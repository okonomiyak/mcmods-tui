//! systemd 連携 (ユニットの検出・`systemctl` の実行・状態の取得・FIFO・journal)。
//!
//! 外部プログラムは `systemctl_path` / `journalctl_path` (または環境変数
//! `MCSRV_SYSTEMCTL` / `MCSRV_JOURNALCTL`) で差し替えられる (テスト用)。
//! パスワードは一切聞かない (`sudo -n`、`--no-ask-password`、標準入力は /dev/null)。

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::launch::LaunchConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    System,
    User,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Scope::System => "system",
            Scope::User => "user",
        }
    }
}

/// `systemctl` を呼ぶための情報。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdSpec {
    pub unit: String,
    pub scope: Scope,
    pub sudo: bool,
    pub systemctl: String,
    pub journalctl: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Show,
    Start,
    Stop,
    Restart,
    Kill,
}

impl Verb {
    pub fn word(self) -> &'static str {
        match self {
            Verb::Show => "show",
            Verb::Start => "start",
            Verb::Stop => "stop",
            Verb::Restart => "restart",
            Verb::Kill => "kill",
        }
    }
}

/// どこからユニットが決まったか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Config,
    Detected,
}

/// `mcsrv-tui.toml` の systemd 関連の設定。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SdConfig {
    pub unit: Option<String>,
    pub scope: Scope,
    pub sudo: bool,
    pub journal: bool,
    pub fifo: Option<PathBuf>,
    pub systemctl: String,
    pub journalctl: String,
}

impl SdConfig {
    pub fn from_launch(cfg: &LaunchConfig, dir: &Path) -> Self {
        let env = |k: &str| std::env::var(k).ok().filter(|s| !s.trim().is_empty());
        let trimmed = |o: &Option<String>| {
            o.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        SdConfig {
            unit: trimmed(&cfg.systemd_unit).filter(|u| !u.starts_with('-')),
            scope: match trimmed(&cfg.systemd_scope).as_deref() {
                Some(s) if s.eq_ignore_ascii_case("user") => Scope::User,
                _ => Scope::System,
            },
            sudo: cfg.systemd_sudo,
            journal: trimmed(&cfg.console).is_some_and(|c| c.eq_ignore_ascii_case("journal")),
            fifo: trimmed(&cfg.stdin_fifo).map(|p| {
                let p = PathBuf::from(p);
                if p.is_absolute() { p } else { dir.join(p) }
            }),
            systemctl: trimmed(&cfg.systemctl_path)
                .or_else(|| env("MCSRV_SYSTEMCTL"))
                .unwrap_or_else(|| "systemctl".into()),
            journalctl: trimmed(&cfg.journalctl_path)
                .or_else(|| env("MCSRV_JOURNALCTL"))
                .unwrap_or_else(|| "journalctl".into()),
        }
    }

    pub fn spec(&self, unit: &str, scope: Scope) -> SdSpec {
        SdSpec {
            unit: unit.to_string(),
            scope,
            sudo: self.sudo,
            systemctl: self.systemctl.clone(),
            journalctl: self.journalctl.clone(),
        }
    }
}

// ---------- コマンドの組み立て ----------

impl SdSpec {
    /// `systemctl` の引数 (プログラム名を除く)。
    fn systemctl_args(&self, verb: Verb) -> Vec<String> {
        let mut a: Vec<String> = Vec::new();
        if self.scope == Scope::User {
            a.push("--user".into());
        }
        a.push("--no-ask-password".into());
        match verb {
            Verb::Show => {
                a.extend(["show", "-p", SHOW_PROPS].map(String::from));
            }
            Verb::Kill => {
                a.extend(["kill", "-s", "SIGKILL"].map(String::from));
            }
            v => a.push(v.word().into()),
        }
        a.push(self.unit.clone());
        a
    }

    /// sudo を通すか。`show` は権限が要らないので、数秒ごとの状態取得で sudo を
    /// 呼ばない (sudo のログが埋まるのと、sudoers に show を書かずに済むように)。
    fn uses_sudo(&self, verb: Verb) -> bool {
        self.sudo && self.scope == Scope::System && !matches!(verb, Verb::Show)
    }

    /// 実際に実行するコマンド (`sudo -n` を使うときは sudo が先頭)。
    pub fn command(&self, verb: Verb) -> Command {
        let args = self.systemctl_args(verb);
        let mut cmd = if self.uses_sudo(verb) {
            let mut c = Command::new("sudo");
            c.arg("-n").arg(&self.systemctl);
            c
        } else {
            Command::new(&self.systemctl)
        };
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    /// 表示用のコマンド文字列。
    pub fn display(&self, verb: Verb) -> String {
        let mut s = String::new();
        if self.uses_sudo(verb) {
            s.push_str("sudo -n ");
        }
        s.push_str("systemctl ");
        if self.scope == Scope::User {
            s.push_str("--user ");
        }
        match verb {
            Verb::Kill => s.push_str("kill -s SIGKILL"),
            v => s.push_str(v.word()),
        }
        s.push(' ');
        s.push_str(&self.unit);
        s
    }
}

const SHOW_PROPS: &str = "LoadState,ActiveState,SubState,MainPID,ActiveEnterTimestamp,ActiveEnterTimestampMonotonic,NRestarts,Result,Restart";

/// 認証・権限のエラーか (sudo -n のパスワード要求、polkit の認証要求など)。
pub fn is_auth_error(stderr: &str) -> bool {
    let l = stderr.to_ascii_lowercase();
    l.contains("a password is required")
        || l.contains("a terminal is required")
        || l.contains("interactive authentication required")
        || l.contains("access denied")
        || l.contains("authentication is required")
        || l.contains("not in the sudoers")
}

/// コマンドを実行して標準出力を返す。失敗は表示用の文を返す。
pub fn run(spec: &SdSpec, verb: Verb) -> Result<String, String> {
    let prog = if spec.uses_sudo(verb) {
        "sudo"
    } else {
        spec.systemctl.as_str()
    };
    let out = spec.command(verb).output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            crate::t!("sd.no_systemctl", path = prog)
        } else {
            crate::t!("sd.cannot_run", path = prog, e = e)
        }
    })?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        return Ok(stdout);
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let err = if err.is_empty() {
        stdout.trim().to_string()
    } else {
        err
    };
    if is_auth_error(&err) {
        return Err(crate::t!("sd.auth", detail = first_line(&err)));
    }
    Err(first_lines(&err, 3))
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").trim().to_string()
}

fn first_lines(s: &str, n: usize) -> String {
    s.lines().take(n).collect::<Vec<_>>().join(" / ")
}

// ---------- 状態 ----------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UnitStatus {
    pub load_state: String,
    pub active: String,
    pub sub: String,
    pub main_pid: u32,
    pub enter_timestamp: String,
    pub restarts: Option<u32>,
    pub result: String,
    pub restart: String,
    /// 起動してからの秒数 (取得時点)。
    pub uptime_secs: Option<u64>,
}

impl UnitStatus {
    pub fn is_active(&self) -> bool {
        self.active == "active"
    }

    /// 自動再起動する設定か (`Restart=always` / `on-failure` など)。
    pub fn auto_restarts(&self) -> bool {
        matches!(
            self.restart.as_str(),
            "always" | "on-failure" | "on-success" | "on-abnormal" | "on-abort" | "on-watchdog"
        )
    }
}

/// `systemctl show` の `Key=Value` 出力を読む。
pub fn parse_show(text: &str) -> UnitStatus {
    let mut s = UnitStatus::default();
    let mut mono: Option<u64> = None;
    for l in text.lines() {
        let Some((k, v)) = l.split_once('=') else {
            continue;
        };
        let v = v.trim();
        match k.trim() {
            "LoadState" => s.load_state = v.to_string(),
            "ActiveState" => s.active = v.to_string(),
            "SubState" => s.sub = v.to_string(),
            "MainPID" => s.main_pid = v.parse().unwrap_or(0),
            "ActiveEnterTimestamp" => s.enter_timestamp = v.to_string(),
            "ActiveEnterTimestampMonotonic" => mono = v.parse().ok(),
            "NRestarts" => s.restarts = v.parse().ok(),
            "Result" => s.result = v.to_string(),
            "Restart" => s.restart = v.to_string(),
            _ => {}
        }
    }
    if s.is_active()
        && let Some(m) = mono.filter(|m| *m > 0)
        && let Some(now) = monotonic_us()
    {
        s.uptime_secs = Some(now.saturating_sub(m) / 1_000_000);
    }
    s
}

#[cfg(unix)]
fn monotonic_us() -> Option<u64> {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let r = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    (r == 0).then(|| ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1000)
}

#[cfg(not(unix))]
fn monotonic_us() -> Option<u64> {
    None
}

/// `systemctl show` を実行して読む。ユニットが無ければエラー。
pub fn show(spec: &SdSpec) -> Result<UnitStatus, String> {
    let text = run(spec, Verb::Show)?;
    let st = parse_show(&text);
    if st.load_state == "not-found" {
        return Err(crate::t!("sd.not_found", unit = spec.unit.as_str()));
    }
    Ok(st)
}

// ---------- 自動検出 ----------

/// `/proc/<pid>/cgroup` の内容からユニットと scope を取り出す。
pub fn parse_cgroup(text: &str) -> Option<(String, Scope)> {
    for line in text.lines() {
        // v2: `0::/path`、v1: `1:name=systemd:/path`
        let mut it = line.splitn(3, ':');
        let (_, ctrl, path) = (it.next()?, it.next()?, it.next()?);
        if !(ctrl.is_empty() || ctrl == "name=systemd") {
            continue;
        }
        let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        let user = segs
            .iter()
            .any(|s| s.starts_with("user@") && s.ends_with(".service"));
        let unit = segs
            .iter()
            .rev()
            .find(|s| s.ends_with(".service") && !s.starts_with("user@"));
        if let Some(u) = unit {
            let scope = if user { Scope::User } else { Scope::System };
            return Some(((*u).to_string(), scope));
        }
    }
    None
}

/// サーバーのプロセス (cwd がサーバーのフォルダ、またはポートを待ち受けている) を探し、
/// 所属する systemd ユニットを返す。Linux 以外では常に None。
pub fn detect(dir: &Path, port: u16) -> Option<(String, Scope)> {
    #[cfg(target_os = "linux")]
    {
        detect_in(Path::new("/proc"), dir, port)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (dir, port);
        None
    }
}

/// `proc` は `/proc` (テストでは偽物を渡せる)。
pub fn detect_in(proc: &Path, dir: &Path, port: u16) -> Option<(String, Scope)> {
    let want = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let pids: Vec<(String, PathBuf)> = std::fs::read_dir(proc)
        .ok()?
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .bytes()
                .all(|b| b.is_ascii_digit())
        })
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    let unit_of = |p: &Path| {
        std::fs::read_to_string(p.join("cgroup"))
            .ok()
            .and_then(|t| parse_cgroup(&t))
    };
    // 1) cwd がサーバーのフォルダのプロセス
    for (_, p) in &pids {
        let Ok(cwd) = std::fs::read_link(p.join("cwd")) else {
            continue;
        };
        if cwd == want
            && let Some(u) = unit_of(p)
        {
            return Some(u);
        }
    }
    // 2) ポートを待ち受けているプロセス
    let inodes = listening_inodes(proc, port);
    if inodes.is_empty() {
        return None;
    }
    for (_, p) in &pids {
        let Ok(fds) = std::fs::read_dir(p.join("fd")) else {
            continue;
        };
        let owns = fds.flatten().any(|f| {
            std::fs::read_link(f.path())
                .ok()
                .and_then(|l| l.to_str().map(str::to_string))
                .is_some_and(|l| {
                    l.strip_prefix("socket:[")
                        .and_then(|r| r.strip_suffix(']'))
                        .is_some_and(|i| inodes.iter().any(|n| n == i))
                })
        });
        if owns && let Some(u) = unit_of(p) {
            return Some(u);
        }
    }
    None
}

/// `/proc/net/tcp{,6}` から、指定ポートで LISTEN しているソケットの inode。
fn listening_inodes(proc: &Path, port: u16) -> Vec<String> {
    let mut v = Vec::new();
    for f in ["net/tcp", "net/tcp6"] {
        let Ok(text) = std::fs::read_to_string(proc.join(f)) else {
            continue;
        };
        for l in text.lines().skip(1) {
            let c: Vec<&str> = l.split_whitespace().collect();
            if c.len() > 9
                && c[3] == "0A"
                && c[1]
                    .rsplit_once(':')
                    .and_then(|(_, p)| u16::from_str_radix(p, 16).ok())
                    == Some(port)
            {
                v.push(c[9].to_string());
            }
        }
    }
    v
}

// ---------- FIFO ----------

#[cfg(unix)]
pub fn is_fifo(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    std::fs::metadata(path).is_ok_and(|m| m.file_type().is_fifo())
}

#[cfg(not(unix))]
pub fn is_fifo(_path: &Path) -> bool {
    false
}

/// FIFO へ 1 行ずつ書く。ブロックしない (読み手がいなければエラー)。
#[cfg(unix)]
pub fn write_fifo(path: &Path, lines: &[String]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| {
            if e.raw_os_error() == Some(libc::ENXIO) {
                crate::t!("sd.fifo_no_reader", path = path.display())
            } else {
                crate::t!("sd.fifo_open", path = path.display(), e = e)
            }
        })?;
    for l in lines {
        let mut buf = l.clone().into_bytes();
        buf.push(b'\n');
        f.write_all(&buf).map_err(|e| {
            if e.kind() == std::io::ErrorKind::WouldBlock {
                crate::t!("sd.fifo_full", path = path.display())
            } else {
                crate::t!("sd.fifo_write", path = path.display(), e = e)
            }
        })?;
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn write_fifo(path: &Path, _lines: &[String]) -> Result<(), String> {
    Err(crate::t!(
        "sd.fifo_open",
        path = path.display(),
        e = "unsupported"
    ))
}

// ---------- journal ----------

/// `journalctl -u <unit> -f -n 200 -o cat` を実行し、1 行ずつ渡す。
/// `cancel` が立つと止める。journalctl が失敗したら標準エラーの内容を返す。
#[cfg(unix)]
pub fn journal_follow(
    spec: &SdSpec,
    cancel: &Arc<AtomicBool>,
    mut on_line: impl FnMut(String),
) -> Result<(), String> {
    let mut cmd = Command::new(&spec.journalctl);
    if spec.scope == Scope::User {
        cmd.arg("--user");
    }
    cmd.args([
        "-u",
        &spec.unit,
        "-f",
        "-n",
        "200",
        "-o",
        "cat",
        "--no-pager",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            crate::t!("sd.no_journalctl", path = spec.journalctl.as_str())
        } else {
            crate::t!("sd.cannot_run", path = spec.journalctl.as_str(), e = e)
        }
    })?;
    let pid = child.id();
    let done = Arc::new(AtomicBool::new(false));
    let watch_done = done.clone();
    // 読み取りで止まっていても中断できるよう、見張りが子を止める
    let cancelled = Arc::new(AtomicBool::new(false));
    let c2 = cancelled.clone();
    let cancel = cancel.clone();
    let watcher = std::thread::spawn(move || {
        while !watch_done.load(Ordering::SeqCst) {
            if cancel.load(Ordering::SeqCst) {
                c2.store(true, Ordering::SeqCst);
                unsafe { libc::kill(pid as i32, libc::SIGTERM) };
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    });
    if let Some(out) = child.stdout.take() {
        for l in BufReader::new(out).lines() {
            match l {
                Ok(l) => on_line(l),
                Err(_) => break,
            }
        }
    }
    let status = child.wait();
    done.store(true, Ordering::SeqCst);
    let _ = watcher.join();
    if cancelled.load(Ordering::SeqCst) {
        return Ok(());
    }
    let mut err = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = e.read_to_string(&mut err);
    }
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => {
            let e = first_lines(err.trim(), 3);
            Err(if e.is_empty() {
                crate::t!("sd.journal_exit", code = s)
            } else {
                e
            })
        }
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(not(unix))]
pub fn journal_follow(
    spec: &SdSpec,
    _cancel: &Arc<AtomicBool>,
    _on_line: impl FnMut(String),
) -> Result<(), String> {
    Err(crate::t!(
        "sd.no_journalctl",
        path = spec.journalctl.as_str()
    ))
}

/// 表示用: 稼働時間 (hh:mm:ss)。
pub fn fmt_uptime(secs: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}
