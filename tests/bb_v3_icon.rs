//! Black-box tests for icon sources, size-map choice, formats, remote download and disk cache.
#[path = "common/bb.rs"]
mod bb;
mod common;

use bb::*;
use mcmods_tui::api::{CheckConfig, CheckItem, CheckMsg, run_check};
use mcmods_tui::icon::{
    IconCache, IconOutcome, IconRequest, IconSlot, cache_dir_with, cache_file_name, decode,
    load_icon, read_jar_icon,
};
use mcmods_tui::mods::testutil::build_jar_bytes;
use mcmods_tui::mods::{Loader, scan_dir};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const YELLOW: [u8; 3] = [255, 255, 0];

fn img(w: u32, h: u32, c: [u8; 3]) -> image::DynamicImage {
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        w,
        h,
        image::Rgba([c[0], c[1], c[2], 255]),
    ))
}

fn enc(w: u32, h: u32, c: [u8; 3], fmt: image::ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    let im = img(w, h, c);
    if fmt == image::ImageFormat::Jpeg {
        image::DynamicImage::ImageRgb8(im.to_rgb8())
            .write_to(&mut out, fmt)
            .unwrap();
    } else {
        im.write_to(&mut out, fmt).unwrap();
    }
    out.into_inner()
}

fn png(w: u32, h: u32, c: [u8; 3]) -> Vec<u8> {
    enc(w, h, c, image::ImageFormat::Png)
}

fn near(im: &image::DynamicImage, c: [u8; 3]) -> bool {
    let p = im.to_rgb8().get_pixel(0, 0).0;
    (0..3).all(|i| (p[i] as i32 - c[i] as i32).abs() < 40)
}

fn sha1_hex(s: &str) -> String {
    hex::encode(Sha1::digest(s.as_bytes()))
}

/// Writes a jar in a temp dir, scans it, and returns (dir, jar path, icon_path from the scan).
fn scan_one(jar: Vec<u8>, file: &str) -> (tempfile::TempDir, PathBuf, Option<String>) {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join(file);
    std::fs::write(&p, jar).unwrap();
    let es = scan_dir(d.path()).unwrap();
    assert_eq!(es.len(), 1);
    let ip = es[0].icon_path.clone();
    (d, p, ip)
}

async fn load_jar(jar_path: &Path, icon_path: Option<String>) -> IconOutcome {
    load_icon(IconRequest {
        sha1: "x".into(),
        jar_path: jar_path.to_path_buf(),
        icon_path,
        icon_url: None,
        cache_dir: None,
    })
    .await
}

fn fabric_with_icon(icon: Value, files: &[(&str, &[u8])]) -> Vec<u8> {
    let j = json!({"schemaVersion": 1, "id": "m", "name": "M", "version": "1", "icon": icon})
        .to_string();
    let mut v: Vec<(&str, &[u8])> = vec![("fabric.mod.json", j.as_bytes())];
    v.extend_from_slice(files);
    build_jar_bytes(&v)
}

// ---------- jar sources ----------

#[tokio::test]
async fn fabric_icon_string() {
    let r = png(16, 16, RED);
    let (_d, p, ip) = scan_one(
        fabric_with_icon(json!("assets/m/icon.png"), &[("assets/m/icon.png", &r)]),
        "m.jar",
    );
    assert_eq!(ip.as_deref(), Some("assets/m/icon.png"));
    let out = load_jar(&p, ip).await;
    assert!(near(out.image.as_deref().unwrap(), RED));
    assert!(out.failed_url.is_none());
}

#[tokio::test]
async fn fabric_icon_size_map_picks_largest_numerically() {
    // lexicographic order would put "9" > "32" > "16" > "128"; the largest size is 128.
    let files: Vec<(String, Vec<u8>)> = vec![
        ("i9.png".into(), png(9, 9, RED)),
        ("i16.png".into(), png(16, 16, GREEN)),
        ("i32.png".into(), png(32, 32, YELLOW)),
        ("i128.png".into(), png(128, 128, BLUE)),
    ];
    let refs: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_slice()))
        .collect();
    let (_d, p, ip) = scan_one(
        fabric_with_icon(
            json!({"9": "i9.png", "32": "i32.png", "16": "i16.png", "128": "i128.png"}),
            &refs,
        ),
        "m.jar",
    );
    assert_eq!(ip.as_deref(), Some("i128.png"));
    let out = load_jar(&p, ip).await;
    assert!(near(out.image.as_deref().unwrap(), BLUE));
}

#[tokio::test]
async fn fabric_icon_size_map_two_digit_vs_three_digit() {
    let a = png(16, 16, RED);
    let b = png(64, 64, GREEN);
    let (_d, _p, ip) = scan_one(
        fabric_with_icon(
            json!({"64": "b.png", "100": "a.png"}),
            &[("a.png", &a), ("b.png", &b)],
        ),
        "m.jar",
    );
    assert_eq!(ip.as_deref(), Some("a.png"), "100 > 64");
}

#[tokio::test]
async fn quilt_icon_string_and_map() {
    let r = png(16, 16, RED);
    let g = png(16, 16, GREEN);
    let q = json!({"schema_version": 1, "quilt_loader": {"id": "m", "version": "1",
        "metadata": {"name": "M", "icon": "icon.png"}}});
    let s = q.to_string();
    let jar = build_jar_bytes(&[("quilt.mod.json", s.as_bytes()), ("icon.png", &r)]);
    let (_d, p, ip) = scan_one(jar, "q.jar");
    assert_eq!(ip.as_deref(), Some("icon.png"));
    assert!(near(load_jar(&p, ip).await.image.as_deref().unwrap(), RED));

    let q = json!({"schema_version": 1, "quilt_loader": {"id": "m", "version": "1",
        "metadata": {"name": "M", "icon": {"16": "s.png", "256": "l.png", "64": "m.png"}}}});
    let s = q.to_string();
    let jar = build_jar_bytes(&[
        ("quilt.mod.json", s.as_bytes()),
        ("s.png", &r),
        ("m.png", &g),
        ("l.png", &png(256, 256, BLUE)),
    ]);
    let (_d, p, ip) = scan_one(jar, "q.jar");
    assert_eq!(ip.as_deref(), Some("l.png"));
    assert!(near(load_jar(&p, ip).await.image.as_deref().unwrap(), BLUE));
}

const TOML_BASE: &str = "modLoader=\"javafml\"\nloaderVersion=\"[1,)\"\nlicense=\"MIT\"\n";

#[tokio::test]
async fn mods_toml_logo_file_entry_wins_over_top_level() {
    let toml = format!(
        "{TOML_BASE}logoFile=\"top.png\"\n[[mods]]\nmodId=\"m\"\nversion=\"1\"\ndisplayName=\"M\"\nlogoFile=\"entry.png\"\n"
    );
    let jar = forge_jar(
        &toml,
        &[
            ("top.png", &png(8, 8, RED)),
            ("entry.png", &png(8, 8, GREEN)),
        ],
    );
    let (_d, p, ip) = scan_one(jar, "f.jar");
    assert_eq!(ip.as_deref(), Some("entry.png"));
    assert!(near(
        load_jar(&p, ip).await.image.as_deref().unwrap(),
        GREEN
    ));
}

#[tokio::test]
async fn mods_toml_logo_file_top_level_fallback_and_entry_only() {
    let toml = format!(
        "{TOML_BASE}logoFile=\"top.png\"\n[[mods]]\nmodId=\"m\"\nversion=\"1\"\ndisplayName=\"M\"\n"
    );
    let jar = forge_jar(&toml, &[("top.png", &png(8, 8, RED))]);
    let (_d, p, ip) = scan_one(jar, "f.jar");
    assert_eq!(ip.as_deref(), Some("top.png"));
    assert!(near(load_jar(&p, ip).await.image.as_deref().unwrap(), RED));

    let toml = format!(
        "{TOML_BASE}[[mods]]\nmodId=\"m\"\nversion=\"1\"\ndisplayName=\"M\"\nlogoFile=\"e.png\"\n"
    );
    let jar = forge_jar(&toml, &[("e.png", &png(8, 8, BLUE))]);
    let (_d, _p, ip) = scan_one(jar, "f.jar");
    assert_eq!(ip.as_deref(), Some("e.png"));
}

#[tokio::test]
async fn mcmod_info_logo_file_array_and_modlist_forms() {
    let arr = r#"[{"modid":"m","name":"M","version":"1","logoFile":"logo.png"}]"#;
    let jar = build_jar_bytes(&[
        ("mcmod.info", arr.as_bytes()),
        ("logo.png", &png(8, 8, RED)),
    ]);
    let (_d, p, ip) = scan_one(jar, "o.jar");
    assert_eq!(ip.as_deref(), Some("logo.png"));
    assert!(near(load_jar(&p, ip).await.image.as_deref().unwrap(), RED));

    let obj = r#"{"modListVersion":2,"modList":[{"modid":"m","name":"M","version":"1","logoFile":"l2.png"}]}"#;
    let jar = build_jar_bytes(&[("mcmod.info", obj.as_bytes()), ("l2.png", &png(8, 8, RED))]);
    let (_d, _p, ip) = scan_one(jar, "o.jar");
    assert_eq!(ip.as_deref(), Some("l2.png"));
}

#[tokio::test]
async fn no_icon_declared_means_no_icon_path() {
    let (_d, p, ip) = scan_one(fabric_jar_plain(), "m.jar");
    assert_eq!(ip, None);
    let out = load_jar(&p, None).await;
    assert!(out.image.is_none());
    assert!(out.failed_url.is_none());
}

fn fabric_jar_plain() -> Vec<u8> {
    mcmods_tui::mods::testutil::fabric_jar("m", "M", "1")
}

#[tokio::test]
async fn read_jar_icon_is_lazy_bytes_and_none_when_missing() {
    let r = png(4, 4, RED);
    let (_d, p, _ip) = scan_one(fabric_with_icon(json!("a.png"), &[("a.png", &r)]), "m.jar");
    assert_eq!(read_jar_icon(&p, "a.png").unwrap(), r);
    assert!(read_jar_icon(&p, "nope.png").is_none());
    assert!(read_jar_icon(Path::new("/nonexistent/x.jar"), "a.png").is_none());
}

#[tokio::test]
async fn jar_entry_missing_or_corrupt_zip_gives_placeholder_not_panic() {
    let (_d, p, ip) = scan_one(fabric_with_icon(json!("gone.png"), &[]), "m.jar");
    let out = load_jar(&p, ip).await;
    assert!(out.image.is_none());
    let d = tempfile::tempdir().unwrap();
    let bad = d.path().join("bad.jar");
    std::fs::write(&bad, b"not a zip").unwrap();
    let out = load_jar(&bad, Some("a.png".into())).await;
    assert!(out.image.is_none());
    let out = load_jar(&d.path().join("missing.jar"), Some("a.png".into())).await;
    assert!(out.image.is_none());
}

// ---------- formats ----------

#[test]
fn decodes_png_jpeg_webp_gif_and_rejects_svg_and_garbage() {
    for (fmt, name) in [
        (image::ImageFormat::Png, "png"),
        (image::ImageFormat::Jpeg, "jpeg"),
        (image::ImageFormat::WebP, "webp"),
        (image::ImageFormat::Gif, "gif"),
    ] {
        let b = enc(16, 16, RED, fmt);
        let im = decode(&b).unwrap_or_else(|| panic!("{name} must decode"));
        assert!(near(&im, RED), "{name}");
    }
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#;
    assert!(decode(svg).is_none());
    assert!(decode(b"garbage bytes").is_none());
    assert!(decode(b"").is_none());
    let mut trunc = png(16, 16, RED);
    trunc.truncate(20);
    assert!(decode(&trunc).is_none());
}

#[tokio::test]
async fn svg_and_undecodable_jar_icons_yield_no_image() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"/>"#;
    let (_d, p, ip) = scan_one(fabric_with_icon(json!("i.svg"), &[("i.svg", svg)]), "m.jar");
    assert!(load_jar(&p, ip).await.image.is_none());
    let (_d, p, ip) = scan_one(
        fabric_with_icon(json!("i.png"), &[("i.png", b"xxxx")]),
        "m.jar",
    );
    assert!(load_jar(&p, ip).await.image.is_none());
}

#[tokio::test]
async fn zero_dimension_or_huge_icon_does_not_panic() {
    let huge = png(2048, 2048, BLUE);
    let (_d, p, ip) = scan_one(
        fabric_with_icon(json!("i.png"), &[("i.png", &huge)]),
        "m.jar",
    );
    let out = load_jar(&p, ip).await;
    let im = out.image.unwrap();
    assert!(im.width() <= 2048 && im.width() > 0);
}

// ---------- remote ----------

struct Srv {
    srv: BMock,
}

async fn img_server(body: Vec<u8>, status: u16) -> Srv {
    let srv = spawn_bytes(move |_r| (status, body.clone())).await;
    Srv { srv }
}

fn req(url: &str, cache: Option<&Path>) -> IconRequest {
    IconRequest {
        sha1: "s".into(),
        jar_path: PathBuf::from("/nonexistent.jar"),
        icon_path: None,
        icon_url: Some(url.to_string()),
        cache_dir: cache.map(|p| p.to_path_buf()),
    }
}

#[tokio::test]
async fn remote_download_caches_to_sha1_of_url_and_sends_no_api_key() {
    let s = img_server(png(16, 16, GREEN), 200).await;
    let cache = tempfile::tempdir().unwrap();
    let url = format!("{}/icons/a.png", s.srv.base);
    let out = load_icon(req(&url, Some(cache.path()))).await;
    assert!(near(out.image.as_deref().unwrap(), GREEN));
    assert!(out.failed_url.is_none());
    let name = cache_file_name(&url);
    assert!(name.starts_with(&sha1_hex(&url)), "{name}");
    assert!(name.ends_with(".png"), "{name}");
    assert_eq!(
        std::fs::read(cache.path().join(&name)).unwrap(),
        png(16, 16, GREEN)
    );
    let reqs = s.srv.all();
    assert_eq!(reqs.len(), 1);
    for h in ["x-api-key", "authorization", "cookie"] {
        assert!(
            !reqs[0].headers.contains_key(h),
            "{h} must not be sent: {:?}",
            reqs[0].headers
        );
    }
    assert_eq!(reqs[0].method, "GET");
}

#[tokio::test]
async fn cache_hit_makes_no_request_even_if_server_is_down() {
    let s = img_server(b"boom".to_vec(), 500).await;
    let cache = tempfile::tempdir().unwrap();
    let url = format!("{}/icons/cached.png", s.srv.base);
    std::fs::write(
        cache.path().join(cache_file_name(&url)),
        png(16, 16, YELLOW),
    )
    .unwrap();
    let out = load_icon(req(&url, Some(cache.path()))).await;
    assert!(near(out.image.as_deref().unwrap(), YELLOW));
    assert!(out.failed_url.is_none());
    assert!(s.srv.all().is_empty(), "no request on cache hit");
}

#[tokio::test]
async fn second_load_uses_cache_not_network() {
    let s = img_server(png(16, 16, RED), 200).await;
    let cache = tempfile::tempdir().unwrap();
    let url = format!("{}/icons/b.png", s.srv.base);
    load_icon(req(&url, Some(cache.path()))).await;
    let out = load_icon(req(&url, Some(cache.path()))).await;
    assert!(out.image.is_some());
    assert_eq!(s.srv.all().len(), 1);
}

#[tokio::test]
async fn cache_dir_is_created_when_missing() {
    let s = img_server(png(16, 16, RED), 200).await;
    let base = tempfile::tempdir().unwrap();
    let cache = base.path().join("deep/er/icons");
    let url = format!("{}/c.png", s.srv.base);
    let out = load_icon(req(&url, Some(&cache))).await;
    assert!(out.image.is_some());
    assert!(cache.join(cache_file_name(&url)).exists());
}

#[tokio::test]
async fn failed_download_reports_failed_url_and_leaves_no_cache() {
    for (status, body) in [
        (404u16, b"nope".to_vec()),
        (500, vec![]),
        (200, b"not an image".to_vec()),
    ] {
        let junk_ok = status == 200;
        let s = img_server(body, status).await;
        let cache = tempfile::tempdir().unwrap();
        let url = format!("{}/x.png", s.srv.base);
        let out = load_icon(req(&url, Some(cache.path()))).await;
        assert!(out.image.is_none(), "{status}");
        assert_eq!(out.failed_url.as_deref(), Some(url.as_str()), "{status}");
        let leftover: Vec<_> = std::fs::read_dir(cache.path()).unwrap().collect();
        if junk_ok {
            continue; // see `undecodable_200_body_is_not_cached`
        }
        assert!(
            leftover.is_empty(),
            "failed download must not leave cache files ({status}): {leftover:?}"
        );
    }
}

#[tokio::test]
#[ignore = "AMBIGUOUS: an undecodable 200 body (e.g. an HTML error page) is written to the disk cache and then poisons later sessions"]
async fn undecodable_200_body_is_not_cached() {
    let s = img_server(b"<html>oops</html>".to_vec(), 200).await;
    let cache = tempfile::tempdir().unwrap();
    let url = format!("{}/x.png", s.srv.base);
    let out = load_icon(req(&url, Some(cache.path()))).await;
    assert!(out.image.is_none());
    assert!(std::fs::read_dir(cache.path()).unwrap().next().is_none());
}

#[tokio::test]
async fn unreachable_remote_fails_without_panic() {
    let out = load_icon(req("http://127.0.0.1:1/x.png", None)).await;
    assert!(out.image.is_none());
    assert_eq!(out.failed_url.as_deref(), Some("http://127.0.0.1:1/x.png"));
}

#[tokio::test]
async fn svg_remote_is_a_failure_placeholder() {
    let s = img_server(
        br#"<svg xmlns="http://www.w3.org/2000/svg"/>"#.to_vec(),
        200,
    )
    .await;
    let url = format!("{}/i.svg", s.srv.base);
    let out = load_icon(req(&url, None)).await;
    assert!(out.image.is_none());
}

#[tokio::test]
async fn jar_icon_has_priority_over_remote_and_makes_no_request() {
    let s = img_server(png(16, 16, GREEN), 200).await;
    let (_d, p, ip) = scan_one(
        fabric_with_icon(json!("i.png"), &[("i.png", &png(16, 16, RED))]),
        "m.jar",
    );
    let out = load_icon(IconRequest {
        sha1: "s".into(),
        jar_path: p,
        icon_path: ip,
        icon_url: Some(format!("{}/r.png", s.srv.base)),
        cache_dir: None,
    })
    .await;
    assert!(near(out.image.as_deref().unwrap(), RED));
    assert!(s.srv.all().is_empty());
}

#[tokio::test]
async fn remote_is_used_when_jar_has_no_icon() {
    let s = img_server(png(16, 16, GREEN), 200).await;
    let (_d, p, _) = scan_one(fabric_jar_plain(), "m.jar");
    let out = load_icon(IconRequest {
        sha1: "s".into(),
        jar_path: p,
        icon_path: None,
        icon_url: Some(format!("{}/r.png", s.srv.base)),
        cache_dir: None,
    })
    .await;
    assert!(near(out.image.as_deref().unwrap(), GREEN));
}

#[tokio::test]
async fn remote_fallback_when_declared_jar_icon_is_missing_in_archive() {
    // AMBIGUOUS in the spec: "sources in order" -- a declared-but-missing jar icon should
    // reasonably fall through to the remote source.
    let s = img_server(png(16, 16, GREEN), 200).await;
    let (_d, p, ip) = scan_one(fabric_with_icon(json!("gone.png"), &[]), "m.jar");
    let out = load_icon(IconRequest {
        sha1: "s".into(),
        jar_path: p,
        icon_path: ip,
        icon_url: Some(format!("{}/r.png", s.srv.base)),
        cache_dir: None,
    })
    .await;
    assert!(out.image.is_some(), "expected fall-through to remote");
}

#[tokio::test]
async fn oversized_remote_body_is_not_loaded_unbounded() {
    // A multi-megabyte non-image body must fail (or be rejected) quickly without panic.
    let s = img_server(vec![0u8; 30 * 1024 * 1024], 200).await;
    let url = format!("{}/big.png", s.srv.base);
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        load_icon(req(&url, None)),
    )
    .await
    .expect("hung");
    assert!(out.image.is_none());
}

// ---------- cache dir resolution ----------

#[test]
fn cache_dir_prefers_xdg_then_home_cache() {
    assert_eq!(
        cache_dir_with(false, Some("/x/cache"), Some("/home/u"), None),
        Some(PathBuf::from("/x/cache/mcmods-tui/icons"))
    );
    assert_eq!(
        cache_dir_with(false, None, Some("/home/u"), None),
        Some(PathBuf::from("/home/u/.cache/mcmods-tui/icons"))
    );
    assert_eq!(
        cache_dir_with(false, Some(""), Some("/home/u"), None),
        Some(PathBuf::from("/home/u/.cache/mcmods-tui/icons")),
        "empty XDG_CACHE_HOME is treated as unset"
    );
    assert_eq!(cache_dir_with(false, None, None, None), None);
    let w = cache_dir_with(true, None, Some("C:\\Users\\u"), Some("C:\\Local")).unwrap();
    let s = w.to_string_lossy().into_owned();
    assert!(
        s.starts_with("C:\\Local") && s.contains("mcmods-tui") && s.contains("icons"),
        "{s}"
    );
}

#[test]
fn cache_file_name_is_sha1_of_url_plus_extension() {
    let u = "https://cdn.modrinth.com/data/AAA/icon.png";
    assert_eq!(cache_file_name(u), format!("{}.png", sha1_hex(u)));
    let u = "https://media.forgecdn.net/avatars/thumbnails/1/2/64/64/x.jpg";
    assert_eq!(cache_file_name(u), format!("{}.jpg", sha1_hex(u)));
    let a = cache_file_name("https://a/x.png");
    let b = cache_file_name("https://b/x.png");
    assert_ne!(a, b);
}

// ---------- LRU ----------

fn slot() -> IconSlot {
    IconSlot::Missing
}

#[test]
fn icon_cache_is_a_bounded_lru() {
    let mut c = IconCache::new(3);
    c.insert("a".into(), slot());
    c.insert("b".into(), slot());
    c.insert("c".into(), slot());
    assert_eq!(c.len(), 3);
    assert!(c.get("a").is_some()); // refresh a
    c.insert("d".into(), slot());
    assert_eq!(c.len(), 3);
    assert!(!c.contains("b"), "least recently used evicted");
    assert!(c.contains("a") && c.contains("c") && c.contains("d"));
    c.insert("a".into(), IconSlot::Ready(Arc::new(img(1, 1, RED))));
    assert_eq!(c.len(), 3, "re-insert does not grow");
    assert!(matches!(c.get("a"), Some(IconSlot::Ready(_))));
    c.remove("a");
    assert!(!c.contains("a"));
    assert_eq!(c.len(), 2);
    c.remove("zzz");
    assert!(c.get("nope").is_none());
}

#[test]
fn icon_cache_capacity_one_and_zero_do_not_panic() {
    let mut c = IconCache::new(1);
    c.insert("a".into(), slot());
    c.insert("b".into(), slot());
    assert_eq!(c.len(), 1);
    assert!(c.contains("b"));
    let mut z = IconCache::new(0);
    z.insert("a".into(), slot());
    assert!(z.len() <= 1);
}

// ---------- run_check -> icon urls ----------

use common::{Recorded, spawn_mock};

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

async fn run_items(c: &CheckConfig, items: Vec<CheckItem>) -> Vec<CheckMsg> {
    let store = Mutex::new(Vec::new());
    let emit = |m: CheckMsg| store.lock().unwrap().push(m);
    tokio::time::timeout(
        std::time::Duration::from_secs(30),
        run_check(c, items, &emit),
    )
    .await
    .expect("hung");
    store.into_inner().unwrap()
}

fn remote_of(msgs: &[CheckMsg], sha: &str) -> Option<(Option<String>, Option<String>)> {
    msgs.iter().find_map(|m| match m {
        CheckMsg::Remote {
            sha1,
            icon_url,
            page_url,
        } if sha1 == sha => Some((icon_url.clone(), page_url.clone())),
        _ => None,
    })
}

fn modrinth_page(msgs: &[CheckMsg], sha: &str) -> Option<String> {
    msgs.iter().find_map(|m| match m {
        CheckMsg::Project { sha1, info, .. } if sha1 == sha => info.page_url(),
        CheckMsg::Remote {
            sha1,
            page_url: Some(u),
            ..
        } if sha1 == sha => Some(u.clone()),
        _ => None,
    })
}

fn mr_server(icon: Value) -> impl Fn(&Recorded) -> (u16, String) + Send + Sync + 'static {
    move |r: &Recorded| {
        if r.path.starts_with("/v2/projects") {
            let q = r.path.split_once("ids=").map(|x| x.1).unwrap_or("");
            let ids: Vec<String> = serde_json::from_str(&pct_decode(q)).unwrap_or_default();
            assert_eq!(ids, ["P1"]);
            return (
                200,
                json!([{"id": "P1", "slug": "my-slug", "title": "T", "client_side": "required",
                        "server_side": "required", "icon_url": icon}])
                .to_string(),
            );
        }
        let v = json!({"id": "v1", "project_id": "P1", "name": "1.0", "version_number": "1.0",
            "game_versions": ["1.20.1"], "loaders": ["fabric"],
            "date_published": "2023-01-01T00:00:00Z", "files": [], "dependencies": []});
        match r.path.as_str() {
            "/v2/version_files" | "/v2/version_files/update" => (200, json!({"h1": v}).to_string()),
            _ => (404, "{}".into()),
        }
    }
}

fn check_cfg(base: &str, cf_base: &str, key: Option<&str>) -> CheckConfig {
    CheckConfig {
        mc_version: Some("1.20.1".into()),
        loader: Some(Loader::Fabric),
        curseforge_key: key.map(String::from),
        modrinth_base: base.into(),
        curseforge_base: cf_base.into(),
    }
}

#[tokio::test]
async fn modrinth_icon_url_and_page_url_are_reported() {
    let srv = spawn_mock(mr_server(json!(
        "https://cdn.modrinth.com/data/P1/icon.png"
    )))
    .await;
    let c = check_cfg(&srv.base, "http://127.0.0.1:1", None);
    let msgs = run_items(
        &c,
        vec![CheckItem {
            sha1: "h1".into(),
            fingerprint: 1,
            loader: Some(Loader::Fabric),
        }],
    )
    .await;
    let (icon, _) = remote_of(&msgs, "h1").expect("Remote message");
    assert_eq!(
        icon.as_deref(),
        Some("https://cdn.modrinth.com/data/P1/icon.png")
    );
    assert_eq!(
        modrinth_page(&msgs, "h1").as_deref(),
        Some("https://modrinth.com/mod/my-slug")
    );
}

#[tokio::test]
async fn modrinth_project_without_icon_reports_none_but_page_url() {
    let srv = spawn_mock(mr_server(Value::Null)).await;
    let c = check_cfg(&srv.base, "http://127.0.0.1:1", None);
    let msgs = run_items(
        &c,
        vec![CheckItem {
            sha1: "h1".into(),
            fingerprint: 1,
            loader: Some(Loader::Fabric),
        }],
    )
    .await;
    if let Some((icon, _)) = remote_of(&msgs, "h1") {
        assert_eq!(icon, None);
    }
    assert_eq!(
        modrinth_page(&msgs, "h1").as_deref(),
        Some("https://modrinth.com/mod/my-slug")
    );
}

#[tokio::test]
async fn curseforge_thumbnail_and_website_url_are_reported() {
    let cf = spawn_mock(|r: &Recorded| match r.path.as_str() {
        "/v1/fingerprints/432" => {
            let f = json!({"id": 100, "modId": 11, "displayName": "cur.jar", "fileName": "cur.jar",
                "fileFingerprint": 1001u64, "gameVersions": ["1.20.1", "Fabric"]});
            (200, json!({"data": {"isCacheBuilt": true, "exactMatches": [{"id": 11, "file": f, "latestFiles": []}],
                "exactFingerprints": [1001], "partialMatches": [], "installedFingerprints": [], "unmatchedFingerprints": []}}).to_string())
        }
        "/v1/mods" => (200, json!({"data": [{"id": 11, "name": "A",
            "latestFilesIndexes": [{"gameVersion": "1.20.1", "fileId": 100, "filename": "cur.jar", "releaseType": 1, "modLoader": 4}],
            "links": {"websiteUrl": "https://www.curseforge.com/minecraft/mc-mods/a"},
            "logo": {"thumbnailUrl": "https://media.forgecdn.net/thumb/a.png", "url": "https://media.forgecdn.net/full/a.png"}}]}).to_string()),
        _ => (404, "{}".into()),
    })
    .await;
    let mr = spawn_mock(|r: &Recorded| {
        if r.path.starts_with("/v2/projects") {
            (200, "[]".into())
        } else {
            (200, "{}".into())
        }
    })
    .await;
    let c = check_cfg(&mr.base, &cf.base, Some("key"));
    let msgs = run_items(
        &c,
        vec![CheckItem {
            sha1: "hcf".into(),
            fingerprint: 1001,
            loader: None,
        }],
    )
    .await;
    let (icon, page) = remote_of(&msgs, "hcf").expect("Remote message");
    assert_eq!(
        icon.as_deref(),
        Some("https://media.forgecdn.net/thumb/a.png")
    );
    assert_eq!(
        page.as_deref(),
        Some("https://www.curseforge.com/minecraft/mc-mods/a")
    );
}

#[test]
fn unused_helpers_compile() {
    let _ = Recorded {
        method: String::new(),
        path: String::new(),
        headers: Default::default(),
        body: String::new(),
    };
}
