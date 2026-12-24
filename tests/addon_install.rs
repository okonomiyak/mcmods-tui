//! `--install-addon` / `--update-addons` and `:addon install`, with a local fake
//! server standing in for codeload.github.com.

mod shellkit;

use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mcsrv_tui::addon::install::{Installer, Outcome, cli, parse_source, read_record};
use mcsrv_tui::app::Options;
use mcsrv_tui::server::DirMode;
use mcsrv_tui::shell::Shell;
use shellkit::*;
use zip::write::SimpleFileOptions;

type Routes = Arc<Mutex<HashMap<String, Vec<u8>>>>;

fn serve() -> (String, Routes) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let routes: Routes = Default::default();
    let r = routes.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let mut buf = [0; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let path = req.split_whitespace().nth(1).unwrap_or("");
            let (status, body) = match r.lock().unwrap().get(path) {
                Some(b) => (200, b.clone()),
                None => (404, Vec::new()),
            };
            let _ = write!(
                s,
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(&body);
        }
    });
    (base, routes)
}

fn zip_of(commit: char, files: &[(&str, &str)]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in files {
        w.start_file(format!("repo-x/{name}"), SimpleFileOptions::default())
            .unwrap();
        w.write_all(body.as_bytes()).unwrap();
    }
    w.set_comment(commit.to_string().repeat(40)).unwrap();
    w.finish().unwrap().into_inner()
}

fn addon_zip(commit: char, name: &str, version: &str) -> Vec<u8> {
    let toml = format!("name = \"{name}\"\nversion = \"{version}\"\n");
    zip_of(
        commit,
        &[
            ("addon.toml", &toml),
            ("init.lua", &format!("-- {version}")),
        ],
    )
}

/// `cli` を動かして (成功したか, 出力, 確認した回数)。
fn run(
    i: &Installer,
    sources: &[&str],
    update: Option<Option<&str>>,
    yes: bool,
) -> (bool, String, usize) {
    let sources: Vec<String> = sources.iter().map(|s| s.to_string()).collect();
    let mut out = String::new();
    let mut asked = 0;
    let ok = cli(
        i,
        &sources,
        update,
        &mut || {
            asked += 1;
            yes
        },
        &mut |l| {
            out.push_str(l);
            out.push('\n');
        },
    );
    (ok, out, asked)
}

fn installer(root: &Path, base: &str) -> Installer {
    let mut i = Installer::new(root.join("addons"), false);
    i.base = base.into();
    i
}

fn backups(root: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(root.join("addons_backup"))
        .into_iter()
        .flatten()
        .map(|e| e.unwrap().path())
        .collect();
    v.sort();
    v
}

#[test]
fn install_update_refuse_and_backup() {
    let t = tempfile::tempdir().unwrap();
    let (base, routes) = serve();
    let i = installer(t.path(), &base);
    let put = |k: &str, v: Vec<u8>| routes.lock().unwrap().insert(k.to_string(), v);
    let dir = t.path().join("addons/demo");

    // 404 と No は何も書かない
    let (ok, out, asked) = run(&i, &["o/missing"], None, true);
    assert!(
        !ok && asked == 0 && out.contains("見つからないか、非公開"),
        "{out}"
    );
    put("/o/demo/zip/HEAD", addon_zip('a', "demo", "1.0"));
    let (ok, out, asked) = run(&i, &["o/demo"], None, false);
    assert!(ok && asked == 1, "{out}");
    assert!(
        out.contains(&"a".repeat(40)) && out.contains("注意"),
        "{out}"
    );
    assert!(!t.path().join("addons").exists());

    let (ok, out, _) = run(&i, &["o/demo"], None, true);
    assert!(ok, "{out}");
    let r = read_record(&dir).unwrap();
    assert_eq!((r.source.as_str(), r.version.as_str()), ("o/demo", "1.0"));
    assert_eq!(fs::read_dir(t.path().join("addons")).unwrap().count(), 1);
    let (_, out, asked) = run(&i, &[], Some(None), true);
    assert!(asked == 0 && out.contains("最新です"), "{out}");

    // 別の取得元と、手で作ったフォルダは上書きしない
    put("/p/demo/zip/HEAD", addon_zip('b', "demo", "6.6"));
    let (ok, out, asked) = run(&i, &["p/demo"], None, true);
    assert!(!ok && asked == 0 && out.contains("別の取得元"), "{out}");
    fs::create_dir(t.path().join("addons/mine")).unwrap();
    put("/o/mine/zip/HEAD", addon_zip('c', "mine", "1"));
    let (ok, out, _) = run(&i, &["o/mine"], None, true);
    assert!(!ok && out.contains("手で作られた"), "{out}");
    assert_eq!(
        fs::read_dir(t.path().join("addons/mine")).unwrap().count(),
        0
    );

    // 利用者の変更は知らせて、古いフォルダごと残す
    fs::write(dir.join("init.lua"), "-- my edit").unwrap();
    fs::write(dir.join("notes.txt"), "keep").unwrap();
    put("/o/demo/zip/HEAD", addon_zip('d', "demo", "2.0"));
    let (_, out, _) = run(&i, &[], Some(Some("demo")), false);
    assert!(
        out.contains("変更: init.lua") && out.contains("追加: notes.txt"),
        "{out}"
    );
    assert!(out.contains("1.0 → 2.0"), "{out}");
    assert!(backups(t.path()).is_empty());
    let (ok, out, _) = run(&i, &[], Some(Some("demo")), true);
    assert!(ok, "{out}");
    let b = backups(t.path());
    assert_eq!(b.len(), 1);
    assert_eq!(fs::read_to_string(b[0].join("notes.txt")).unwrap(), "keep");
    assert!(!dir.join("notes.txt").exists());

    // 残すのは自分の名前の形の 3 件だけ
    let other = t.path().join("addons_backup/demo-manual");
    fs::create_dir(&other).unwrap();
    for (n, c) in ['e', 'f', '1', '2'].into_iter().enumerate() {
        put("/o/demo/zip/HEAD", addon_zip(c, "demo", &format!("3.{n}")));
        assert!(run(&i, &[], Some(None), true).0);
    }
    assert_eq!(backups(t.path()).len(), 4);
    assert!(other.exists());
    let versions: Vec<String> = backups(t.path())
        .iter()
        .filter_map(|p| read_record(p))
        .map(|r| r.version)
        .collect();
    assert_eq!(versions, ["3.0", "3.1", "3.2"]);

    // 1 つの失敗で残りを止めない。コミット指定は固定
    put("/o/two/zip/HEAD", addon_zip('3', "two", "1"));
    assert!(run(&i, &["o/two"], None, true).0);
    put(
        &format!("/o/pin/zip/{}", "4".repeat(40)),
        addon_zip('4', "pin", "1"),
    );
    assert!(run(&i, &[&format!("o/pin@{}", "4".repeat(40))], None, true).0);
    routes.lock().unwrap().remove("/o/demo/zip/HEAD");
    put("/o/two/zip/HEAD", addon_zip('5', "two", "2"));
    let (ok, out, asked) = run(&i, &[], Some(None), true);
    assert!(!ok && asked == 1 && out.contains("固定"), "{out}");
    assert_eq!(
        read_record(&t.path().join("addons/two")).unwrap().version,
        "2"
    );

    // 確認の間に変わったら書かない
    put("/o/two/zip/HEAD", addon_zip('6', "two", "3"));
    let outcome = i.plan(parse_source("o/two", false).unwrap());
    let Outcome::Ready(plan) = outcome else {
        panic!("no plan: {outcome:?}");
    };
    fs::remove_file(t.path().join("addons/two/.mcsrv-install.toml")).unwrap();
    assert!(i.apply(&plan).is_err());
}

#[test]
fn offline_bundled_local_and_cli_without_a_terminal() {
    let t = tempfile::tempdir().unwrap();
    let mut i = installer(t.path(), "http://127.0.0.1:1");
    i.offline = true;
    let (ok, out, _) = run(&i, &["o/r"], None, true);
    assert!(!ok && out.contains("--offline"), "{out}");
    let src = t.path().join("work");
    fs::create_dir_all(src.join(".git")).unwrap();
    fs::write(src.join("addon.toml"), "name = \"loc\"\nversion = \"1\"\n").unwrap();
    fs::write(src.join("init.lua"), "error('must not run')").unwrap();
    let (ok, out, _) = run(&i, &["kubejs", src.to_str().unwrap()], None, true);
    assert!(ok, "{out}");
    assert!(t.path().join("addons/kubejs/init.lua").is_file());
    assert!(t.path().join("addons/loc/init.lua").is_file());
    assert!(!t.path().join("addons/loc/.git").exists());
    let (ok, out, asked) = run(&i, &[], Some(None), true);
    assert!(ok && asked == 0, "{out}");

    let dir = t.path().join("other");
    let bin = env!("CARGO_BIN_EXE_mcsrv-tui");
    let mc = |args: &[&str]| {
        Command::new(bin)
            .args(["--addons-dir"])
            .arg(&dir)
            .args(args)
            .stdin(std::process::Stdio::null())
            .env("XDG_CONFIG_HOME", t.path())
            .env("XDG_STATE_HOME", t.path())
            .output()
            .unwrap()
    };
    let o = mc(&["--install-addon", "kubejs"]);
    assert!(!o.status.success() && !dir.exists(), "{o:?}");
    let o = mc(&["--install-addon", "kubejs", "--yes", "--offline"]);
    assert!(o.status.success(), "{o:?}");
    let o = mc(&["--list-addons"]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("bundled:kubejs"));
}

#[test]
fn tui_installs_and_loads() {
    let t = tempfile::tempdir().unwrap();
    let server = t.path().join("server");
    fs::create_dir_all(server.join("logs")).unwrap();
    fs::write(server.join("server.properties"), "server-port=1\n").unwrap();
    let mut sh = Shell::new(
        server,
        DirMode::Server,
        None,
        None,
        Options { offline: true },
    );
    sh.set_addons(Some(t.path().join("addons")), Some(t.path().join("state")));
    sh.load_config(None, false);
    let eff = sh.start();
    run_effects(&mut sh, eff);

    // 補完
    sk(&mut sh, ":addon ins<Tab>kube<Tab>");
    assert_eq!(sh.input.as_ref().unwrap().text, "addon install kubejs");
    sk(&mut sh, "<CR>");
    let mut screen = String::new();
    for _ in 0..50 {
        pump(&mut sh, 50, |_| false);
        screen = render(&mut sh, 80, 24);
        if screen.contains("(y/N)") {
            break;
        }
    }
    assert!(
        screen.contains("注意") && screen.contains("bundled:kubejs") && screen.contains("(y/N)"),
        "{screen}"
    );
    // 出た直後のキーは無視する
    sk(&mut sh, "y");
    assert!(!t.path().join("addons/kubejs").exists());
    std::thread::sleep(Duration::from_millis(600));
    sk(&mut sh, "y");
    assert!(pump(&mut sh, 5000, |s| {
        s.tabs.iter().any(|x| s.tab_label(*x) == "KubeJS")
    }));

    sk(&mut sh, ":addon update<CR>");
    assert!(pump(&mut sh, 5000, |s| {
        s.messages.iter().any(|m| m.0.contains("最新です"))
    }));
}
