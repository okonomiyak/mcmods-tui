//! `examples/addons/kubejs` against fake server folders.

mod shellkit;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use mcsrv_tui::app::Options;
use mcsrv_tui::server::DirMode;
use mcsrv_tui::shell::Shell;
use shellkit::*;

fn put(p: &Path, body: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, body).unwrap();
}

struct Env {
    tmp: tempfile::TempDir,
}

impl Env {
    fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        put(
            &tmp.path().join("server/server.properties"),
            "server-port=1\n",
        );
        let dst = tmp.path().join("addons/kubejs");
        fs::create_dir_all(&dst).unwrap();
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/addons/kubejs");
        for f in ["addon.toml", "init.lua"] {
            fs::copy(src.join(f), dst.join(f)).unwrap();
        }
        Env { tmp }
    }
    fn server(&self) -> PathBuf {
        self.tmp.path().join("server")
    }
    fn file(&self, rel: &str, body: &str) {
        put(&self.server().join(rel), body);
    }
    /// KubeJS の jar (中身は使わないので、ファイル名から版がわかる)。
    fn jar(&self, name: &str) {
        self.file(&format!("mods/{name}"), "");
    }
    fn shell(&self) -> Shell {
        let mut sh = Shell::new(
            self.server(),
            DirMode::Server,
            None,
            None,
            Options { offline: true },
        );
        sh.set_addons(
            Some(self.tmp.path().join("addons")),
            Some(self.tmp.path().join("state")),
        );
        sh.load_config(None, false);
        let fx = sh.start();
        run_effects(&mut sh, fx);
        sh
    }
}

fn command(sh: &mut Shell, cmd: &str) {
    sk(sh, &format!(":{cmd}<CR>"));
}

fn screen(sh: &mut Shell) -> String {
    render(sh, 140, 60)
}

fn msgs(sh: &Shell) -> String {
    sh.messages
        .iter()
        .map(|m| m.0.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

fn line_of(s: &str, needle: &str) -> usize {
    s.lines()
        .position(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("{needle} not on screen:\n{s}"))
}

/// 画面の `needle` の行へカーソルを移す (タブの 1 行目が画面の上から 2 行目)。
fn goto(sh: &mut Shell, needle: &str) {
    sk(sh, "gg");
    let s = screen(sh);
    let first = line_of(&s, "Minecraft");
    let row = line_of(&s, needle) - first + 1;
    sk(sh, &format!("{row}G"));
}

#[test]
fn list_order_states_and_1201_errors() {
    let e = Env::new();
    e.jar("kubejs-forge-2001.6.5-build.14.jar");
    let s = "kubejs/server_scripts";
    e.file(&format!("{s}/b_plain.js"), "console.log('b')\n");
    e.file(&format!("{s}/sub/high.js"), "// priority: 10\n");
    e.file(&format!("{s}/a_off.js.disabled"), "");
    e.file(&format!("{s}/c_skip.ts"), "// ignored: true\n");
    e.file(
        &format!("{s}/d_mode.js"),
        "// packmode: hard\n// requires: create\n",
    );
    e.file(&format!("{s}/types.d.ts"), "");
    e.file(&format!("{s}/notes.txt"), "");
    e.file(
        "logs/kubejs/server.log",
        "[10:00:00] [INFO] Loaded script server_scripts:b_plain.js in 0.001 s\n\
         [10:00:01] [ERROR] ! sub/high.js#12: Error in 'ServerEvents.recipes': boom\n\
         [10:00:01] [ERROR] ! java.lang.RuntimeException: boom\n\
         [10:00:01] [ERROR] !   at dev.latvian.mods.kubejs.Foo.bar(Foo.java:3)\n\
         [10:00:02] [ERROR] ! Error loading KubeJS script: server_scripts:b_plain.js: x (server_scripts:b_plain.js#3)\n\
         [10:00:03] [WARN] d_mode.js#4: careful\n",
    );
    let mut sh = e.shell();
    command(&mut sh, "kjs");
    let t = screen(&mut sh);
    assert!(t.contains("2001.6.5"), "{t}");
    assert!(t.contains("server エラー 2 / 警告 1"), "{t}");
    assert!(line_of(&t, "sub/high.js") < line_of(&t, "a_off.js"));
    assert!(line_of(&t, "a_off.js") < line_of(&t, "b_plain.js"));
    assert!(line_of(&t, "b_plain.js") < line_of(&t, "c_skip.ts"));
    assert!(t.contains("ignored") && t.contains("無効"), "{t}");
    assert!(
        t.contains("packmode:hard") && t.contains("requires:create"),
        "{t}"
    );
    assert!(!t.contains("types.d.ts") && !t.contains("notes.txt"), "{t}");
    assert!(t.contains("sub/high.js  エラー 1件"), "{t}");
    assert!(t.contains("server: sub/high.js:12  Error in"), "{t}");
    assert!(t.contains("server: b_plain.js:3  Error loading"), "{t}");

    // E で次のエラー行へ移り、Enter でその行をエディタで開く
    let log = e.tmp.path().join("edited.txt");
    let fake = e.tmp.path().join("vim");
    put(
        &fake,
        &format!("#!/bin/sh\necho \"$@\" > {}\n", log.display()),
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        EDITOR.with(|c| *c.borrow_mut() = fake.display().to_string());
        sk(&mut sh, "ggE<CR>");
        let got = fs::read_to_string(&log).unwrap();
        assert!(
            got.starts_with("+12 ") && got.trim().ends_with("sub/high.js"),
            "{got}"
        );
    }

    // 再読込のコマンド (停止中は送らない)
    sk(&mut sh, "r");
    assert!(msgs(&sh).contains("停止中"), "{}", msgs(&sh));

    // 切り替えと、衝突の拒否
    goto(&mut sh, "b_plain.js");
    sk(&mut sh, "x");
    let dir = e.server().join(s);
    assert!(dir.join("b_plain.js.disabled").exists() && !dir.join("b_plain.js").exists());
    put(&dir.join("b_plain.js"), "new");
    goto(&mut sh, "無効        b_plain.js");
    sk(&mut sh, "x");
    assert!(msgs(&sh).contains("同じ名前"), "{}", msgs(&sh));
    assert_eq!(fs::read_to_string(dir.join("b_plain.js")).unwrap(), "new");
}

#[test]
fn legacy_log_reload_names_and_new_script() {
    for (jar, suffix, log, line, template) in [
        (
            "kubejs-forge-1802.5.5-build.569.jar",
            "_scripts",
            "server.txt",
            "[10:00:00] [ERR  ] server_scripts:main.js:7: bad thing\n[10:00:00] [WARN ] meh\n",
            "onEvent('recipes'",
        ),
        (
            "kubejs-forge-2001.6.5-build.14.jar",
            "_scripts",
            "server.log",
            "[10:00:00] [ERROR] ! main.js#7: bad thing\n[10:00:00] [WARN] meh\n",
            "ServerEvents.recipes",
        ),
        (
            "kubejs-neoforge-2101.7.2-build.1.jar",
            "-scripts",
            "server.log",
            "[10:00:00] [ERROR] ! main.js#7: bad thing\n[10:00:00] [WARN] meh\n",
            "ServerEvents.recipes",
        ),
    ] {
        let e = Env::new();
        e.jar(jar);
        e.file("kubejs/server_scripts/main.js", "");
        e.file(&format!("logs/kubejs/{log}"), line);
        let mut sh = e.shell();
        command(&mut sh, "kjs");
        let t = screen(&mut sh);
        assert!(t.contains("server エラー 1 / 警告 1"), "{jar}: {t}");
        assert!(t.contains("server: main.js:7  bad thing"), "{jar}: {t}");

        // 偽のサーバーを起動して、送られた行を調べる
        e.file("eula.txt", "eula=true\n");
        e.file("mcsrv-tui.toml", "start_command = \"sh go.sh\"\n");
        e.file(
            "go.sh",
            "while read l; do echo \"$l\" >> got.txt; [ \"$l\" = stop ] && exit 0; done\n",
        );
        sk(&mut sh, "8gtS");
        assert!(
            pump(&mut sh, 5000, |s| msgs(s).contains("起動しました")),
            "{}",
            msgs(&sh)
        );
        for (cmd, line) in [
            ("kjs reload server", format!("kubejs reload server{suffix}")),
            (
                "kjs reload startup",
                format!("kubejs reload startup{suffix}"),
            ),
        ] {
            command(&mut sh, cmd);
            let got = e.server().join("got.txt");
            assert!(
                pump(&mut sh, 5000, |_| fs::read_to_string(&got)
                    .is_ok_and(|s| s.lines().any(|l| l == line))),
                "{jar}: {line}: {}",
                msgs(&sh)
            );
        }
        // 再読込のあとにログを読み直して知らせる
        e.file(&format!("logs/kubejs/{log}"), "[10:00:09] [INFO] ok\n");
        assert!(
            pump(&mut sh, 8000, |s| msgs(s).contains("KubeJS: OK")
                || msgs(s).contains("ログは更新されていません")),
            "{jar}: {}",
            msgs(&sh)
        );
        kill_child();

        command(&mut sh, "kjs new server sub/extra");
        let made = fs::read_to_string(e.server().join("kubejs/server_scripts/sub/extra.js"))
            .unwrap_or_else(|err| panic!("{err}: {}", msgs(&sh)));
        assert!(made.contains(template), "{jar}: {made}");
        for bad in ["../x", "/abs", "a/../../x", "a\\b", "c:x"] {
            command(&mut sh, &format!("kjs new server {bad}"));
            assert!(msgs(&sh).contains("使えない名前"), "{bad}");
            sh.messages.clear();
        }
        command(&mut sh, "kjs new server main");
        assert!(msgs(&sh).contains("同じ名前"), "{}", msgs(&sh));
        assert!(!e.server().join("kubejs/x.js").exists());
    }
}

#[test]
fn missing_folder_missing_mod_and_big_log() {
    let e = Env::new();
    let mut sh = e.shell();
    command(&mut sh, "kjs");
    let t = screen(&mut sh);
    assert!(t.contains("MOD が見つかりません"), "{t}");
    assert!(t.contains("kubejs/ フォルダがありません"), "{t}");

    // 大きいログと多いスクリプトでも時間内に描ける
    e.jar("kubejs-forge-2001.6.5-build.14.jar");
    for i in 0..600 {
        e.file(
            &format!("kubejs/server_scripts/s{i:03}.js"),
            "// priority: 1\n",
        );
    }
    let body =
        "[10:00:00] [ERROR] ! s000.js#1: repeated failure in a tick handler\n".repeat(60_000);
    e.file("logs/kubejs/server.log", &body);
    let mut sh = e.shell();
    let started = Instant::now();
    command(&mut sh, "kjs");
    let t = screen(&mut sh);
    eprintln!("big render: {:?}", started.elapsed());
    assert!(t.contains("末尾の 2 MiB"), "{t}\n{}", msgs(&sh));
}
