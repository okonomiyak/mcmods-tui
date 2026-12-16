mod shellkit;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mcsrv_tui::server::status::{self, Api, DiagIn, Hint, PingState};
use mcsrv_tui::server::systemd::{self as sd, Scope, SdSpec, Verb};
use mcsrv_tui::tabs::{Sender, TabId};
use shellkit::*;

// ---------- helpers ----------

fn spec(systemctl: &str) -> SdSpec {
    SdSpec {
        unit: "minecraft.service".into(),
        scope: Scope::System,
        sudo: false,
        systemctl: systemctl.into(),
        journalctl: "journalctl".into(),
    }
}

const SHOW_ACTIVE: &str = "LoadState=loaded\nActiveState=active\nSubState=running\nMainPID=4242\nActiveEnterTimestamp=Tue 2026-12-16 10:00:00 UTC\nActiveEnterTimestampMonotonic=1000000\nNRestarts=2\nResult=success\nRestart=on-failure\n";

/// A fake systemctl that logs its arguments and answers `show` from `state` (a file).
fn fake_systemctl(tools: &Path, log: &Path) -> String {
    let body = format!(
        r#"#!/bin/sh
echo "$@" >> {log}
case "$*" in
  *" show "*)
    if [ -f {state} ]; then cat {state}; else printf '{show}'; fi ;;
  *" stop "*) printf 'LoadState=loaded\nActiveState=inactive\nSubState=dead\nMainPID=0\nRestart=on-failure\n' > {state} ;;
esac
exit 0
"#,
        log = log.display(),
        state = tools.join("state").display(),
        show = SHOW_ACTIVE.replace('\n', "\\n"),
    );
    script(tools, "systemctl", &body)
}

fn http_mock(
    route: impl Fn(&str) -> (u16, String) + Send + Sync + 'static,
) -> (String, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { break };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 2048];
            while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = s.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let head = String::from_utf8_lossy(&buf).to_string();
            let path = head
                .lines()
                .next()
                .unwrap_or("")
                .split(' ')
                .nth(1)
                .unwrap_or("")
                .to_string();
            log.lock().unwrap().push(path.clone());
            let (code, body) = route(&path);
            let _ = write!(
                s,
                "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (format!("http://127.0.0.1:{port}"), seen)
}

/// A tiny fake Minecraft server answering the status request (and the ping).
fn fake_slp(json: &'static str) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { break };
            std::thread::spawn(move || {
                let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
                let pkt = |s: &mut std::net::TcpStream| -> Option<(i32, Vec<u8>)> {
                    let len = status::read_varint(s).ok()?;
                    let mut b = vec![0u8; len as usize];
                    s.read_exact(&mut b).ok()?;
                    let mut c = std::io::Cursor::new(b);
                    let id = status::read_varint(&mut c).ok()?;
                    let mut rest = Vec::new();
                    c.read_to_end(&mut rest).ok()?;
                    Some((id, rest))
                };
                let Some((0, hs)) = pkt(&mut s) else { return };
                assert!(hs.len() > 4);
                let Some((0, _)) = pkt(&mut s) else { return };
                let mut body = Vec::new();
                status::write_varint(&mut body, json.len() as i32);
                body.extend_from_slice(json.as_bytes());
                let mut out = Vec::new();
                status::write_varint(&mut out, body.len() as i32 + 1);
                out.push(0);
                out.extend(body);
                let _ = s.write_all(&out);
                if let Some((1, payload)) = pkt(&mut s) {
                    let mut out = Vec::new();
                    status::write_varint(&mut out, payload.len() as i32 + 1);
                    out.push(1);
                    out.extend(payload);
                    let _ = s.write_all(&out);
                }
            });
        }
    });
    port
}

const SLP_JSON: &str = r#"{"version":{"name":"1.21.4","protocol":769},"players":{"max":20,"online":3},"description":{"text":"§aHello ","extra":[{"text":"World"}]}}"#;

const MCSTATUS_ON: &str = r#"{"online":true,"host":"mc.example.test","port":25565,"ip_address":"203.0.113.7","eula_blocked":false,"retrieved_at":1700000000000,"expires_at":1700000060000,"version":{"name_clean":"1.21.4","protocol":769},"players":{"online":3,"max":20,"list":[]},"motd":{"clean":"Hello World"},"srv_record":null}"#;

// ---------- cgroup / detection ----------

#[test]
fn cgroup_parsing_system_and_user() {
    assert_eq!(
        sd::parse_cgroup("0::/system.slice/minecraft.service\n"),
        Some(("minecraft.service".into(), Scope::System))
    );
    assert_eq!(
        sd::parse_cgroup("0::/user.slice/user-1000.slice/user@1000.service/app.slice/mc.service\n"),
        Some(("mc.service".into(), Scope::User))
    );
    // a unit with sub-cgroups, and cgroup v1
    assert_eq!(
        sd::parse_cgroup("0::/system.slice/mc.service/payload\n"),
        Some(("mc.service".into(), Scope::System))
    );
    assert_eq!(
        sd::parse_cgroup("12:cpu:/x\n1:name=systemd:/system.slice/old.service\n"),
        Some(("old.service".into(), Scope::System))
    );
    // login sessions and the user manager itself are not servers
    assert_eq!(
        sd::parse_cgroup("0::/user.slice/user-1000.slice/session-3.scope\n"),
        None
    );
    assert_eq!(
        sd::parse_cgroup("0::/user.slice/user-1000.slice/user@1000.service/init.scope\n"),
        None
    );
    assert_eq!(sd::parse_cgroup(""), None);
}

#[cfg(unix)]
#[test]
fn detect_finds_the_unit_by_cwd_and_by_listening_port() {
    let server = tempfile::tempdir().unwrap();
    let proc = tempfile::tempdir().unwrap();
    // pid 10: a login shell sitting in the dir (not a service); pid 11: the service
    for (pid, cg) in [
        ("10", "0::/user.slice/user-0.slice/session-1.scope\n"),
        ("11", "0::/system.slice/minecraft.service\n"),
    ] {
        let p = proc.path().join(pid);
        std::fs::create_dir(&p).unwrap();
        std::fs::write(p.join("cgroup"), cg).unwrap();
        std::os::unix::fs::symlink(server.path().canonicalize().unwrap(), p.join("cwd")).unwrap();
    }
    assert_eq!(
        sd::detect_in(proc.path(), server.path(), 25565),
        Some(("minecraft.service".into(), Scope::System))
    );
    // by port: cwd elsewhere, but the process owns the listening socket's inode
    let other = tempfile::tempdir().unwrap();
    let proc2 = tempfile::tempdir().unwrap();
    let p = proc2.path().join("20");
    std::fs::create_dir_all(p.join("fd")).unwrap();
    std::fs::write(p.join("cgroup"), "0::/system.slice/mc2.service\n").unwrap();
    std::os::unix::fs::symlink("socket:[777]", p.join("fd/3")).unwrap();
    std::fs::create_dir_all(proc2.path().join("net")).unwrap();
    std::fs::write(
        proc2.path().join("net/tcp"),
        "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 00000000:63DD 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 777 1 0\n",
    )
    .unwrap();
    assert_eq!(
        sd::detect_in(proc2.path(), other.path(), 25565),
        Some(("mc2.service".into(), Scope::System))
    );
    assert_eq!(sd::detect_in(proc2.path(), other.path(), 25566), None);
}

// ---------- systemctl ----------

#[test]
fn show_output_is_parsed() {
    let st = sd::parse_show(SHOW_ACTIVE);
    assert!(st.is_active());
    assert_eq!(
        (st.sub.as_str(), st.main_pid, st.restarts),
        ("running", 4242, Some(2))
    );
    assert_eq!(st.restart, "on-failure");
    assert!(st.auto_restarts());
    let failed =
        sd::parse_show("ActiveState=failed\nSubState=failed\nResult=exit-code\nMainPID=0\n");
    assert!(!failed.is_active());
    assert_eq!(failed.result, "exit-code");
}

#[cfg(unix)]
#[test]
fn systemctl_verbs_run_through_the_fake_script() {
    let tools = tempfile::tempdir().unwrap();
    let log = tools.path().join("log");
    let sc = fake_systemctl(tools.path(), &log);
    let s = spec(&sc);
    let st = sd::show(&s).unwrap();
    assert_eq!(st.main_pid, 4242);
    for v in [Verb::Start, Verb::Stop, Verb::Restart, Verb::Kill] {
        sd::run(&s, v).unwrap();
    }
    let lines: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    assert!(
        lines[0].contains("show -p") && lines[0].ends_with("minecraft.service"),
        "{lines:?}"
    );
    assert_eq!(lines[1], "--no-ask-password start minecraft.service");
    assert_eq!(lines[2], "--no-ask-password stop minecraft.service");
    assert_eq!(lines[3], "--no-ask-password restart minecraft.service");
    assert_eq!(
        lines[4],
        "--no-ask-password kill -s SIGKILL minecraft.service"
    );
    // user scope adds --user; sudo wraps with `sudo -n`
    let mut u = spec("systemctl");
    u.scope = Scope::User;
    assert_eq!(
        u.display(Verb::Stop),
        "systemctl --user stop minecraft.service"
    );
    let mut sudo = spec("/bin/systemctl");
    sudo.sudo = true;
    let cmd = sudo.command(Verb::Start);
    assert_eq!(cmd.get_program(), "sudo");
    let args: Vec<_> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args[..3], ["-n", "/bin/systemctl", "--no-ask-password"]);
    // the periodic status query needs no privileges, so it never goes through sudo
    assert_eq!(sudo.command(Verb::Show).get_program(), "/bin/systemctl");
}

#[cfg(unix)]
#[test]
fn password_required_explains_sudoers_and_missing_systemctl_is_clear() {
    let tools = tempfile::tempdir().unwrap();
    let sc = script(
        tools.path(),
        "systemctl",
        "#!/bin/sh\necho 'sudo: a password is required' >&2\nexit 1\n",
    );
    let e = sd::run(&spec(&sc), Verb::Stop).unwrap_err();
    assert!(e.contains("NOPASSWD") && e.contains("polkit"), "{e}");
    let sc = script(
        tools.path(),
        "pk",
        "#!/bin/sh\necho 'Failed to stop x: Interactive authentication required.' >&2\nexit 1\n",
    );
    assert!(
        sd::run(&spec(&sc), Verb::Stop)
            .unwrap_err()
            .contains("NOPASSWD")
    );
    // a plain failure shows stderr
    let sc = script(
        tools.path(),
        "bad",
        "#!/bin/sh\necho 'Unit minecraft.service not loaded.' >&2\nexit 5\n",
    );
    assert!(
        sd::run(&spec(&sc), Verb::Start)
            .unwrap_err()
            .contains("not loaded")
    );
    // missing program
    let e = sd::run(&spec("/nonexistent/systemctl"), Verb::Start).unwrap_err();
    assert!(e.contains("/nonexistent/systemctl"), "{e}");
}

// ---------- FIFO ----------

#[cfg(unix)]
#[test]
fn fifo_send_never_blocks_and_reports_a_missing_reader() {
    use std::os::unix::ffi::OsStrExt;
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("stdin");
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    assert!(sd::is_fifo(&p));
    assert!(!sd::is_fifo(d.path()));
    // nobody reads: an error (ENXIO), immediately
    let e = sd::write_fifo(&p, &["say hi".into()]).unwrap_err();
    assert!(e.contains("読んでいる") || e.contains("reading"), "{e}");
    // with a reader the lines arrive in order
    let mut r = std::fs::OpenOptions::new()
        .read(true)
        .custom_open_nonblock()
        .open(&p)
        .unwrap();
    sd::write_fifo(&p, &["say hi".into(), "list".into()]).unwrap();
    let mut got = String::new();
    r.read_to_string(&mut got).ok();
    assert_eq!(got, "say hi\nlist\n");
}

#[cfg(unix)]
trait NonBlock {
    fn custom_open_nonblock(&mut self) -> &mut Self;
}
#[cfg(unix)]
impl NonBlock for std::fs::OpenOptions {
    fn custom_open_nonblock(&mut self) -> &mut Self {
        use std::os::unix::fs::OpenOptionsExt;
        self.custom_flags(libc::O_NONBLOCK)
    }
}

// ---------- status APIs ----------

#[test]
fn mcstatus_and_mcsrvstat_are_parsed_tolerantly() {
    let r = status::parse_remote(Api::Mcstatus, MCSTATUS_ON).unwrap();
    assert!(r.online);
    assert_eq!(r.ip.as_deref(), Some("203.0.113.7"));
    assert_eq!(r.version.as_deref(), Some("1.21.4"));
    assert_eq!(r.players, Some((3, 20)));
    assert_eq!(r.motd.as_deref(), Some("Hello World"));
    assert_eq!(
        (r.retrieved_ms, r.expires_ms),
        (Some(1700000000000), Some(1700000060000))
    );
    // offline with most fields missing
    let r = status::parse_remote(
        Api::Mcstatus,
        r#"{"online":false,"host":"x","port":25565,"eula_blocked":true}"#,
    )
    .unwrap();
    assert!(!r.online && r.eula_blocked && r.version.is_none() && r.players.is_none());
    assert!(status::parse_remote(Api::Mcstatus, "<html>").is_err());

    let r = status::parse_remote(
        Api::Mcsrvstat,
        r#"{"online":true,"ip":"198.51.100.2","port":25570,"hostname":"mc.example.test","version":"Paper 1.21","protocol":{"version":767},"players":{"online":1,"max":10},"motd":{"clean":["line one","line two"]},"debug":{"cachetime":1700000000,"cacheexpire":1700000060}}"#,
    )
    .unwrap();
    assert!(r.online && r.port == Some(25570));
    assert_eq!(r.motd.as_deref(), Some("line one / line two"));
    assert_eq!(r.protocol, Some(767));
    assert_eq!(r.expires_ms, Some(1700000060000));
    let r = status::parse_remote(
        Api::Mcsrvstat,
        r#"{"online":false,"ip":"1.2.3.4","port":25565}"#,
    )
    .unwrap();
    assert!(!r.online && r.players.is_none() && r.motd.is_none());

    // addresses and URLs
    let t = status::parse_address("mc.example.com:25566").unwrap();
    assert_eq!((t.host.as_str(), t.port), ("mc.example.com", Some(25566)));
    assert_eq!(
        status::parse_address("[::1]:25565").unwrap().query(),
        "[::1]:25565"
    );
    assert!(
        status::parse_address("bad host").is_none() && status::parse_address("a:99999").is_none()
    );
    let t = status::parse_address("mc.example.com").unwrap();
    assert_eq!(
        Api::Mcstatus.url("https://api.mcstatus.io/", &t),
        "https://api.mcstatus.io/v2/status/java/mc.example.com"
    );
    assert_eq!(
        Api::Mcsrvstat.url("https://api.mcsrvstat.us", &t),
        "https://api.mcsrvstat.us/3/mc.example.com"
    );
    assert_eq!(Api::parse(Some("MCSRVSTAT")), Api::Mcsrvstat);
    assert_eq!(Api::parse(None), Api::Mcstatus);
}

#[test]
fn local_server_list_ping_against_a_fake_server() {
    let port = fake_slp(SLP_JSON);
    let l = status::local_ping("127.0.0.1", port, Duration::from_secs(3)).unwrap();
    assert_eq!(l.version.as_deref(), Some("1.21.4"));
    assert_eq!(l.players, Some((3, 20)));
    assert_eq!(l.motd.as_deref(), Some("Hello World"));
    assert!(l.latency_ms.is_some());
    // nothing there
    let free = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    assert!(status::local_ping("127.0.0.1", free, Duration::from_secs(1)).is_err());
}

#[test]
fn diagnosis_picks_the_likely_causes() {
    let off = Ok(status::Remote::default());
    let d = |local_ok, remote: &Result<status::Remote, String>, source, port_given, bound| {
        status::diagnose(&DiagIn {
            local_ok,
            remote,
            source,
            local_port: 25565,
            port_given,
            bound_loopback: bound,
        })
    };
    use status::AddrSource::*;
    assert_eq!(
        d(true, &Err("x".into()), Auto, true, false),
        [Hint::ApiUnreachable]
    );
    assert_eq!(d(false, &off, Config, true, false), [Hint::LocalDown]);
    assert_eq!(
        d(true, &off, Auto, true, false),
        [Hint::PortForward, Hint::Firewall, Hint::Cgnat]
    );
    assert_eq!(
        d(true, &off, Config, true, true),
        [Hint::PortForward, Hint::Firewall, Hint::BindLocal]
    );
    let srv = Ok(status::Remote {
        port: Some(25570),
        ..Default::default()
    });
    assert!(d(true, &srv, Typed, false, false).contains(&Hint::SrvMismatch));
    let on = Ok(status::Remote {
        online: true,
        ..Default::default()
    });
    assert!(d(true, &on, Auto, true, false).is_empty());
    assert_eq!(d(false, &on, Auto, true, false), [Hint::LocalFailed]);
    let blocked = Ok(status::Remote {
        eula_blocked: true,
        ..Default::default()
    });
    assert_eq!(d(true, &blocked, Config, true, false)[0], Hint::EulaBlocked);
}

#[test]
fn run_ping_combines_public_ip_api_and_local_ping() {
    let slp = fake_slp(SLP_JSON);
    let (base, seen) = http_mock(|p| {
        if p == "/" {
            (200, "203.0.113.7".into())
        } else {
            (200, MCSTATUS_ON.into())
        }
    });
    let r = status::run_ping(status::PingReq {
        api: Api::Mcstatus,
        base: base.clone(),
        ip_base: base,
        address: None,
        source: status::AddrSource::Auto,
        local_host: "127.0.0.1".into(),
        local_port: slp,
        bound_loopback: false,
    });
    assert_eq!(r.target, format!("203.0.113.7:{slp}"));
    assert_eq!(r.public_ip.as_deref(), Some("203.0.113.7"));
    assert!(r.remote.as_ref().unwrap().online && r.local.is_ok() && r.hints.is_empty());
    let paths = seen.lock().unwrap().clone();
    assert_eq!(
        paths,
        [
            "/".to_string(),
            format!("/v2/status/java/203.0.113.7:{slp}")
        ]
    );
}

// ---------- in the shell ----------

fn sd_server(tools: &Path, extra: &str) -> tempfile::TempDir {
    let d = fake_server();
    write(d.path(), "eula.txt", "eula=true\n");
    let log = tools.join("log");
    let sc = fake_systemctl(tools, &log);
    write(
        d.path(),
        "mcsrv-tui.toml",
        &format!("systemd_unit = \"minecraft.service\"\nsystemctl_path = \"{sc}\"\n{extra}"),
    );
    d
}

fn log_lines(tools: &Path) -> Vec<String> {
    std::fs::read_to_string(tools.join("log"))
        .map(|s| s.lines().map(String::from).collect())
        .unwrap_or_default()
}

#[cfg(unix)]
#[test]
fn server_tab_drives_the_unit_with_systemctl() {
    let tools = tempfile::tempdir().unwrap();
    let d = sd_server(tools.path(), "");
    let mut sh = server_shell(d.path());
    sk(&mut sh, "8gt");
    assert_eq!(sh.active_tab(), TabId::Server);
    // S starts through systemctl (no child process of ours)
    sk(&mut sh, "S");
    assert!(pump(&mut sh, 3000, |_| log_lines(tools.path())
        .iter()
        .any(|l| l.contains("start minecraft.service"))));
    assert!(sh.srv.ours().is_none());
    assert!(pump(&mut sh, 3000, |s| msg(s).contains("systemctl start")));
    // X asks first, then stops with systemctl (never an RCON/stdin stop)
    sk(&mut sh, "X");
    assert!(sh.srv.confirm.is_some());
    sk(&mut sh, "y");
    assert!(pump(&mut sh, 3000, |_| log_lines(tools.path())
        .iter()
        .any(|l| l.contains("stop minecraft.service"))));
    assert!(pump(&mut sh, 3000, |s| msg(s).contains("完了しました")));
    // :restart and :kill
    sk(&mut sh, ":restart<CR>");
    assert!(pump(&mut sh, 3000, |_| log_lines(tools.path())
        .iter()
        .any(|l| l.contains("restart minecraft.service"))));
    assert!(pump(&mut sh, 3000, |s| msg(s).contains("完了しました")));
    sk(&mut sh, ":kill<CR>");
    sk(&mut sh, "y");
    assert!(pump(&mut sh, 3000, |_| log_lines(tools.path())
        .iter()
        .any(|l| l.contains("kill -s SIGKILL minecraft.service"))));
    // the status refresh fills the header
    assert!(pump(&mut sh, 4000, |s| matches!(s.sd.status, Some(Ok(_)))));
    let screen = render(&mut sh, 120, 30);
    assert!(screen.contains("systemd: minecraft.service"), "{screen}");
}

#[cfg(unix)]
#[test]
fn overview_shows_the_unit_state_and_quit_never_stops_it() {
    let tools = tempfile::tempdir().unwrap();
    let (d, _l) = external(None);
    write(d.path(), "eula.txt", "eula=true\n");
    let sc = fake_systemctl(tools.path(), &tools.path().join("log"));
    write(
        d.path(),
        "mcsrv-tui.toml",
        &format!("systemd_unit = \"minecraft.service\"\nsystemctl_path = \"{sc}\"\n"),
    );
    let mut sh = server_shell(d.path());
    assert!(pump(&mut sh, 4000, |s| matches!(s.sd.status, Some(Ok(_)))));
    let screen = render(&mut sh, 120, 40);
    assert!(
        screen.contains("起動中 (systemd: minecraft.service, PID 4242"),
        "{screen}"
    );
    assert!(screen.contains("Restart=on-failure"), "{screen}");
    // quitting does not prompt or touch the unit
    sk(&mut sh, ":q<CR>");
    assert!(sh.should_quit && !sh.quit_confirm);
    assert!(!log_lines(tools.path()).iter().any(|l| l.contains(" stop ")));
}

#[test]
fn missing_systemctl_is_reported_when_configured() {
    let d = fake_server();
    write(
        d.path(),
        "mcsrv-tui.toml",
        "systemd_unit = \"minecraft.service\"\nsystemctl_path = \"/nonexistent/systemctl\"\n",
    );
    let mut sh = server_shell(d.path());
    assert!(pump(&mut sh, 4000, |s| matches!(s.sd.status, Some(Err(_)))));
    assert!(msg(&sh).contains("/nonexistent/systemctl"), "{}", msg(&sh));
    // not configured: silently off
    let d = fake_server();
    let mut sh = server_shell(d.path());
    pump(&mut sh, 800, |_| false);
    assert!(sh.sd.status.is_none() && msg(&sh).is_empty());
}

#[cfg(unix)]
#[test]
fn fifo_is_the_sender_for_an_external_server() {
    use std::os::unix::ffi::OsStrExt;
    let (d, _l) = external(None);
    let p = d.path().join("stdin");
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    write(d.path(), "mcsrv-tui.toml", "stdin_fifo = \"stdin\"\n");
    let mut sh = server_shell(d.path());
    assert!(pump(&mut sh, 4000, |s| s.sender() == Sender::Fifo));
    let r = std::cell::RefCell::new({
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&p)
            .unwrap()
    });
    sk(&mut sh, "8gt");
    sk(&mut sh, "isay hi<CR>");
    let got = std::cell::RefCell::new(String::new());
    let ok = pump(&mut sh, 3000, |_| {
        let mut b = String::new();
        r.borrow_mut().read_to_string(&mut b).ok();
        got.borrow_mut().push_str(&b);
        got.borrow().contains("say hi")
    });
    assert!(ok, "{:?}", got.borrow());
    assert!(render(&mut sh, 120, 30).contains("FIFO"));
}

#[cfg(unix)]
#[test]
fn journal_console_follows_journalctl_and_falls_back_to_the_log() {
    let tools = tempfile::tempdir().unwrap();
    let (d, _l) = external(None);
    let sc = fake_systemctl(tools.path(), &tools.path().join("log"));
    let jc = script(
        tools.path(),
        "journalctl",
        "#!/bin/sh\necho \"args: $*\"\necho 'journal line one'\nsleep 30\n",
    );
    write(
        d.path(),
        "mcsrv-tui.toml",
        &format!(
            "systemd_unit = \"minecraft.service\"\nsystemctl_path = \"{sc}\"\njournalctl_path = \"{jc}\"\nconsole = \"journal\"\n"
        ),
    );
    let mut sh = server_shell(d.path());
    sk(&mut sh, "8gt");
    assert!(pump(&mut sh, 5000, |s| s
        .srv
        .console_texts()
        .iter()
        .any(|l| l.contains("journal line one"))));
    let all = sh.srv.console_texts().join("\n");
    assert!(
        all.contains("-u minecraft.service -f -n 200 -o cat"),
        "{all}"
    );
    // a failing journalctl: message and fall back to latest.log
    let (d2, _l2) = external(None);
    let jc = script(
        tools.path(),
        "jc2",
        "#!/bin/sh\necho 'No journal files were opened due to insufficient permissions.' >&2\nexit 1\n",
    );
    write(
        d2.path(),
        "mcsrv-tui.toml",
        &format!(
            "systemd_unit = \"minecraft.service\"\nsystemctl_path = \"{sc}\"\njournalctl_path = \"{jc}\"\nconsole = \"journal\"\n"
        ),
    );
    let mut sh2 = server_shell(d2.path());
    sk(&mut sh2, "8gt");
    assert!(pump(&mut sh2, 5000, |s| s
        .srv
        .console_texts()
        .iter()
        .any(|l| l.contains("hello warn"))));
    assert!(
        sh2.srv
            .console_texts()
            .join("\n")
            .contains("insufficient permissions")
    );
}

#[test]
fn ping_is_refused_offline_and_runs_on_demand_otherwise() {
    let slp = fake_slp(SLP_JSON);
    let (base, seen) = http_mock(|_| (200, MCSTATUS_ON.into()));
    let d = fake_server();
    write(
        d.path(),
        "server.properties",
        &format!("server-port={slp}\n"),
    );
    write(
        d.path(),
        "mcsrv-tui.toml",
        &format!("public_address = \"mc.example.test:25565\"\nstatus_api_base = \"{base}\"\n"),
    );
    let mut sh = server_shell(d.path());
    // --offline: refuses, nothing is sent
    sk(&mut sh, "P");
    assert!(msg(&sh).contains("--offline"), "{}", msg(&sh));
    assert!(seen.lock().unwrap().is_empty());
    sh.offline = false;
    // no automatic checks
    pump(&mut sh, 800, |_| false);
    assert!(seen.lock().unwrap().is_empty());
    sk(&mut sh, "P");
    assert!(pump(&mut sh, 5000, |s| matches!(
        s.sd.ping,
        PingState::Done(_)
    )));
    assert_eq!(
        *seen.lock().unwrap(),
        ["/v2/status/java/mc.example.test:25565".to_string()]
    );
    assert!(msg(&sh).contains("外部から接続可"), "{}", msg(&sh));
    let screen = render(&mut sh, 130, 60);
    for want in [
        "疎通確認",
        "外部から接続可",
        "mc.example.test:25565",
        "203.0.113.7",
        "1.21.4",
        "3/20",
        "Hello World",
        "キャッシュ",
        "mcstatus.io に送られます",
    ] {
        assert!(screen.contains(want), "missing {want}\n{screen}");
    }
    // :ping with an address overrides public_address
    sk(&mut sh, ":ping other.example.test<CR>");
    assert!(pump(&mut sh, 5000, |_| seen.lock().unwrap().len() == 2));
    assert_eq!(
        seen.lock().unwrap()[1],
        "/v2/status/java/other.example.test"
    );
    // bad input is rejected without a request
    sk(&mut sh, ":ping a/b<CR>");
    assert!(msg(&sh).contains("a/b"));
}
