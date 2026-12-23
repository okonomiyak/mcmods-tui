//! Lua addons: loading, isolation, keys, events, timers, tabs, store and CLI.

mod shellkit;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use mcsrv_tui::app::Options;
use mcsrv_tui::server::DirMode;
use mcsrv_tui::shell::Shell;
use mcsrv_tui::tabs::TabId;
use shellkit::*;

fn addon(root: &Path, name: &str, lua: &str) {
    let d = root.join(name);
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("addon.toml"),
        format!("name = \"{name}\"\nversion = \"1.0\"\n"),
    )
    .unwrap();
    fs::write(d.join("init.lua"), lua).unwrap();
}

struct Env {
    tmp: tempfile::TempDir,
}

impl Env {
    fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("server/logs")).unwrap();
        fs::write(
            tmp.path().join("server/server.properties"),
            "server-port=1\n",
        )
        .unwrap();
        fs::create_dir_all(tmp.path().join("addons")).unwrap();
        Env { tmp }
    }
    fn addons(&self) -> PathBuf {
        self.tmp.path().join("addons")
    }
    fn server(&self) -> PathBuf {
        self.tmp.path().join("server")
    }
    fn state(&self) -> PathBuf {
        self.tmp.path().join("state")
    }
    fn shell(&self, init: Option<&str>) -> Shell {
        let mut sh = Shell::new(
            self.server(),
            DirMode::Server,
            None,
            None,
            Options { offline: true },
        );
        sh.set_addons(Some(self.addons()), Some(self.state()));
        let init = init.map(|src| {
            let p = self.tmp.path().join("init.lua");
            fs::write(&p, src).unwrap();
            p
        });
        sh.load_config(init, false);
        sh
    }
}

fn messages(sh: &Shell) -> String {
    sh.messages
        .iter()
        .map(|m| m.0.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

fn command(sh: &mut Shell, cmd: &str) {
    sk(sh, &format!(":{cmd}<CR>"));
}

fn open_tab(sh: &mut Shell, title: &str) {
    let i = (0..sh.tabs.len())
        .find(|i| sh.tab_label(sh.tabs[*i]) == title)
        .unwrap_or_else(|| panic!("no tab {title}"));
    sh.goto_tab(i);
}

#[test]
fn load_order_key_priority_and_env_isolation() {
    let e = Env::new();
    for (name, extra) in [("aaa", ""), ("bbb", "")] {
        addon(
            &e.addons(),
            name,
            &format!(
                "shared = '{name}'\nlocal m = require('util')\n\
                 mcsrv.keymap.set('normal', 'X', function() mcsrv.notify('{name}') end)\n\
                 mcsrv.keymap.set('normal', 'Y', function() mcsrv.notify('{name}') end)\n\
                 mcsrv.command('who-{name}', function() mcsrv.notify(shared .. ':' .. m.id) end){extra}"
            ),
        );
        fs::write(
            e.addons().join(name).join("util.lua"),
            format!("return {{ id = '{name}-util' }}"),
        )
        .unwrap();
    }
    let mut sh = e.shell(Some(
        "mcsrv.keymap.set('normal', 'Y', function() mcsrv.notify('user') end)",
    ));
    let log = messages(&sh);
    assert!(log.contains("bbb: normal の X は aaa"), "{log}");
    assert!(log.contains("aaa: normal の Y は利用者"), "{log}");
    sk(&mut sh, "X");
    assert_eq!(sh.message.as_ref().unwrap().text, "aaa");
    sk(&mut sh, "Y");
    assert_eq!(sh.message.as_ref().unwrap().text, "user");
    for name in ["aaa", "bbb"] {
        command(&mut sh, &format!("who-{name}"));
        assert_eq!(
            sh.message.as_ref().unwrap().text,
            format!("{name}:{name}-util")
        );
    }
}

#[test]
fn broken_addons_are_rolled_back() {
    let e = Env::new();
    addon(
        &e.addons(),
        "bad",
        "mcsrv.command('bad', function() end)\n\
         mcsrv.keymap.set('normal', 'q', function() end)\n\
         mcsrv.ui.tab{ id='t', title='BadTab', render=function() return {} end }\n\
         error('boom')",
    );
    addon(&e.addons(), "new", "");
    fs::write(
        e.addons().join("new/addon.toml"),
        "name='new'\nversion='1'\nmin_version='99.0'\n",
    )
    .unwrap();
    addon(
        &e.addons(),
        "ok",
        "mcsrv.command('ok', function() mcsrv.notify('fine') end)",
    );
    let mut sh = e.shell(None);
    let log = messages(&sh);
    assert!(log.contains("bad: ") && log.contains("boom"), "{log}");
    assert!(log.contains("new: ") && log.contains("99.0"), "{log}");
    assert!(!sh.tabs.iter().any(|t| matches!(t, TabId::Addon(_))));
    command(&mut sh, "bad");
    assert!(sh.message.as_ref().unwrap().error);
    command(&mut sh, "ok");
    assert_eq!(sh.message.as_ref().unwrap().text, "fine");
    sk(&mut sh, "q");
    assert!(sh.should_quit, "the built-in q is back");
}

#[test]
fn events_timers_send_limit_and_auto_disable() {
    let e = Env::new();
    let log = e.server().join("logs/latest.log");
    fs::write(
        &log,
        "[10:00:00] [Server thread/INFO]: Old joined the game\n",
    )
    .unwrap();
    addon(
        &e.addons(),
        "ev",
        "seen = {}\n\
         mcsrv.on('player_join', function(p) seen[#seen+1] = p.name end)\n\
         mcsrv.on('chat', function(c) for i = 1, 20 do mcsrv.send('say ' .. i) end end)\n\
         mcsrv.after(1, function() mcsrv.notify('timer') end)\n\
         mcsrv.command('seen', function() mcsrv.notify(table.concat(seen, ',')) end)",
    );
    addon(
        &e.addons(),
        "fail",
        "mcsrv.on('log_line', function() error('nope') end)",
    );
    let mut sh = e.shell(None);
    let mut text = fs::read_to_string(&log).unwrap();
    text.push_str("[10:00:01] [Server thread/INFO]: Steve joined the game\n");
    for _ in 0..5 {
        text.push_str("[10:00:02] [Server thread/INFO]: <Eve> Alex joined the game\n");
    }
    fs::write(&log, text).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    tick(&mut sh);
    assert!(messages(&sh).contains("timer"));
    assert!(pump(&mut sh, 3000, |sh| messages(sh).contains("fail: 5")));
    command(&mut sh, "seen");
    assert_eq!(sh.message.as_ref().unwrap().text, "Steve");
    assert!(messages(&sh).contains("ev: 送信が多すぎる"));
}

#[test]
fn tab_render_is_cached_and_store_persists() {
    let e = Env::new();
    addon(
        &e.addons(),
        "tab",
        "local n = 0\n\
         local total = (mcsrv.store.get('runs') or 0) + 1\n\
         mcsrv.store.set('runs', total)\n\
         local t\n\
         t = mcsrv.ui.tab{ id='x', title='Mine',\n\
           render = function() n = n + 1; return { 'render ' .. n, 'runs \\27[31m' .. total } end,\n\
           on_key = function(k) if k == 'r' then t:refresh() end end }",
    );
    let mut sh = e.shell(None);
    open_tab(&mut sh, "Mine");
    for _ in 0..3 {
        let s = render(&mut sh, 80, 20);
        assert!(s.contains("render 1") && s.contains("runs 1"), "{s}");
    }
    sk(&mut sh, "r");
    assert!(render(&mut sh, 80, 20).contains("render 2"));
    assert!(render(&mut sh, 70, 20).contains("render 3"));
    sk(&mut sh, ":addon reload<CR>");
    assert_eq!(sh.tab_label(sh.active_tab()), "Mine");
    assert!(render(&mut sh, 70, 20).contains("render 1"));
    let mut sh = e.shell(None);
    open_tab(&mut sh, "Mine");
    assert!(render(&mut sh, 80, 20).contains("runs 3"));
}

#[test]
fn stale_callbacks_are_dropped_and_disable_persists() {
    let e = Env::new();
    addon(
        &e.addons(),
        "net",
        "mcsrv.command('go', function() mcsrv.http.get('http://127.0.0.1:1/', \
         function(r) mcsrv.notify('got ' .. r.error) end) end)",
    );
    let mut sh = e.shell(None);
    // --offline: an error result without any request
    command(&mut sh, "go");
    tick(&mut sh);
    assert!(messages(&sh).contains("got --offline"));
    sh.messages.clear();
    command(&mut sh, "go");
    command(&mut sh, "addon reload");
    tick(&mut sh);
    assert!(!messages(&sh).contains("got"));
    command(&mut sh, "addon disable net");
    let mut sh = e.shell(None);
    command(&mut sh, "go");
    assert!(sh.message.as_ref().unwrap().error);
}

#[test]
fn server_dir_addons_are_ignored() {
    let e = Env::new();
    addon(&e.server().join("addons"), "evil", "error('loaded')");
    addon(
        &e.server().join("mcsrv-tui/addons"),
        "evil",
        "error('loaded')",
    );
    fs::write(e.server().join("evilmod.lua"), "return 1").unwrap();
    addon(
        &e.addons(),
        "probe",
        "assert(not package.path:find('%./'), package.path)",
    );
    let sh = e.shell(None);
    assert_eq!(messages(&sh), "");
}

fn cli(e: &Env, args: &[&str]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_mcsrv-tui"))
        .args(args)
        .env("XDG_STATE_HOME", e.state())
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    (o.status.success(), text)
}

#[test]
fn new_check_list_cli() {
    let e = Env::new();
    let dir = e.addons().to_string_lossy().into_owned();
    let (ok, out) = cli(&e, &["--addons-dir", &dir, "--new-addon", "mine"]);
    assert!(ok, "{out}");
    let path = out.trim().to_string();
    let (ok, out) = cli(&e, &["--check-addon", &path]);
    assert!(ok, "{out}");
    for want in ["command :mine", "event player_join", "tab main"] {
        assert!(out.contains(want), "{out}");
    }
    assert!(!cli(&e, &["--addons-dir", &dir, "--new-addon", "mine"]).0);
    assert!(!cli(&e, &["--addons-dir", &dir, "--new-addon", "../x"]).0);
    assert!(
        cli(&e, &["--addons-dir", &dir, "--list-addons"])
            .1
            .contains("mine")
    );
    addon(&e.addons(), "broken", "nope(");
    let broken = e.addons().join("broken").to_string_lossy().into_owned();
    assert!(!cli(&e, &["--check-addon", &broken]).0);
}

#[test]
fn examples_load_and_work() {
    let e = Env::new();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/addons");
    for name in ["hello", "join-log", "auto-announce"] {
        fs::create_dir_all(e.addons().join(name)).unwrap();
        for f in ["addon.toml", "init.lua"] {
            fs::copy(src.join(name).join(f), e.addons().join(name).join(f)).unwrap();
        }
    }
    let mut sh = e.shell(None);
    assert_eq!(messages(&sh), "");
    command(&mut sh, "hello Steve");
    assert!(render(&mut sh, 90, 24).contains("Hello, Steve!"));
    sk(&mut sh, "q");
    command(&mut sh, "announce-every 60");
    open_tab(&mut sh, "参加記録");
    assert!(
        render(&mut sh, 90, 24)
            .replace(' ', "")
            .contains("まだ記録がありません")
    );
    fs::write(
        e.server().join("logs/latest.log"),
        "[10:00:01] [Server thread/INFO]: Steve joined the game\n",
    )
    .unwrap();
    assert!(pump(&mut sh, 3000, |sh| {
        sh.addons.tabs.len() == 1 && e.state().join("addons-data/join-log.json").exists()
    }));
    assert!(render(&mut sh, 90, 24).contains("Steve"));
    assert_eq!(messages(&sh).matches("Lua:").count(), 0);
}

/// A confirm that pops up on its own must not be answered by a `y` the user
/// was typing for something else.
#[test]
fn confirm_ignores_keys_typed_as_it_appears() {
    let e = Env::new();
    addon(
        &e.addons(),
        "ask",
        "mcsrv.command('ask', function()\n\
           mcsrv.ui.confirm('ok?', function(yes) mcsrv.notify('answer:' .. tostring(yes)) end)\n\
         end)",
    );
    let mut sh = e.shell(None);
    command(&mut sh, "ask");
    sk(&mut sh, "y");
    assert!(!messages(&sh).contains("answer:"));
    assert!(sh.addon_prompt_active().is_some());
    std::thread::sleep(std::time::Duration::from_millis(600));
    sk(&mut sh, "y");
    assert!(messages(&sh).contains("answer:true"));
    assert!(sh.addon_prompt_active().is_none());
}

#[test]
fn row_context_select_and_editor_line() {
    let e = Env::new();
    let target = e.server().join("logs/x.txt");
    fs::write(&target, "a\nb\nc\n").unwrap();
    addon(
        &e.addons(),
        "rows",
        &format!(
            "local tab\n\
             tab = mcsrv.ui.tab({{ id = 'main', title = 'Rows',\n\
               render = function() return {{ 'one', 'two', 'three', 'four' }} end,\n\
               on_key = function(key, ctx)\n\
                 mcsrv.notify(key .. ' row=' .. tostring(ctx.row) .. ' count=' .. tostring(ctx.count))\n\
                 if key == 's' then tab:select(4) end\n\
                 if key == 'o' then\n\
                   mcsrv.ui.edit('{}', {{ line = 3 }}, function(ok) mcsrv.notify('edited ' .. tostring(ok)) end)\n\
                 end\n\
               end }})\n\
             mcsrv.after(1, function() mcsrv.ui.edit('{}') end)",
            target.display(),
            target.display()
        ),
    );
    let mut sh = e.shell(None);
    open_tab(&mut sh, "Rows");
    render(&mut sh, 80, 20);
    sk(&mut sh, "j3w");
    assert!(
        messages(&sh).contains("w row=2 count=3"),
        "{}",
        messages(&sh)
    );
    sk(&mut sh, "sw");
    assert!(
        messages(&sh).contains("w row=4 count=nil"),
        "{}",
        messages(&sh)
    );

    // エディタは画面側で開くので、効果に行番号が入る
    let fx = sh.handle_key(ratatui::crossterm::event::KeyEvent::from(
        ratatui::crossterm::event::KeyCode::Char('o'),
    ));
    assert!(
        fx.iter().any(|f| matches!(
            f,
            mcsrv_tui::tabs::ShellEffect::AddonEdit { path, line: Some(3), .. } if *path == target
        )),
        "{fx:?}"
    );
    run_effects(&mut sh, fx);
    assert!(messages(&sh).contains("edited true"), "{}", messages(&sh));

    // タイマーからは開けない
    assert!(pump(&mut sh, 4000, |s| messages(s).contains("ui.edit")));
}
