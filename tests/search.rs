mod common;
use common::*;
use mcmods_tui::app::Mode;

fn named_app(names: &[&str]) -> (tempfile::TempDir, mcmods_tui::app::App) {
    let d = tempfile::tempdir().unwrap();
    for n in names {
        write_fabric(d.path(), &format!("{n}.jar"), n, "1.0");
    }
    let app = app_for(d.path());
    (d, app)
}

const SET: [&str; 6] = ["alpha", "Beta", "gamma", "delta-Beta", "epsilon", "zeta"];

#[test]
fn forward_search_enter_lands_on_match() {
    let (_d, mut app) = named_app(&SET);
    keys(&mut app, "/gam<CR>");
    assert_eq!(app.entries[app.cursor].name, "gamma");
    assert!(matches!(app.mode, Mode::Normal));
}

#[test]
fn case_insensitive() {
    let (_d, mut app) = named_app(&SET);
    keys(&mut app, "/BETA<CR>");
    assert!(app.entries[app.cursor].name.to_lowercase().contains("beta"));
}

#[test]
fn matches_file_name_too() {
    let d = tempfile::tempdir().unwrap();
    write_fabric(d.path(), "first.jar", "One", "1");
    write_fabric(d.path(), "zzz-secret.jar", "Two", "1");
    let mut app = app_for(d.path());
    keys(&mut app, "/secret<CR>");
    assert_eq!(app.entries[app.cursor].file_name, "zzz-secret.jar");
}

#[test]
fn incremental_cursor_moves_while_typing_and_esc_restores() {
    let (_d, mut app) = named_app(&SET);
    keys(&mut app, "j"); // on Beta? sorted: alpha, Beta, delta-Beta, epsilon, gamma, zeta
    let origin = app.cursor;
    keys(&mut app, "/zet");
    assert!(matches!(app.mode, Mode::Search { .. }));
    assert_eq!(
        app.entries[app.cursor].name, "zeta",
        "cursor moves while typing"
    );
    keys(&mut app, "<Esc>");
    assert_eq!(app.cursor, origin, "Esc restores the original row");
    assert!(matches!(app.mode, Mode::Normal));
}

#[test]
fn backspace_on_empty_cancels_and_restores() {
    let (_d, mut app) = named_app(&SET);
    keys(&mut app, "2j");
    let origin = app.cursor;
    keys(&mut app, "/z<BS>");
    assert!(matches!(app.mode, Mode::Search { .. }));
    keys(&mut app, "<BS>");
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.cursor, origin);
}

#[test]
fn not_found_reports_e486_and_keeps_cursor() {
    let (_d, mut app) = named_app(&SET);
    keys(&mut app, "j");
    let origin = app.cursor;
    keys(&mut app, "/nomatch<CR>");
    assert!(msg(&app).contains("E486"), "{:?}", msg(&app));
    assert_eq!(app.cursor, origin);
}

#[test]
fn n_and_upper_n_directions_and_wrap() {
    let (_d, mut app) = named_app(&SET);
    // sorted: alpha, Beta, delta-Beta, epsilon, gamma, zeta ; "beta" -> rows 1,2
    keys(&mut app, "/beta<CR>");
    assert_eq!(app.cursor, 1);
    keys(&mut app, "n");
    assert_eq!(app.cursor, 2);
    keys(&mut app, "n");
    assert_eq!(app.cursor, 1, "wraps around");
    assert!(!msg(&app).is_empty(), "wrap message expected");
    keys(&mut app, "N");
    assert_eq!(app.cursor, 2, "N goes opposite (wrap backwards)");
    keys(&mut app, "N");
    assert_eq!(app.cursor, 1);
}

#[test]
fn backward_search_and_n_semantics() {
    let (_d, mut app) = named_app(&SET);
    keys(&mut app, "G?beta<CR>");
    assert_eq!(app.cursor, 2);
    keys(&mut app, "n");
    assert_eq!(app.cursor, 1, "n repeats in the same (backward) direction");
    keys(&mut app, "N");
    assert_eq!(app.cursor, 2, "N is opposite (forward)");
}

#[test]
fn empty_enter_repeats_last_pattern() {
    let (_d, mut app) = named_app(&SET);
    keys(&mut app, "/beta<CR>");
    assert_eq!(app.cursor, 1);
    keys(&mut app, "/<CR>");
    assert_eq!(app.cursor, 2);
    assert!(matches!(app.mode, Mode::Normal));
}

#[test]
fn n_without_previous_search_is_harmless() {
    let (_d, mut app) = named_app(&SET);
    keys(&mut app, "nN");
    assert_eq!(app.cursor, 0);
    assert!(!app.should_quit);
}

#[test]
fn noh_clears_highlight() {
    let (_d, mut app) = named_app(&SET);
    keys(&mut app, "/beta<CR>");
    assert!(app.hlsearch);
    assert!(app.search_pattern_active().is_some());
    keys(&mut app, ":noh<CR>");
    assert!(!app.hlsearch);
    assert!(app.search_pattern_active().is_none());
    // n still works after :noh
    keys(&mut app, "n");
    assert_eq!(app.cursor, 2);
    keys(&mut app, ":nohlsearch<CR>");
    assert!(!app.hlsearch);
}

#[test]
fn search_with_count() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..6 {
        write_fabric(d.path(), &format!("m{i}-x.jar"), &format!("m{i}-x"), "1");
    }
    let mut app = app_for(d.path());
    keys(&mut app, "/x<CR>");
    let first = app.cursor;
    keys(&mut app, "gg2n");
    assert!(
        app.cursor >= first,
        "count on n advances multiple matches, got {}",
        app.cursor
    );
}

#[test]
fn search_after_toggle_finds_renamed_file_name() {
    let (_d, mut app) = named_app(&["alpha", "beta", "gamma"]);
    keys(&mut app, "<Space>"); // alpha.jar -> alpha.jar.disabled
    keys(&mut app, "G/disabled<CR>");
    assert_eq!(app.entries[app.cursor].file_name, "alpha.jar.disabled");
    keys(&mut app, "/alpha<CR>");
    assert_eq!(app.entries[app.cursor].name, "alpha");
}

#[test]
fn search_in_empty_input_esc_in_normal_state() {
    let (_d, mut app) = named_app(&SET);
    keys(&mut app, "/<Esc>");
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.cursor, 0);
}

#[test]
fn search_while_in_visual_extends_or_moves_without_panic() {
    let (_d, mut app) = named_app(&SET);
    keys(&mut app, "v/zeta<CR>");
    assert!(app.cursor == 5);
}
