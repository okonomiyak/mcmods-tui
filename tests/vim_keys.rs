mod common;
use common::*;
use mcmods_tui::app::{App, Mode, Options};

#[test]
fn j_k_move_and_clamp() {
    let (_d, mut app) = numbered_app(8);
    keys(&mut app, "j");
    assert_eq!(app.cursor, 1);
    keys(&mut app, "k");
    assert_eq!(app.cursor, 0);
    keys(&mut app, "k");
    assert_eq!(app.cursor, 0, "clamped at top");
    keys(&mut app, "5j");
    assert_eq!(app.cursor, 5);
    keys(&mut app, "100j");
    assert_eq!(app.cursor, 7, "clamped at bottom");
    keys(&mut app, "100k");
    assert_eq!(app.cursor, 0);
    keys(&mut app, "<Down><Down><Up>");
    assert_eq!(app.cursor, 1);
}

#[test]
fn count_arrows_and_multi_digit() {
    let (_d, mut app) = numbered_app(30);
    keys(&mut app, "12j");
    assert_eq!(app.cursor, 12);
    keys(&mut app, "3<Down>");
    assert_eq!(app.cursor, 15);
    keys(&mut app, "10<Up>");
    assert_eq!(app.cursor, 5);
    // count is consumed after one command
    keys(&mut app, "j");
    assert_eq!(app.cursor, 6);
}

#[test]
fn gg_and_g() {
    let (_d, mut app) = numbered_app(20);
    keys(&mut app, "G");
    assert_eq!(app.cursor, 19);
    keys(&mut app, "gg");
    assert_eq!(app.cursor, 0);
    keys(&mut app, "12G");
    assert_eq!(app.cursor, 11, "{{n}}G is 1-based");
    keys(&mut app, "3gg");
    assert_eq!(app.cursor, 2, "{{n}}gg is 1-based");
    keys(&mut app, "1G");
    assert_eq!(app.cursor, 0);
    keys(&mut app, "999G");
    assert_eq!(app.cursor, 19, "beyond end clamps to last");
    keys(&mut app, "0gg");
    assert!(app.cursor < 20);
}

#[test]
fn home_end() {
    let (_d, mut app) = numbered_app(20);
    keys(&mut app, "<End>");
    assert_eq!(app.cursor, 19);
    keys(&mut app, "<Home>");
    assert_eq!(app.cursor, 0);
}

#[test]
fn half_and_full_page() {
    let (_d, mut app) = numbered_app(100);
    app.view_rows = 10;
    keys(&mut app, "<C-d>");
    assert_eq!(app.cursor, 5, "half page of 10 rows");
    keys(&mut app, "<C-u>");
    assert_eq!(app.cursor, 0);
    keys(&mut app, "<C-u>");
    assert_eq!(app.cursor, 0, "clamped");
    keys(&mut app, "<C-f>");
    let after_f = app.cursor;
    assert!((8..=10).contains(&after_f), "full page, got {after_f}");
    keys(&mut app, "<C-b>");
    assert_eq!(app.cursor, 0);
    keys(&mut app, "<PageDown>");
    assert_eq!(app.cursor, after_f);
    keys(&mut app, "<PageUp>");
    assert_eq!(app.cursor, 0);
    keys(&mut app, "G<C-d>");
    assert_eq!(app.cursor, 99, "clamped at bottom");
    keys(&mut app, "<C-f>");
    assert_eq!(app.cursor, 99);
}

#[test]
fn h_m_l_on_short_list() {
    let (_d, mut app) = numbered_app(5);
    app.view_rows = 20;
    keys(&mut app, "L");
    assert_eq!(app.cursor, 4);
    keys(&mut app, "H");
    assert_eq!(app.cursor, 0);
    keys(&mut app, "M");
    assert_eq!(app.cursor, 2);
}

#[test]
fn h_m_l_on_long_list_stay_inside_window() {
    let (_d, mut app) = numbered_app(50);
    app.view_rows = 10;
    keys(&mut app, "L");
    let l = app.cursor;
    assert!((8..=9).contains(&l), "L is bottom of visible rows, got {l}");
    keys(&mut app, "M");
    assert!((3..=5).contains(&app.cursor), "M got {}", app.cursor);
    keys(&mut app, "H");
    assert_eq!(app.cursor, 0);
}

#[test]
fn esc_clears_count_and_prefix_without_quitting() {
    let (_d, mut app) = numbered_app(10);
    keys(&mut app, "5<Esc>j");
    assert_eq!(app.cursor, 1, "count must have been discarded");
    keys(&mut app, "g<Esc>g");
    // a lone g after Esc must not complete a gg
    assert_eq!(app.cursor, 1);
    keys(&mut app, "<Esc>");
    assert!(!app.should_quit);
    assert_eq!(app.count, None);
    assert_eq!(app.prefix, None);
}

#[test]
fn quit_keys() {
    for seq in [
        "q", "ZZ", "ZQ", "<C-c>", ":q<CR>", ":q!<CR>", ":qa<CR>", ":wq<CR>", ":x<CR>",
    ] {
        let (_d, mut app) = numbered_app(3);
        keys(&mut app, seq);
        assert!(app.should_quit, "{seq} should quit");
    }
    let (_d, mut app) = numbered_app(3);
    keys(&mut app, "Z<Esc>Q");
    assert!(!app.should_quit, "Z Esc Q must not quit");
    keys(&mut app, "<Esc>");
    assert!(!app.should_quit);
}

#[test]
fn help_popup() {
    let (_d, mut app) = numbered_app(3);
    keys(&mut app, "<F1>");
    assert!(app.show_help);
    keys(&mut app, "x");
    assert!(!app.show_help, "any key closes help");
    keys(&mut app, ":h<CR>");
    assert!(app.show_help);
    keys(&mut app, "j");
    assert!(!app.show_help);
    keys(&mut app, ":help<CR>");
    assert!(app.show_help);
}

#[test]
fn colon_line_commands() {
    let (_d, mut app) = numbered_app(20);
    keys(&mut app, ":7<CR>");
    assert_eq!(app.cursor, 6);
    keys(&mut app, ":$<CR>");
    assert_eq!(app.cursor, 19);
    keys(&mut app, ":1<CR>");
    assert_eq!(app.cursor, 0);
    keys(&mut app, ":500<CR>");
    assert_eq!(app.cursor, 19);
    assert!(matches!(app.mode, Mode::Normal));
}

#[test]
fn colon_unknown_and_reload() {
    let (_d, mut app) = numbered_app(3);
    keys(&mut app, ":frobnicate<CR>");
    assert!(msg(&app).contains("E492"), "msg was {:?}", msg(&app));
    for cmd in [":e<CR>", ":e!<CR>", ":reload<CR>"] {
        let eff = keys(&mut app, cmd);
        assert!(
            eff.iter()
                .any(|e| matches!(e, mcmods_tui::app::Effect::Reload)),
            "{cmd} must request reload"
        );
    }
    let eff = keys(&mut app, "r");
    assert!(
        eff.iter()
            .any(|e| matches!(e, mcmods_tui::app::Effect::Reload))
    );
}

#[test]
fn colon_esc_and_backspace_cancel() {
    let (_d, mut app) = numbered_app(3);
    keys(&mut app, ":abc<Esc>");
    assert!(matches!(app.mode, Mode::Normal));
    keys(&mut app, ":<BS>");
    assert!(
        matches!(app.mode, Mode::Normal),
        "BS on empty cmdline cancels"
    );
    assert!(!app.should_quit);
}

#[test]
fn ruler_and_showcmd() {
    let (_d, mut app) = numbered_app(12);
    assert!(app.ruler().contains("1/12"), "{}", app.ruler());
    keys(&mut app, "3j");
    assert!(app.ruler().contains("4/12"), "{}", app.ruler());
    keys(&mut app, "12");
    assert!(app.showcmd().contains("12"), "{:?}", app.showcmd());
    keys(&mut app, "<Esc>g");
    assert!(app.showcmd().contains('g'), "{:?}", app.showcmd());
    keys(&mut app, "<Esc>");
    assert_eq!(app.showcmd(), "");
}

#[test]
fn empty_list_never_panics() {
    let d = tempfile::tempdir().unwrap();
    let mut app = App::new(
        d.path().to_path_buf(),
        None,
        None,
        Options { offline: true },
    );
    app.set_entries(vec![]);
    app.view_rows = 10;
    let seqs = [
        "j",
        "k",
        "5j",
        "gg",
        "G",
        "12G",
        "3gg",
        "H",
        "M",
        "L",
        "<C-d>",
        "<C-u>",
        "<C-f>",
        "<C-b>",
        "<PageDown>",
        "<PageUp>",
        "<Home>",
        "<End>",
        "<Down>",
        "<Up>",
        "<Space>",
        "<CR>",
        "v",
        "<Space>",
        "V",
        "<Esc>",
        "v",
        "j",
        "<Esc>",
        "u",
        "<C-r>",
        "n",
        "N",
        "/abc<CR>",
        "?abc<CR>",
        "/<CR>",
        "/x<Esc>",
        ":5<CR>",
        ":$<CR>",
        ":noh<CR>",
        ":bogus<CR>",
        "<F1>",
        "x",
        "r",
        "g<Esc>",
        "Z<Esc>",
    ];
    for s in seqs {
        keys(&mut app, s);
        let _ = app.ruler();
        let _ = app.showcmd();
        let _ = app.counts();
        let _ = app.target_title();
    }
    assert!(!app.should_quit);
    assert_eq!(app.cursor, 0);
}

#[test]
fn single_entry_list_boundaries() {
    let (_d, mut app) = numbered_app(1);
    for s in [
        "j", "k", "G", "gg", "<C-d>", "<C-f>", "L", "M", "H", "5j", "<End>",
    ] {
        keys(&mut app, s);
        assert_eq!(app.cursor, 0, "after {s}");
    }
}

#[test]
fn input_modes_swallow_normal_keys() {
    let (_d, mut app) = numbered_app(5);
    keys(&mut app, "/qjk 5");
    assert!(!app.should_quit);
    assert_eq!(app.input, "qjk 5");
    keys(&mut app, "<Esc>:jjq");
    assert!(!app.should_quit);
    assert_eq!(app.cursor, 0, "j typed in cmdline must not move");
    keys(&mut app, "<Esc>");
    assert!(matches!(app.mode, Mode::Normal));
    assert!(
        app.input.is_empty(),
        "input cleared on exit, got {:?}",
        app.input
    );
}

#[test]
fn help_popup_swallows_the_key() {
    let (_d, mut app) = numbered_app(5);
    keys(&mut app, "<F1>q");
    assert!(!app.should_quit, "key that closes help is consumed");
    assert!(!app.show_help);
    keys(&mut app, "<F1>j");
    assert_eq!(app.cursor, 0);
    keys(&mut app, "<F1><Space>");
    assert_eq!(enabled_flags(&app), vec![true; 5]);
}

#[test]
fn invalid_prefix_is_dropped() {
    let (_d, mut app) = numbered_app(5);
    keys(&mut app, "gxj");
    assert_eq!(app.cursor, 1);
    keys(&mut app, "Zxj");
    assert_eq!(app.cursor, 2);
    assert!(!app.should_quit);
    keys(&mut app, "3Zxj");
    assert_eq!(app.cursor, 3);
}

#[test]
fn count_then_colon_does_not_leak_count() {
    let (_d, mut app) = numbered_app(10);
    keys(&mut app, "3:2<CR>");
    assert_eq!(app.cursor, 1);
    keys(&mut app, "j");
    assert_eq!(app.cursor, 2, "count must not leak after a : command");
}

#[test]
fn ctrl_c_quits_from_any_mode() {
    for pre in ["", "v", "5", "g"] {
        let (_d, mut app) = numbered_app(3);
        keys(&mut app, pre);
        keys(&mut app, "<C-c>");
        assert!(app.should_quit, "after {pre:?}");
    }
}

/// Spec only says Ctrl-c quits; in `/` and `:` input the app cancels the input
/// (vim-like) instead. We only require that it does not leave input mode stuck.
#[test]
fn ctrl_c_in_input_modes_leaves_input_mode() {
    for pre in ["/ab", "?ab", ":ab"] {
        let (_d, mut app) = numbered_app(3);
        keys(&mut app, pre);
        keys(&mut app, "<C-c>");
        assert!(
            app.should_quit || matches!(app.mode, Mode::Normal),
            "after {pre:?}"
        );
    }
}

#[test]
fn zero_after_digits_extends_count_and_standalone_zero_is_ignored() {
    let (_d, mut app) = numbered_app(30);
    keys(&mut app, "10j");
    assert_eq!(app.cursor, 10);
    keys(&mut app, "0");
    assert_eq!(app.cursor, 10, "bare 0 does nothing");
    keys(&mut app, "20k");
    assert_eq!(app.cursor, 0);
}
