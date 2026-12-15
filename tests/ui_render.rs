mod common;
use common::*;
use mcmods_tui::api::{Source, UpdateStatus};
use mcmods_tui::app::{App, Options};
use mcmods_tui::mods::Loader;
use mcmods_tui::ui::draw;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn render(app: &mut App, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| draw(f, app)).unwrap();
    let buf = term.backend().buffer().clone();
    let mut s = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            s.push_str(buf[(x, y)].symbol());
        }
        s.push('\n');
    }
    s
}

#[test]
fn small_and_degenerate_sizes_do_not_panic() {
    for n in [0usize, 1, 7] {
        let (_d, mut app) = numbered_app(n);
        for (w, h) in [
            (1, 1),
            (10, 3),
            (0, 0),
            (1, 10),
            (200, 1),
            (5, 2),
            (80, 24),
            (300, 80),
            (3, 100),
        ] {
            render(&mut app, w, h);
            keys(&mut app, "j");
            keys(&mut app, "v");
            render(&mut app, w, h);
            keys(&mut app, "<Esc>/a");
            render(&mut app, w, h);
            keys(&mut app, "<Esc>:abc");
            render(&mut app, w, h);
            keys(&mut app, "<Esc><F1>");
            render(&mut app, w, h);
            keys(&mut app, "x");
        }
    }
}

#[test]
fn empty_list_renders() {
    let d = tempfile::tempdir().unwrap();
    let mut app = App::new(
        d.path().to_path_buf(),
        None,
        None,
        Options { offline: true },
    );
    app.set_entries(vec![]);
    let s = render(&mut app, 80, 20);
    assert!(s.contains("0/0") || s.contains('0'));
}

#[test]
fn header_shows_dir_and_target() {
    let (d, mut app) = numbered_app(3);
    app.cli_mc = Some("1.20.1".into());
    app.cli_loader = Some(Loader::Fabric);
    let s = render(&mut app, 120, 20);
    let dir = d.path().to_string_lossy().to_string();
    assert!(s.contains(&dir), "dir missing:\n{s}");
    assert!(s.contains("MC 1.20.1 / Fabric"), "target missing:\n{s}");
    assert!(!app.is_auto_detected());
}

#[test]
fn auto_detected_marker() {
    let (_d, mut app) = numbered_app(3);
    app.detected_mc = Some("1.20.1".into());
    app.detected_loader = Some(Loader::Forge);
    assert!(app.is_auto_detected());
    let t = app.target_title();
    assert!(t.contains("MC 1.20.1 / Forge"), "{t}");
    assert!(t.contains("自動推定"), "{t}");
    assert_eq!(app.mc_display(), Some("1.20.1"));
    assert_eq!(app.loader_display(), Some(Loader::Forge));
}

#[test]
fn cli_overrides_detected_in_display() {
    let (_d, mut app) = numbered_app(1);
    app.cli_mc = Some("1.19.2".into());
    app.detected_mc = Some("1.20.1".into());
    assert_eq!(app.mc_display(), Some("1.19.2"));
}

#[test]
fn counts_total_enabled_disabled_updates() {
    let (_d, mut app) = numbered_app(5);
    keys(&mut app, "<Space>j<Space>");
    app.entries[2].update = UpdateStatus::Available {
        source: Source::Modrinth,
        latest: "9".into(),
    };
    app.entries[3].update = UpdateStatus::Available {
        source: Source::CurseForge,
        latest: "9".into(),
    };
    app.entries[4].update = UpdateStatus::UpToDate(Source::Modrinth);
    assert_eq!(app.counts(), (5, 3, 2, 2));
    let t = app.counts_title();
    for n in ["5", "3", "2"] {
        assert!(t.contains(n), "{t}");
    }
    let s = render(&mut app, 120, 20);
    assert!(s.contains('5'));
}

#[test]
fn long_names_do_not_panic_and_cjk_ok() {
    let d = tempfile::tempdir().unwrap();
    let long = "x".repeat(500);
    write_fabric(
        d.path(),
        &format!("{}.jar", "y".repeat(200)),
        &long,
        &"9".repeat(300),
    );
    write_fabric(
        d.path(),
        "日本語のとても長い名前のモッド日本語のとても長い名前のモッド.jar",
        "日本語のとても長い名前のモッド日本語のとても長い名前のモッド",
        "1.0",
    );
    write_fabric(d.path(), "emoji🎉.jar", "emoji🎉🎉🎉", "1.0");
    let mut app = app_for(d.path());
    for w in [1u16, 7, 20, 33, 80, 400] {
        for h in [1u16, 3, 8, 30] {
            render(&mut app, w, h);
        }
    }
    keys(&mut app, "/日本<CR>");
    render(&mut app, 40, 10);
    render(&mut app, 41, 10);
}

#[test]
fn ruler_and_message_visible_at_normal_size() {
    let (_d, mut app) = numbered_app(12);
    keys(&mut app, "3j");
    let s = render(&mut app, 100, 24);
    assert!(s.contains("4/12"), "ruler missing:\n{s}");
    keys(&mut app, "/nomatch<CR>");
    let s = render(&mut app, 100, 24);
    assert!(s.contains("E486"), "message missing:\n{s}");
}

#[test]
fn view_rows_updated_by_draw_and_scrolls_with_cursor() {
    let (_d, mut app) = numbered_app(100);
    render(&mut app, 80, 12);
    assert!(
        app.view_rows >= 1 && app.view_rows < 12,
        "view_rows={}",
        app.view_rows
    );
    keys(&mut app, "G");
    let s = render(&mut app, 80, 12);
    assert!(
        s.contains("name99"),
        "last row must be visible after G:\n{s}"
    );
    keys(&mut app, "gg");
    let s = render(&mut app, 80, 12);
    assert!(s.contains("name00"));
}

#[test]
fn help_popup_renders_in_tiny_terminal() {
    let (_d, mut app) = numbered_app(2);
    keys(&mut app, "<F1>");
    for (w, h) in [(1, 1), (20, 5), (200, 60), (80, 24)] {
        render(&mut app, w, h);
    }
}
