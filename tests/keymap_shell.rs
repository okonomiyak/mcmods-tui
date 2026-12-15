mod shellkit;

use mcsrv_tui::keymap::Target;
use mcsrv_tui::tabs::TabId;
use shellkit::*;

fn act(s: &str) -> Target {
    Target::Action(s.into())
}

#[test]
fn remapped_key_runs_the_action_and_old_key_still_works_until_deleted() {
    let d = fake_server();
    let mut sh = server_shell(d.path());
    sk(&mut sh, "3gt"); // settings
    assert_eq!(sh.active_tab(), TabId::Settings);
    let before = render(&mut sh, 100, 24);
    sh.km.set("normal", "J", act("cursor.down")).unwrap();
    sk(&mut sh, "J");
    let after = render(&mut sh, 100, 24);
    assert_ne!(before, after, "J moved the cursor");
    // delete j: it no longer moves
    sh.km.del("normal", "j").unwrap();
    sh.km.del("normal", "<Down>").unwrap();
    let a = render(&mut sh, 100, 24);
    sk(&mut sh, "j");
    assert_eq!(a, render(&mut sh, 100, 24));
}

#[test]
fn tab_specific_binding_wins_over_normal_and_global() {
    let d = fake_server();
    let mut sh = server_shell(d.path());
    sh.km.set("global", "x", act("quit")).unwrap();
    sh.km.set("settings", "x", act("cursor.down")).unwrap();
    sk(&mut sh, "3gt");
    sk(&mut sh, "x");
    assert!(!sh.should_quit, "settings context wins");
    sk(&mut sh, "gT");
    sk(&mut sh, "x"); // overview has no x: falls to global
    assert!(sh.should_quit);
}

#[test]
fn multi_key_sequence_shows_pending_in_showcmd() {
    let d = fake_server();
    let mut sh = server_shell(d.path());
    sh.km.set("normal", "<leader>q", act("quit")).unwrap();
    sk(&mut sh, "2");
    assert_eq!(sh.showcmd(), "2");
    sk(&mut sh, "\\");
    assert_eq!(sh.showcmd(), "2\\");
    let s = render(&mut sh, 100, 24);
    assert!(s.contains("2\\"), "{s}");
    sk(&mut sh, "<Esc>");
    assert_eq!(sh.showcmd(), "");
    assert!(!sh.should_quit);
    sk(&mut sh, "\\q");
    assert!(sh.should_quit);
}

#[test]
fn text_input_is_not_remapped() {
    let d = fake_server();
    let mut sh = server_shell(d.path());
    sh.km.set("global", "x", act("quit")).unwrap();
    sk(&mut sh, ":");
    sk(&mut sh, "xyz");
    sk(&mut sh, "<Esc>");
    assert!(!sh.should_quit);
}

#[test]
fn footer_and_help_follow_remaps() {
    let d = fake_server();
    let mut sh = server_shell(d.path());
    sk(&mut sh, "5gt"); // worlds
    assert_eq!(sh.active_tab(), TabId::Worlds);
    let s = render(&mut sh, 140, 24);
    assert!(s.contains("b:バックアップ"), "{s}");
    sh.km.set("worlds", "B", act("worlds.backup")).unwrap();
    sh.km.del("worlds", "b").unwrap();
    let s = render(&mut sh, 140, 24);
    assert!(s.contains("B:バックアップ"), "{s}");
    sk(&mut sh, "<F1>");
    let s = render(&mut sh, 100, 60);
    assert!(s.contains("B  "), "help lists the new key\n{s}");
    sk(&mut sh, "x");
    // the tab hint follows too
    sh.km.set("global", "<C-n>", act("tab.next")).unwrap();
    sh.km.del("global", "gt").unwrap();
    sh.km.del("global", "<Tab>").unwrap();
    let s = render(&mut sh, 140, 24);
    assert!(s.contains("Ctrl-n:次のタブ"), "{s}");
}

#[test]
fn keymaps_popup_lists_and_scrolls() {
    let d = fake_server();
    let mut sh = server_shell(d.path());
    sh.km
        .set("overview", "<leader>z", act("overview.reload"))
        .unwrap();
    sk(&mut sh, ":keymaps<CR>");
    let s = render(&mut sh, 100, 30);
    assert!(s.contains("[overview]"), "{s}");
    assert!(s.contains("\\z"), "{s}");
    sk(&mut sh, "G");
    let s2 = render(&mut sh, 100, 30);
    assert!(s2.contains("<leader>"), "{s2}");
    sk(&mut sh, "q");
    let s3 = render(&mut sh, 100, 30);
    assert!(!s3.contains("キーマップ"), "{s3}");
}

#[test]
fn counts_reach_actions() {
    let d = fake_server();
    let mut sh = server_shell(d.path());
    sh.km.set("normal", "<C-n>", act("tab.next")).unwrap();
    sk(&mut sh, "3<C-n>"); // like 3gt: the 3rd tab
    assert_eq!(sh.active_tab(), TabId::Settings);
}
