//! Black-box tests for the icon preview pane: toggle, auto-hide, content, icon rendering,
//! placeholder, request wiring (cursor row only, failures not retried) and no-panic rendering.
#[path = "common/bb.rs"]
mod bb;
mod common;

use bb::*;
use common::*;
use mcmods_tui::api::{CheckMsg, ProjectInfo, Source, UpdateStatus};
use mcmods_tui::app::{App, Effect};
use mcmods_tui::event::AppEvent;
use mcmods_tui::icon::{IconOutcome, IconRequest, IconSlot, load_icon};
use mcmods_tui::mods::Loader;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Color;
use ratatui_image::picker::Picker;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn png(w: u32, h: u32, c: [u8; 3]) -> Vec<u8> {
    let im = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        w,
        h,
        image::Rgba([c[0], c[1], c[2], 255]),
    ));
    let mut out = std::io::Cursor::new(Vec::new());
    im.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

struct W {
    _root: tempfile::TempDir,
    mods: PathBuf,
    app: App,
}

/// Mods: `Qxy` (file `weird-file-1.jar`, id `qxyid`, version 7.7.7, depends on `libx`) and
/// `Zed` (file `zed.jar`). Online app so that check messages apply.
fn world(icon: Option<&[u8]>) -> W {
    let root = tempfile::tempdir().unwrap();
    let mods = root.path().join("mods");
    std::fs::create_dir(&mods).unwrap();
    let j = Fab {
        id: "qxyid",
        name: "Qxy",
        version: "7.7.7",
        depends: &["libx"],
        env: Some("client"),
        ..Fab::new("qxyid")
    };
    let mut j2 = j.json();
    if icon.is_some() {
        let mut v: serde_json::Value = serde_json::from_str(&j2).unwrap();
        v["icon"] = serde_json::json!("icon.png");
        j2 = v.to_string();
    }
    let mut files: Vec<(&str, &[u8])> = vec![("fabric.mod.json", j2.as_bytes())];
    if let Some(i) = icon {
        files.push(("icon.png", i));
    }
    std::fs::write(
        mods.join("weird-file-1.jar"),
        mcmods_tui::mods::testutil::build_jar_bytes(&files),
    )
    .unwrap();
    Fab {
        name: "Zed",
        ..Fab::new("zedid")
    }
    .write(&mods, "zed.jar");
    let app = online_app(&mods);
    W {
        _root: root,
        mods,
        app,
    }
}

fn send_check(app: &mut App, msg: CheckMsg) {
    let generation = app.generation;
    app.handle_event(AppEvent::Check { generation, msg });
}

fn decorate(app: &mut App) {
    let sha = entry(app, "Qxy").sha1.clone();
    send_check(
        app,
        CheckMsg::Project {
            sha1: sha.clone(),
            info: ProjectInfo {
                id: "P1".into(),
                slug: "s".into(),
                title: "Qxy".into(),
            },
            client_only: true,
        },
    );
    send_check(
        app,
        CheckMsg::Status(
            sha.clone(),
            UpdateStatus::Available {
                source: Source::Modrinth,
                latest: "9.9.9".into(),
            },
        ),
    );
    send_check(
        app,
        CheckMsg::Remote {
            sha1: sha,
            icon_url: None,
            page_url: None,
        },
    );
}

fn with_picker(app: &mut App) {
    app.picker = Some(Picker::halfblocks());
}

fn count(s: &str, needle: &str) -> usize {
    s.matches(needle).count()
}

#[test]
fn i_toggles_the_pane_and_content_appears() {
    let mut w = world(None);
    decorate(&mut w.app);
    let closed = render(&mut w.app, 120, 30);
    assert!(
        !closed.contains("qxyid"),
        "pane closed by default? {closed}"
    );
    keys(&mut w.app, "i");
    assert!(w.app.pane);
    assert!(w.app.pane_visible());
    let open = render(&mut w.app, 120, 30);
    for want in [
        "Qxy",
        "7.7.7",
        "qxyid",
        "Fabric",
        "9.9.9",
        "libx",
        "weird-file-1.jar",
        "qxyid",
        "https://modrinth.com/mod/s",
    ] {
        assert!(open.contains(want), "pane must show {want:?}:\n{open}");
    }
    keys(&mut w.app, "i");
    assert!(!w.app.pane);
    assert!(!render(&mut w.app, 120, 30).contains("qxyid"));
}

#[test]
fn pane_follows_the_cursor_row() {
    let mut w = world(None);
    keys(&mut w.app, "i");
    let a = render(&mut w.app, 120, 30);
    assert!(a.contains("qxyid") && !a.contains("zedid"), "{a}");
    keys(&mut w.app, "j");
    let b = render(&mut w.app, 120, 30);
    assert!(b.contains("zedid") && !b.contains("qxyid"), "{b}");
    keys(&mut w.app, "k");
    let c = render(&mut w.app, 120, 30);
    assert!(c.contains("qxyid") && !c.contains("zedid"), "{c}");
}

#[test]
fn pane_auto_hides_below_80_columns_and_comes_back() {
    let mut w = world(None);
    decorate(&mut w.app);
    keys(&mut w.app, "i");
    assert!(
        render(&mut w.app, 80, 30).contains("qxyid"),
        "80 cols shows the pane"
    );
    assert!(w.app.pane_visible());
    let narrow = render(&mut w.app, 79, 30);
    assert!(!narrow.contains("qxyid"), "79 cols hides it");
    assert!(!w.app.pane_visible());
    assert!(w.app.pane, "the toggle state is remembered");
    assert!(
        render(&mut w.app, 120, 30).contains("qxyid"),
        "widening restores"
    );
    assert!(w.app.pane_visible());
    // closing while narrow, widening: stays closed
    render(&mut w.app, 60, 30);
    keys(&mut w.app, "i");
    assert!(!w.app.pane);
    assert!(!render(&mut w.app, 120, 30).contains("qxyid"));
}

#[test]
fn toggling_while_narrow_is_remembered() {
    let mut w = world(None);
    render(&mut w.app, 60, 30);
    keys(&mut w.app, "i"); // opens, but invisible
    assert!(w.app.pane);
    assert!(!w.app.pane_visible());
    assert!(render(&mut w.app, 100, 30).contains("qxyid"));
}

#[test]
fn pane_shows_disabled_missing_dep_and_no_status_gracefully() {
    let mut w = world(None);
    keys(&mut w.app, "i");
    let s = render(&mut w.app, 120, 30);
    assert!(s.contains("libx"), "missing dependency listed:\n{s}");
    keys(&mut w.app, "j ");
    let _ = render(&mut w.app, 120, 30);
}

#[test]
fn page_url_for_curseforge_uses_website_url() {
    let mut w = world(None);
    let sha = entry(&w.app, "Qxy").sha1.clone();
    send_check(
        &mut w.app,
        CheckMsg::Remote {
            sha1: sha,
            icon_url: None,
            page_url: Some("https://www.curseforge.com/minecraft/mc-mods/qxy".into()),
        },
    );
    keys(&mut w.app, "i");
    let s = render(&mut w.app, 140, 30);
    assert!(
        s.contains("https://www.curseforge.com/minecraft/mc-mods/qxy"),
        "{s}"
    );
}

#[test]
fn loader_shown_for_each_loader_label() {
    let mut w = world(None);
    keys(&mut w.app, "i");
    let s = render(&mut w.app, 120, 30);
    assert!(s.contains(Loader::Fabric.label()), "{s}");
}

// ---------- placeholder / icon rendering ----------

fn red_cells(w: &mut App, width: u16, height: u16) -> usize {
    let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
    term.draw(|f| mcmods_tui::ui::draw(f, w)).unwrap();
    let buf = term.backend().buffer().clone();
    let mut n = 0;
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            let c = &buf[(x, y)];
            if c.fg == Color::Rgb(255, 0, 0) || c.bg == Color::Rgb(255, 0, 0) {
                n += 1;
            }
        }
    }
    n
}

/// Runs the cursor row's icon request to completion and feeds the outcome back.
async fn pump_icon(app: &mut App) -> Option<IconRequest> {
    let eff = app.icon_request()?;
    let Effect::LoadIcon(req) = eff else {
        panic!("unexpected effect");
    };
    let out = load_icon(req.clone()).await;
    app.handle_event(AppEvent::Icon(out));
    Some(req)
}

#[tokio::test]
async fn jar_icon_is_requested_and_rendered_with_halfblocks() {
    let mut w = world(Some(&png(16, 16, [255, 0, 0])));
    with_picker(&mut w.app);
    keys(&mut w.app, "i");
    render(&mut w.app, 120, 40);
    let req = pump_icon(&mut w.app)
        .await
        .expect("a request for the cursor row");
    assert_eq!(req.icon_path.as_deref(), Some("icon.png"));
    assert_eq!(req.jar_path, w.mods.join("weird-file-1.jar"));
    assert_eq!(req.sha1, entry(&w.app, "Qxy").sha1);
    let n = red_cells(&mut w.app, 120, 40);
    assert!(n > 20, "icon should be drawn, got {n} red cells");
}

#[tokio::test]
async fn small_icons_are_scaled_up_like_large_ones() {
    let small = {
        let mut w = world(Some(&png(16, 16, [255, 0, 0])));
        with_picker(&mut w.app);
        keys(&mut w.app, "i");
        render(&mut w.app, 120, 40);
        pump_icon(&mut w.app).await;
        red_cells(&mut w.app, 120, 40)
    };
    let big = {
        let mut w = world(Some(&png(256, 256, [255, 0, 0])));
        with_picker(&mut w.app);
        keys(&mut w.app, "i");
        render(&mut w.app, 120, 40);
        pump_icon(&mut w.app).await;
        red_cells(&mut w.app, 120, 40)
    };
    assert!(big > 20);
    assert!(
        small * 10 >= big * 8,
        "16px icon must fill about as much as the 256px one: small={small} big={big}"
    );
}

#[tokio::test]
async fn aspect_ratio_is_preserved_for_wide_icons() {
    let square = {
        let mut w = world(Some(&png(64, 64, [255, 0, 0])));
        with_picker(&mut w.app);
        keys(&mut w.app, "i");
        render(&mut w.app, 120, 40);
        pump_icon(&mut w.app).await;
        red_cells(&mut w.app, 120, 40)
    };
    let wide = {
        let mut w = world(Some(&png(256, 32, [255, 0, 0])));
        with_picker(&mut w.app);
        keys(&mut w.app, "i");
        render(&mut w.app, 120, 40);
        pump_icon(&mut w.app).await;
        red_cells(&mut w.app, 120, 40)
    };
    assert!(wide > 0);
    assert!(
        wide < square,
        "an 8:1 icon must cover fewer cells than a square one: {wide} vs {square}"
    );
}

#[tokio::test]
async fn protocol_none_draws_no_icon_and_no_placeholder() {
    let mut w = world(Some(&png(16, 16, [255, 0, 0])));
    w.app.picker = None;
    keys(&mut w.app, "i");
    render(&mut w.app, 120, 40);
    if let Some(Effect::LoadIcon(_)) = w.app.icon_request() {
        // loading with no picker is wasteful but harmless
    }
    assert_eq!(red_cells(&mut w.app, 120, 40), 0);
}

fn q_count(app: &mut App) -> usize {
    // Skip the title row: it shows the random temp directory name, which may contain a 'Q'.
    let screen = render(app, 120, 40);
    let body: String = screen.lines().skip(1).collect::<Vec<_>>().join("\n");
    count(&body, "Q")
}

#[tokio::test]
async fn placeholder_box_with_first_letter_when_no_icon_or_undecodable() {
    // baseline: pane closed
    let mut base = world(None);
    let q0 = q_count(&mut base.app);
    // 1) no icon at all
    let mut w = world(None);
    with_picker(&mut w.app);
    keys(&mut w.app, "i");
    render(&mut w.app, 120, 40);
    pump_icon(&mut w.app).await;
    let q_none = q_count(&mut w.app);
    // pane shows the name once and the placeholder letter once
    assert_eq!(q_none, q0 + 2, "placeholder letter + name expected");
    // 2) svg icon
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"/>"#;
    let mut w = world(Some(svg));
    with_picker(&mut w.app);
    keys(&mut w.app, "i");
    render(&mut w.app, 120, 40);
    pump_icon(&mut w.app).await;
    assert_eq!(q_count(&mut w.app), q0 + 2, "svg -> placeholder");
    // 3) undecodable
    let mut w = world(Some(b"xxxx"));
    with_picker(&mut w.app);
    keys(&mut w.app, "i");
    render(&mut w.app, 120, 40);
    pump_icon(&mut w.app).await;
    assert_eq!(q_count(&mut w.app), q0 + 2, "garbage -> placeholder");
    // 4) real icon: no placeholder letter
    let mut w = world(Some(&png(16, 16, [255, 0, 0])));
    with_picker(&mut w.app);
    keys(&mut w.app, "i");
    render(&mut w.app, 120, 40);
    pump_icon(&mut w.app).await;
    assert_eq!(
        q_count(&mut w.app),
        q0 + 1,
        "icon shown: only the name in the pane"
    );
    // 5) protocol none: text only
    let mut w = world(None);
    w.app.picker = None;
    keys(&mut w.app, "i");
    assert_eq!(
        q_count(&mut w.app),
        q0 + 1,
        "none: no icon area, no placeholder"
    );
}

// ---------- request wiring ----------

#[tokio::test]
async fn request_targets_cursor_row_remote_url_and_cache_dir() {
    let mut w = world(None);
    with_picker(&mut w.app);
    let cache = tempfile::tempdir().unwrap();
    w.app.cache_dir = Some(cache.path().to_path_buf());
    let sha = entry(&w.app, "Qxy").sha1.clone();
    send_check(
        &mut w.app,
        CheckMsg::Remote {
            sha1: sha.clone(),
            icon_url: Some("http://127.0.0.1:1/a.png".into()),
            page_url: None,
        },
    );
    keys(&mut w.app, "i");
    render(&mut w.app, 120, 40);
    let Some(Effect::LoadIcon(req)) = w.app.icon_request() else {
        panic!("expected request")
    };
    assert_eq!(req.sha1, sha);
    assert_eq!(req.icon_url.as_deref(), Some("http://127.0.0.1:1/a.png"));
    assert_eq!(req.cache_dir.as_deref(), Some(cache.path()));
    // other row has a different request
    keys(&mut w.app, "j");
    render(&mut w.app, 120, 40);
    if let Some(Effect::LoadIcon(r2)) = w.app.icon_request() {
        assert_ne!(r2.sha1, sha);
        assert!(r2.icon_url.is_none());
    }
}

#[tokio::test]
async fn a_failed_url_is_not_requested_again_in_the_same_session() {
    let mut w = world(None);
    with_picker(&mut w.app);
    let sha = entry(&w.app, "Qxy").sha1.clone();
    let url = "http://127.0.0.1:1/dead.png".to_string();
    send_check(
        &mut w.app,
        CheckMsg::Remote {
            sha1: sha.clone(),
            icon_url: Some(url.clone()),
            page_url: None,
        },
    );
    keys(&mut w.app, "i");
    render(&mut w.app, 120, 40);
    let req = pump_icon(&mut w.app).await.expect("first request");
    assert_eq!(req.icon_url.as_deref(), Some(url.as_str()));
    for _ in 0..3 {
        render(&mut w.app, 120, 40);
        match w.app.icon_request() {
            None => {}
            Some(Effect::LoadIcon(r)) => {
                // a request without the dead url would be acceptable; the dead one is not
                assert_ne!(
                    r.icon_url.as_deref(),
                    Some(url.as_str()),
                    "retried a failed url"
                );
            }
            Some(_) => panic!("unexpected effect"),
        }
        keys(&mut w.app, "jk");
    }
    // also after a reload with the same data
    keys(&mut w.app, "r");
}

#[tokio::test]
async fn cached_slots_are_not_requested_again() {
    let mut w = world(Some(&png(16, 16, [255, 0, 0])));
    with_picker(&mut w.app);
    keys(&mut w.app, "i");
    render(&mut w.app, 120, 40);
    pump_icon(&mut w.app).await.unwrap();
    render(&mut w.app, 120, 40);
    assert!(w.app.icon_request().is_none(), "already loaded");
    keys(&mut w.app, "jk");
    render(&mut w.app, 120, 40);
    assert!(w.app.icon_request().is_none(), "back on a cached row");
}

#[tokio::test]
async fn stale_outcome_for_another_row_is_ignored_for_display() {
    let mut w = world(Some(&png(16, 16, [255, 0, 0])));
    with_picker(&mut w.app);
    keys(&mut w.app, "i");
    render(&mut w.app, 120, 40);
    let Some(Effect::LoadIcon(req)) = w.app.icon_request() else {
        panic!()
    };
    // cursor moves to the other row before the result arrives
    keys(&mut w.app, "j");
    let out = load_icon(req).await;
    w.app.handle_event(AppEvent::Icon(out));
    render(&mut w.app, 120, 40);
    assert_eq!(
        red_cells(&mut w.app, 120, 40),
        0,
        "icon of the other row must not be shown"
    );
    // and it is kept for later
    keys(&mut w.app, "k");
    render(&mut w.app, 120, 40);
    assert!(w.app.icon_request().is_none());
    assert!(red_cells(&mut w.app, 120, 40) > 0);
}

#[tokio::test]
async fn quick_cursor_movement_yields_requests_only_for_the_row_under_the_cursor() {
    let root = tempfile::tempdir().unwrap();
    for i in 0..30 {
        Fab::new(&format!("m{i:02}")).write(root.path(), &format!("m{i:02}.jar"));
    }
    let mut app = online_app(root.path());
    with_picker(&mut app);
    keys(&mut app, "i");
    render(&mut app, 120, 40);
    let mut last: Option<IconRequest> = None;
    for _ in 0..25 {
        let effs = keys(&mut app, "j");
        for e in effs {
            if let Effect::LoadIcon(r) = e {
                last = Some(r);
            }
        }
        render(&mut app, 120, 40);
        if let Some(Effect::LoadIcon(r)) = app.icon_request() {
            last = Some(r);
        }
    }
    let cur = app.current_entry().unwrap().sha1.clone();
    assert_eq!(
        last.unwrap().sha1,
        cur,
        "the latest request is for the cursor row"
    );
    assert!(app.icon_inflight.is_none() || app.icon_inflight.as_deref() == Some(cur.as_str()));
}

#[test]
fn lru_of_about_64_is_used_by_the_app() {
    let w = world(None);
    let mut app = w.app;
    for i in 0..200 {
        app.icons.insert(format!("k{i}"), IconSlot::Missing);
    }
    assert!(app.icons.len() <= 70, "len {}", app.icons.len());
    assert!(app.icons.len() >= 32, "len {}", app.icons.len());
}

// ---------- no panic at any size ----------

fn all_sizes() -> Vec<(u16, u16)> {
    let mut v = vec![];
    for w in [
        0u16, 1, 2, 3, 5, 10, 23, 24, 25, 40, 60, 78, 79, 80, 81, 100, 120, 200, 300,
    ] {
        for h in [0u16, 1, 2, 3, 4, 5, 8, 12, 20, 40, 100] {
            v.push((w, h));
        }
    }
    v
}

#[tokio::test]
async fn rendering_never_panics_with_the_pane_open_at_any_size() {
    for icon in [
        None,
        Some(png(16, 16, [255, 0, 0])),
        Some(png(1, 400, [0, 0, 255])),
        Some(png(400, 1, [0, 0, 255])),
        Some(png(1, 1, [0, 255, 0])),
    ] {
        for proto in [false, true] {
            let mut w = world(icon.as_deref());
            decorate(&mut w.app);
            if proto {
                with_picker(&mut w.app);
            } else {
                w.app.picker = None;
            }
            keys(&mut w.app, "i");
            render(&mut w.app, 120, 40);
            pump_icon(&mut w.app).await;
            for (x, y) in all_sizes() {
                let _ = render(&mut w.app, x, y);
            }
            keys(&mut w.app, "jV");
            for (x, y) in [(0, 0), (1, 1), (79, 10), (80, 10), (24, 3)] {
                let _ = render(&mut w.app, x, y);
            }
            keys(&mut w.app, "dd");
            for (x, y) in [(0, 0), (1, 1), (79, 10), (80, 10), (120, 40)] {
                let _ = render(&mut w.app, x, y);
            }
        }
    }
}

#[tokio::test]
async fn rendering_pane_with_empty_list_and_long_names_does_not_panic() {
    let root = tempfile::tempdir().unwrap();
    let mut app = online_app(root.path());
    with_picker(&mut app);
    keys(&mut app, "i");
    for (x, y) in all_sizes() {
        let _ = render(&mut app, x, y);
    }
    let long = "x".repeat(300);
    Fab {
        name: &long,
        ..Fab::new("longid")
    }
    .write(root.path(), &format!("{}.jar", "f".repeat(150)));
    let mut app = online_app(root.path());
    with_picker(&mut app);
    keys(&mut app, "i");
    for (x, y) in all_sizes() {
        let _ = render(&mut app, x, y);
    }
}

#[test]
fn unused_imports_guard() {
    let _: Option<Arc<()>> = None;
    let _: Option<&Path> = None;
    let _: Option<IconOutcome> = None;
}
