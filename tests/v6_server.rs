mod shellkit;

use std::path::Path;

use mcsrv_tui::server::launch::{self, resolve};
use mcsrv_tui::server::{ServerInfo, detect};
use mcsrv_tui::shell::Shell;
use mcsrv_tui::tabs::server::{EULA_PROMPT, KILL_PROMPT, QUIT_PROMPT, ServerMsg};
use mcsrv_tui::tabs::{Pane, TabId};
use shellkit::*;

fn no_env(_: &str) -> Option<String> {
    None
}

fn info_of(dir: &Path) -> ServerInfo {
    detect(dir)
}

fn display(dir: &Path) -> String {
    resolve(dir, &info_of(dir), &no_env).unwrap().display
}

// ---------- launch command resolution ----------

#[test]
fn auto_detected_commands_per_server_type() {
    let t = |files: &[&str]| {
        let d = tempfile::tempdir().unwrap();
        for f in files {
            write(d.path(), f, "x");
        }
        d
    };
    assert_eq!(
        display(t(&["paper-1.21.4-100.jar"]).path()),
        "java -jar paper-1.21.4-100.jar nogui"
    );
    assert_eq!(
        display(t(&["purpur-1.21.4-2300.jar"]).path()),
        "java -jar purpur-1.21.4-2300.jar nogui"
    );
    assert_eq!(
        display(t(&["folia-1.21.4-10.jar"]).path()),
        "java -jar folia-1.21.4-10.jar nogui"
    );
    assert_eq!(
        display(t(&["fabric-server-launch.jar", "server.jar"]).path()),
        "java -jar fabric-server-launch.jar nogui"
    );
    assert_eq!(
        display(t(&["quilt-server-launch.jar"]).path()),
        "java -jar quilt-server-launch.jar nogui"
    );
    assert_eq!(
        display(t(&["server.jar"]).path()),
        "java -jar server.jar nogui"
    );
    // two Paper builds: the newest wins
    assert_eq!(
        display(t(&["paper-1.21.4-9.jar", "paper-1.21.4-100.jar"]).path()),
        "java -jar paper-1.21.4-100.jar nogui"
    );
}

#[cfg(unix)]
#[test]
fn forge_run_script_is_used_with_nogui() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    mkdir(d.path(), "libraries/net/minecraftforge/forge/1.20.1-47.2.0");
    write(d.path(), "run.sh", "#!/bin/sh\n");
    // not executable: run through sh
    let l = resolve(d.path(), &info_of(d.path()), &no_env).unwrap();
    assert_eq!(l.display, "sh run.sh nogui");
    assert!(l.source.contains("run.sh"));
    // executable: run directly (absolute path, honours the shebang)
    std::fs::set_permissions(
        d.path().join("run.sh"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let l = resolve(d.path(), &info_of(d.path()), &no_env).unwrap();
    assert!(
        l.program.ends_with("run.sh") && l.args == ["nogui"],
        "{l:?}"
    );
}

#[test]
fn config_overrides_and_java_resolution() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "paper-1.21.4-100.jar", "x");
    // JAVA_HOME is used only when the binary exists
    let jh = tempfile::tempdir().unwrap();
    let env = |k: &str| (k == "JAVA_HOME").then(|| jh.path().to_string_lossy().into_owned());
    assert!(
        resolve(d.path(), &info_of(d.path()), &env)
            .unwrap()
            .display
            .starts_with("java ")
    );
    write(jh.path(), "bin/java", "x");
    let l = resolve(d.path(), &info_of(d.path()), &env).unwrap();
    assert!(l.program.starts_with(jh.path().to_str().unwrap()), "{l:?}");
    // java setting beats JAVA_HOME; jvm_args go before -jar
    write(
        d.path(),
        "mcsrv-tui.toml",
        "java = \"/opt/j 21/bin/java\"\njvm_args = [\"-Xmx2G\", \"-Dfoo=bar\"]\nstop_timeout_secs = 5\nstop_command = \"end\"\n",
    );
    let l = resolve(d.path(), &info_of(d.path()), &env).unwrap();
    assert_eq!(l.program, "/opt/j 21/bin/java");
    assert_eq!(
        l.args,
        [
            "-Xmx2G",
            "-Dfoo=bar",
            "-jar",
            "paper-1.21.4-100.jar",
            "nogui"
        ]
    );
    assert_eq!((l.stop_timeout_secs, l.stop_command.as_str()), (5, "end"));
    // start_command as a string (with quotes) and as an array
    write(
        d.path(),
        "mcsrv-tui.toml",
        "start_command = \"./go.sh --flag \\\"a b\\\"\"\n",
    );
    let l = resolve(d.path(), &info_of(d.path()), &env).unwrap();
    assert_eq!(
        (l.program.as_str(), l.args.as_slice()),
        (
            "./go.sh",
            ["--flag".to_string(), "a b".to_string()].as_slice()
        )
    );
    assert!(l.source.contains("start_command"));
    assert_eq!((l.stop_timeout_secs, l.stop_command.as_str()), (60, "stop"));
    write(
        d.path(),
        "mcsrv-tui.toml",
        "start_command = [\"java\", \"-jar\", \"x.jar\"]\n",
    );
    let l = resolve(d.path(), &info_of(d.path()), &env).unwrap();
    assert_eq!(l.display, "java -jar x.jar");
    assert_eq!(l.java.as_deref(), Some("java"));
}

#[test]
fn unknown_server_and_broken_config_give_helpful_errors() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "server.properties", "");
    let e = resolve(d.path(), &info_of(d.path()), &no_env).unwrap_err();
    assert!(
        e.contains("start_command") && e.contains("mcsrv-tui.toml"),
        "{e}"
    );
    write(d.path(), "mcsrv-tui.toml", "start_command = [\n");
    let e = resolve(d.path(), &info_of(d.path()), &no_env).unwrap_err();
    assert!(e.contains("形式が不正"), "{e}");
    write(d.path(), "mcsrv-tui.toml", "start_command = []\n");
    assert!(resolve(d.path(), &info_of(d.path()), &no_env).is_err());
    assert!(launch::load_config(Path::new("/nonexistent-dir-xyz")).is_ok());
}

// ---------- fake server lifecycle ----------

const OK: &str = r#"#!/bin/sh
echo "[12:00:00] [Server thread/INFO]: Starting fake server"
printf '\033[32mgreen text\033[0m\n'
while IFS= read -r line; do
  echo "[12:00:02] [Server thread/INFO]: got: $line"
  if [ "$line" = "stop" ]; then echo "Stopping"; exit 0; fi
done
exit 0
"#;

/// Ignores `stop`; leaves a grandchild `sleep` in the same process group.
const STUBBORN: &str = r#"#!/bin/sh
sleep 300 &
echo "SLEEP_PID=$!"
echo "[12:00:00] [Server thread/INFO]: Starting stubborn server"
while IFS= read -r line; do echo "got: $line"; done
"#;

const CRASH: &str = r#"#!/bin/sh
echo "[12:00:00] [Server thread/ERROR]: boom"
mkdir -p crash-reports
echo x > crash-reports/crash-2099-01-01_00.00.00-server.txt
exit 1
"#;

#[cfg(unix)]
fn script(dir: &Path, name: &str, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p.to_string_lossy().into_owned()
}

/// A server dir whose start_command is the fake script. Returns (server dir, scripts dir).
#[cfg(unix)]
fn fake(body: &str, extra: &str) -> (tempfile::TempDir, tempfile::TempDir) {
    let tools = tempfile::tempdir().unwrap();
    let s = script(tools.path(), "fake.sh", body);
    let d = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    write(
        d.path(),
        "server.properties",
        &format!("server-port={port}\n"),
    );
    write(d.path(), "eula.txt", "eula=true\n");
    mkdir(d.path(), "mods");
    write(
        d.path(),
        "mcsrv-tui.toml",
        &format!("start_command = [\"{s}\"]\n{extra}"),
    );
    (d, tools)
}

fn server_tab(d: &Path) -> Shell {
    let mut sh = server_shell(d);
    sk(&mut sh, "8gt");
    assert_eq!(sh.active_tab(), TabId::Server);
    sh
}

fn console_has(sh: &Shell, s: &str) -> bool {
    sh.srv.console_texts().iter().any(|l| l.contains(s))
}

fn alive(sh: &Shell) -> bool {
    sh.srv.ours().is_some()
}

#[cfg(target_os = "linux")]
fn gone(pid: u32) -> bool {
    // a zombie that nobody reaped counts as gone
    for _ in 0..100 {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Err(_) => return true,
            Ok(s) if s.rsplit(") ").next().is_some_and(|r| r.starts_with('Z')) => return true,
            _ => std::thread::sleep(std::time::Duration::from_millis(20)),
        }
    }
    false
}

#[cfg(all(unix, not(target_os = "linux")))]
fn gone(pid: u32) -> bool {
    for _ in 0..100 {
        if !mcsrv_tui::server::proc::pid_exists(pid) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    false
}

#[cfg(unix)]
#[test]
fn start_console_input_stop_and_start_again() {
    let (d, _t) = fake(OK, "");
    let mut sh = server_tab(d.path());
    sk(&mut sh, "S");
    assert!(pump(&mut sh, 5000, alive), "child started");
    let pid = child_pid().unwrap();
    assert!(pump(&mut sh, 5000, |s| console_has(
        s,
        "Starting fake server"
    )));
    assert!(pump(&mut sh, 5000, |s| console_has(s, "green text")));
    assert!(sh.srv.console_texts().iter().all(|l| !l.contains('\x1b')));
    // the overview reports it exactly
    sk(&mut sh, "1gt");
    let s = render(&mut sh, 120, 30);
    assert!(
        s.contains("このTUIから起動") && s.contains(&format!("PID {pid}")),
        "{s}"
    );
    sk(&mut sh, "8gt");

    // input mode captures keys (q does not quit); Enter sends; history works
    sk(&mut sh, "i");
    assert!(sh.srv.captures_input());
    sk(&mut sh, "say hi<CR>");
    assert!(pump(&mut sh, 5000, |s| console_has(s, "got: say hi")));
    sk(&mut sh, "q");
    assert!(!sh.should_quit && sh.srv.input.as_deref() == Some("q"));
    sk(&mut sh, "<BS><Up>");
    assert_eq!(sh.srv.input.as_deref(), Some("say hi"));
    sk(&mut sh, "<Down>");
    assert_eq!(sh.srv.input.as_deref(), Some(""));
    sk(&mut sh, "<Esc>");
    assert!(!sh.srv.captures_input());

    // graceful stop
    sk(&mut sh, ":stop<CR>");
    assert!(pump(&mut sh, 5000, |s| !alive(s) && !s.srv.alive()));
    assert!(gone(pid));
    assert!(console_has(&sh, "終了コード 0"));
    assert!(console_has(&sh, "got: stop"));

    // and again (the previous exit must not block a new start)
    sk(&mut sh, "S");
    assert!(pump(&mut sh, 5000, alive), "second start: {}", msg(&sh));
    let pid2 = child_pid().unwrap();
    assert_ne!(pid, pid2);
    sk(&mut sh, "X");
    assert_eq!(sh.srv.hint(), mcsrv_tui::tabs::server::STOP_PROMPT);
    sk(&mut sh, "y");
    assert!(pump(&mut sh, 5000, |s| !s.srv.alive()));
    assert!(gone(pid2));
}

#[cfg(unix)]
#[test]
fn ignored_stop_times_out_and_kill_takes_the_whole_process_group() {
    let (d, _t) = fake(STUBBORN, "stop_timeout_secs = 1\n");
    let mut sh = server_tab(d.path());
    sk(&mut sh, ":start<CR>");
    assert!(pump(&mut sh, 5000, |s| console_has(s, "SLEEP_PID=")));
    let pid = child_pid().unwrap();
    let sleep_pid: u32 = sh
        .srv
        .console_texts()
        .iter()
        .find_map(|l| l.strip_prefix("SLEEP_PID=").and_then(|n| n.parse().ok()))
        .unwrap();
    sk(&mut sh, ":stop<CR>");
    assert!(sh.srv.stopping());
    assert!(
        pump(&mut sh, 6000, |s| s
            .message
            .as_ref()
            .is_some_and(|m| m.error
                && m.text.contains("1 秒以内")
                && m.text.contains(":kill"))),
        "timeout offers :kill: {}",
        msg(&sh)
    );
    assert!(alive(&sh), "still running after the timeout");
    sk(&mut sh, ":kill<CR>");
    assert_eq!(sh.srv.hint(), KILL_PROMPT);
    sk(&mut sh, "n");
    assert!(alive(&sh), "n keeps it running");
    sk(&mut sh, ":kill<CR>y");
    assert!(pump(&mut sh, 5000, |s| !s.srv.alive()));
    assert!(gone(pid), "server process");
    assert!(gone(sleep_pid), "its child in the same process group");
}

#[cfg(unix)]
#[test]
fn nonzero_exit_reports_code_and_the_new_crash_report() {
    let (d, _t) = fake(CRASH, "");
    let mut sh = server_tab(d.path());
    sk(&mut sh, "S");
    assert!(pump(&mut sh, 5000, |s| console_has(s, "終了コード 1")));
    let m = sh.message.as_ref().unwrap();
    assert!(m.error);
    assert!(
        m.text.contains("異常終了") && m.text.contains("crash-2099-01-01"),
        "{}",
        m.text
    );
    // a crash report that already existed before the start is not blamed
    let (d, _t) = fake(CRASH.replace("crash-2099", "crash-2098").as_str(), "");
    write(
        d.path(),
        "crash-reports/crash-2098-01-01_00.00.00-server.txt",
        "old",
    );
    let mut sh = server_tab(d.path());
    sk(&mut sh, "S");
    assert!(pump(&mut sh, 5000, |s| console_has(s, "終了コード 1")));
    assert!(
        !sh.message
            .as_ref()
            .unwrap()
            .text
            .contains("クラッシュレポート")
    );
}

#[cfg(unix)]
#[test]
fn restart_stops_then_starts_after_a_clean_exit() {
    let (d, _t) = fake(OK, "");
    let mut sh = server_tab(d.path());
    sk(&mut sh, "S");
    assert!(pump(&mut sh, 5000, alive));
    let pid = child_pid().unwrap();
    sk(&mut sh, ":restart<CR>");
    assert!(sh.srv.restart_pending());
    assert!(
        pump(&mut sh, 8000, |s| s.srv.run == 2 && alive(s)),
        "{}",
        msg(&sh)
    );
    let two = |s: &Shell| {
        s.srv
            .console_texts()
            .iter()
            .filter(|l| l.contains("Starting fake server"))
            .count()
            == 2
    };
    assert!(pump(&mut sh, 5000, two));
    assert_ne!(child_pid().unwrap(), pid);
    assert!(gone(pid));
    let n = sh
        .srv
        .console_texts()
        .iter()
        .filter(|l| l.contains("Starting fake server"))
        .count();
    assert_eq!(n, 2);
    sk(&mut sh, ":stop<CR>");
    assert!(pump(&mut sh, 5000, |s| !s.srv.alive()));
}

#[cfg(unix)]
#[test]
fn quitting_while_our_server_runs_asks_and_leaves_no_orphan() {
    let (d, _t) = fake(OK, "");
    let mut sh = server_tab(d.path());
    sk(&mut sh, "S");
    assert!(pump(&mut sh, 5000, alive));
    let pid = child_pid().unwrap();

    // n cancels the quit; the server keeps running
    sk(&mut sh, ":q<CR>");
    assert!(sh.quit_confirm && !sh.should_quit);
    assert_eq!(msg(&sh), QUIT_PROMPT);
    sk(&mut sh, "n");
    assert!(!sh.quit_confirm && !sh.should_quit && alive(&sh));

    // Ctrl-c behaves like :q, from any tab (here the MOD tab with plain q)
    sk(&mut sh, "2gt");
    sk(&mut sh, "q");
    assert!(sh.quit_confirm, "q on the MOD tab asks too");
    sk(&mut sh, "n");
    sk(&mut sh, "8gt");
    sk(&mut sh, "<C-c>");
    assert!(sh.quit_confirm);

    // y: graceful stop, then quit once the process is gone
    sk(&mut sh, "y");
    assert!(!sh.should_quit, "waits for the exit");
    assert!(pump(&mut sh, 8000, |s| s.should_quit));
    assert!(gone(pid), "no orphan left behind");
}

#[cfg(unix)]
#[test]
fn shutdown_helper_stops_gracefully_and_kills_when_ignored() {
    use mcsrv_tui::server::proc::{Emit, ProcManager};
    for (body, extra, must_kill) in [(OK, "", false), (STUBBORN, "stop_timeout_secs = 1\n", true)] {
        let (d, _t) = fake(body, extra);
        let l = resolve(d.path(), &info_of(d.path()), &no_env).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let emit: Emit = std::sync::Arc::new(move |m| {
            let _ = tx.lock().unwrap().send(m);
        });
        let mut m = ProcManager::default();
        m.start(1, &l, &emit);
        let pid = loop {
            if let ServerMsg::Started { pid, .. } = rx.recv().unwrap() {
                break pid;
            }
        };
        let t = std::time::Instant::now();
        m.shutdown(&mut |_| {});
        assert!(!m.alive());
        assert!(gone(pid));
        assert_eq!(t.elapsed().as_secs_f32() >= 1.0, must_kill);
    }
}

#[cfg(unix)]
#[test]
fn eula_is_offered_first_and_double_start_is_refused() {
    let (d, _t) = fake(OK, "");
    write(d.path(), "eula.txt", "eula=false\n");
    let mut sh = server_tab(d.path());
    sk(&mut sh, "S");
    assert_eq!(sh.srv.hint(), EULA_PROMPT);
    sk(&mut sh, "n");
    assert!(!sh.srv.alive());
    assert!(
        std::fs::read_to_string(d.path().join("eula.txt"))
            .unwrap()
            .contains("false")
    );
    sk(&mut sh, "Sy");
    assert!(
        std::fs::read_to_string(d.path().join("eula.txt"))
            .unwrap()
            .contains("eula=true")
    );
    assert!(pump(&mut sh, 5000, alive));
    sk(&mut sh, "S");
    assert!(msg(&sh).contains("既に起動"), "{}", msg(&sh));
    sk(&mut sh, ":stop<CR>");
    assert!(pump(&mut sh, 5000, |s| !s.srv.alive()));

    // something else already listens on the server port
    let (d, _t) = fake(OK, "");
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    write(
        d.path(),
        "server.properties",
        &format!("server-port={}\n", l.local_addr().unwrap().port()),
    );
    let mut sh = server_tab(d.path());
    sk(&mut sh, "S");
    assert!(msg(&sh).contains("二重起動"), "{}", msg(&sh));
    assert!(!sh.srv.alive());
    drop(l);
}

#[cfg(unix)]
#[test]
fn startcmd_shows_the_command_and_where_it_came_from() {
    let (d, _t) = fake(OK, "");
    let mut sh = server_tab(d.path());
    sk(&mut sh, ":startcmd<CR>");
    assert!(
        msg(&sh).contains("fake.sh") && msg(&sh).contains("start_command"),
        "{}",
        msg(&sh)
    );
    let t = tempfile::tempdir().unwrap();
    write(t.path(), "server.properties", "");
    let mut sh = server_tab(t.path());
    sk(&mut sh, ":startcmd<CR>");
    assert!(msg(&sh).contains("start_command を設定"), "{}", msg(&sh));
    sk(&mut sh, "S");
    assert!(msg(&sh).contains("start_command"));
}

#[test]
fn java_mismatch_is_warned_in_the_overview() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "paper-1.21.4-100.jar", "x");
    write(d.path(), "server.properties", "");
    let mut sh = server_shell(d.path());
    let _ = sh.handle_event(mcsrv_tui::event::AppEvent::Server(ServerMsg::Java(Ok((
        17,
        "openjdk version \"17.0.9\"".into(),
    )))));
    let s = render(&mut sh, 120, 30);
    assert!(
        s.contains("Java 17") && s.contains("Java 21 以上が必要"),
        "{s}"
    );
    let _ = sh.handle_event(mcsrv_tui::event::AppEvent::Server(ServerMsg::Java(Ok((
        21,
        String::new(),
    )))));
    assert!(!render(&mut sh, 120, 30).contains("以上が必要"));
}

#[test]
fn server_tab_renders_at_small_sizes() {
    let d = fake_server();
    let mut sh = server_tab(d.path());
    for (w, h) in [
        (120, 40),
        (80, 24),
        (40, 10),
        (20, 5),
        (10, 3),
        (3, 2),
        (1, 1),
    ] {
        let _ = render(&mut sh, w, h);
    }
    sk(&mut sh, ":h<CR>");
    let _ = render(&mut sh, 60, 20);
    sk(&mut sh, "<Esc>");
    // footer keeps the tab hint
    let s = render(&mut sh, 100, 20);
    assert!(
        s.contains("gt/Tab:次のタブ") && s.contains("8:サーバー"),
        "{s}"
    );
}
