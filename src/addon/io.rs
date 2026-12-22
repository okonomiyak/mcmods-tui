//! アドオンの `mcsrv.http` と `mcsrv.exec` の実行 (専用スレッドで呼ぶ)。

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::api::{ExecRes, HttpReq, HttpRes, MAX_BODY};

pub const HTTP_TIMEOUT: u64 = 10;
pub const EXEC_TIMEOUT: Duration = Duration::from_secs(60);
/// `exec` の標準出力・標準エラーそれぞれの上限。
pub const EXEC_OUTPUT: usize = 64 * 1024;

fn failed(e: impl std::fmt::Display) -> HttpRes {
    HttpRes {
        error: Some(e.to_string()),
        ..Default::default()
    }
}

async fn request(req: HttpReq) -> HttpRes {
    let client = match crate::api::build_client_with_timeout(&req.url, HTTP_TIMEOUT) {
        Ok(c) => c,
        Err(e) => return failed(e),
    };
    let Ok(method) = reqwest::Method::from_bytes(req.method.as_bytes()) else {
        return failed(crate::t!("addon.err.method"));
    };
    let mut b = client.request(method, &req.url);
    for (k, v) in &req.headers {
        b = b.header(k, v);
    }
    if let Some(body) = req.body {
        b = b.body(body);
    }
    let mut r = match b.send().await {
        Ok(r) => r,
        // URL (トークンを含むことがある) は表示しない
        Err(e) => return failed(e.without_url()),
    };
    let status = r.status().as_u16();
    let mut body = Vec::new();
    loop {
        match r.chunk().await {
            Ok(Some(c)) => {
                if body.len() + c.len() > MAX_BODY {
                    return HttpRes {
                        status,
                        error: Some(crate::t!("addon.err.body_big")),
                        ..Default::default()
                    };
                }
                body.extend_from_slice(&c);
            }
            Ok(None) => break,
            Err(e) => return failed(e.without_url()),
        }
    }
    HttpRes {
        ok: (200..300).contains(&status),
        status,
        body: String::from_utf8_lossy(&body).into_owned(),
        error: None,
    }
}

pub fn http(req: HttpReq) -> HttpRes {
    match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt.block_on(request(req)),
        Err(e) => failed(e),
    }
}

/// 実行中の `exec` のプロセス (終了時に止める)。
pub type Children = Arc<Mutex<HashSet<u32>>>;

pub fn kill(pid: u32) {
    #[cfg(unix)]
    // SAFETY: シグナル送信のみ。子はプロセスグループのリーダー
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
        libc::kill(pid as i32, libc::SIGKILL);
    }
    #[cfg(not(unix))]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// 上限まで取り、残りは読み捨てる (子が詰まらないように)。
fn drain(mut r: impl Read + Send + 'static) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut buf = [0u8; 8192];
        while let Ok(n) = r.read(&mut buf) {
            if n == 0 {
                break;
            }
            let room = EXEC_OUTPUT.saturating_sub(out.len());
            out.extend_from_slice(&buf[..n.min(room)]);
        }
        let _ = tx.send(out);
    });
    rx
}

/// シェルを介さずに実行する。標準入力は空。
pub fn exec(argv: &[String], cwd: &Path, children: &Children, timeout: Duration) -> ExecRes {
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return ExecRes {
                error: Some(e.to_string()),
                ..Default::default()
            };
        }
    };
    let pid = child.id();
    if let Ok(mut c) = children.lock() {
        c.insert(pid);
    }
    let out = child.stdout.take().map(drain);
    let err = child.stderr.take().map(drain);
    let start = Instant::now();
    let mut error = None;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() >= timeout => {
                kill(pid);
                error = Some(crate::t!("addon.err.timeout", secs = timeout.as_secs()));
                break child.wait().ok();
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => {
                error = Some(e.to_string());
                kill(pid);
                break child.wait().ok();
            }
        }
    };
    // 孫がパイプを持ったままなら、まとめて止める
    let take = |rx: Option<mpsc::Receiver<Vec<u8>>>| {
        let Some(rx) = rx else {
            return String::new();
        };
        let bytes = rx.recv_timeout(Duration::from_secs(1)).unwrap_or_else(|_| {
            kill(pid);
            rx.recv_timeout(Duration::from_secs(1)).unwrap_or_default()
        });
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let (stdout, stderr) = (take(out), take(err));
    if let Ok(mut c) = children.lock() {
        c.remove(&pid);
    }
    let code = status.and_then(|s| s.code());
    ExecRes {
        ok: error.is_none() && status.is_some_and(|s| s.success()),
        code,
        stdout,
        stderr,
        error,
    }
}
