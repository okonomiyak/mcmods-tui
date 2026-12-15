mod shellkit;

use std::path::Path;

use mcsrv_tui::i18n::{self, Lang};
use mcsrv_tui::keymap::Target;
use mcsrv_tui::shell::Shell;
use mcsrv_tui::tabs::TabId;
use shellkit::*;

fn cfg(dir: &Path, body: &str) -> std::path::PathBuf {
    let p = dir.join("init.lua");
    std::fs::write(&p, body).unwrap();
    p
}

fn loaded(server: &Path, conf: &Path) -> Shell {
    let mut sh = server_shell(server);
    sh.load_config(Some(conf.to_path_buf()), true);
    sh
}

fn all_messages(sh: &Shell) -> String {
    sh.messages
        .iter()
        .map(|(t, _)| t.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn lang_switch_and_strings_override_from_a_file() {
    let d = fake_server();
    let c = tempfile::tempdir().unwrap();
    let p = cfg(
        c.path(),
        r#"mcsrv.lang("en")
           mcsrv.strings({ ["tab.logs"] = "LOGFILES" })"#,
    );
    let mut sh = loaded(d.path(), &p);
    let s = render(&mut sh, 120, 12);
    assert!(s.contains("Overview"), "{s}");
    assert!(s.contains("LOGFILES"), "{s}");
    assert!(sh.messages.is_empty(), "{:?}", sh.messages);
}

#[test]
fn define_lang_falls_back_to_ja_for_missing_ids() {
    let d = fake_server();
    let c = tempfile::tempdir().unwrap();
    let p = cfg(
        c.path(),
        r#"mcsrv.define_lang("xx", { ["tab.overview"] = "OVW" })
           mcsrv.lang("xx")"#,
    );
    let mut sh = loaded(d.path(), &p);
    let s = render(&mut sh, 120, 12);
    assert!(s.contains("OVW"), "{s}");
    assert!(s.contains("ログ"), "missing ids fall back to ja\n{s}");
}

#[test]
fn keymap_with_string_action_and_del() {
    let d = fake_server();
    let c = tempfile::tempdir().unwrap();
    let p = cfg(
        c.path(),
        r#"mcsrv.keymap.set("normal", "J", "cursor.down")
           mcsrv.keymap.set("global", "<C-n>", "tab.next")
           mcsrv.keymap.del("global", "gt")"#,
    );
    let mut sh = loaded(d.path(), &p);
    sk(&mut sh, "gt");
    assert_eq!(sh.active_tab(), TabId::Overview, "gt was deleted");
    sk(&mut sh, "<C-n>");
    assert_eq!(sh.active_tab(), TabId::Mods);
    sk(&mut sh, "2<C-n>");
    assert_eq!(sh.active_tab(), TabId::Mods, "2gt-style count: 2nd tab");
    let l = sh.km.list("normal");
    assert!(
        l.iter()
            .any(|(_, t)| *t == Target::Action("cursor.down".into()))
    );
}

#[test]
fn function_binding_gets_count_tab_and_can_call_notify_action_and_tab() {
    let d = fake_server();
    let c = tempfile::tempdir().unwrap();
    let p = cfg(
        c.path(),
        r#"mcsrv.keymap.set("global", "<leader>n", function(ctx)
             mcsrv.notify("count=" .. tostring(ctx.count) .. " tab=" .. ctx.tab)
           end)
           mcsrv.keymap.set("global", "<leader>t", function(ctx)
             mcsrv.tab("settings")
             mcsrv.action("cursor.down", 2)
           end)
           mcsrv.keymap.set("global", "<leader>e", function() mcsrv.notify("boom", "error") end)"#,
    );
    let mut sh = loaded(d.path(), &p);
    sk(&mut sh, "7\\n");
    assert!(msg(&sh).contains("count=7 tab=overview"), "{}", msg(&sh));
    sk(&mut sh, "\\n");
    assert!(msg(&sh).contains("count=nil"), "{}", msg(&sh));
    sk(&mut sh, "\\t");
    assert_eq!(sh.active_tab(), TabId::Settings);
    sk(&mut sh, "\\e");
    assert!(msg(&sh).contains("boom"));
    assert!(sh.messages.iter().any(|(t, e)| t == "boom" && *e));
}

#[test]
fn send_reports_false_without_a_sender_and_sends_through_rcon_with_one() {
    // no sender
    let d = fake_server();
    let c = tempfile::tempdir().unwrap();
    let p = cfg(
        c.path(),
        r#"mcsrv.keymap.set("global", "<leader>s", function()
             local ok, why = mcsrv.send("say hi")
             mcsrv.notify(tostring(ok) .. ":" .. tostring(why ~= nil))
           end)"#,
    );
    let mut sh = loaded(d.path(), &p);
    sk(&mut sh, "\\s");
    assert!(msg(&sh).contains("false:true"), "{}", msg(&sh));
    // with RCON
    let m = mock("pw-secret-123", echo());
    let (d, _l) = external(Some(m.port));
    let mut sh = loaded(d.path(), &p);
    sk(&mut sh, "\\s");
    assert!(
        pump(&mut sh, 5000, |_| m
            .cmds
            .lock()
            .unwrap()
            .iter()
            .any(|c| c == "say hi")),
        "{:?}",
        m.cmds.lock().unwrap()
    );
    assert!(msg(&sh).contains("true:false"), "{}", msg(&sh));
}

#[test]
fn errors_carry_file_and_line_and_loading_keeps_going() {
    let d = fake_server();
    let c = tempfile::tempdir().unwrap();
    let p = cfg(
        c.path(),
        "mcsrv.keymap.set(\"nope\", \"x\", \"quit\")\n\
         mcsrv.keymap.set(\"normal\", \"x\", \"no.such.action\")\n\
         mcsrv.keymap.set(\"normal\", \"<Bogus>\", \"quit\")\n\
         mcsrv.keymap.set(\"normal\", \"Q\", \"cursor.down\")\n\
         error(\"kaboom\")\n\
         mcsrv.keymap.set(\"normal\", \"W\", \"cursor.down\")\n",
    );
    let mut sh = loaded(d.path(), &p);
    let all = all_messages(&sh);
    assert!(
        all.contains("init.lua:1:") && all.contains("不明なコンテキスト"),
        "{all}"
    );
    assert!(
        all.contains("init.lua:2:") && all.contains("不明なアクション"),
        "{all}"
    );
    assert!(
        all.contains("init.lua:3:") && all.contains("Bogus"),
        "{all}"
    );
    assert!(
        all.contains("init.lua:5:") && all.contains("kaboom"),
        "{all}"
    );
    // what was applied before the runtime error stays; what comes after does not
    let l = sh.km.list("normal");
    let has = |k: &str| {
        l.iter()
            .any(|(s, _)| mcsrv_tui::keymap::notation_seq(s) == k)
    };
    assert!(has("Q"));
    assert!(!has("W"));
    // the message line shows the first error; :messages lists them all
    assert!(msg(&sh).contains("init.lua:1:"), "{}", msg(&sh));
    sk(&mut sh, ":messages<CR>");
    let s = render(&mut sh, 120, 30);
    assert!(s.contains("init.lua:5"), "{s}");
}

#[test]
fn syntax_errors_are_reported_and_defaults_stay() {
    let d = fake_server();
    let c = tempfile::tempdir().unwrap();
    let p = cfg(c.path(), "mcsrv.lang(\n");
    let mut sh = loaded(d.path(), &p);
    assert!(
        all_messages(&sh).contains("init.lua:"),
        "{}",
        all_messages(&sh)
    );
    sk(&mut sh, "gt");
    assert_eq!(sh.active_tab(), TabId::Mods, "default keys still work");
}

#[test]
fn an_infinite_loop_is_cut_off_by_the_time_budget() {
    let d = fake_server();
    let c = tempfile::tempdir().unwrap();
    let p = cfg(
        c.path(),
        r#"mcsrv.keymap.set("global", "<leader>l", function() while true do end end)
           while true do end"#,
    );
    let t = std::time::Instant::now();
    let mut sh = loaded(d.path(), &p);
    assert!(t.elapsed() < std::time::Duration::from_secs(3));
    assert!(
        all_messages(&sh).contains("時間制限"),
        "{}",
        all_messages(&sh)
    );
    // handlers are cut off too; the shell keeps working
    sk(&mut sh, ":source<CR>");
    let t = std::time::Instant::now();
    sh.km.set("global", "<leader>l", Target::Lua(0)).ok();
    assert!(t.elapsed() < std::time::Duration::from_secs(3));
    sk(&mut sh, "gt");
    assert_eq!(sh.active_tab(), TabId::Mods);
}

#[test]
fn handler_infinite_loop_is_cut_off() {
    let d = fake_server();
    let c = tempfile::tempdir().unwrap();
    let p = cfg(
        c.path(),
        r#"mcsrv.keymap.set("global", "<leader>l", function() while true do end end)"#,
    );
    let mut sh = loaded(d.path(), &p);
    let t = std::time::Instant::now();
    sk(&mut sh, "\\l");
    assert!(t.elapsed() < std::time::Duration::from_secs(3));
    assert!(msg(&sh).contains("時間制限"), "{}", msg(&sh));
}

#[test]
fn source_resets_to_defaults_and_reapplies() {
    let d = fake_server();
    let c = tempfile::tempdir().unwrap();
    let p = cfg(
        c.path(),
        r#"mcsrv.lang("en")
           mcsrv.keymap.set("global", "X", "quit")"#,
    );
    let mut sh = loaded(d.path(), &p);
    assert!(render(&mut sh, 120, 12).contains("Overview"));
    // runtime change that :source must throw away
    sh.km
        .set("global", "Y", Target::Action("quit".into()))
        .unwrap();
    // edit the file: no more lang, a different key
    std::fs::write(&p, r#"mcsrv.keymap.set("global", "Z", "quit")"#).unwrap();
    sk(&mut sh, ":source<CR>");
    let s = render(&mut sh, 120, 12);
    assert!(s.contains("概要"), "back to ja\n{s}");
    let l = sh.km.list("global");
    let has = |k: &str| {
        l.iter()
            .any(|(s, _)| mcsrv_tui::keymap::notation_seq(s) == k)
    };
    assert!(has("Z") && !has("X") && !has("Y"));
    // dropping the file entirely gives plain defaults
    std::fs::remove_file(&p).unwrap();
    sh.lua_explicit = false;
    sk(&mut sh, ":source<CR>");
    let l = sh.km.list("global");
    assert!(
        !l.iter()
            .any(|(s, _)| mcsrv_tui::keymap::notation_seq(s) == "Z")
    );
}

#[test]
fn missing_default_config_means_defaults_and_explicit_missing_is_reported() {
    let d = fake_server();
    let mut sh = server_shell(d.path());
    sh.load_config(Some(d.path().join("nope.lua")), false);
    assert!(sh.messages.is_empty());
    sh.load_config(Some(d.path().join("nope.lua")), true);
    assert!(
        all_messages(&sh).contains("見つかりません"),
        "{}",
        all_messages(&sh)
    );
}

#[test]
fn an_init_lua_in_the_server_directory_is_never_loaded() {
    let d = fake_server();
    std::fs::write(d.path().join("init.lua"), "mcsrv.lang(\"en\")").unwrap();
    std::fs::create_dir_all(d.path().join(".config/mcsrv-tui")).unwrap();
    std::fs::write(
        d.path().join(".config/mcsrv-tui/init.lua"),
        "mcsrv.lang(\"en\")",
    )
    .unwrap();
    // path resolution only looks at the user's config dirs
    let env = |k: &str| match k {
        "XDG_CONFIG_HOME" => Some("/xdg".to_string()),
        "HOME" => Some("/home/u".to_string()),
        "APPDATA" => Some("C:\\Users\\u\\AppData\\Roaming".to_string()),
        _ => None,
    };
    use mcsrv_tui::lua::default_config_path as dp;
    assert_eq!(
        dp(&env, false).unwrap(),
        Path::new("/xdg/mcsrv-tui/init.lua")
    );
    let env2 = |k: &str| (k == "HOME").then(|| "/home/u".to_string());
    assert_eq!(
        dp(&env2, false).unwrap(),
        Path::new("/home/u/.config/mcsrv-tui/init.lua")
    );
    assert!(
        dp(&env, true).unwrap().ends_with("mcsrv-tui/init.lua")
            || dp(&env, true).unwrap().ends_with("mcsrv-tui\\init.lua")
    );
    assert!(dp(&|_| None, false).is_none());
    // and a shell for that directory stays in ja
    i18n::install(Lang::default());
    let mut sh = server_shell(d.path());
    sh.load_config(None, false);
    let s = render(&mut sh, 120, 12);
    assert!(s.contains("概要"), "{s}");
}

#[test]
fn leader_can_be_changed_and_keymap_list_works() {
    let d = fake_server();
    let c = tempfile::tempdir().unwrap();
    let p = cfg(
        c.path(),
        r#"mcsrv.leader("<Space>")
           mcsrv.keymap.set("global", "<leader>q", "quit")
           local n = 0
           for _, row in ipairs(mcsrv.keymap.list("global")) do
             if row.lhs == "<Space>q" and row.action == "quit" then n = n + 1 end
           end
           if n ~= 1 then error("list failed") end"#,
    );
    let mut sh = loaded(d.path(), &p);
    assert!(sh.messages.is_empty(), "{:?}", sh.messages);
    sk(&mut sh, "<Space>q");
    assert!(sh.should_quit);
}
