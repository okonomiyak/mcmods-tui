#![allow(dead_code)]

//! Test helpers: drive a `Shell` with vim-style key strings and run its effects
//! synchronously (what main.rs does with background tasks).

use std::path::Path;

use mcsrv_tui::app::{Effect, Options};
use mcsrv_tui::event::AppEvent;
use mcsrv_tui::mods::scan_dir;
use mcsrv_tui::server::logs::{list_sources, load, poll};
use mcsrv_tui::server::overview::{compute_sizes, gather_quick, probe_status};
use mcsrv_tui::server::{DirMode, classify};
use mcsrv_tui::shell::Shell;
use mcsrv_tui::tabs::logview::LogMsg;
use mcsrv_tui::tabs::overview::OverviewMsg;
use mcsrv_tui::tabs::{ShellEffect, TabId};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

thread_local! {
    /// The editor command used when a test presses `e` in the config tab.
    pub static CLIPBOARD: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    pub static OPENED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    pub static EDITOR: std::cell::RefCell<String> = std::cell::RefCell::new("true".to_string());
}

pub fn set_editor(cmd: &str) {
    EDITOR.with(|c| *c.borrow_mut() = cmd.to_string());
}

thread_local! {
    static PROCS: std::cell::RefCell<mcsrv_tui::server::proc::ProcManager> =
        std::cell::RefCell::new(Default::default());
    static CHAN: (
        mcsrv_tui::server::proc::Emit,
        std::sync::mpsc::Receiver<mcsrv_tui::tabs::server::ServerMsg>,
    ) = {
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let emit: mcsrv_tui::server::proc::Emit = std::sync::Arc::new(move |m| {
            let _ = tx.lock().unwrap().send(m);
        });
        (emit, rx)
    };
}

/// The PID of the server child started from this test thread (if alive).
pub fn child_pid() -> Option<u32> {
    PROCS.with(|p| p.borrow().pid())
}

pub fn kill_child() {
    PROCS.with(|p| p.borrow_mut().kill());
}

/// Handle server events (child output, exits, RCON replies) until `cond` holds or `ms` pass.
/// Ticks the shell every ~100 ms like the 500 ms timer would.
pub fn pump(sh: &mut Shell, ms: u64, cond: impl Fn(&Shell) -> bool) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    let mut last_tick = std::time::Instant::now();
    loop {
        if cond(sh) {
            return true;
        }
        if std::time::Instant::now() > deadline {
            return false;
        }
        let m = CHAN.with(|(_, rx)| rx.recv_timeout(std::time::Duration::from_millis(20)).ok());
        if let Some(m) = m {
            let eff = sh.handle_event(AppEvent::Server(m));
            run_effects(sh, eff);
        }
        if last_tick.elapsed() > std::time::Duration::from_millis(100) {
            last_tick = std::time::Instant::now();
            tick(sh);
        }
    }
}

pub fn server_shell(dir: &Path) -> Shell {
    let mut sh = Shell::new(
        dir.to_path_buf(),
        classify(dir),
        None,
        None,
        Options { offline: true },
    );
    let eff = sh.start();
    run_effects(&mut sh, eff);
    sh
}

pub fn shell_with_mode(dir: &Path, mode: DirMode) -> Shell {
    let mut sh = Shell::new(
        dir.to_path_buf(),
        mode,
        None,
        None,
        Options { offline: true },
    );
    let eff = sh.start();
    run_effects(&mut sh, eff);
    sh
}

/// Executes effects like main.rs would, feeding the results back until quiet.
pub fn run_effects(sh: &mut Shell, effects: Vec<ShellEffect>) {
    let mut queue: Vec<ShellEffect> = effects;
    let mut guard = 0;
    while let Some(e) = queue.pop() {
        guard += 1;
        assert!(guard < 1000, "effect loop");
        let emit = CHAN.with(|(e, _)| e.clone());
        let Some(e) = PROCS.with(|p| p.borrow_mut().run_effect(e, &emit)) else {
            continue;
        };
        let ev = match e {
            ShellEffect::ServerStart { .. }
            | ShellEffect::ServerWrite { .. }
            | ShellEffect::ServerKill
            | ShellEffect::RconSend { .. }
            | ShellEffect::Send { .. }
            | ShellEffect::LoadIds { .. }
            | ShellEffect::JavaCheck { .. }
            | ShellEffect::TailLoad { .. }
            | ShellEffect::TailPoll { .. }
            | ShellEffect::Systemctl { .. }
            | ShellEffect::SdDetect { .. }
            | ShellEffect::FifoWrite { .. }
            | ShellEffect::JournalStart { .. }
            | ShellEffect::JournalStop
            | ShellEffect::Ping { .. }
            | ShellEffect::AddonHttp { .. }
            | ShellEffect::AddonExec { .. }
            | ShellEffect::AddonTail { .. }
            | ShellEffect::AddonInstall(_)
            | ShellEffect::Wget(_) => None,
            ShellEffect::Mods(Effect::Reload) => {
                let result = scan_dir(&sh.mods.dir).map_err(|e| format!("{e:#}"));
                Some(AppEvent::Scanned {
                    generation: sh.mods.generation,
                    result,
                })
            }
            ShellEffect::Mods(_) => None,
            ShellEffect::Plugins(Effect::Reload) => {
                let result = scan_dir(&sh.plugins.dir).map_err(|e| format!("{e:#}"));
                Some(AppEvent::Plugins(Box::new(AppEvent::Scanned {
                    generation: sh.plugins.generation,
                    result,
                })))
            }
            ShellEffect::Plugins(_) => None,
            ShellEffect::LoadOverview { generation, dir } => {
                let quick = gather_quick(&dir);
                let level = quick.level_name.clone();
                let sizes = compute_sizes(&dir, &level);
                queue.extend(sh.handle_event(AppEvent::Overview {
                    generation,
                    msg: OverviewMsg::Quick(Box::new(quick)),
                }));
                Some(AppEvent::Overview {
                    generation,
                    msg: OverviewMsg::Sizes(sizes),
                })
            }
            ShellEffect::ProbeStatus {
                generation,
                dir,
                level,
                port,
            } => Some(AppEvent::Overview {
                generation,
                msg: OverviewMsg::Status(probe_status(&dir, &level, port)),
            }),
            ShellEffect::LoadWorlds { generation, dir } => {
                let quick = mcsrv_tui::tabs::worlds::load_quick(&dir);
                let sizes = mcsrv_tui::tabs::worlds::load_sizes(&dir, &quick);
                queue.extend(sh.handle_event(AppEvent::Worlds {
                    generation,
                    msg: quick,
                }));
                Some(AppEvent::Worlds {
                    generation,
                    msg: sizes,
                })
            }
            ShellEffect::StartBackup {
                op,
                dir,
                level,
                stamp,
                cancel,
            } => Some(AppEvent::Worlds {
                generation: op,
                msg: mcsrv_tui::tabs::worlds::WorldsMsg::BackupDone(
                    mcsrv_tui::server::worlds::create_backup(
                        &dir,
                        &level,
                        &stamp,
                        &cancel,
                        &|_| {},
                    ),
                ),
            }),
            ShellEffect::StartRestore {
                op,
                dir,
                level,
                backup,
                stamp,
                cancel,
            } => Some(AppEvent::Worlds {
                generation: op,
                msg: mcsrv_tui::tabs::worlds::WorldsMsg::RestoreDone(
                    mcsrv_tui::server::worlds::restore_backup(
                        &dir,
                        &level,
                        &backup,
                        &stamp,
                        &cancel,
                        &|_| {},
                    ),
                ),
            }),
            ShellEffect::LookupPlayer { op, name, base } => {
                // run on its own thread/runtime so a mock server on the test runtime keeps serving
                let res = std::thread::spawn(move || {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .unwrap()
                        .block_on(mcsrv_tui::server::players::mojang_lookup(&base, &name))
                })
                .join()
                .unwrap();
                Some(AppEvent::Players {
                    generation: op,
                    msg: mcsrv_tui::tabs::players::PlayersMsg::Lookup(res),
                })
            }
            ShellEffect::Upload { base, body, file } => {
                let result = std::thread::spawn(move || {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .unwrap()
                        .block_on(mcsrv_tui::mclogs::upload(&base, body))
                })
                .join()
                .unwrap();
                Some(AppEvent::Mclogs(mcsrv_tui::mclogs::MclogsMsg::Uploaded {
                    file,
                    result,
                }))
            }
            ShellEffect::DeleteUpload { base, id, token } => {
                let result = std::thread::spawn(move || {
                    let r = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .unwrap()
                        .block_on(mcsrv_tui::mclogs::delete(&base, &id, &token));
                    (id, r)
                })
                .join()
                .unwrap();
                Some(AppEvent::Mclogs(mcsrv_tui::mclogs::MclogsMsg::Deleted {
                    id: result.0,
                    result: result.1,
                }))
            }
            ShellEffect::Modrinth {
                generation,
                base,
                req,
            } => {
                let res = std::thread::spawn(move || {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .unwrap()
                        .block_on(mcsrv_tui::api::browse::run(&base, req))
                })
                .join()
                .unwrap();
                Some(AppEvent::Modrinth {
                    generation,
                    msg: mcsrv_tui::tabs::modrinth::ModrinthMsg::Browse(res),
                })
            }
            ShellEffect::ModrinthInstall { generation, items } => {
                let msgs = std::thread::spawn(move || {
                    let log = std::sync::Mutex::new(Vec::new());
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .unwrap()
                        .block_on(mcsrv_tui::update::run_installs(items, &|m| {
                            log.lock().unwrap().push(m)
                        }));
                    log.into_inner().unwrap()
                })
                .join()
                .unwrap();
                for m in msgs {
                    let eff = sh.handle_event(AppEvent::Modrinth {
                        generation,
                        msg: mcsrv_tui::tabs::modrinth::ModrinthMsg::Install(m),
                    });
                    queue.extend(eff);
                }
                None
            }
            ShellEffect::ModrinthIcon { .. } => None,
            ShellEffect::Clipboard(t) => {
                CLIPBOARD.with(|c| c.borrow_mut().push(t));
                None
            }
            ShellEffect::OpenUrl(u) => {
                OPENED.with(|c| c.borrow_mut().push(u));
                None
            }
            ShellEffect::RunEditor { path } => {
                let cmd = EDITOR.with(|c| c.borrow().clone());
                Some(AppEvent::Config(
                    mcsrv_tui::tabs::config::ConfigMsg::EditorDone(
                        mcsrv_tui::server::config::run_editor(&cmd, &path),
                    ),
                ))
            }
            ShellEffect::AddonEdit {
                epoch,
                id,
                path,
                line,
            } => {
                let cmd = EDITOR.with(|c| c.borrow().clone());
                Some(AppEvent::Server(
                    mcsrv_tui::tabs::server::ServerMsg::AddonEdit {
                        epoch,
                        id,
                        res: mcsrv_tui::server::config::run_editor_at(&cmd, &path, line),
                    },
                ))
            }
            ShellEffect::ListLogs { generation, dir } => Some(AppEvent::Log {
                generation,
                msg: LogMsg::Sources(list_sources(&dir)),
            }),
            ShellEffect::LoadLog { generation, source } => Some(AppEvent::Log {
                generation,
                msg: LogMsg::Loaded(load(&source.path).map_err(|e| e.to_string())),
            }),
            ShellEffect::PollLog { generation, state } => Some(AppEvent::Log {
                generation,
                msg: LogMsg::Polled(poll(&state)),
            }),
        };
        if let Some(ev) = ev {
            queue.extend(sh.handle_event(ev));
        }
    }
}

fn k(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn tag_event(tag: &str) -> KeyEvent {
    match tag {
        "Esc" => k(KeyCode::Esc),
        "CR" => k(KeyCode::Enter),
        "BS" => k(KeyCode::Backspace),
        "Space" => k(KeyCode::Char(' ')),
        "Tab" => k(KeyCode::Tab),
        "S-Tab" => k(KeyCode::BackTab),
        "F1" => k(KeyCode::F(1)),
        "Up" => k(KeyCode::Up),
        "Down" => k(KeyCode::Down),
        "Left" => k(KeyCode::Left),
        "Right" => k(KeyCode::Right),
        t if t.starts_with("C-") => KeyEvent::new(
            KeyCode::Char(t.chars().nth(2).unwrap()),
            KeyModifiers::CONTROL,
        ),
        other => panic!("unknown key tag {other}"),
    }
}

/// Sends keys in vim notation (`<CR>`, `<Esc>`, `<C-r>`, `<Tab>`, ...). Effects are run.
pub fn sk(sh: &mut Shell, s: &str) {
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ev = if chars[i] == '<'
            && let Some(p) = chars[i..].iter().position(|&c| c == '>')
        {
            let tag: String = chars[i + 1..i + p].iter().collect();
            i += p + 1;
            tag_event(&tag)
        } else {
            let c = chars[i];
            i += 1;
            if c.is_ascii_uppercase() {
                KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT)
            } else {
                k(KeyCode::Char(c))
            }
        };
        let eff = sh.handle_key(ev);
        run_effects(sh, eff);
    }
}

/// Runs a tick (like the 500 ms timer) and its effects.
pub fn tick(sh: &mut Shell) {
    let eff = sh.handle_event(AppEvent::Tick);
    run_effects(sh, eff);
}

pub fn msg(sh: &Shell) -> String {
    if sh.active_tab() == TabId::Mods {
        sh.mods
            .message
            .as_ref()
            .map(|m| m.text.clone())
            .unwrap_or_default()
    } else {
        sh.message
            .as_ref()
            .map(|m| m.text.clone())
            .unwrap_or_default()
    }
}

pub fn render(sh: &mut Shell, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| mcsrv_tui::ui::draw_shell(f, sh)).unwrap();
    let buf = term.backend().buffer().clone();
    let mut s = String::new();
    for y in 0..buf.area.height {
        let mut x = 0;
        while x < buf.area.width {
            let sym = buf[(x, y)].symbol();
            s.push_str(sym);
            x += ratatui::text::Span::raw(sym.to_string()).width().max(1) as u16;
        }
        s.push('\n');
    }
    s
}

pub fn write(dir: &Path, rel: &str, content: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

pub fn mkdir(dir: &Path, rel: &str) {
    std::fs::create_dir_all(dir.join(rel)).unwrap();
}

/// A minimal server dir: server.properties + eula + mods/.
pub fn fake_server() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    write(
        d.path(),
        "server.properties",
        "#Minecraft server properties\nmotd=Hello\nserver-port=25565\ndifficulty=easy\n",
    );
    write(d.path(), "eula.txt", "#EULA\neula=false\n");
    mkdir(d.path(), "mods");
    d
}

// ---- RCON mock and an "externally running" server (used by the v6 tests) ----

use mcsrv_tui::server::rcon::{encode, read_packet};
use std::io::Write as _;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

pub type Script = Arc<dyn Fn(&str) -> Vec<String> + Send + Sync>;

pub struct Mock {
    pub port: u16,
    pub cmds: Arc<Mutex<Vec<String>>>,
}

/// A mock RCON server: `password` is checked, `script` maps a command to its response packets.
pub fn mock(password: &'static str, script: Script) -> Mock {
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

pub fn echo() -> Script {
    Arc::new(|c| vec![format!("ok: {c}")])
}

/// An "externally running" server: the port answers (a listener we hold) and latest.log exists.
pub fn external(rcon_port: Option<u16>) -> (tempfile::TempDir, TcpListener) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let d = tempfile::tempdir().unwrap();
    let mut props = format!(
        "online-mode=false\nserver-port={}\n",
        l.local_addr().unwrap().port()
    );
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

// ---- fake server scripts ----

#[cfg(unix)]
pub fn script(dir: &std::path::Path, name: &str, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p.to_string_lossy().into_owned()
}

/// A server dir whose start_command is the fake script. Returns (server dir, scripts dir).
#[cfg(unix)]
pub fn fake(body: &str, extra: &str) -> (tempfile::TempDir, tempfile::TempDir) {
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

#[cfg(target_os = "linux")]
pub fn gone(pid: u32) -> bool {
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
pub fn gone(pid: u32) -> bool {
    for _ in 0..100 {
        if !mcsrv_tui::server::proc::pid_exists(pid) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    false
}
