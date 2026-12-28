//! サーバーの子プロセスと、バックグラウンドで動かす副作用 (RCON・Java 確認・ログ追従) の実行。
//!
//! main とテスト用ヘルパーの両方が `ProcManager::run_effect` を使う。

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::server::launch::{Launch, parse_java_major};
use crate::server::logs::{load, poll};
use crate::server::rcon::run_commands;
use crate::tabs::ShellEffect;
use crate::tabs::server::ServerMsg;

/// イベントループへメッセージを送る関数。
pub type Emit = Arc<dyn Fn(ServerMsg) + Send + Sync>;

#[derive(Debug)]
struct Running {
    run: u64,
    pid: u32,
    stdin: Arc<Mutex<Option<std::process::ChildStdin>>>,
    alive: Arc<AtomicBool>,
    stop_command: String,
    stop_timeout: u64,
}

#[derive(Debug, Default)]
pub struct ProcManager {
    cur: Option<Running>,
    /// 動いている `journalctl -f` の中止フラグ。
    journal: Option<Arc<AtomicBool>>,
    /// 実行中のアドオンの `exec`。
    exec: crate::addon::io::Children,
}

/// 出力を 1 行ずつ読む (UTF-8 でなくても落ちない)。
fn read_lines(r: impl std::io::Read, run: u64, emit: Emit) {
    let mut br = BufReader::new(r);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match br.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                while matches!(buf.last(), Some(b'\n' | b'\r')) {
                    buf.pop();
                }
                emit(ServerMsg::Line {
                    run,
                    text: String::from_utf8_lossy(&buf).into_owned(),
                });
            }
        }
    }
}

impl Drop for ProcManager {
    /// 最後の砦: 何かの経路で子が残っていたら強制終了する (孤児を残さない)。
    fn drop(&mut self) {
        self.kill();
    }
}

impl ProcManager {
    pub fn alive(&self) -> bool {
        self.cur
            .as_ref()
            .is_some_and(|r| r.alive.load(Ordering::SeqCst))
    }

    pub fn pid(&self) -> Option<u32> {
        self.cur.as_ref().filter(|_| self.alive()).map(|r| r.pid)
    }

    /// 子プロセスを起動する。結果は `emit` で通知する。
    pub fn start(&mut self, run: u64, l: &Launch, emit: &Emit) {
        if self.alive() {
            emit(ServerMsg::SpawnFailed {
                run,
                err: crate::t!("server.already_running"),
            });
            return;
        }
        let mut cmd = Command::new(&l.program);
        cmd.args(&l.args)
            .current_dir(&l.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // 自分の Ctrl-c などのシグナルを受けないよう、別のプロセスグループにする
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW
            cmd.creation_flags(0x0000_0200 | 0x0800_0000);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                emit(ServerMsg::SpawnFailed {
                    run,
                    err: crate::i18n::tr_args(
                        "proc.cannot_start",
                        &[("0", (l.program).to_string()), ("e", (e).to_string())],
                    ),
                });
                return;
            }
        };
        let pid = child.id();
        let stdin = Arc::new(Mutex::new(child.stdin.take()));
        let alive = Arc::new(AtomicBool::new(true));
        self.cur = Some(Running {
            run,
            pid,
            stdin,
            alive: alive.clone(),
            stop_command: l.stop_command.clone(),
            stop_timeout: l.stop_timeout_secs,
        });
        emit(ServerMsg::Started { run, pid });
        let mut readers = Vec::new();
        if let Some(o) = child.stdout.take() {
            let e = emit.clone();
            readers.push(std::thread::spawn(move || read_lines(o, run, e)));
        }
        if let Some(o) = child.stderr.take() {
            let e = emit.clone();
            readers.push(std::thread::spawn(move || read_lines(o, run, e)));
        }
        let emit = emit.clone();
        std::thread::spawn(move || {
            let status = child.wait();
            // 孫プロセスがパイプを持ち続けても固まらないよう、読み切りは短く待つ
            let until = Instant::now() + Duration::from_secs(2);
            for r in readers {
                while !r.is_finished() && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(10));
                }
                if r.is_finished() {
                    let _ = r.join();
                }
            }
            alive.store(false, Ordering::SeqCst);
            let code = status.ok().and_then(|s| s.code());
            emit(ServerMsg::Exited { run, code });
        });
    }

    /// 標準入力へ 1 行ずつ書く。
    pub fn write(&self, lines: &[String]) -> Result<(), String> {
        let Some(r) = self.cur.as_ref().filter(|_| self.alive()) else {
            return Err(crate::t!("proc.the_server_is_not"));
        };
        let mut g = r
            .stdin
            .lock()
            .map_err(|_| crate::t!("proc.stdin_is_unavailable").to_string())?;
        let Some(w) = g.as_mut() else {
            return Err(crate::t!("proc.stdin_is_closed"));
        };
        for l in lines {
            w.write_all(l.as_bytes())
                .and_then(|_| w.write_all(b"\n"))
                .map_err(|e| crate::i18n::tr_args("proc.cannot_send", &[("e", (e).to_string())]))?;
        }
        w.flush()
            .map_err(|e| crate::i18n::tr_args("proc.cannot_send", &[("e", (e).to_string())]))
    }

    /// プロセスグループごと強制終了する。
    pub fn kill(&mut self) {
        let Some(r) = self.cur.as_ref().filter(|_| self.alive()) else {
            return;
        };
        kill_group(r.pid);
    }

    /// 終了時の後始末: 生きていれば stop を送って待ち、時間切れなら強制終了する。
    /// 孤児プロセスを残さないための最後の砦。
    pub fn shutdown(&mut self, on_wait: &mut dyn FnMut(u64)) {
        let Some(r) = self.cur.as_ref().filter(|_| self.alive()) else {
            return;
        };
        let stop = r.stop_command.clone();
        let timeout = r.stop_timeout;
        let _ = self.write(&[stop]);
        let start = Instant::now();
        while self.alive() {
            let el = start.elapsed().as_secs();
            if el >= timeout {
                self.kill();
                // 死ぬのを少し待つ
                let until = Instant::now() + Duration::from_secs(3);
                while self.alive() && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(20));
                }
                break;
            }
            on_wait(timeout - el);
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    pub fn run_id(&self) -> Option<u64> {
        self.cur.as_ref().map(|r| r.run)
    }

    /// サーバー関連の副作用を実行する。対象外ならそのまま返す (実行したら None)。
    pub fn run_effect(&mut self, e: ShellEffect, emit: &Emit) -> Option<ShellEffect> {
        match e {
            ShellEffect::ServerStart { run, launch } => self.start(run, &launch, emit),
            ShellEffect::ServerWrite { lines } => {
                if let Err(err) = self.write(&lines) {
                    emit(ServerMsg::Notice { text: err });
                }
            }
            ShellEffect::ServerKill => self.kill(),
            ShellEffect::RconSend {
                op,
                port,
                password,
                lines,
            } => {
                let emit = emit.clone();
                std::thread::spawn(move || {
                    let result = run_commands(port, &password.0, &lines, Duration::from_secs(30));
                    emit(ServerMsg::Rcon { op, result });
                });
            }
            ShellEffect::LoadIds { dir, mc } => {
                let emit = emit.clone();
                std::thread::spawn(move || {
                    let ids = crate::completion::ids::load(&dir, mc.as_deref());
                    emit(ServerMsg::Ids(Box::new(ids)));
                });
            }
            ShellEffect::JavaCheck { java } => {
                let emit = emit.clone();
                std::thread::spawn(move || emit(ServerMsg::Java(java_version(&java))));
            }
            ShellEffect::TailLoad { generation, path } => {
                let emit = emit.clone();
                std::thread::spawn(move || {
                    let result = load(&path).map_err(|e| e.to_string());
                    emit(ServerMsg::TailLoaded { generation, result });
                });
            }
            ShellEffect::TailPoll { generation, state } => {
                let emit = emit.clone();
                std::thread::spawn(move || {
                    emit(ServerMsg::TailPolled {
                        generation,
                        poll: poll(&state),
                    });
                });
            }
            ShellEffect::Systemctl { op, spec, verb } => {
                let emit = emit.clone();
                std::thread::spawn(move || {
                    use crate::server::systemd as sd;
                    if verb == sd::Verb::Show {
                        emit(ServerMsg::SdStatus {
                            op,
                            result: sd::show(&spec),
                        });
                    } else {
                        emit(ServerMsg::SdDone {
                            op,
                            verb,
                            result: sd::run(&spec, verb).map(|_| ()),
                        });
                    }
                });
            }
            ShellEffect::SdDetect { dir, port } => {
                let emit = emit.clone();
                std::thread::spawn(move || {
                    emit(ServerMsg::SdDetected(crate::server::systemd::detect(
                        &dir, port,
                    )));
                });
            }
            ShellEffect::FifoWrite { path, lines } => {
                let emit = emit.clone();
                std::thread::spawn(move || {
                    if let Err(text) = crate::server::systemd::write_fifo(&path, &lines) {
                        emit(ServerMsg::Notice { text });
                    }
                });
            }
            ShellEffect::JournalStart { generation, spec } => {
                if let Some(old) = self.journal.take() {
                    old.store(true, Ordering::SeqCst);
                }
                let cancel = Arc::new(AtomicBool::new(false));
                self.journal = Some(cancel.clone());
                let emit = emit.clone();
                std::thread::spawn(move || {
                    let e2 = emit.clone();
                    let result =
                        crate::server::systemd::journal_follow(&spec, &cancel, move |text| {
                            e2(ServerMsg::Journal { generation, text })
                        });
                    if !cancel.load(Ordering::SeqCst) {
                        emit(ServerMsg::JournalEnded { generation, result });
                    }
                });
            }
            ShellEffect::JournalStop => {
                if let Some(old) = self.journal.take() {
                    old.store(true, Ordering::SeqCst);
                }
            }
            ShellEffect::Ping { op: _, req } => {
                let emit = emit.clone();
                std::thread::spawn(move || {
                    emit(ServerMsg::Ping(Box::new(crate::server::status::run_ping(
                        *req,
                    ))));
                });
            }
            ShellEffect::AddonHttp { epoch, id, req } => {
                let emit = emit.clone();
                std::thread::spawn(move || {
                    let res = crate::addon::io::http(req);
                    emit(ServerMsg::AddonHttp { epoch, id, res });
                });
            }
            ShellEffect::AddonExec {
                epoch,
                id,
                argv,
                cwd,
            } => {
                let (emit, children) = (emit.clone(), self.exec.clone());
                std::thread::spawn(move || {
                    use crate::addon::io;
                    let res = io::exec(&argv, &cwd, &children, io::EXEC_TIMEOUT);
                    emit(ServerMsg::AddonExec { epoch, id, res });
                });
            }
            ShellEffect::AddonInstall(job) => {
                let emit = emit.clone();
                std::thread::spawn(move || {
                    let done = crate::addon::install::run_job(*job);
                    emit(ServerMsg::AddonInstall(Box::new(done)));
                });
            }
            ShellEffect::Wget(start) => {
                let emit = emit.clone();
                std::thread::spawn(move || {
                    let id = start.id;
                    crate::wget::run(*start, |msg| {
                        emit(ServerMsg::Wget {
                            id,
                            msg: Box::new(msg),
                        });
                    });
                });
            }
            ShellEffect::AddonTail { epoch, path, tail } => {
                let emit = emit.clone();
                std::thread::spawn(move || {
                    let (tail, lines) = tail.poll(&path);
                    emit(ServerMsg::AddonTail { epoch, tail, lines });
                });
            }
            other => return Some(other),
        }
        None
    }
}

impl ProcManager {
    /// アドオンが起動して残っているプロセスを止める (終了時)。
    pub fn kill_exec(&self) {
        if let Ok(c) = self.exec.lock() {
            c.iter().for_each(|p| crate::addon::io::kill(*p));
        }
    }
}

/// `<java> -version` を実行してメジャーバージョンを得る。
pub fn java_version(java: &str) -> Result<(u32, String), String> {
    let out = Command::new(java)
        .arg("-version")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            crate::i18n::tr_args(
                "proc.cannot_run",
                &[("java", (java).to_string()), ("e", (e).to_string())],
            )
        })?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    let first = text.lines().next().unwrap_or("").trim().to_string();
    parse_java_major(&text)
        .map(|m| (m, first))
        .ok_or_else(|| crate::t!("proc.cannot_read_the_java").to_string())
}

#[cfg(unix)]
fn kill_group(pid: u32) {
    // 子は自分がリーダーのプロセスグループ。run.sh から起動された java も一緒に止める
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
        libc::kill(pid as i32, libc::SIGKILL);
    }
}

#[cfg(not(unix))]
fn kill_group(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// テスト・確認用: PID のプロセスが存在するか。
#[cfg(unix)]
pub fn pid_exists(pid: u32) -> bool {
    unsafe { libc::kill(pid as i32, 0) == 0 }
}
