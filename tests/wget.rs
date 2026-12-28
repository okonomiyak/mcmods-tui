//! `:wget` against a local fake HTTP server.

mod shellkit;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::Duration;

use mcsrv_tui::app::Options;
use mcsrv_tui::server::DirMode;
use mcsrv_tui::shell::Shell;
use shellkit::*;

const JAR: &[u8] = b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";

/// 要求のパスごとの応答を返す。`/slow` は途中まで送って止まる。
fn serve() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            std::thread::spawn(move || {
                let mut buf = [0; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                assert!(!req.to_ascii_lowercase().contains("\r\nreferer:"));
                let path = req.split_whitespace().nth(1).unwrap_or("");
                let path = path.split('?').next().unwrap();
                let send = |s: &mut std::net::TcpStream, head: &str, len: usize, body: &[u8]| {
                    let _ = write!(
                        s,
                        "HTTP/1.1 {head}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
                    );
                    let _ = s.write_all(body);
                };
                match path {
                    "/mod.jar" => send(&mut s, "200 OK", JAR.len(), JAR),
                    "/go" => send(&mut s, "302 Found\r\nLocation: /mod.jar", 0, b""),
                    "/loop" => send(&mut s, "302 Found\r\nLocation: /loop", 0, b""),
                    "/page.jar" => {
                        let b = b"<!DOCTYPE html><html></html>";
                        send(&mut s, "200 OK\r\nContent-Type: text/html", b.len(), b)
                    }
                    "/short.txt" => send(&mut s, "200 OK", 100, b"abc"),
                    "/huge" => send(&mut s, "200 OK", 3 << 30, b""),
                    "/slow.bin" => {
                        send(&mut s, "200 OK", 1000, b"abc");
                        std::thread::sleep(Duration::from_secs(20));
                    }
                    "/named" => send(
                        &mut s,
                        "200 OK\r\nContent-Disposition: attachment; filename=cfg.txt",
                        2,
                        b"hi",
                    ),
                    _ => send(&mut s, "404 Not Found", 0, b""),
                }
            });
        }
    });
    base
}

struct Env {
    tmp: tempfile::TempDir,
    base: String,
}

impl Env {
    fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("s/mods")).unwrap();
        fs::write(tmp.path().join("s/server.properties"), "server-port=1\n").unwrap();
        Env { tmp, base: serve() }
    }
    fn dir(&self) -> PathBuf {
        self.tmp.path().join("s")
    }
    fn shell(&self, offline: bool) -> Shell {
        let mut sh = Shell::new(self.dir(), DirMode::Server, None, None, Options { offline });
        let fx = sh.start();
        run_effects(&mut sh, fx);
        sh
    }
    /// クエリ付きの URL で始める。
    fn wget(&self, sh: &mut Shell, path: &str, dest: &str) {
        sh.messages.clear();
        sk(
            sh,
            &format!(":wget {}{path}?token=s3cret {dest}<CR>", self.base),
        );
    }
}

fn msgs(sh: &Shell) -> String {
    sh.messages
        .iter()
        .map(|m| m.0.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

fn wait_msg(sh: &mut Shell, needle: &str) {
    assert!(
        pump(sh, 5000, |s| msgs(s).contains(needle)),
        "{needle}: {}",
        msgs(sh)
    );
    assert!(!msgs(sh).contains("s3cret"), "{}", msgs(sh));
}

fn wait_confirm(sh: &mut Shell) -> String {
    for _ in 0..100 {
        pump(sh, 50, |_| false);
        let screen = render(sh, 100, 30);
        if screen.contains("(y/N)") {
            assert!(!screen.contains("s3cret"), "{screen}");
            return screen;
        }
    }
    panic!("no confirm: {}", msgs(sh));
}

fn answer(sh: &mut Shell, key: &str) {
    std::thread::sleep(Duration::from_millis(550));
    sk(sh, key);
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    v.sort();
    v
}

#[test]
fn confirm_download_and_replace() {
    let e = Env::new();
    let mods = e.dir().join("mods");
    let mut sh = e.shell(false);

    e.wget(&mut sh, "/go", "");
    let screen = wait_confirm(&mut sh);
    assert!(
        screen.contains("mod.jar") && screen.contains("注意: http"),
        "{screen}"
    );
    // 出た直後のキーは効かない。No は何も書かない
    sk(&mut sh, "y");
    assert!(names(&mods).is_empty());
    answer(&mut sh, "n");
    wait_msg(&mut sh, "取り消しました");
    assert!(names(&mods).is_empty());

    e.wget(&mut sh, "/go", "");
    wait_confirm(&mut sh);
    answer(&mut sh, "y");
    wait_msg(&mut sh, "保存しました: mod.jar");
    wait_msg(&mut sh, "SHA-256: ");
    assert_eq!(fs::read(mods.join("mod.jar")).unwrap(), JAR);
    assert_eq!(names(&mods), ["mod.jar"]);

    fs::write(mods.join("mod.jar"), "old").unwrap();
    e.wget(&mut sh, "/mod.jar", "mods/");
    assert!(wait_confirm(&mut sh).contains("置き換え"));
    answer(&mut sh, "y");
    wait_msg(&mut sh, "保存しました");
    let backup = e.dir().join("mods_backup");
    let stamp = &names(&backup)[0];
    assert_eq!(
        fs::read(backup.join(stamp).join("mod.jar")).unwrap(),
        b"old"
    );

    // jar でないファイルはサーバーの直下へ。古いものは .bak
    fs::write(e.dir().join("cfg.txt"), "old").unwrap();
    sk(&mut sh, "1gt");
    e.wget(&mut sh, "/named", "");
    wait_confirm(&mut sh);
    answer(&mut sh, "y");
    wait_msg(&mut sh, "保存しました: cfg.txt");
    assert_eq!(fs::read(e.dir().join("cfg.txt")).unwrap(), b"hi");
    assert!(
        names(&e.dir())
            .iter()
            .any(|n| n.starts_with("cfg.txt.bak-"))
    );
}

#[test]
fn failures_leave_nothing() {
    let e = Env::new();
    let mut sh = e.shell(false);
    let before = names(&e.dir());
    for (path, dest, want) in [
        ("/page.jar", "", "Web ページ"),
        ("/short.txt", "", "途中で切れました"),
    ] {
        e.wget(&mut sh, path, dest);
        wait_confirm(&mut sh);
        answer(&mut sh, "y");
        wait_msg(&mut sh, want);
        assert!(names(&e.dir().join("mods")).is_empty(), "{path}");
        assert_eq!(names(&e.dir()), before, "{path}");
    }
    for (path, dest, want) in [
        ("/loop", "", "転送が多すぎます"),
        ("/nothing", "", "HTTP 404"),
        ("/huge", "", "大きすぎます"),
        ("/mod.jar", "../x", "相対パス"),
    ] {
        e.wget(&mut sh, path, dest);
        wait_msg(&mut sh, want);
    }

    // 途中で中止すると .part が消える
    e.wget(&mut sh, "/slow.bin", "");
    wait_confirm(&mut sh);
    answer(&mut sh, "y");
    let part = e.dir().join("slow.bin.part");
    assert!(pump(&mut sh, 5000, |_| part.exists()));
    sk(&mut sh, ":wget http://example.invalid/x<CR>");
    wait_msg(&mut sh, "別のダウンロード中");
    sk(&mut sh, ":wget cancel<CR>");
    wait_msg(&mut sh, "取り消しました");
    assert_eq!(names(&e.dir()), before);

    // 終了しても消える
    e.wget(&mut sh, "/slow.bin", "");
    wait_confirm(&mut sh);
    answer(&mut sh, "y");
    assert!(pump(&mut sh, 5000, |_| part.exists()));
    drop(sh);
    assert_eq!(names(&e.dir()), before);

    let mut sh = e.shell(true);
    e.wget(&mut sh, "/mod.jar", "");
    wait_msg(&mut sh, "--offline");
}

#[test]
fn input_prompt_completion_and_running_server() {
    let e = Env::new();
    let mut sh = e.shell(false);
    fs::create_dir(e.dir().join("config")).unwrap();
    sk(&mut sh, ":wget http://h/x co<Tab>");
    assert_eq!(sh.input.as_ref().unwrap().text, "wget http://h/x config/");
    sk(&mut sh, "<Esc>");

    // 引数なしは入力欄。貼り付けはキー入力として届く
    sk(&mut sh, ":wget<CR>");
    assert!(render(&mut sh, 100, 30).contains("URL [保存先]"));
    let pasted = format!("{}/mod.jar mods/a.jar\n", e.base);
    for k in mcsrv_tui::event::paste_keys(&pasted) {
        let fx = sh.handle_key(k);
        run_effects(&mut sh, fx);
    }
    wait_confirm(&mut sh);
    answer(&mut sh, "y");
    wait_msg(&mut sh, "保存しました: a.jar");

    // 稼働中は mods の中のファイルを置き換えない
    fs::write(e.dir().join("eula.txt"), "eula=true\n").unwrap();
    fs::write(
        e.dir().join("mcsrv-tui.toml"),
        "start_command = \"sh go.sh\"\n",
    )
    .unwrap();
    fs::write(e.dir().join("go.sh"), "read x\n").unwrap();
    sk(&mut sh, "8gtS");
    assert!(
        pump(&mut sh, 5000, |s| msgs(s).contains("起動しました")),
        "{}",
        msgs(&sh)
    );
    e.wget(&mut sh, "/mod.jar", "mods/a.jar");
    wait_msg(&mut sh, "稼働中は置き換えません");
    e.wget(&mut sh, "/mod.jar", "mods/b.jar");
    wait_confirm(&mut sh);
    answer(&mut sh, "y");
    wait_msg(&mut sh, "再起動で反映");
    kill_child();
}
