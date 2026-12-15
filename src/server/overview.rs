//! 概要タブのデータ収集 (EULA・サイズ・クラッシュレポート・起動状態の推定)。

use std::fs;
use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::{Duration, SystemTime};

use super::{ServerInfo, detect};
use crate::server::props::Props;

/// サーバー起動中かの推定結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunStatus {
    /// `127.0.0.1:<port>` に接続できたか。
    pub port_open: bool,
    /// `session.lock` が他プロセスにロックされているか (判定できなければ None)。
    pub locked: Option<bool>,
}

impl RunStatus {
    pub fn running(&self) -> bool {
        self.port_open || self.locked == Some(true)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Eula {
    Accepted,
    NotAccepted,
    Missing,
}

#[derive(Debug, Clone)]
pub struct CrashReport {
    pub name: String,
    pub time: Option<SystemTime>,
}

/// すぐ分かる情報 (サイズ以外)。
#[derive(Debug, Clone)]
pub struct QuickInfo {
    pub server: ServerInfo,
    pub level_name: String,
    pub port: u16,
    pub eula: Eula,
    pub world_exists: bool,
    pub world_mtime: Option<SystemTime>,
    pub crash: Option<CrashReport>,
}

/// ディレクトリごとのサイズ (計算に時間がかかる)。
#[derive(Debug, Clone, Default)]
pub struct Sizes {
    pub world: Option<u64>,
    pub dirs: Vec<(String, u64)>,
}

pub fn read_eula(dir: &Path) -> Eula {
    let Ok(text) = fs::read_to_string(dir.join("eula.txt")) else {
        return Eula::Missing;
    };
    let mut accepted = false;
    for l in text.lines() {
        let l = l.trim();
        if l.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = l.split_once('=')
            && k.trim() == "eula"
        {
            accepted = v.trim().eq_ignore_ascii_case("true");
        }
    }
    if accepted {
        Eula::Accepted
    } else {
        Eula::NotAccepted
    }
}

/// `eula=true` を書く。他の行はそのまま保つ。ファイルが無ければ作る。
pub fn accept_eula(dir: &Path) -> std::io::Result<()> {
    let path = dir.join("eula.txt");
    let new = match fs::read_to_string(&path) {
        Ok(text) => {
            let mut done = false;
            let mut out = String::with_capacity(text.len() + 16);
            for seg in text.split_inclusive('\n') {
                let body = seg.trim_end_matches(['\n', '\r']);
                let eol = &seg[body.len()..];
                let t = body.trim_start();
                let is_eula = !t.starts_with('#')
                    && t.split_once('=').is_some_and(|(k, _)| k.trim() == "eula");
                if is_eula {
                    if !done {
                        out.push_str("eula=true");
                        out.push_str(if eol.is_empty() { "" } else { eol });
                        done = true;
                    }
                    // 重複した eula= 行は 1 つにまとめる
                } else {
                    out.push_str(seg);
                }
            }
            if !done {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str("eula=true\n");
            }
            out
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "eula=true\n".to_string(),
        Err(e) => return Err(e),
    };
    let tmp = dir.join("eula.txt.tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(new.as_bytes())?;
        f.sync_all()?;
    }
    fs::rename(&tmp, &path)
}

/// 最新のクラッシュレポート。
pub fn latest_crash(dir: &Path) -> Option<CrashReport> {
    let rd = fs::read_dir(dir.join("crash-reports")).ok()?;
    rd.flatten()
        .filter(|e| e.path().is_file())
        .map(|e| {
            let t = e.metadata().and_then(|m| m.modified()).ok();
            (e.file_name().to_string_lossy().into_owned(), t)
        })
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)))
        .map(|(name, time)| CrashReport { name, time })
}

/// server.properties から (level-name, server-port) を読む。
pub fn read_props_basics(dir: &Path) -> (String, u16) {
    let mut level = "world".to_string();
    let mut port = 25565u16;
    if let Ok(bytes) = fs::read(dir.join("server.properties")) {
        let p = Props::parse(&bytes);
        if let Some(v) = p.get("level-name")
            && !v.trim().is_empty()
        {
            level = v;
        }
        if let Some(v) = p.get("server-port")
            && let Ok(n) = v.trim().parse::<u16>()
        {
            port = n;
        }
    }
    (level, port)
}

pub fn gather_quick(dir: &Path) -> QuickInfo {
    let (level_name, port) = read_props_basics(dir);
    let wd = dir.join(&level_name);
    let meta = fs::metadata(&wd).ok();
    QuickInfo {
        server: detect(dir),
        eula: read_eula(dir),
        world_exists: meta.as_ref().is_some_and(|m| m.is_dir()),
        world_mtime: meta.and_then(|m| m.modified().ok()),
        crash: latest_crash(dir),
        level_name,
        port,
    }
}

/// ディレクトリの合計サイズ (シンボリックリンクは辿らない)。
pub fn dir_size(path: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() {
                total += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    total
}

/// 表示対象のトップレベルディレクトリ名。
pub fn size_targets(level: &str) -> Vec<String> {
    vec![
        level.to_string(),
        format!("{level}_nether"),
        format!("{level}_the_end"),
        "mods".into(),
        "plugins".into(),
        "config".into(),
        "logs".into(),
        "crash-reports".into(),
        "mods_backup".into(),
        "plugins_backup".into(),
    ]
}

pub fn compute_sizes(dir: &Path, level: &str) -> Sizes {
    let mut s = Sizes::default();
    for name in size_targets(level) {
        let p = dir.join(&name);
        if p.is_dir() {
            let n = dir_size(&p);
            if name == level {
                s.world = Some(n);
            }
            s.dirs.push((name, n));
        }
    }
    s
}

/// `127.0.0.1:port` への接続と `session.lock` から起動状態を推定する。
pub fn probe_status(dir: &Path, level: &str, port: u16) -> RunStatus {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let port_open = TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok();
    RunStatus {
        port_open,
        locked: lock_held(&dir.join(level).join("session.lock")),
    }
}

/// ファイルが他プロセスにロックされているか。ロックは保持しない。
#[cfg(unix)]
pub fn lock_held(path: &Path) -> Option<bool> {
    use std::os::unix::io::AsRawFd;
    let f = fs::OpenOptions::new().read(true).open(path).ok()?;
    // Java の FileChannel.tryLock は fcntl の書き込みロック。F_GETLK で衝突を問い合わせる
    // (flock とは別系統なので std の try_lock では検出できない)。
    let mut fl: libc::flock = unsafe { std::mem::zeroed() };
    fl.l_type = libc::F_WRLCK as _;
    fl.l_whence = libc::SEEK_SET as _;
    fl.l_start = 0;
    fl.l_len = 0;
    let r = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETLK, &mut fl) };
    if r != 0 {
        return None;
    }
    // F_UNLCK は Linux では c_int、macOS では c_short なので l_type の型に揃えて比べる。
    let unlocked: libc::c_short = libc::F_UNLCK as _;
    Some(fl.l_type != unlocked)
}

#[cfg(not(unix))]
pub fn lock_held(path: &Path) -> Option<bool> {
    let f = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .ok()?;
    match f.try_lock() {
        Ok(()) => {
            let _ = f.unlock();
            Some(false)
        }
        Err(std::fs::TryLockError::WouldBlock) => Some(true),
        Err(_) => None,
    }
}

/// 概要タブが保持するデータ。
#[derive(Debug, Clone, Default)]
pub struct OverviewData {
    pub quick: Option<QuickInfo>,
    /// None なら計算中。
    pub sizes: Option<Sizes>,
    pub status: Option<RunStatus>,
}
