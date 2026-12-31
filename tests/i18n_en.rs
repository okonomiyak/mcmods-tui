mod shellkit;

use mcsrv_tui::i18n::{self, Lang};
use mcsrv_tui::t;
use shellkit::*;

fn en() {
    i18n::install(Lang::named("en"));
}

#[test]
fn ja_is_the_default_and_matches_the_old_text() {
    assert_eq!(t!("tab.overview"), "概要");
    assert_eq!(
        t!("settings.e37_no_write_since"),
        mcsrv_tui::t!("settings.e37_no_write_since")
    );
    assert_eq!(
        t!("server.the_server_is_running"),
        mcsrv_tui::t!("server.the_server_is_running")
    );
    assert_eq!(
        t!("players.the_server_is_running"),
        mcsrv_tui::t!("players.the_server_is_running")
    );
}

#[test]
fn fallback_to_ja_then_to_the_key() {
    let mut l = Lang::named("xx");
    l.custom.insert(
        "xx".into(),
        [("tab.logs".to_string(), "LOG".to_string())].into(),
    );
    i18n::install(l);
    assert_eq!(t!("tab.logs"), "LOG");
    assert_eq!(t!("tab.overview"), "概要"); // missing in xx -> ja
    assert_eq!(t!("no.such.key"), "no.such.key"); // missing everywhere -> the key
}

#[test]
fn placeholders_are_filled_by_name() {
    en();
    assert_eq!(
        t!("app.e486_pattern_not_found", pat = "foo"),
        "E486: Pattern not found: foo"
    );
    i18n::install(Lang::default());
    assert_eq!(
        t!("app.e486_pattern_not_found", pat = "foo"),
        "E486: パターンが見つかりません: foo"
    );
}

#[test]
fn error_codes_survive_translation() {
    en();
    for id in ["settings.e37_no_write_since", "app.e35_no_previous_search"] {
        let s = t!(id);
        assert!(s.starts_with('E'), "{id}: {s}");
    }
}

#[test]
fn en_renders_every_tab_at_many_sizes_without_panicking() {
    en();
    let d = fake_server();
    let mut sh = server_shell(d.path());
    let n = sh.tabs.len();
    for i in 0..n {
        sk(&mut sh, &format!("{}gt", i + 1));
        for (w, h) in [(20, 5), (40, 8), (60, 12), (100, 30)] {
            let s = render(&mut sh, w, h);
            assert!(!s.is_empty());
        }
        sk(&mut sh, "<F1>");
        let s = render(&mut sh, 100, 60);
        assert!(s.contains("Tabs (all tabs)"), "tab {i}\n{s}");
        sk(&mut sh, "x");
    }
}

#[test]
fn en_labels_and_hints() {
    en();
    let d = fake_server();
    let mut sh = server_shell(d.path());
    let s = render(&mut sh, 120, 30);
    assert!(s.contains("Overview"), "{s}");
    assert!(s.contains("next tab"), "{s}");
    sk(&mut sh, "5gt");
    let s = render(&mut sh, 140, 24);
    assert!(s.contains("b:backup"), "{s}");
    sk(&mut sh, "3gt");
    let s = render(&mut sh, 140, 24);
    assert!(s.contains("toggle"), "{s}");
}

#[test]
fn en_overview_labels_stay_aligned() {
    en();
    let d = fake_server();
    let mut sh = server_shell(d.path());
    let s = render(&mut sh, 100, 30);
    // the value column is the same for every label (labels are padded by display width)
    let cols: Vec<usize> = ["Type", "Minecraft", "Loader version", "Port"]
        .iter()
        .filter_map(|l| {
            let line = s.lines().find(|x| x.starts_with(&format!("│{l}")))?;
            let rest = &line["│".len() + l.len()..];
            let gap = rest.len() - rest.trim_start().len();
            Some(l.chars().count() + gap)
        })
        .collect();
    assert!(cols.len() == 4, "{s}");
    assert!(cols.windows(2).all(|w| w[0] == w[1]), "{cols:?}\n{s}");
}

// ---------- :lang と優先順 ----------

use mcsrv_tui::shell::Shell;

fn current() -> String {
    i18n::current().name
}

/// 状態フォルダと init.lua を指定して起動し直す。
fn boot(dir: &std::path::Path, state: &std::path::Path, cli: Option<&str>, lua: &str) -> Shell {
    i18n::install(Lang::default());
    let path = state.join("init.lua");
    std::fs::write(&path, lua).unwrap();
    let mut sh = server_shell(dir);
    sh.set_lang_options(cli.map(str::to_string), Some(state.to_path_buf()));
    sh.load_config(Some(path), true);
    sh
}

#[test]
fn lang_command_applies_at_once_and_is_remembered() {
    let d = fake_server();
    let state = tempfile::tempdir().unwrap();
    let mut sh = boot(d.path(), state.path(), None, "");
    assert!(render(&mut sh, 80, 24).contains("概要"));
    sk(&mut sh, ":lang en_US<CR>");
    assert_eq!(current(), "en");
    assert_eq!(msg(&sh), "Language set to English");
    assert!(render(&mut sh, 80, 24).contains("Overview"));
    // 出たままの状態表示も訳し直す
    sk(&mut sh, ":lang ja<CR>");
    sh.mods.progress = t!("app.update_finished");
    let japanese = sh.mods.progress.clone();
    sk(&mut sh, ":lang en<CR>");
    assert_ne!(sh.mods.progress, japanese);
    assert_eq!(sh.mods.progress, t!("app.update_finished"));
    // init.lua には書かない
    assert_eq!(
        std::fs::read_to_string(state.path().join("init.lua")).unwrap(),
        ""
    );
    sh = boot(d.path(), state.path(), None, "");
    assert_eq!(current(), "en");
    // :source でも保たれる
    sh.source();
    assert_eq!(current(), "en");
}

#[test]
fn lang_priority_is_option_then_init_lua_then_remembered() {
    let d = fake_server();
    let state = tempfile::tempdir().unwrap();
    std::fs::write(state.path().join("lang"), "en").unwrap();
    let lua = "mcsrv.lang('ja_JP.UTF-8')";
    boot(d.path(), state.path(), None, "");
    assert_eq!(current(), "en");
    boot(d.path(), state.path(), None, lua);
    assert_eq!(current(), "ja");
    let mut sh = boot(d.path(), state.path(), Some("en"), lua);
    assert_eq!(current(), "en");
    // この起動の間は :lang が勝ち、次回は init.lua になることを知らせる
    sk(&mut sh, ":lang en<CR>");
    assert!(msg(&sh).contains("init.lua"), "{}", msg(&sh));
    sh.source();
    assert_eq!(current(), "en");
}

#[test]
fn lang_lists_and_completes_including_custom_languages() {
    let d = fake_server();
    let state = tempfile::tempdir().unwrap();
    let lua = "mcsrv.define_lang('pirate', { ['tab.logs'] = 'ARR' })";
    let mut sh = boot(d.path(), state.path(), Some("pirate"), lua);
    assert_eq!(current(), "pirate");
    sk(&mut sh, ":lang<CR>");
    let s = render(&mut sh, 80, 24);
    assert!(s.contains("English") && s.contains("* pirate"), "{s}");
    sk(&mut sh, "q");
    sk(&mut sh, ":lang e<Tab><CR>");
    assert_eq!(current(), "en");
    sk(&mut sh, ":lang pir<Tab><CR>");
    assert_eq!(current(), "pirate");
    sk(&mut sh, ":lang xx<CR>");
    assert!(msg(&sh).contains("xx"), "{}", msg(&sh));
    assert_eq!(current(), "pirate");
}
