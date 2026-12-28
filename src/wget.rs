//! `:wget` — URL からサーバーのフォルダへファイルを落とす。
//!
//! ここは検査と通信。確認・置き換え・表示は `shell::wget`。
//! 通信は専用のスレッドで行い、応答ヘッダーを受け取ったところで止まって
//! 利用者の返事 ([`Cmd`]) を待つ。本文はその後でしか読まない。
//! 画面やログに出す URL にはクエリを含めない (トークンが入ることがある)。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::Url;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::fsname::safe_segment;

pub const MAX_SIZE: u64 = 2 << 30;
const MAX_REDIRECTS: usize = 5;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

/// URL を検査する (http / https のみ。ユーザー名やパスワード入りは不可)。
pub fn validate_url(s: &str) -> Result<Url, String> {
    // 解析エラーの文には入力を含めない
    let url = Url::parse(s).map_err(|_| crate::t!("wget.err.url"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(crate::t!("wget.err.url"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(crate::t!("wget.err.userinfo"));
    }
    let host = url.host_str().unwrap_or("").trim_end_matches('.');
    let host = host.strip_prefix("www.").unwrap_or(host);
    if matches!(
        host,
        "modrinth.com" | "curseforge.com" | "minecraft.curseforge.com"
    ) && !url.path().starts_with("/api/")
    {
        return Err(crate::t!("wget.err.page_url"));
    }
    Ok(url)
}

/// `host` または `host:port`。
pub fn host_of(url: &Url) -> String {
    let h = url.host_str().unwrap_or("");
    match url.port() {
        Some(p) => format!("{h}:{p}"),
        None => h.to_string(),
    }
}

/// 表示用の URL (クエリとフラグメントは除く)。
pub fn show_url(url: &Url) -> String {
    format!("{}://{}{}", url.scheme(), host_of(url), url.path())
}

fn percent_decode(s: &[u8]) -> Vec<u8> {
    let hex = |b: u8| (b as char).to_digit(16);
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'%'
            && i + 2 < s.len()
            && let (Some(a), Some(b)) = (hex(s[i + 1]), hex(s[i + 2]))
        {
            out.push((a * 16 + b) as u8);
            i += 3;
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    out
}

/// サーバーが指定してきた名前として使ってよいか (隠しファイルや紛らわしい文字は不可)。
pub fn usable_name(s: &str) -> bool {
    safe_segment(s) && !s.starts_with('.') && crate::addon::install::clean(s) == s
}

/// `Content-Disposition` の名前の候補 (`filename*` が先)。
pub fn disposition_names(value: &str) -> Vec<String> {
    // 引用符の中の ";" では区切らない
    let mut parts = Vec::new();
    let (mut cur, mut quoted, mut escaped) = (String::new(), false, false);
    for c in value.chars() {
        if escaped {
            escaped = false;
            cur.push(c);
        } else if quoted && c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
        } else if c == ';' && !quoted {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    parts.push(cur);
    let mut extended = None;
    let mut plain = None;
    for p in &parts {
        let Some((k, v)) = p.split_once('=') else {
            continue;
        };
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "filename*" => {
                let mut it = v.splitn(3, '\'');
                if let (Some(charset), Some(_), Some(enc)) = (it.next(), it.next(), it.next()) {
                    let bytes = percent_decode(enc.as_bytes());
                    extended = if charset.eq_ignore_ascii_case("utf-8") {
                        String::from_utf8(bytes).ok()
                    } else if charset.eq_ignore_ascii_case("iso-8859-1") {
                        Some(bytes.into_iter().map(char::from).collect())
                    } else {
                        None
                    };
                }
            }
            "filename" => plain = Some(v.to_string()),
            _ => {}
        }
    }
    extended.into_iter().chain(plain).collect()
}

/// URL の最後の部分 (パーセント符号を戻す)。
pub fn url_name(url: &Url) -> Option<String> {
    let last = url.path_segments()?.next_back()?;
    String::from_utf8(percent_decode(last.as_bytes())).ok()
}

/// 保存する名前: `Content-Disposition`、なければ最後の URL。
pub fn file_name(disposition: Option<&str>, url: &Url) -> Option<String> {
    disposition
        .map(disposition_names)
        .unwrap_or_default()
        .into_iter()
        .chain(url_name(url))
        .find(|n| usable_name(n))
}

/// `path` のうち実在する部分が、リンクをたどっても `root` の中にあるか。
pub fn inside(root: &Path, path: &Path) -> bool {
    let Ok(root_real) = std::fs::canonicalize(root) else {
        return false;
    };
    let Ok(rest) = path.strip_prefix(root) else {
        return false;
    };
    let mut cur = root.to_path_buf();
    for c in rest.components() {
        cur.push(c);
        if std::fs::symlink_metadata(&cur).is_err() {
            return true;
        }
        match std::fs::canonicalize(&cur) {
            Ok(real) if real.starts_with(&root_real) => {}
            // 行き先のないリンクも外とみなす
            _ => return false,
        }
    }
    true
}

/// 指定された保存先を (フォルダ, ファイル名) にする。`root` の外は指定できない。
pub fn parse_dest(root: &Path, dest: &str) -> Result<(PathBuf, Option<String>), String> {
    let bad = || crate::t!("wget.err.dest", dest = crate::addon::install::clean(dest));
    // Windows では "\" も区切り
    let norm = if cfg!(windows) {
        dest.replace('\\', "/")
    } else {
        dest.to_string()
    };
    let b = norm.as_bytes();
    if norm.starts_with(['/', '\\']) || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
    {
        return Err(bad());
    }
    let parts: Vec<&str> = norm
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    if parts.iter().any(|p| !safe_segment(p)) {
        return Err(bad());
    }
    let full = parts.iter().fold(root.to_path_buf(), |p, s| p.join(s));
    if !inside(root, &full) {
        return Err(bad());
    }
    let into = norm.ends_with('/') || parts.is_empty() || full.is_dir();
    Ok(match parts.last() {
        Some(name) if !into => (
            full.parent().map(Path::to_path_buf).ok_or_else(bad)?,
            Some(name.to_string()),
        ),
        _ => (full, None),
    })
}

// ---------- 通信 ----------

/// 利用者の返事。
#[derive(Debug)]
pub enum Cmd {
    /// `dir/name` に向けて本文を受け取る。`archive` なら zip の形式を確かめる。
    Go {
        dir: PathBuf,
        name: String,
        archive: bool,
    },
    Cancel,
}

#[derive(Debug, Clone)]
pub struct Head {
    /// 転送後の URL。
    pub url: Url,
    pub disposition: Option<String>,
    pub length: Option<u64>,
}

#[derive(Debug)]
pub struct Fetched {
    /// 受け取りが終わった一時ファイル (置き換えは呼び出し側)。
    pub part: PathBuf,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug)]
pub enum Msg {
    Head(Result<Head, String>),
    Progress { received: u64, speed: u64 },
    Done(Result<Fetched, String>),
}

type PartSlot = Arc<Mutex<Option<PathBuf>>>;

fn slot(p: &PartSlot) -> std::sync::MutexGuard<'_, Option<PathBuf>> {
    p.lock().unwrap_or_else(|e| e.into_inner())
}

/// 画面側が持つ取っ手。手放すと中止して、自分の `.part` を消す。
#[derive(Debug)]
pub struct Job {
    cmd: UnboundedSender<Cmd>,
    finished: std::sync::mpsc::Receiver<()>,
    part: PartSlot,
}

impl Job {
    pub fn send(&self, c: Cmd) {
        let _ = self.cmd.send(c);
    }

    /// 一時ファイルを移し終えたので、もう消さない。
    pub fn keep(&self) {
        slot(&self.part).take();
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = self.cmd.send(Cmd::Cancel);
        // スレッドが終わる (送り側が閉じる) のを待つ
        let _ = self.finished.recv_timeout(Duration::from_secs(5));
        if let Some(p) = slot(&self.part).take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// スレッドに渡すもの。
#[derive(Debug)]
pub struct Start {
    pub id: u64,
    url: Url,
    cmd: UnboundedReceiver<Cmd>,
    finished: std::sync::mpsc::Sender<()>,
    part: PartSlot,
}

pub fn job(id: u64, url: Url) -> (Job, Start) {
    let (tx, rx) = unbounded_channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let part = PartSlot::default();
    (
        Job {
            cmd: tx,
            finished: done_rx,
            part: part.clone(),
        },
        Start {
            id,
            url,
            cmd: rx,
            finished: done_tx,
            part,
        },
    )
}

/// エラーの文 (URL は含めない)。
fn describe(e: reqwest::Error) -> String {
    let e = e.without_url();
    let mut cause: &dyn std::error::Error = &e;
    while let Some(c) = cause.source() {
        cause = c;
    }
    let cause = crate::addon::install::clean(&cause.to_string());
    crate::t!("wget.err.network", e = cause)
}

async fn request(url: Url) -> Result<reqwest::Response, String> {
    let refused: Arc<Mutex<Option<String>>> = Default::default();
    let why = refused.clone();
    let redirect = reqwest::redirect::Policy::custom(move |a| {
        let prev_https = a.previous().last().is_some_and(|u| u.scheme() == "https");
        let next = a.url();
        let reason = if a.previous().len() > MAX_REDIRECTS {
            Some(crate::t!("wget.err.redirects", n = MAX_REDIRECTS))
        } else if prev_https && next.scheme() != "https" {
            Some(crate::t!("wget.err.downgrade"))
        } else if !matches!(next.scheme(), "http" | "https")
            || !next.username().is_empty()
            || next.password().is_some()
        {
            Some(crate::t!("wget.err.redirect_url"))
        } else {
            None
        };
        match reason {
            Some(r) => {
                *why.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
                a.error("refused")
            }
            None => a.follow(),
        }
    });
    let mut b = reqwest::Client::builder()
        .user_agent(crate::api::user_agent())
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(STALL_TIMEOUT)
        .referer(false)
        .redirect(redirect);
    if matches!(url.host_str(), Some("127.0.0.1" | "localhost")) {
        b = b.no_proxy();
    }
    let r = b.build().map_err(describe)?.get(url).send().await;
    let r = r.map_err(|e| {
        let why = refused.lock().unwrap_or_else(|e| e.into_inner()).take();
        why.unwrap_or_else(|| describe(e))
    })?;
    if r.status() != reqwest::StatusCode::OK {
        return Err(crate::t!("wget.err.status", status = r.status().as_u16()));
    }
    Ok(r)
}

fn head_of(r: &reqwest::Response) -> Result<Head, String> {
    let length = r.content_length();
    if length.is_some_and(|l| l > MAX_SIZE) {
        return Err(crate::t!("wget.err.too_big"));
    }
    Ok(Head {
        url: r.url().clone(),
        disposition: r
            .headers()
            .get(reqwest::header::CONTENT_DISPOSITION)
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned()),
        length,
    })
}

fn looks_like_html(head: &[u8]) -> bool {
    let s = String::from_utf8_lossy(head);
    let s = s.trim_start_matches('\u{feff}').trim_start();
    let s = s.to_ascii_lowercase();
    s.starts_with("<!doctype html") || s.starts_with("<html") || s.starts_with("<!--")
}

fn check_archive(head: &[u8]) -> Result<(), String> {
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        Ok(())
    } else if looks_like_html(head) {
        Err(crate::t!("wget.err.web_page"))
    } else {
        Err(crate::t!("wget.err.not_zip"))
    }
}

/// まだない `<name>.part` を作る (他のものには触れない)。
fn create_part(dir: &Path, name: &str) -> std::io::Result<(PathBuf, std::fs::File)> {
    let mut last = None;
    for n in 1..100 {
        let p = dir.join(if n == 1 {
            format!("{name}.part")
        } else {
            format!("{name}.{n}.part")
        });
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
        {
            Ok(f) => return Ok((p, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::ErrorKind::AlreadyExists.into()))
}

struct Body<'a> {
    part: &'a PartSlot,
    emit: &'a dyn Fn(Msg),
}

impl Body<'_> {
    async fn receive(
        &self,
        mut r: reqwest::Response,
        cmd: &mut UnboundedReceiver<Cmd>,
        dir: &Path,
        name: &str,
        archive: bool,
    ) -> Result<Option<Fetched>, String> {
        let write = |e: std::io::Error| crate::t!("wget.err.write", e = e);
        let length = r.content_length();
        let (path, mut file) = create_part(dir, name).map_err(write)?;
        *slot(self.part) = Some(path.clone());
        let started = Instant::now();
        let mut shown = started;
        let mut size = 0u64;
        let mut sha = Sha256::new();
        let mut head: Vec<u8> = Vec::new();
        let mut checked = !archive;
        loop {
            let chunk = tokio::select! {
                // 返事の口に何か来るか閉じたら中止
                _ = cmd.recv() => return Ok(None),
                c = r.chunk() => c,
            };
            let chunk = chunk.map_err(|e| {
                if length.is_some_and(|l| size < l) && !e.is_timeout() {
                    crate::t!("wget.err.short")
                } else {
                    describe(e)
                }
            })?;
            let Some(chunk) = chunk else {
                break;
            };
            size += chunk.len() as u64;
            if size > MAX_SIZE {
                return Err(crate::t!("wget.err.too_big"));
            }
            if !checked {
                head.extend(chunk.iter().take(512 - head.len()));
                if head.len() >= 512 {
                    check_archive(&head)?;
                    checked = true;
                }
            }
            sha.update(&chunk);
            file.write_all(&chunk).map_err(write)?;
            if shown.elapsed() >= PROGRESS_EVERY {
                shown = Instant::now();
                let speed = (size as f64 / started.elapsed().as_secs_f64()) as u64;
                (self.emit)(Msg::Progress {
                    received: size,
                    speed,
                });
            }
        }
        if length.is_some_and(|l| size != l) {
            return Err(crate::t!("wget.err.short"));
        }
        if !checked {
            check_archive(&head)?;
        }
        file.sync_all().map_err(write)?;
        Ok(Some(Fetched {
            part: path,
            size,
            sha256: hex::encode(sha.finalize()),
        }))
    }
}

/// スレッドの本体。
pub fn run(start: Start, emit: impl Fn(Msg)) {
    let Start {
        url,
        mut cmd,
        finished,
        part,
        ..
    } = start;
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => return emit(Msg::Head(Err(e.to_string()))),
    };
    let result = rt.block_on(async {
        let response = tokio::select! {
            _ = cmd.recv() => return None,
            r = request(url) => r,
        };
        let response = match response.and_then(|r| Ok((head_of(&r)?, r))) {
            Ok((head, r)) => {
                emit(Msg::Head(Ok(head)));
                r
            }
            Err(e) => {
                emit(Msg::Head(Err(e)));
                return None;
            }
        };
        let Some(Cmd::Go { dir, name, archive }) = cmd.recv().await else {
            return None;
        };
        let body = Body {
            part: &part,
            emit: &emit,
        };
        body.receive(response, &mut cmd, &dir, &name, archive)
            .await
            .transpose()
    });
    // 失敗と中止では、自分の一時ファイルを消す
    if !matches!(result, Some(Ok(_)))
        && let Some(p) = slot(&part).take()
    {
        let _ = std::fs::remove_file(p);
    }
    if let Some(r) = result {
        emit(Msg::Done(r));
    }
    drop(finished);
    // 名前解決のスレッドが残っていても待たない
    rt.shutdown_background();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        for bad in [
            "ftp://a/b",
            "file:///etc/passwd",
            "example.com/x",
            "http://u:p@example.com/x",
            "http://u@example.com/x",
            "https://modrinth.com/mod/sodium",
            "https://www.curseforge.com/minecraft/mc-mods/jei",
        ] {
            assert!(validate_url(bad).is_err(), "{bad}");
        }
        validate_url("https://cdn.modrinth.com/data/x.jar").unwrap();
        let u = validate_url("https://example.com:8443/a/b.jar?token=s3cret#f").unwrap();
        assert_eq!(show_url(&u), "https://example.com:8443/a/b.jar");
    }

    #[test]
    fn names() {
        let u = |s: &str| Url::parse(s).unwrap();
        let at = u("https://h/dl/My%20Mod%2B1.jar?x=1");
        assert_eq!(file_name(None, &at).unwrap(), "My Mod+1.jar");
        assert_eq!(
            file_name(Some("attachment; filename=\"a;b \\\"c.jar\""), &at).unwrap(),
            "My Mod+1.jar",
            "quotes are not allowed in names"
        );
        assert_eq!(
            file_name(Some("attachment; filename=x.jar"), &at).unwrap(),
            "x.jar"
        );
        assert_eq!(
            file_name(
                Some("attachment; filename=\"x.jar\"; filename*=UTF-8''%E6%97%A5.jar"),
                &at
            )
            .unwrap(),
            "日.jar"
        );
        for bad in ["../x.jar", ".htaccess", "a/b", "CON", "a\u{202e}b"] {
            let d = format!("attachment; filename=\"{bad}\"");
            assert_eq!(file_name(Some(&d), &at).unwrap(), "My Mod+1.jar", "{bad}");
        }
        for url in ["https://h/", "https://h/a%2Fb", "https://h/%2e%2e"] {
            assert_eq!(file_name(None, &u(url)), None, "{url}");
        }
    }

    #[test]
    fn destinations() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("s");
        std::fs::create_dir_all(root.join("mods")).unwrap();
        std::fs::create_dir(t.path().join("out")).unwrap();
        let ok = |d: &str| parse_dest(&root, d).unwrap();
        assert_eq!(ok("mods"), (root.join("mods"), None));
        assert_eq!(ok("new/"), (root.join("new"), None));
        assert_eq!(ok("./a.txt"), (root.clone(), Some("a.txt".into())));
        assert_eq!(ok("mods/x.jar"), (root.join("mods"), Some("x.jar".into())));
        for bad in [
            "..",
            "../x",
            "mods/../../x",
            "/etc/x",
            "C:/x",
            "C:x",
            "a/con",
        ] {
            assert!(parse_dest(&root, bad).is_err(), "{bad}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(t.path().join("out"), root.join("link")).unwrap();
            symlink(t.path().join("out/none"), root.join("dangling")).unwrap();
            symlink(root.join("mods"), root.join("ok")).unwrap();
            for bad in ["link/", "link/x", "dangling", "dangling/x"] {
                assert!(parse_dest(&root, bad).is_err(), "{bad}");
            }
            assert_eq!(ok("ok/").0, root.join("ok"));
        }
    }
}
