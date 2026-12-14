mod common;
use common::*;
use mcmods_tui::api::{CheckMsg, Source, UpdateStatus};
use mcmods_tui::app::Mode;
use mcmods_tui::event::AppEvent;
use mcmods_tui::mods::scan_dir;

fn online_app(n: usize) -> (tempfile::TempDir, mcmods_tui::app::App) {
    let d = numbered_dir(n);
    let mut app = mcmods_tui::app::App::new(
        d.path().to_path_buf(),
        None,
        None,
        mcmods_tui::app::Options { offline: false },
    );
    app.set_entries(scan_dir(d.path()).unwrap());
    app.view_rows = 10;
    (d, app)
}

#[test]
fn huge_counts_do_not_overflow() {
    let (_d, mut app) = numbered_app(5);
    keys(&mut app, "99999999999999999999999999j");
    assert!(app.cursor < 5);
    keys(&mut app, "18446744073709551615G");
    assert_eq!(app.cursor, 4);
    keys(&mut app, "18446744073709551615k");
    assert_eq!(app.cursor, 0);
    keys(&mut app, "18446744073709551616j");
    assert!(app.cursor < 5);
    keys(&mut app, "99999999999999999999<C-d>");
    assert!(app.cursor < 5);
    keys(
        &mut app,
        "99999999999999999999<C-f>:99999999999999999999999<CR>",
    );
    assert!(app.cursor < 5);
}

#[test]
fn zero_view_rows_does_not_panic() {
    let (_d, mut app) = numbered_app(5);
    app.view_rows = 0;
    for s in [
        "<C-d>",
        "<C-u>",
        "<C-f>",
        "<C-b>",
        "<PageDown>",
        "<PageUp>",
        "H",
        "M",
        "L",
        "G",
        "gg",
    ] {
        keys(&mut app, s);
        assert!(app.cursor < 5, "{s}");
    }
    app.view_rows = 1;
    for s in ["<C-d>", "<C-u>", "<C-f>", "<C-b>", "H", "M", "L"] {
        keys(&mut app, s);
        assert!(app.cursor < 5, "{s}");
    }
}

#[test]
fn zero_count_is_not_a_count() {
    let (_d, mut app) = numbered_app(10);
    keys(&mut app, "3j0j");
    assert!(app.cursor < 10);
    keys(&mut app, "gg10j");
    assert_eq!(app.cursor, 9);
}

#[test]
fn undo_with_target_name_now_occupied_is_error_not_panic() {
    let d = tempfile::tempdir().unwrap();
    write_fabric(d.path(), "a.jar", "A", "1");
    let mut app = app_for(d.path());
    keys(&mut app, "<Space>"); // a.jar -> a.jar.disabled
    write_jar(d.path(), "a.jar", b"intruder");
    keys(&mut app, "u");
    assert_eq!(
        std::fs::read(d.path().join("a.jar")).unwrap(),
        b"intruder",
        "must never overwrite"
    );
    assert!(d.path().join("a.jar.disabled").exists());
}

#[test]
fn undo_when_file_vanished_is_harmless() {
    let d = tempfile::tempdir().unwrap();
    write_fabric(d.path(), "a.jar", "A", "1");
    let mut app = app_for(d.path());
    keys(&mut app, "<Space>");
    std::fs::remove_file(d.path().join("a.jar.disabled")).unwrap();
    keys(&mut app, "u<C-r>");
    assert!(!app.should_quit);
}

#[test]
fn stale_generation_events_are_ignored() {
    let (d, mut app) = online_app(3);
    let before = app.entries.len();
    let stale = app.generation.wrapping_add(7);
    write_fabric(d.path(), "extra.jar", "Extra", "1");
    let es = scan_dir(d.path()).unwrap();
    app.handle_event(AppEvent::Scanned {
        generation: stale,
        result: Ok(es),
    });
    assert_eq!(
        app.entries.len(),
        before,
        "stale scan result must be dropped"
    );
    let sha = app.entries[0].sha1.clone();
    app.handle_event(AppEvent::Check {
        generation: stale,
        msg: CheckMsg::Status(sha.clone(), UpdateStatus::UpToDate(Source::Modrinth)),
    });
    assert_ne!(
        app.entries[0].update,
        UpdateStatus::UpToDate(Source::Modrinth),
        "stale status must be ignored"
    );
}

#[test]
fn current_generation_check_status_applied_by_hash() {
    let (_d, mut app) = online_app(3);
    let g = app.generation;
    let sha = app.entries[1].sha1.clone();
    app.handle_event(AppEvent::Check {
        generation: g,
        msg: CheckMsg::Status(
            sha,
            UpdateStatus::Available {
                source: Source::Modrinth,
                latest: "2".into(),
            },
        ),
    });
    assert!(app.entries[1].update.is_available());
    assert_eq!(app.counts().3, 1);
    // unknown hash: ignored
    app.handle_event(AppEvent::Check {
        generation: g,
        msg: CheckMsg::Status("nope".into(), UpdateStatus::NotFound),
    });
}

#[test]
fn status_follows_entry_after_toggle() {
    let (_d, mut app) = online_app(2);
    let g = app.generation;
    let sha = app.entries[0].sha1.clone();
    keys(&mut app, "<Space>");
    app.handle_event(AppEvent::Check {
        generation: g,
        msg: CheckMsg::Status(sha, UpdateStatus::UpToDate(Source::Modrinth)),
    });
    assert_eq!(
        app.entries[0].update,
        UpdateStatus::UpToDate(Source::Modrinth)
    );
    assert!(!app.entries[0].enabled);
}

#[test]
fn set_entries_shrinks_clamps_cursor_and_visual() {
    let (d, mut app) = numbered_app(10);
    keys(&mut app, "Gv");
    for i in 3..10 {
        std::fs::remove_file(d.path().join(format!("name{i:02}.jar"))).unwrap();
    }
    app.set_entries(scan_dir(d.path()).unwrap());
    assert!(app.cursor < 3);
    if let Some((a, b)) = app.visual_range() {
        assert!(a <= b && b < 3, "range {a}..{b}");
    }
    keys(&mut app, "<Space>");
    assert!(app.cursor < 3);
}

#[test]
fn set_entries_to_empty_then_keys() {
    let (_d, mut app) = numbered_app(4);
    keys(&mut app, "3jv");
    app.set_entries(vec![]);
    assert_eq!(app.cursor, 0);
    keys(&mut app, "jk<Space>u<C-r>G<Esc>");
    assert!(matches!(app.mode, Mode::Normal));
}

#[test]
fn cursor_preserved_on_same_mod_across_reload() {
    let (d, mut app) = numbered_app(6);
    keys(&mut app, "3j");
    let name = app.entries[app.cursor].file_name.clone();
    app.set_entries(scan_dir(d.path()).unwrap());
    assert_eq!(app.entries[app.cursor].file_name, name);
}

#[test]
fn search_escape_inside_visual_keeps_visual_semantics() {
    let (_d, mut app) = numbered_app(8);
    keys(&mut app, "jvjj");
    let (a, b) = app.visual_range().unwrap();
    assert_eq!((a, b), (1, 3));
    keys(&mut app, "/name06<Esc>");
    assert_eq!(app.cursor, 3, "Esc restores");
    // Spec is silent on whether visual mode survives a cancelled search.
    assert!(
        matches!(app.mode, Mode::Visual { .. } | Mode::Normal),
        "got {:?}",
        app.mode
    );
}

#[test]
fn wrap_message_has_text_and_not_found_not_error_free() {
    let (_d, mut app) = numbered_app(5);
    keys(&mut app, "3j/name01<CR>");
    assert_eq!(app.cursor, 1);
    assert!(!msg(&app).is_empty());
}

#[test]
fn unicode_input_in_cmdline_and_search() {
    let (_d, mut app) = numbered_app(3);
    keys(&mut app, "/日本語<BS><BS><BS><BS><BS>");
    keys(&mut app, "<Esc>:日本<CR>");
    assert!(msg(&app).contains("E492"));
}

#[test]
fn fuzz_random_keys_keep_invariants() {
    let tokens: Vec<&str> = vec![
        "j",
        "k",
        "g",
        "G",
        "gg",
        "5",
        "1",
        "0",
        "9",
        "<C-d>",
        "<C-u>",
        "<C-f>",
        "<C-b>",
        "<PageDown>",
        "<PageUp>",
        "<Home>",
        "<End>",
        "H",
        "M",
        "L",
        "<Space>",
        "<CR>",
        "v",
        "V",
        "<Esc>",
        "u",
        "<C-r>",
        "/",
        "?",
        "n",
        "N",
        ":",
        "name",
        "0",
        "1",
        "<BS>",
        "x",
        "Z",
        ":noh<CR>",
        ":5<CR>",
        ":$<CR>",
        "r",
        "<F1>",
        "<Down>",
        "<Up>",
        "q",
    ];
    for seed in 0..40u64 {
        let (d, mut app) = numbered_app(7);
        let mut x = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        for _ in 0..400 {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let t = tokens[(x >> 33) as usize % tokens.len()];
            keys(&mut app, t);
            if app.should_quit {
                app.should_quit = false;
            }
            assert!(
                app.cursor < app.entries.len(),
                "cursor {} seed {seed} tok {t}",
                app.cursor
            );
            if let Some((a, b)) = app.visual_range() {
                assert!(a <= b && b < app.entries.len());
            }
            let _ = app.ruler();
            let _ = app.showcmd();
        }
        // on-disk files never lost or duplicated
        let disk = names_on_disk(d.path());
        assert_eq!(disk.len(), 7, "seed {seed}: {disk:?}");
        let mut bases: Vec<String> = disk
            .iter()
            .map(|n| n.trim_end_matches(".disabled").to_string())
            .collect();
        bases.sort();
        bases.dedup();
        assert_eq!(bases.len(), 7);
        // entries match disk state
        for e in &app.entries {
            assert!(
                d.path().join(&e.file_name).exists(),
                "{} missing (seed {seed})",
                e.file_name
            );
            assert_eq!(e.enabled, !e.file_name.ends_with(".disabled"));
        }
    }
}

#[test]
fn ruler_on_empty_list() {
    let d = tempfile::tempdir().unwrap();
    let mut app = mcmods_tui::app::App::new(d.path().to_path_buf(), None, None, Default::default());
    app.set_entries(vec![]);
    assert!(app.ruler().contains("0/0"), "{:?}", app.ruler());
}

#[test]
fn single_match_n_wraps_onto_itself_with_message() {
    let (_d, mut app) = numbered_app(6);
    keys(&mut app, "/name03<CR>");
    assert_eq!(app.cursor, 3);
    keys(&mut app, "n");
    assert_eq!(app.cursor, 3);
    assert!(
        !msg(&app).contains("E486"),
        "pattern exists: {:?}",
        msg(&app)
    );
}

#[test]
fn backward_incremental_and_esc_restore() {
    let (_d, mut app) = numbered_app(8);
    keys(&mut app, "5j?name02");
    assert_eq!(app.cursor, 2);
    keys(&mut app, "<Esc>");
    assert_eq!(app.cursor, 5);
}

#[test]
fn typing_past_a_match_then_no_match_does_not_strand_cursor_on_stale_row() {
    let (_d, mut app) = numbered_app(8);
    keys(&mut app, "/name05x<Esc>");
    assert_eq!(app.cursor, 0);
}

#[test]
fn ctrl_d_extends_visual_range() {
    let (_d, mut app) = numbered_app(30);
    keys(&mut app, "v<C-d>");
    let (a, b) = app.visual_range().unwrap();
    assert_eq!(a, 0);
    assert_eq!(b, app.cursor);
    assert!(b > 0);
}
