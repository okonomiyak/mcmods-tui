//! Icon preview pane: path extraction, remote fetch + cache, placeholder, pane layout.
#[path = "common/bb.rs"]
mod bb;
mod common;

use bb::*;
use common::*;
use mcmods_tui::api::{CheckConfig, CheckItem, CheckMsg, run_check};
use mcmods_tui::app::{App, Effect};
use mcmods_tui::event::AppEvent;
use mcmods_tui::icon::{IconRequest, IconSlot, cache_file_name, decode, load_icon, read_jar_icon};
use mcmods_tui::mods::Loader;
use mcmods_tui::mods::metadata::parse_jar;
use mcmods_tui::mods::testutil::{build_jar, build_jar_bytes};
use serde_json::json;
use std::sync::{Arc, Mutex};

fn png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(w, h, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
    let mut out = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

fn render_text(app: &mut App, w: u16, h: u16) -> String {
    use ratatui::{Terminal, backend::TestBackend};
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| mcmods_tui::ui::draw(f, app)).unwrap();
    let buf = term.backend().buffer().clone();
    let mut s = String::new();
    for y in 0..h {
        let mut skip = 0;
        for x in 0..w {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            let sym = buf[(x, y)].symbol();
            skip = ratatui::text::Line::from(sym).width().saturating_sub(1);
            s.push_str(sym);
        }
        s.push('\n');
    }
    s
}

// ---------- icon path extraction ----------

fn icon_of(files: &[(&str, &str)]) -> Option<String> {
    parse_jar(&build_jar(files)).unwrap().icon
}

#[test]
fn fabric_icon_string_and_size_map() {
    assert_eq!(
        icon_of(&[(
            "fabric.mod.json",
            r#"{"id":"a","icon":"assets/a/icon.png"}"#
        )])
        .as_deref(),
        Some("assets/a/icon.png")
    );
    assert_eq!(
        icon_of(&[(
            "fabric.mod.json",
            r#"{"id":"a","icon":{"16":"s.png","128":"big.png","64":"mid.png"}}"#
        )])
        .as_deref(),
        Some("big.png")
    );
    // sizes compare numerically, not lexically ("9" < "128")
    assert_eq!(
        icon_of(&[(
            "fabric.mod.json",
            r#"{"id":"a","icon":{"9":"x.png","128":"y.png"}}"#
        )])
        .as_deref(),
        Some("y.png")
    );
    assert_eq!(icon_of(&[("fabric.mod.json", r#"{"id":"a"}"#)]), None);
    assert_eq!(
        icon_of(&[("fabric.mod.json", r#"{"id":"a","icon":""}"#)]),
        None
    );
    assert_eq!(
        icon_of(&[("fabric.mod.json", r#"{"id":"a","icon":5}"#)]),
        None
    );
    assert_eq!(
        icon_of(&[("fabric.mod.json", r#"{"id":"a","icon":"/lead.png"}"#)]).as_deref(),
        Some("lead.png")
    );
}

#[test]
fn quilt_icon_string_and_size_map() {
    let q = |icon: serde_json::Value| {
        icon_of(&[(
            "quilt.mod.json",
            &json!({"quilt_loader":{"id":"q","version":"1","metadata":{"name":"Q","icon":icon}}})
                .to_string(),
        )])
    };
    assert_eq!(q(json!("q.png")).as_deref(), Some("q.png"));
    assert_eq!(
        q(json!({"32":"a.png","256":"b.png"})).as_deref(),
        Some("b.png")
    );
    assert_eq!(q(json!(null)), None);
}

#[test]
fn forge_logo_file_top_level_or_in_mods_entry() {
    assert_eq!(
        icon_of(&[(
            "META-INF/mods.toml",
            "logoFile=\"top.png\"\n[[mods]]\nmodId=\"m\"\n"
        )])
        .as_deref(),
        Some("top.png")
    );
    assert_eq!(
        icon_of(&[(
            "META-INF/mods.toml",
            "logoFile=\"top.png\"\n[[mods]]\nmodId=\"m\"\nlogoFile=\"entry.png\"\n"
        )])
        .as_deref(),
        Some("entry.png")
    );
    assert_eq!(
        icon_of(&[(
            "META-INF/neoforge.mods.toml",
            "[[mods]]\nmodId=\"m\"\nlogoFile=\"nf.png\"\n"
        )])
        .as_deref(),
        Some("nf.png")
    );
    assert_eq!(
        icon_of(&[("META-INF/mods.toml", "[[mods]]\nmodId=\"m\"\n")]),
        None
    );
}

#[test]
fn mcmod_info_logo_file() {
    assert_eq!(
        icon_of(&[("mcmod.info", r#"[{"modid":"o","logoFile":"/logo.png"}]"#)]).as_deref(),
        Some("logo.png")
    );
    assert_eq!(
        icon_of(&[(
            "mcmod.info",
            r#"{"modList":[{"modid":"o","logoFile":"l.png"}]}"#
        )])
        .as_deref(),
        Some("l.png")
    );
}

#[test]
fn entry_stores_path_and_bytes_are_read_lazily_from_the_jar() {
    let d = tempfile::tempdir().unwrap();
    let icon = png(32, 32, [200, 10, 10]);
    let jar = build_jar_bytes(&[
        (
            "fabric.mod.json",
            br#"{"id":"a","name":"A","version":"1","icon":"assets/a/icon.png"}"#,
        ),
        ("assets/a/icon.png", &icon),
    ]);
    write_jar(d.path(), "a.jar", &jar);
    let app = app_for(d.path());
    let e = &app.entries[0];
    assert_eq!(e.icon_path.as_deref(), Some("assets/a/icon.png"));
    let bytes = read_jar_icon(&e.path, e.icon_path.as_deref().unwrap()).unwrap();
    assert_eq!(bytes, icon);
    assert!(read_jar_icon(&e.path, "nope.png").is_none());
}

// ---------- loading: jar first, then remote with disk cache ----------

fn req(
    jar: &std::path::Path,
    path: Option<&str>,
    url: Option<&str>,
    cache: Option<&std::path::Path>,
) -> IconRequest {
    IconRequest {
        sha1: "sha".into(),
        jar_path: jar.to_path_buf(),
        icon_path: path.map(String::from),
        icon_url: url.map(String::from),
        cache_dir: cache.map(|p| p.to_path_buf()),
    }
}

#[tokio::test]
async fn jar_icon_wins_over_remote() {
    let d = tempfile::tempdir().unwrap();
    let jar = build_jar_bytes(&[("i.png", &png(8, 8, [1, 2, 3]))]);
    write_jar(d.path(), "a.jar", &jar);
    let srv = spawn_bytes(|_| (200, vec![])).await;
    let out = load_icon(req(
        &d.path().join("a.jar"),
        Some("i.png"),
        Some(&format!("{}/x.png", srv.base)),
        None,
    ))
    .await;
    assert!(out.image.is_some());
    assert!(out.failed_url.is_none());
    assert!(
        srv.all().is_empty(),
        "remote is not contacted when the jar has an icon"
    );
}

#[tokio::test]
async fn remote_fetch_is_cached_on_disk() {
    let d = tempfile::tempdir().unwrap();
    let cache = d.path().join("cache");
    let body = png(64, 64, [9, 9, 200]);
    let b2 = body.clone();
    let srv = spawn_bytes(move |r| {
        if r.path == "/icons/p.png" {
            (200, b2.clone())
        } else {
            (404, vec![])
        }
    })
    .await;
    let url = format!("{}/icons/p.png", srv.base);
    let jar = d.path().join("none.jar");
    let a = load_icon(req(&jar, None, Some(&url), Some(&cache))).await;
    assert!(a.image.is_some());
    assert_eq!(srv.all().len(), 1);
    let r = &srv.all()[0];
    assert!(r.headers["user-agent"].starts_with("okonomiyak/mcmods-tui/"));
    assert!(!r.headers.contains_key("x-api-key"));
    let cached = cache.join(cache_file_name(&url));
    assert_eq!(std::fs::read(&cached).unwrap(), body);
    // second load: served from disk, no new request
    let b = load_icon(req(&jar, None, Some(&url), Some(&cache))).await;
    assert!(b.image.is_some());
    assert_eq!(srv.all().len(), 1, "cache hit must not hit the network");
    // no leftover temp files
    let names: Vec<_> = std::fs::read_dir(&cache)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
}

#[tokio::test]
async fn failed_remote_reports_failed_url_and_svg_is_rejected() {
    let d = tempfile::tempdir().unwrap();
    let cache = d.path().join("cache");
    let srv = spawn_bytes(|r| match r.path.as_str() {
        "/logo.svg" => (
            200,
            b"<svg xmlns='http://www.w3.org/2000/svg'></svg>".to_vec(),
        ),
        _ => (404, b"nope".to_vec()),
    })
    .await;
    let jar = d.path().join("none.jar");
    for p in ["/missing.png", "/logo.svg"] {
        let url = format!("{}{p}", srv.base);
        let out = load_icon(req(&jar, None, Some(&url), Some(&cache))).await;
        assert!(out.image.is_none());
        assert_eq!(out.failed_url.as_deref(), Some(url.as_str()));
    }
    // unreachable host
    let out = load_icon(req(&jar, None, Some("http://127.0.0.1:1/x.png"), None)).await;
    assert!(out.image.is_none() && out.failed_url.is_some());
    // nothing at all
    let out = load_icon(req(&jar, None, None, None)).await;
    assert!(out.image.is_none() && out.failed_url.is_none());
}

// ---------- app: requests, LRU, no retry loops ----------

fn pane_app(n: usize) -> (tempfile::TempDir, App) {
    let d = numbered_dir(n);
    let mut app = app_for(d.path());
    app.pane = true;
    app.term_width = 120;
    (d, app)
}

fn load_effect(e: Option<Effect>) -> IconRequest {
    match e {
        Some(Effect::LoadIcon(r)) => r,
        other => panic!("expected LoadIcon, got {other:?}"),
    }
}

#[test]
fn request_only_for_cursor_row_and_only_once() {
    let (_d, mut app) = pane_app(5);
    let r = load_effect(app.icon_request());
    assert_eq!(r.sha1, app.entries[0].sha1);
    assert!(app.icon_request().is_none(), "already in flight");
    // cursor moves: a new request for the new row (the old one may be cancelled by main)
    keys(&mut app, "j");
    let r2 = load_effect(app.icon_request());
    assert_eq!(r2.sha1, app.entries[1].sha1);
    assert_eq!(app.icon_inflight.as_deref(), Some(r2.sha1.as_str()));
    // result of the stale request arrives: cached, but the in-flight slot is untouched
    app.handle_event(AppEvent::Icon(mcmods_tui::icon::IconOutcome {
        sha1: r.sha1.clone(),
        image: None,
        failed_url: None,
    }));
    assert_eq!(app.icon_inflight.as_deref(), Some(r2.sha1.as_str()));
    assert!(app.icons.contains(&r.sha1));
    // answer for the current row: no further requests, no retry loop even though Missing
    app.handle_event(AppEvent::Icon(mcmods_tui::icon::IconOutcome {
        sha1: r2.sha1.clone(),
        image: None,
        failed_url: None,
    }));
    assert!(app.icon_inflight.is_none());
    assert!(app.icon_request().is_none());
    keys(&mut app, "k");
    assert!(
        app.icon_request().is_none(),
        "cached Missing is not retried"
    );
}

#[test]
fn no_requests_when_hidden_or_disabled() {
    let (_d, mut app) = pane_app(2);
    app.pane = false;
    assert!(app.icon_request().is_none());
    app.pane = true;
    app.term_width = 79;
    assert!(app.icon_request().is_none(), "auto-hidden below 80 cols");
    app.term_width = 80;
    app.picker = None; // --image-protocol none
    assert!(app.icon_request().is_none());
}

#[test]
fn failed_urls_are_not_requested_again_in_the_session() {
    let (_d, mut app) = pane_app(2);
    app.entries[0].icon_url = Some("https://cdn.example/a.png".into());
    let r = load_effect(app.icon_request());
    assert_eq!(r.icon_url.as_deref(), Some("https://cdn.example/a.png"));
    app.handle_event(AppEvent::Icon(mcmods_tui::icon::IconOutcome {
        sha1: r.sha1.clone(),
        image: None,
        failed_url: Some("https://cdn.example/a.png".into()),
    }));
    // even if the cache entry is dropped (e.g. a Remote message), the URL is not offered again
    app.icons.remove(&r.sha1);
    let r = load_effect(app.icon_request());
    assert_eq!(r.icon_url, None);
}

#[test]
fn remote_message_sets_urls_and_lets_a_missing_icon_retry() {
    let (_d, mut app) = pane_app(1);
    let r = load_effect(app.icon_request());
    app.handle_event(AppEvent::Icon(mcmods_tui::icon::IconOutcome {
        sha1: r.sha1.clone(),
        image: None,
        failed_url: None,
    }));
    assert!(app.icon_request().is_none());
    let g = app.generation;
    app.handle_event(AppEvent::Check {
        generation: g,
        msg: CheckMsg::Remote {
            sha1: r.sha1.clone(),
            icon_url: Some("https://cdn/x.png".into()),
            page_url: Some("https://www.curseforge.com/minecraft/mc-mods/x".into()),
        },
    });
    assert_eq!(
        app.entries[0].icon_url.as_deref(),
        Some("https://cdn/x.png")
    );
    let r2 = load_effect(app.icon_request());
    assert_eq!(r2.icon_url.as_deref(), Some("https://cdn/x.png"));
}

#[test]
fn decoded_icons_are_kept_in_a_bounded_lru() {
    let (_d, mut app) = pane_app(1);
    let img = Arc::new(image::DynamicImage::new_rgba8(4, 4));
    for i in 0..300 {
        app.icons
            .insert(format!("k{i}"), IconSlot::Ready(img.clone()));
    }
    assert_eq!(app.icons.len(), 64);
}

// ---------- pane layout ----------

#[test]
fn i_toggles_pane_and_it_auto_hides_below_80_columns() {
    let (_d, mut app) = pane_app(3);
    app.pane = false;
    let out = render_text(&mut app, 120, 20);
    assert!(!out.contains("プレビュー"));
    keys(&mut app, "i");
    assert!(app.pane);
    let out = render_text(&mut app, 120, 20);
    assert!(out.contains("プレビュー"), "{out}");
    assert!(out.contains("ファイル: name00.jar"), "{out}");
    // narrower than 80 columns: hidden, but the choice is remembered
    let out = render_text(&mut app, 79, 20);
    assert!(!out.contains("プレビュー"));
    assert!(app.pane);
    let out = render_text(&mut app, 80, 20);
    assert!(out.contains("プレビュー"));
    keys(&mut app, "i");
    assert!(!app.pane);
    assert!(!render_text(&mut app, 120, 20).contains("プレビュー"));
}

#[test]
fn pane_width_is_about_forty_percent_with_a_minimum() {
    let (_d, mut app) = pane_app(1);
    let out = render_text(&mut app, 100, 12);
    let line = out.lines().next().unwrap();
    let idx = line.find("プレビュー").unwrap();
    // the pane starts around column 60 of 100
    let col = ratatui::text::Line::from(&line[..idx]).width();
    assert!((58..=62).contains(&col), "col {col}: {line}");
    let out = render_text(&mut app, 80, 12);
    let line = out.lines().next().unwrap();
    let col = ratatui::text::Line::from(&line[..line.find("プレビュー").unwrap()]).width();
    assert!((46..=50).contains(&col), "col {col}");
}

#[test]
fn placeholder_shows_first_letter_when_there_is_no_icon() {
    let d = tempfile::tempdir().unwrap();
    Fab {
        name: "zeta mod",
        ..Fab::new("zeta")
    }
    .write(d.path(), "zeta.jar");
    let mut app = app_for(d.path());
    app.pane = true;
    let out = render_text(&mut app, 100, 20);
    assert!(out.contains('Z'), "{out}");
    // the same for an SVG-only mod (decode fails -> Missing)
    let r = load_effect(app.icon_request());
    app.handle_event(AppEvent::Icon(mcmods_tui::icon::IconOutcome {
        sha1: r.sha1,
        image: None,
        failed_url: None,
    }));
    assert!(render_text(&mut app, 100, 20).contains('Z'));
    assert!(decode(b"<svg/>").is_none());
}

#[test]
fn image_pane_renders_with_halfblocks_and_survives_tiny_terminals() {
    let (_d, mut app) = pane_app(3);
    let r = load_effect(app.icon_request());
    let img = decode(&png(100, 100, [250, 10, 10])).unwrap();
    app.handle_event(AppEvent::Icon(mcmods_tui::icon::IconOutcome {
        sha1: r.sha1,
        image: Some(Arc::new(img)),
        failed_url: None,
    }));
    {
        use ratatui::{Terminal, backend::TestBackend, style::Color};
        let mut term = Terminal::new(TestBackend::new(120, 24)).unwrap();
        term.draw(|f| mcmods_tui::ui::draw(f, &mut app)).unwrap();
        let buf = term.backend().buffer().clone();
        // halfblocks (primitive encoder) paints the image with fg/bg colours
        let painted = buf
            .content()
            .iter()
            .any(|c| c.bg == Color::Rgb(250, 10, 10) || c.fg == Color::Rgb(250, 10, 10));
        assert!(painted, "image pixels were not drawn into the pane");
    }
    for (w, h) in [
        (80, 3),
        (80, 1),
        (81, 5),
        (100, 2),
        (200, 60),
        (80, 40),
        (90, 8),
    ] {
        for p in [true, false] {
            app.pane = p;
            render_text(&mut app, w, h);
        }
    }
    // switching rows swaps the protocol state without panicking
    app.pane = true;
    keys(&mut app, "jj");
    render_text(&mut app, 120, 24);
    keys(&mut app, "gg");
    render_text(&mut app, 120, 24);
}

#[test]
fn pane_shows_details_and_page_urls() {
    let d = tempfile::tempdir().unwrap();
    Fab {
        name: "Detail Mod",
        env: Some("client"),
        depends: &["ghost"],
        ..Fab::new("detail")
    }
    .write(d.path(), "detail.jar");
    let mut app = app_for(d.path());
    app.pane = true;
    app.picker = None; // text only
    app.entries[0].update = mcmods_tui::api::UpdateStatus::Available {
        source: mcmods_tui::api::Source::Modrinth,
        latest: "9.9".into(),
    };
    app.entries[0].project = Some(mcmods_tui::api::ProjectInfo {
        id: "P".into(),
        slug: "detail-mod".into(),
        title: "Detail".into(),
    });
    let out = render_text(&mut app, 140, 24);
    for want in [
        "Detail Mod",
        "ID: detail",
        "ローダー: Fabric",
        "クライアント専用: はい",
        "⬆ 9.9",
        "依存不足: ghost",
        "ファイル: detail.jar",
        "https://modrinth.com/mod/detail-mod",
    ] {
        assert!(out.contains(want), "missing {want:?} in\n{out}");
    }
    // CurseForge page URL when there is no Modrinth slug
    app.entries[0].project = None;
    app.entries[0].page_url = Some("https://www.curseforge.com/minecraft/mc-mods/detail".into());
    assert!(render_text(&mut app, 140, 24).contains("curseforge.com/minecraft/mc-mods/detail"));
}

#[test]
fn test_helpers_do_not_touch_the_terminal_for_protocol_detection() {
    // App::new must pick halfblocks without querying stdio (this test would hang/garble otherwise)
    let d = tempfile::tempdir().unwrap();
    let app = App::new(
        d.path().into(),
        None,
        None,
        mcmods_tui::app::Options::default(),
    );
    let p = app.picker.as_ref().unwrap();
    assert_eq!(
        p.protocol_type(),
        ratatui_image::picker::ProtocolType::Halfblocks
    );
    use clap::ValueEnum;
    assert!(mcmods_tui::icon::detect_picker(mcmods_tui::icon::ImageProtocol::None).is_none());
    assert_eq!(
        mcmods_tui::icon::detect_picker(mcmods_tui::icon::ImageProtocol::Halfblocks)
            .unwrap()
            .protocol_type(),
        ratatui_image::picker::ProtocolType::Halfblocks
    );
    let names: Vec<_> = mcmods_tui::icon::ImageProtocol::value_variants()
        .iter()
        .map(|v| v.to_possible_value().unwrap().get_name().to_string())
        .collect();
    assert_eq!(
        names,
        ["auto", "halfblocks", "sixel", "kitty", "iterm2", "none"]
    );
}

// ---------- pipeline: icon URLs from Modrinth and CurseForge ----------

#[tokio::test]
async fn pipeline_emits_remote_icon_and_page_urls() {
    let srv = spawn_bytes(|r| {
        let p = r.path.split('?').next().unwrap();
        let ver = json!({"id":"v1","project_id":"P1","name":"1","version_number":"1",
            "game_versions":["1.20.1"],"loaders":["fabric"],"date_published":"2023-01-01T00:00:00Z"});
        let body = match p {
            "/v2/version_files" => json!({"mr1": ver}),
            "/v2/version_files/update" => json!({"mr1": ver}),
            "/v2/projects" => json!([{"id":"P1","slug":"s","title":"T","server_side":"required",
                "icon_url":"https://cdn.modrinth.com/data/P1/icon.png"}]),
            "/v1/fingerprints/432" => json!({"data":{"exactMatches":[{"id":900,
                "file":{"id":5,"modId":900,"fileFingerprint":222,"gameVersions":["1.20.1","Fabric"]},
                "latestFiles":[]}]}}),
            "/v1/mods" => json!({"data":[{"id":900,"name":"cf",
                "links":{"websiteUrl":"https://www.curseforge.com/minecraft/mc-mods/cf"},
                "logo":{"thumbnailUrl":"https://media.forgecdn.net/avatars/thumbnails/1/2/64/64/x.png","url":"https://full"},
                "latestFilesIndexes":[{"gameVersion":"1.20.1","fileId":5,"filename":"f.jar","releaseType":1,"modLoader":4}]}]}),
            _ => return (404, b"{}".to_vec()),
        };
        (200, body.to_string().into_bytes())
    })
    .await;
    let cfg = CheckConfig {
        mc_version: None,
        loader: None,
        curseforge_key: Some("k".into()),
        modrinth_base: srv.base.clone(),
        curseforge_base: srv.base.clone(),
    };
    let msgs = Mutex::new(Vec::new());
    run_check(
        &cfg,
        vec![
            CheckItem {
                sha1: "mr1".into(),
                fingerprint: 111,
                loader: Some(Loader::Fabric),
            },
            CheckItem {
                sha1: "cf1".into(),
                fingerprint: 222,
                loader: Some(Loader::Fabric),
            },
        ],
        &|m| msgs.lock().unwrap().push(m),
    )
    .await;
    let msgs = msgs.into_inner().unwrap();
    let remote = |sha: &str| {
        msgs.iter().find_map(|m| match m {
            CheckMsg::Remote {
                sha1,
                icon_url,
                page_url,
            } if sha1 == sha => Some((icon_url.clone(), page_url.clone())),
            _ => None,
        })
    };
    assert_eq!(
        remote("mr1").unwrap(),
        (
            Some("https://cdn.modrinth.com/data/P1/icon.png".into()),
            None
        )
    );
    assert_eq!(
        remote("cf1").unwrap(),
        (
            Some("https://media.forgecdn.net/avatars/thumbnails/1/2/64/64/x.png".into()),
            Some("https://www.curseforge.com/minecraft/mc-mods/cf".into())
        )
    );
}

#[test]
fn binary_rejects_unknown_image_protocol_and_accepts_none() {
    let d = tempfile::tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_mcmods-tui");
    let bad = std::process::Command::new(bin)
        .arg(d.path())
        .args(["--image-protocol", "bogus", "--export", "md", "--offline"])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    for p in ["auto", "halfblocks", "sixel", "kitty", "iterm2", "none"] {
        let ok = std::process::Command::new(bin)
            .arg(d.path())
            .args(["--image-protocol", p, "--export", "md", "--offline"])
            .output()
            .unwrap();
        assert!(
            ok.status.success(),
            "{p}: {}",
            String::from_utf8_lossy(&ok.stderr)
        );
    }
}

#[test]
fn small_icon_is_upscaled_to_fill_the_icon_area() {
    use ratatui::{Terminal, backend::TestBackend, style::Color};
    let (_d, mut app) = pane_app(3);
    let r = load_effect(app.icon_request());
    let img = decode(&png(16, 16, [250, 10, 10])).unwrap();
    app.handle_event(AppEvent::Icon(mcmods_tui::icon::IconOutcome {
        sha1: r.sha1,
        image: Some(Arc::new(img)),
        failed_url: None,
    }));
    let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
    term.draw(|f| mcmods_tui::ui::draw(f, &mut app)).unwrap();
    let buf = term.backend().buffer().clone();
    let red = Color::Rgb(250, 10, 10);
    let (mut minx, mut maxx, mut miny, mut maxy) = (u16::MAX, 0, u16::MAX, 0);
    for y in 0..40 {
        for x in 0..120 {
            let c = &buf[(x, y)];
            if c.bg == red || c.fg == red {
                minx = minx.min(x);
                maxx = maxx.max(x);
                miny = miny.min(y);
                maxy = maxy.max(y);
            }
        }
    }
    let (w, h) = (maxx - minx + 1, maxy - miny + 1);
    // halfblocks default font is 10x20 -> a square icon of h rows is 2h cols wide
    assert!(h >= 10, "icon only {h} rows tall");
    assert!(w >= 2 * h - 2, "icon only {w} cols wide for {h} rows");
}

#[tokio::test]
async fn corrupt_cache_file_is_removed_and_redownloaded() {
    let d = tempfile::tempdir().unwrap();
    let cache = d.path().join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let body = png(32, 32, [1, 2, 3]);
    let b2 = body.clone();
    let srv = spawn_bytes(move |_r| (200, b2.clone())).await;
    let url = format!("{}/icons/c.png", srv.base);
    let cached = cache.join(cache_file_name(&url));
    std::fs::write(&cached, b"<html>junk</html>").unwrap();
    let jar = d.path().join("none.jar");
    let out = load_icon(req(&jar, None, Some(&url), Some(&cache))).await;
    assert!(out.image.is_some());
    assert!(out.failed_url.is_none());
    assert_eq!(srv.all().len(), 1, "downloaded once");
    assert_eq!(
        std::fs::read(&cached).unwrap(),
        body,
        "replaced by good bytes"
    );
}
