mod shellkit;

use std::io::Write;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mcsrv_tui::server::rcon::{self, RconClient, Secret, encode, read_packet};
use mcsrv_tui::tabs::server::NO_SENDER;
use mcsrv_tui::tabs::{Pane, Sender, TabId};
use shellkit::*;

type Script = Arc<dyn Fn(&str) -> Vec<String> + Send + Sync>;

struct Mock {
    port: u16,
    cmds: Arc<Mutex<Vec<String>>>,
}

/// A mock RCON server: `password` is checked, `script` maps a command to its response packets.
fn mock(password: &'static str, script: Script) -> Mock {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let cmds = Arc::new(Mutex::new(Vec::new()));
    let log = cmds.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { break };
            let (script, log) = (script.clone(), log.clone());
            std::thread::spawn(move || {
                while let Ok(p) = read_packet(&mut s) {
                    let out = match p.kind {
                        3 if p.body == password => encode(p.id, 2, ""),
                        3 => encode(-1, 2, ""),
                        2 => {
                            log.lock().unwrap().push(p.body.clone());
                            script(&p.body)
                                .iter()
                                .flat_map(|b| encode(p.id, 0, b))
                                .collect()
                        }
                        k => encode(p.id, 0, &format!("Unknown request {k:x}")),
                    };
                    if s.write_all(&out).is_err() {
                        break;
                    }
                }
            });
        }
    });
    Mock { port, cmds }
}

fn echo() -> Script {
    Arc::new(|c| vec![format!("ok: {c}")])
}

fn addr(m: &Mock) -> std::net::SocketAddr {
    std::net::SocketAddr::from(([127, 0, 0, 1], m.port))
}

#[test]
fn login_and_command_roundtrip() {
    let m = mock("pw", echo());
    let mut c = RconClient::connect(addr(&m), "pw", Duration::from_secs(5)).unwrap();
    assert_eq!(c.command("list").unwrap(), "ok: list");
    assert_eq!(c.command("say hi").unwrap(), "ok: say hi");
    assert_eq!(*m.cmds.lock().unwrap(), ["list", "say hi"]);
}

#[test]
fn wrong_password_is_reported_without_echoing_it() {
    let m = mock("pw", echo());
    let e = RconClient::connect(addr(&m), "hunter2-wrong", Duration::from_secs(5))
        .err()
        .unwrap();
    assert!(e.contains("認証に失敗"), "{e}");
    assert!(!e.contains("hunter2"), "{e}");
    // nothing listening: a clear error, not a hang
    let free = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    assert!(RconClient::connect(free, "pw", Duration::from_secs(2)).is_err());
}

#[test]
fn multi_packet_responses_are_joined() {
    let m = mock(
        "pw",
        Arc::new(|c| {
            if c == "big" {
                vec!["part1-".into(), "part2-".into(), "part3".into()]
            } else {
                vec![]
            }
        }),
    );
    let mut c = RconClient::connect(addr(&m), "pw", Duration::from_secs(5)).unwrap();
    assert_eq!(c.command("big").unwrap(), "part1-part2-part3");
    // an empty response is fine too
    assert_eq!(c.command("save-on").unwrap(), "");
    // commands run in order over one connection
    let r = rcon::run_commands(
        m.port,
        "pw",
        &["a".into(), "b".into(), "c".into()],
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(
        r.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
        ["a", "b", "c"]
    );
    assert_eq!(
        m.cmds
            .lock()
            .unwrap()
            .iter()
            .rev()
            .take(3)
            .rev()
            .collect::<Vec<_>>(),
        ["a", "b", "c"]
    );
}

#[test]
fn secret_never_shows_in_debug_output() {
    let s = Secret("topsecret".into());
    assert!(!format!("{s:?}").contains("topsecret"));
    let e = mcsrv_tui::tabs::ShellEffect::RconSend {
        op: 0,
        port: 1,
        password: s,
        lines: vec![],
    };
    assert!(!format!("{e:?}").contains("topsecret"));
}

/// An "externally running" server: the port answers (a listener we hold) and latest.log exists.
fn external(rcon_port: Option<u16>) -> (tempfile::TempDir, TcpListener) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let d = tempfile::tempdir().unwrap();
    let mut props = format!("server-port={}\n", l.local_addr().unwrap().port());
    if let Some(p) = rcon_port {
        props.push_str(&format!(
            "enable-rcon=true\nrcon.port={p}\nrcon.password=pw-secret-123\n"
        ));
    }
    write(d.path(), "server.properties", &props);
    mkdir(d.path(), "mods");
    write(
        d.path(),
        "logs/latest.log",
        "[12:00:00] [Server thread/INFO]: Done (3.2s)!\n[12:00:01] [Server thread/WARN]: hello warn\n",
    );
    (d, l)
}

fn console_has(sh: &mcsrv_tui::shell::Shell, s: &str) -> bool {
    sh.srv.console_texts().iter().any(|l| l.contains(s))
}

#[test]
fn external_server_with_rcon_tails_the_log_and_sends_commands() {
    let m = mock("pw-secret-123", echo());
    let (d, _l) = external(Some(m.port));
    let mut sh = server_shell(d.path());
    sk(&mut sh, "8gt");
    assert_eq!(sh.active_tab(), TabId::Server);
    assert_eq!(sh.sender(), Sender::Rcon);
    assert!(
        pump(&mut sh, 5000, |s| console_has(s, "Done (3.2s)!")),
        "tail loads"
    );
    assert!(sh.srv.is_tailing());
    // new log lines appear while following
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(d.path().join("logs/latest.log"))
        .unwrap();
    writeln!(f, "[12:00:09] [Server thread/INFO]: Steve joined the game").unwrap();
    assert!(pump(&mut sh, 5000, |s| console_has(s, "Steve joined")));

    // `i` sends through RCON; the reply shows inline
    sk(&mut sh, "i");
    assert!(sh.srv.captures_input());
    sk(&mut sh, "say hi<CR>");
    assert!(pump(&mut sh, 5000, |s| console_has(s, "[RCON] ok: say hi")));
    assert!(console_has(&sh, "[RCON] > say hi"));
    assert_eq!(*m.cmds.lock().unwrap(), ["say hi"]);
    sk(&mut sh, "<Esc>");

    // the password is never rendered
    let screen = render(&mut sh, 140, 30);
    assert!(!screen.contains("pw-secret-123"));
    assert!(!sh.srv.console_texts().join("\n").contains("pw-secret-123"));
    assert!(screen.contains("RCON"), "{screen}");
}

#[test]
fn wrong_rcon_password_shows_an_error_in_the_console() {
    let m = mock("another-password", echo());
    let (d, _l) = external(Some(m.port));
    let mut sh = server_shell(d.path());
    sk(&mut sh, "8gt");
    sk(&mut sh, "isay hi<CR>");
    assert!(pump(&mut sh, 5000, |s| console_has(s, "認証に失敗")));
    assert!(!console_has(&sh, "pw-secret-123"));
}

#[test]
fn external_server_without_rcon_is_read_only_with_a_hint() {
    let (d, _l) = external(None);
    let mut sh = server_shell(d.path());
    sk(&mut sh, "8gt");
    assert_eq!(sh.sender(), Sender::None);
    assert!(pump(&mut sh, 5000, |s| console_has(s, "Done (3.2s)!")));
    sk(&mut sh, "i");
    assert!(!sh.srv.captures_input());
    assert_eq!(msg(&sh), NO_SENDER);
    assert!(NO_SENDER.contains("enable-rcon=true"));
    let s = render(&mut sh, 160, 30);
    assert!(s.contains("RCON を有効にすると"), "{s}");
}

#[test]
fn rcon_is_not_used_when_the_server_is_not_running() {
    // rcon configured but nothing running: no sender, no tail
    let m = mock("pw-secret-123", echo());
    let d = tempfile::tempdir().unwrap();
    let dead = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    write(
        d.path(),
        "server.properties",
        &format!(
            "server-port={dead}\nenable-rcon=true\nrcon.port={}\nrcon.password=pw-secret-123\n",
            m.port
        ),
    );
    let mut sh = server_shell(d.path());
    sk(&mut sh, "8gt");
    assert_eq!(sh.sender(), Sender::None);
    assert!(!sh.srv.is_tailing());
    assert!(m.cmds.lock().unwrap().is_empty());
}
