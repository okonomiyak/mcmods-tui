mod shellkit;

use mcsrv_tui::server::DirMode;
use mcsrv_tui::tabs::TabId;
use shellkit::*;

fn shell() -> (tempfile::TempDir, mcsrv_tui::shell::Shell) {
    let d = fake_server();
    for i in 0..5 {
        let jar = mcsrv_tui::mods::testutil::fabric_jar(&format!("m{i}"), &format!("m{i}"), "1.0");
        std::fs::write(d.path().join(format!("mods/m{i}.jar")), jar).unwrap();
    }
    write(
        d.path(),
        "logs/latest.log",
        "[10:00:00] [Server thread/INFO]: a\n[10:00:01] [Server thread/WARN]: b\n[10:00:02] [Server thread/ERROR]: c\n",
    );
    let sh = server_shell(d.path());
    (d, sh)
}

#[test]
fn server_mode_has_the_tabs_in_order() {
    let (_d, sh) = shell();
    assert_eq!(sh.mode, DirMode::Server);
    assert_eq!(
        sh.tabs,
        vec![
            TabId::Overview,
            TabId::Mods,
            TabId::Settings,
            TabId::Logs,
            TabId::Worlds,
            TabId::Players,
            TabId::Config,
            TabId::Server,
            TabId::Modrinth,
        ]
    );
    assert_eq!(sh.active_tab(), TabId::Overview);
    let labels: Vec<_> = sh.tabs.iter().map(|t| t.label()).collect();
    assert_eq!(
        labels,
        [
            "概要",
            "MOD",
            "設定",
            "ログ",
            "ワールド",
            "プレイヤー",
            "コンフィグ",
            "サーバー",
            "Modrinth"
        ]
    );
}

#[test]
fn tab_bar_is_drawn_and_marks_the_active_tab() {
    let (_d, mut sh) = shell();
    let s = render(&mut sh, 100, 20);
    let first = s.lines().next().unwrap();
    for l in ["1:概要", "2:MOD", "3:設定", "4:ログ"] {
        assert!(first.contains(l), "{first}");
    }
}

#[test]
fn gt_and_gt_capital_cycle() {
    let (_d, mut sh) = shell();
    sk(&mut sh, "gt");
    assert_eq!(sh.active_tab(), TabId::Mods);
    sk(&mut sh, "gt");
    assert_eq!(sh.active_tab(), TabId::Settings);
    sk(&mut sh, "gt");
    sk(&mut sh, "gt");
    sk(&mut sh, "gt");
    sk(&mut sh, "gt");
    sk(&mut sh, "gt");
    sk(&mut sh, "gt");
    sk(&mut sh, "gt");
    assert_eq!(sh.active_tab(), TabId::Overview, "wraps around");
    sk(&mut sh, "gT");
    assert_eq!(sh.active_tab(), TabId::Modrinth, "wraps backwards");
    sk(&mut sh, "gT");
    assert_eq!(sh.active_tab(), TabId::Server);
}

#[test]
fn count_gt_goes_to_absolute_tab() {
    let (_d, mut sh) = shell();
    sk(&mut sh, "3gt");
    assert_eq!(sh.active_tab(), TabId::Settings);
    sk(&mut sh, "1gt");
    assert_eq!(sh.active_tab(), TabId::Overview);
    sk(&mut sh, "4gt");
    assert_eq!(sh.active_tab(), TabId::Logs);
    sk(&mut sh, "9gt");
    assert_eq!(
        sh.active_tab(),
        TabId::Modrinth,
        "out of range clamps to last"
    );
    sk(&mut sh, "5gT");
    assert_eq!(sh.active_tab(), TabId::Logs, "count backwards");
}

#[test]
fn plain_digits_are_counts_not_tab_switches() {
    let (_d, mut sh) = shell();
    sk(&mut sh, "3");
    assert_eq!(sh.active_tab(), TabId::Overview);
    sk(&mut sh, "<Esc>");
    sk(&mut sh, "gt");
    // on the MOD tab digits still work as counts: 3j moves the cursor
    sk(&mut sh, "3j");
    assert_eq!(sh.active_tab(), TabId::Mods);
    assert_eq!(sh.mods.cursor, 3);
}

#[test]
fn tab_and_shift_tab() {
    let (_d, mut sh) = shell();
    sk(&mut sh, "<Tab>");
    assert_eq!(sh.active_tab(), TabId::Mods);
    sk(&mut sh, "<Tab>");
    assert_eq!(sh.active_tab(), TabId::Settings);
    sk(&mut sh, "<S-Tab>");
    assert_eq!(sh.active_tab(), TabId::Mods);
    sk(&mut sh, "<S-Tab><S-Tab>");
    assert_eq!(sh.active_tab(), TabId::Modrinth);
}

#[test]
fn tab_commands() {
    let (_d, mut sh) = shell();
    sk(&mut sh, ":tab 3<CR>");
    assert_eq!(sh.active_tab(), TabId::Settings);
    sk(&mut sh, ":tabn<CR>");
    assert_eq!(sh.active_tab(), TabId::Logs);
    sk(&mut sh, ":tabp<CR>");
    assert_eq!(sh.active_tab(), TabId::Settings);
    sk(&mut sh, ":tabnext<CR>");
    assert_eq!(sh.active_tab(), TabId::Logs);
    sk(&mut sh, ":tab 1<CR>");
    assert_eq!(sh.active_tab(), TabId::Overview);
    sk(&mut sh, ":tablast<CR>");
    assert_eq!(sh.active_tab(), TabId::Modrinth);
    sk(&mut sh, ":tabfirst<CR>");
    assert_eq!(sh.active_tab(), TabId::Overview);
    sk(&mut sh, ":tab 0<CR>");
    assert!(msg(&sh).contains("E474"), "{}", msg(&sh));
    assert_eq!(sh.active_tab(), TabId::Overview);
    sk(&mut sh, ":tab<CR>");
    assert!(msg(&sh).contains("E471"));
    sk(&mut sh, ":tab x<CR>");
    assert!(msg(&sh).contains("E474"));
}

#[test]
fn tab_commands_work_from_the_mod_tab_too() {
    let (_d, mut sh) = shell();
    sk(&mut sh, "gt");
    assert_eq!(sh.active_tab(), TabId::Mods);
    sk(&mut sh, ":tab 4<CR>");
    assert_eq!(sh.active_tab(), TabId::Logs);
    sk(&mut sh, "2gt");
    assert_eq!(sh.active_tab(), TabId::Mods);
    sk(&mut sh, "<Tab>");
    assert_eq!(sh.active_tab(), TabId::Settings);
    sk(&mut sh, "gT");
    sk(&mut sh, "gT");
    assert_eq!(sh.active_tab(), TabId::Overview);
}

#[test]
fn each_tab_keeps_its_own_cursor() {
    let (_d, mut sh) = shell();
    // MOD tab cursor
    sk(&mut sh, "gt3j");
    assert_eq!(sh.mods.cursor, 3);
    // settings cursor
    sk(&mut sh, "gt2j");
    assert_eq!(sh.settings.cursor, 2);
    // logs cursor (loaded lazily on first visit)
    sk(&mut sh, "gt");
    assert_eq!(sh.logs.cursor, 2, "starts at the end");
    sk(&mut sh, "gg");
    assert_eq!(sh.logs.cursor, 0);
    // back and forth
    sk(&mut sh, "gT");
    assert_eq!(sh.settings.cursor, 2);
    sk(&mut sh, "gT");
    assert_eq!(sh.mods.cursor, 3);
    sk(&mut sh, "3gt");
    assert_eq!(sh.settings.cursor, 2);
    sk(&mut sh, "4gt");
    assert_eq!(sh.logs.cursor, 0);
}

#[test]
fn each_tab_keeps_its_own_mode() {
    let (_d, mut sh) = shell();
    // MOD tab in visual mode survives a tab round trip
    sk(&mut sh, "gtv");
    assert!(matches!(sh.mods.mode, mcsrv_tui::app::Mode::Visual { .. }));
    sk(&mut sh, "gt");
    sk(&mut sh, "gT");
    assert!(matches!(sh.mods.mode, mcsrv_tui::app::Mode::Visual { .. }));
    sk(&mut sh, "<Esc>");
    assert_eq!(sh.mods.mode, mcsrv_tui::app::Mode::Normal);
}

#[test]
fn settings_edits_survive_tab_switches() {
    let (_d, mut sh) = shell();
    sk(&mut sh, "3gtjj<Space>"); // select difficulty? toggles/cycles enum
    let modified = sh.settings.is_dirty();
    assert!(modified);
    sk(&mut sh, "gt");
    sk(&mut sh, "gT");
    assert!(sh.settings.is_dirty());
    sk(&mut sh, "4gt:q<CR>");
    assert!(msg(&sh).contains("E37"), "{}", msg(&sh));
    assert!(!sh.should_quit);
}

#[test]
fn global_quit_works_on_every_tab() {
    for start in ["", "gt", "2gt", "3gt", "4gt"] {
        let (_d, mut sh) = shell();
        sk(&mut sh, start);
        sk(&mut sh, ":q<CR>");
        assert!(sh.should_quit, "tab after {start:?}");
    }
    for q in [":q!<CR>", ":wq<CR>", ":x<CR>", "<C-c>", "ZZ", "q"] {
        for start in ["", "gt", "2gt", "3gt", "4gt"] {
            let (_d, mut sh) = shell();
            sk(&mut sh, start);
            sk(&mut sh, q);
            assert!(sh.should_quit, "{q:?} after {start:?}");
        }
    }
}

#[test]
fn f1_help_works_everywhere_and_lists_tab_keys() {
    let expect = [
        ("", "概要タブ"),
        ("gt", "MOD"),
        ("2gt", "設定タブ"),
        ("3gt", "ログタブ"),
    ];
    for (i, (_, needle)) in expect.iter().enumerate() {
        let (_d, mut sh) = shell();
        sk(&mut sh, &format!("{}gt", i + 1));
        sk(&mut sh, "<F1>");
        let s = render(&mut sh, 100, 60);
        assert!(s.contains("gt / gT"), "global tab help on tab {i}\n{s}");
        assert!(
            s.contains(needle),
            "tab {i} help should mention {needle}\n{s}"
        );
        sk(&mut sh, "x"); // any key closes
    }
}

#[test]
fn missing_mods_dir_shows_notice() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "server.properties", "");
    let mut sh = server_shell(d.path());
    sk(&mut sh, "gt");
    let s = render(&mut sh, 100, 20);
    assert!(s.contains("mods フォルダがありません"), "{s}");
    // other tabs still work
    sk(&mut sh, "gt");
    assert_eq!(sh.active_tab(), TabId::Settings);
    // overview reports it too
    sk(&mut sh, "1gt");
    assert!(render(&mut sh, 100, 40).contains("mods フォルダがありません"));
    // creating the folder and pressing r loads it
    std::fs::create_dir(d.path().join("mods")).unwrap();
    sk(&mut sh, "2gtr");
    assert!(!sh.mods_missing);
}

#[test]
fn overview_counts_mods_from_the_mod_tab() {
    let (_d, mut sh) = shell();
    let s = render(&mut sh, 100, 40);
    assert!(s.contains("5件 (有効 5 / 無効 0)"), "{s}");
    sk(&mut sh, "gt<Space>");
    sk(&mut sh, "1gt");
    let s = render(&mut sh, 100, 40);
    assert!(s.contains("有効 4 / 無効 1"), "{s}");
}

#[test]
fn every_tab_renders_at_every_small_size_without_panicking() {
    let (_d, mut sh) = shell();
    let sizes = [
        (0, 0),
        (1, 1),
        (2, 2),
        (10, 3),
        (20, 5),
        (40, 8),
        (80, 24),
        (200, 60),
        (3, 100),
        (120, 2),
    ];
    for tab in 1..=6 {
        sk(&mut sh, &format!("{tab}gt"));
        for (w, h) in sizes {
            render(&mut sh, w, h);
            sk(&mut sh, "j");
            sk(&mut sh, "<F1>");
            render(&mut sh, w, h);
            sk(&mut sh, "x");
            sk(&mut sh, ":ab");
            render(&mut sh, w, h);
            sk(&mut sh, "<Esc>/a");
            render(&mut sh, w, h);
            sk(&mut sh, "<Esc>");
        }
    }
    // pickers and editors too
    sk(&mut sh, "3gtgg<CR>");
    for (w, h) in sizes {
        render(&mut sh, w, h);
    }
    sk(&mut sh, "<Esc>");
    sk(&mut sh, "4go");
    sk(&mut sh, "o");
    for (w, h) in sizes {
        render(&mut sh, w, h);
    }
}

#[test]
fn unknown_command_reports_error_on_non_mod_tabs() {
    let (_d, mut sh) = shell();
    sk(&mut sh, ":frobnicate<CR>");
    assert!(msg(&sh).contains("E492"), "{}", msg(&sh));
}

#[test]
fn background_results_for_other_tabs_do_not_disturb_the_active_tab() {
    let (_d, mut sh) = shell();
    sk(&mut sh, "3gt");
    // ticks keep probing the server status while on the settings tab
    for _ in 0..12 {
        tick(&mut sh);
    }
    assert_eq!(sh.active_tab(), TabId::Settings);
    assert!(sh.overview.data.status.is_some());
}

#[test]
fn tab_hint_is_always_in_the_footer_and_survives_narrow_widths() {
    let (_d, mut sh) = shell();
    for tab in 1..=6 {
        sk(&mut sh, &format!("{tab}gt"));
        for w in [120u16, 60, 24] {
            let s = render(&mut sh, w, 20);
            let last = s.lines().rfind(|l| !l.trim().is_empty()).unwrap();
            assert!(
                last.contains("gt/Tab:次のタブ"),
                "tab {tab} width {w}: {last:?}"
            );
        }
    }
    // also when the MOD folder is missing, and not in legacy mode
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "server.properties", "");
    let mut sh = server_shell(d.path());
    sk(&mut sh, "2gt");
    let s = render(&mut sh, 60, 10);
    assert!(s.contains("gt/Tab:次のタブ"));
    let t = tempfile::tempdir().unwrap();
    write(t.path(), "a.jar", "x");
    let mut sh = shell_with_mode(t.path(), DirMode::ModsOnly);
    assert!(!render(&mut sh, 100, 10).contains("gt/Tab"));
}
