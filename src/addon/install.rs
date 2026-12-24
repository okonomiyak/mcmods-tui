//! アドオンのインストールと更新。
//!
//! 取得元は、バイナリに同梱のもの・GitHub の公開リポジトリ・手元のフォルダ。
//! 中身は一度だけ読み込んで検査し ([`Plan`])、確認されたそのバイト列を書き込む。
//! 検査やインストールでアドオンのコードは実行しない。

use std::collections::{BTreeMap, HashSet};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha1::{Digest, Sha1};

use super::{ENTRY, MANIFEST, Manifest, discover, parse_manifest, sanitize, valid_name};

pub const CODELOAD: &str = "https://codeload.github.com";
/// インストール元の記録 (アドオンのフォルダの中)。
pub const RECORD: &str = ".mcsrv-install.toml";
pub const BACKUP_DIR: &str = "addons_backup";
const MAX_DOWNLOAD: usize = 10 << 20;
const MAX_TOTAL: u64 = 20 << 20;
const MAX_FILES: usize = 500;
const MAX_ENTRIES: usize = 10_000;
const KEEP_BACKUPS: usize = 3;
const TIMEOUT: Duration = Duration::from_secs(60);
const LIST_MAX: usize = 5;

type Embedded = (&'static str, &'static [(&'static str, &'static [u8])]);
const BUNDLED: &[Embedded] = include!(concat!(env!("OUT_DIR"), "/bundled_addons.rs"));

pub type Files = BTreeMap<String, Vec<u8>>;

pub fn bundled_names() -> Vec<&'static str> {
    BUNDLED.iter().map(|b| b.0).collect()
}

/// 画面に出すための 1 行 (制御文字と、表示の向きを変える文字を除く)。
pub fn clean(s: &str) -> String {
    sanitize(s)
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}' | '\u{feff}')
        })
        .take(200)
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Bundled(String),
    GitHub {
        owner: String,
        repo: String,
        /// リポジトリ内のフォルダ (ルートなら空)。
        path: String,
        git_ref: Option<String>,
    },
    Local(PathBuf),
}

impl Source {
    /// 記録に残す形 (`@ref` は含まない)。
    pub fn key(&self) -> String {
        match self {
            Source::Bundled(n) => format!("bundled:{n}"),
            Source::GitHub {
                owner, repo, path, ..
            } if path.is_empty() => format!("{owner}/{repo}"),
            Source::GitHub {
                owner, repo, path, ..
            } => format!("{owner}/{repo}/{path}"),
            Source::Local(p) => format!("path:{}", p.display()),
        }
    }

    fn same(&self, key: &str) -> bool {
        match self {
            // 持ち主とリポジトリ名は大文字小文字を区別しない
            Source::GitHub { .. } => {
                let split = |s: &str| {
                    let mut it = s.splitn(3, '/');
                    (
                        it.next().unwrap_or("").to_ascii_lowercase(),
                        it.next().unwrap_or("").to_ascii_lowercase(),
                        it.next().unwrap_or("").to_string(),
                    )
                };
                !key.starts_with("path:") && split(key) == split(&self.key())
            }
            _ => self.key() == key,
        }
    }

    fn git_ref(&self) -> Option<&str> {
        match self {
            Source::GitHub { git_ref, .. } => git_ref.as_deref(),
            _ => None,
        }
    }
}

fn is_local_syntax(s: &str) -> bool {
    let b = s.as_bytes();
    s == "."
        || s == ".."
        || ["./", "../", ".\\", "..\\", "/", "\\"]
            .iter()
            .any(|p| s.starts_with(p))
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
}

fn name_chars(s: &str, extra: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

fn valid_ref(r: &str) -> bool {
    name_chars(r, "._/+-")
        && r.len() <= 200
        && !r.starts_with(['/', '-', '.'])
        && !r.ends_with('/')
        && !r.contains("..")
        && !r.contains("//")
}

/// 引数を解釈する。手元のフォルダはパスの書き方のときだけ (`local` が false なら不可)。
pub fn parse_source(input: &str, local: bool) -> Result<Source, String> {
    let s = input.trim();
    let bad = || crate::t!("install.err.source", s = clean(s));
    if is_local_syntax(s) {
        if !local {
            return Err(crate::t!("install.err.local_cli"));
        }
        let p = std::fs::canonicalize(s)
            .map_err(|e| crate::t!("install.err.local", path = clean(s), e = e))?;
        return Ok(Source::Local(p));
    }
    let (url, rest) = match s.strip_prefix("https://github.com/") {
        Some(r) => (true, r),
        None if s.contains("://") || s.starts_with("git@") => return Err(bad()),
        None => (false, s),
    };
    let (spec, git_ref) = match rest.split_once('@') {
        Some((a, r)) => (a, Some(r.to_string())),
        None => (rest, None),
    };
    if git_ref.as_deref().is_some_and(|r| !valid_ref(r)) {
        return Err(bad());
    }
    let spec = spec.strip_suffix('/').unwrap_or(spec);
    let parts: Vec<&str> = spec.split('/').collect();
    if parts.len() == 1 && !url && git_ref.is_none() {
        return if bundled_names().contains(&spec) {
            Ok(Source::Bundled(spec.into()))
        } else {
            Err(crate::t!(
                "install.err.bundled",
                name = clean(spec),
                list = bundled_names().join(", ")
            ))
        };
    }
    if parts.len() < 2 {
        return Err(bad());
    }
    let owner = parts[0];
    let mut repo = parts[1];
    let mut sub = &parts[2..];
    let mut git_ref = git_ref;
    if url {
        repo = repo.strip_suffix(".git").unwrap_or(repo);
        match sub {
            [] => {}
            ["tree", r, p @ ..] if git_ref.is_none() && valid_ref(r) => {
                git_ref = Some((*r).to_string());
                sub = p;
            }
            _ => return Err(bad()),
        }
    }
    if !name_chars(owner, "-")
        || owner.len() > 39
        || !name_chars(repo, "._-")
        || matches!(repo, "." | "..")
        || sub.iter().any(|p| !safe_segment(p))
    {
        return Err(bad());
    }
    Ok(Source::GitHub {
        owner: owner.into(),
        repo: repo.into(),
        path: sub.join("/"),
        git_ref,
    })
}

/// どの OS でも安全なファイル名か。
fn safe_segment(s: &str) -> bool {
    if s.is_empty()
        || s.len() > 200
        || s == "."
        || s == ".."
        || s.ends_with(['.', ' '])
        || s.chars()
            .any(|c| c.is_control() || "<>:\"|?*\\/".contains(c))
    {
        return false;
    }
    let stem = s
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let numbered = |p: &str| {
        stem.strip_prefix(p).is_some_and(|n| {
            n.chars().count() == 1 && n.chars().all(|c| "0123456789¹²³".contains(c))
        })
    };
    !(matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || numbered("COM")
        || numbered("LPT"))
}

/// 大文字小文字を区別しないと重なる名前 (ファイルとフォルダの衝突も含む) を調べる。
fn check_duplicates<'a>(names: impl Iterator<Item = &'a str>) -> Result<(), String> {
    let mut files = HashSet::new();
    let mut dirs: BTreeMap<String, String> = BTreeMap::new();
    for name in names {
        let dup = || crate::t!("install.err.duplicate", name = clean(name));
        let lower = name.to_lowercase();
        if !files.insert(lower) {
            return Err(dup());
        }
        for (i, _) in name.match_indices('/') {
            let dir = &name[..i];
            let prev = dirs
                .entry(dir.to_lowercase())
                .or_insert_with(|| dir.to_string());
            if prev != dir {
                return Err(dup());
            }
        }
    }
    if let Some(d) = dirs.keys().find(|d| files.contains(*d)) {
        return Err(crate::t!("install.err.duplicate", name = clean(d)));
    }
    Ok(())
}

/// 上限を超えないように 1 件読む。
fn add_file(out: &mut Files, total: &mut u64, rel: String, r: impl Read) -> Result<(), String> {
    if out.len() >= MAX_FILES {
        return Err(crate::t!("install.err.too_many", n = MAX_FILES));
    }
    let mut body = Vec::new();
    r.take(MAX_TOTAL - *total + 1)
        .read_to_end(&mut body)
        .map_err(|e| crate::t!("install.err.archive", e = e))?;
    *total += body.len() as u64;
    if *total > MAX_TOTAL {
        return Err(crate::t!("install.err.too_big"));
    }
    out.insert(rel, body);
    Ok(())
}

/// どのフォルダがアドオンか: 指定の場所の `addon.toml`、なければ `*/` と `addons/*/`。
fn select<'a>(names: impl Iterator<Item = &'a str>, sub: &str) -> Result<String, Vec<String>> {
    let prefix = if sub.is_empty() {
        String::new()
    } else {
        format!("{sub}/")
    };
    let mut found = Vec::new();
    for n in names {
        let Some(rel) = n.strip_prefix(&prefix) else {
            continue;
        };
        let parts: Vec<&str> = rel.split('/').collect();
        match parts.as_slice() {
            [MANIFEST] => return Ok(sub.to_string()),
            [dir, MANIFEST] => found.push(format!("{prefix}{dir}")),
            ["addons", dir, MANIFEST] => found.push(format!("{prefix}addons/{dir}")),
            _ => {}
        }
    }
    found.sort();
    match found.len() {
        1 => Ok(found.remove(0)),
        _ => Err(found),
    }
}

struct Fetched {
    files: Files,
    commit: Option<String>,
    /// 解決後のリポジトリ内のフォルダ。
    path: String,
}

/// GitHub の zip を検査して、アドオンのフォルダの中身を取り出す。
fn unpack(bytes: &[u8], sub: &str, source: &str) -> Result<Fetched, String> {
    let bad = |e: &dyn std::fmt::Display| crate::t!("install.err.archive", e = e);
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| bad(&e))?;
    if zip.len() > MAX_ENTRIES {
        return Err(crate::t!("install.err.too_many", n = MAX_ENTRIES));
    }
    let commit = std::str::from_utf8(zip.comment())
        .ok()
        .map(str::trim)
        .filter(|c| c.len() == 40 && c.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_string);
    let mut top: Option<String> = None;
    // (番号, 先頭のフォルダを除いた名前, シンボリックリンクか)
    let mut entries = Vec::new();
    for i in 0..zip.len() {
        let f = zip.by_index_raw(i).map_err(|e| bad(&e))?;
        let name = std::str::from_utf8(f.name_raw())
            .map_err(|e| bad(&e))?
            .to_string();
        let trimmed = name.strip_suffix('/').unwrap_or(&name);
        if !trimmed.split('/').all(safe_segment) {
            return Err(crate::t!("install.err.path", name = clean(&name)));
        }
        let link = f.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000);
        let dir = name.ends_with('/');
        let (first, rest) = match trimmed.split_once('/') {
            Some((a, b)) => (a, b),
            None if dir => (trimmed, ""),
            None => return Err(crate::t!("install.err.path", name = clean(&name))),
        };
        if top.get_or_insert_with(|| first.to_string()) != first {
            return Err(crate::t!("install.err.path", name = clean(&name)));
        }
        if !dir {
            entries.push((i, rest.to_string(), link));
        }
    }
    let path = select(entries.iter().map(|e| e.1.as_str()), sub).map_err(|found| {
        if found.is_empty() {
            crate::t!("install.err.no_manifest")
        } else {
            let at = source.split('@').next().unwrap_or(source);
            let at = at.splitn(3, '/').take(2).collect::<Vec<_>>().join("/");
            let suffix = source.find('@').map_or("", |i| &source[i..]);
            let list: Vec<String> = found
                .iter()
                .map(|f| format!("  {at}/{f}{suffix}"))
                .collect();
            crate::t!("install.err.several", list = list.join("\n"))
        }
    })?;
    let prefix = if path.is_empty() {
        String::new()
    } else {
        format!("{path}/")
    };
    let mut wanted = Vec::new();
    for (i, name, link) in entries {
        let Some(rel) = name.strip_prefix(&prefix) else {
            continue;
        };
        if link {
            return Err(crate::t!("install.err.symlink", name = clean(&name)));
        }
        // 記録ファイルはアドオン側から持ち込ませない
        if !rel.split('/').any(|p| p.eq_ignore_ascii_case(RECORD)) {
            wanted.push((i, rel.to_string()));
        }
    }
    check_duplicates(wanted.iter().map(|w| w.1.as_str()))?;
    let mut files = Files::new();
    let mut total = 0;
    for (i, rel) in wanted {
        let f = zip.by_index(i).map_err(|e| bad(&e))?;
        add_file(&mut files, &mut total, rel, f)?;
    }
    Ok(Fetched {
        files,
        commit,
        path,
    })
}

/// 手元のフォルダの中身 (`.git` は除く。シンボリックリンクは不可)。
fn read_local(root: &Path) -> Result<Files, String> {
    let fail = |e: std::io::Error| {
        crate::t!(
            "install.err.local",
            path = clean(&root.display().to_string()),
            e = e
        )
    };
    let mut files = Files::new();
    let mut total = 0;
    let mut todo = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = todo.pop() {
        for e in std::fs::read_dir(&dir).map_err(fail)? {
            let e = e.map_err(fail)?;
            let name = e.file_name().to_string_lossy().into_owned();
            if name == ".git" || name.eq_ignore_ascii_case(RECORD) {
                continue;
            }
            let rel = format!("{prefix}{name}");
            let meta = std::fs::symlink_metadata(e.path()).map_err(fail)?;
            if meta.file_type().is_symlink() {
                return Err(crate::t!("install.err.symlink", name = clean(&rel)));
            }
            if !safe_segment(&name) {
                return Err(crate::t!("install.err.path", name = clean(&rel)));
            }
            if meta.is_dir() {
                if rel.matches('/').count() >= 16 {
                    return Err(crate::t!("install.err.path", name = clean(&rel)));
                }
                todo.push((e.path(), format!("{rel}/")));
            } else if meta.is_file() {
                let f = std::fs::File::open(e.path()).map_err(fail)?;
                add_file(&mut files, &mut total, rel, f)?;
            }
        }
    }
    check_duplicates(files.keys().map(String::as_str))?;
    Ok(files)
}

async fn download(url: String) -> Result<Vec<u8>, String> {
    let fail = |e: reqwest::Error| crate::t!("install.err.fetch", e = e.without_url());
    let secure = url.starts_with("https://");
    let host = reqwest::Url::parse(&url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string));
    // 転送は同じホストの中だけ
    let redirect = reqwest::redirect::Policy::custom(move |a| {
        let ok = a.previous().len() <= 3
            && a.url().host_str() == host.as_deref()
            && (!secure || a.url().scheme() == "https");
        if ok { a.follow() } else { a.stop() }
    });
    let mut b = reqwest::Client::builder()
        .user_agent(crate::api::user_agent())
        .timeout(TIMEOUT)
        .https_only(secure)
        .redirect(redirect);
    if !secure {
        b = b.no_proxy();
    }
    let mut r = b
        .build()
        .map_err(fail)?
        .get(&url)
        .send()
        .await
        .map_err(fail)?;
    let status = r.status().as_u16();
    if status == 404 {
        return Err(crate::t!("install.err.not_found"));
    }
    if status != 200 {
        return Err(crate::t!("install.err.status", status = status));
    }
    let mut body = Vec::new();
    while let Some(c) = r.chunk().await.map_err(fail)? {
        if body.len() + c.len() > MAX_DOWNLOAD {
            return Err(crate::t!("install.err.download_big"));
        }
        body.extend_from_slice(&c);
    }
    Ok(body)
}

/// 非同期の実行環境の中からも呼べるように、専用のスレッドで取得する。
fn download_blocking(url: String) -> Result<Vec<u8>, String> {
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| crate::t!("install.err.fetch", e = e))?
            .block_on(download(url))
    })
    .join()
    .unwrap_or_else(|_| Err(crate::t!("install.err.fetch", e = "panic")))
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Record {
    pub source: String,
    #[serde(rename = "ref")]
    pub git_ref: Option<String>,
    pub commit: Option<String>,
    pub version: String,
    /// ファイル → SHA-1。
    #[serde(default)]
    pub files: BTreeMap<String, String>,
}

impl Record {
    /// `owner/repo@abc1234` の形。
    pub fn label(&self) -> String {
        match &self.commit {
            Some(c) => clean(&format!("{}@{}", self.source, short(c))),
            None => clean(&self.source),
        }
    }

    fn to_source(&self) -> Result<Source, String> {
        if let Some(p) = self.source.strip_prefix("path:") {
            return std::fs::canonicalize(p)
                .map(Source::Local)
                .map_err(|e| crate::t!("install.err.local", path = clean(p), e = e));
        }
        let s = self.source.strip_prefix("bundled:").unwrap_or(&self.source);
        let mut src = parse_source(s, false)?;
        if let Source::GitHub { git_ref, .. } = &mut src {
            git_ref.clone_from(&self.git_ref);
        }
        Ok(src)
    }

    /// コミットを指定して入れたもの (更新で動かさない)。
    fn pinned(&self) -> bool {
        match (&self.git_ref, &self.commit) {
            (Some(r), Some(c)) => r.len() >= 7 && c.starts_with(&r.to_ascii_lowercase()),
            _ => false,
        }
    }
}

fn short(c: &str) -> String {
    c.chars().take(7).collect()
}

pub fn read_record(dir: &Path) -> Option<Record> {
    let p = dir.join(RECORD);
    let meta = std::fs::symlink_metadata(&p).ok()?;
    if !meta.is_file() || meta.len() > 1 << 20 {
        return None;
    }
    toml::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

fn hash(body: &[u8]) -> String {
    hex::encode(Sha1::digest(body))
}

/// インストール後に利用者が変えたファイル (変更・追加・削除)。
fn local_changes(dir: &Path, record: &Record) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut todo = vec![(dir.to_path_buf(), String::new())];
    while let Some((d, prefix)) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let rel = format!("{prefix}{}", e.file_name().to_string_lossy());
            let Ok(meta) = std::fs::symlink_metadata(e.path()) else {
                continue;
            };
            if meta.is_dir() && rel.matches('/').count() < 16 {
                todo.push((e.path(), format!("{rel}/")));
                continue;
            }
            if rel == RECORD {
                continue;
            }
            match record.files.get(&rel) {
                None => out.push(crate::t!("install.added", file = clean(&rel))),
                Some(h) => {
                    seen.insert(rel.clone());
                    let same = meta.is_file()
                        && meta.len() <= MAX_TOTAL
                        && std::fs::read(e.path()).is_ok_and(|b| &hash(&b) == h);
                    if !same {
                        out.push(crate::t!("install.edited", file = clean(&rel)));
                    }
                }
            }
        }
    }
    for f in record.files.keys().filter(|f| !seen.contains(*f)) {
        out.push(crate::t!("install.removed", file = clean(f)));
    }
    out.sort();
    out
}

/// 確認して書き込むもの一式。
#[derive(Debug)]
pub struct Plan {
    pub manifest: Manifest,
    pub record: Record,
    files: Files,
    /// いまインストールされているもの。
    pub previous: Option<Record>,
    pub changes: Vec<String>,
}

impl Plan {
    pub fn name(&self) -> &str {
        &self.manifest.name
    }

    /// 確認の前に見せる内容 (警告を先頭にする)。
    pub fn summary(&self) -> Vec<String> {
        let m = &self.manifest;
        let size: usize = self.files.values().map(Vec::len).sum();
        let title = if self.previous.is_some() {
            crate::t!("install.title_update", name = clean(&m.name))
        } else {
            crate::t!("install.title_new", name = clean(&m.name))
        };
        let mut v = vec![title, crate::t!("install.warning")];
        v.push(crate::t!("install.source", v = clean(&self.record.source)));
        if let Some(r) = &self.record.git_ref {
            v.push(crate::t!("install.ref", v = clean(r)));
        }
        if let Some(c) = &self.record.commit {
            v.push(crate::t!("install.commit", v = c));
        }
        v.push(crate::t!("install.name", v = clean(&m.name)));
        let version = match &self.previous {
            Some(p) => format!("{} → {}", clean(&p.version), clean(&m.version)),
            None => clean(&m.version),
        };
        v.push(crate::t!("install.version", v = version));
        if let (Some(p), Some(new)) = (
            self.previous.as_ref().and_then(|p| p.commit.as_deref()),
            &self.record.commit,
        ) {
            v.push(format!("commit: {} → {}", short(p), short(new)));
        }
        v.push(crate::t!("install.author", v = clean(&m.author)));
        v.push(crate::t!("install.description", v = clean(&m.description)));
        v.push(crate::t!(
            "install.files",
            n = self.files.len(),
            size = size.div_ceil(1024)
        ));
        if !self.changes.is_empty() {
            v.push(crate::t!("install.local_changes"));
            v.extend(self.changes.iter().take(LIST_MAX).map(|c| format!("  {c}")));
            if self.changes.len() > LIST_MAX {
                v.push(crate::t!("install.more", n = self.changes.len() - LIST_MAX));
            }
        }
        if self.previous.is_some() {
            v.push(crate::t!("install.backup_note"));
        }
        v
    }
}

#[derive(Debug)]
pub enum Outcome {
    Latest(String),
    Pinned(String, String),
    Ready(Box<Plan>),
    Failed(String, String),
}

impl Outcome {
    /// 確認の要らない結果の表示 (メッセージ, エラーか)。
    pub fn message(&self) -> Option<(String, bool)> {
        match self {
            Outcome::Latest(n) => Some((crate::t!("install.latest", name = clean(n)), false)),
            Outcome::Pinned(n, c) => Some((
                crate::t!("install.pinned", name = clean(n), commit = short(c)),
                false,
            )),
            Outcome::Failed(n, e) => Some((format!("{}: {e}", clean(n)), true)),
            Outcome::Ready(_) => None,
        }
    }
}

#[derive(Debug)]
pub struct Applied {
    pub name: String,
    pub version: String,
    pub backup: Option<PathBuf>,
}

impl Applied {
    pub fn message(&self) -> String {
        let mut s = crate::t!(
            "install.done",
            name = clean(&self.name),
            version = clean(&self.version)
        );
        if let Some(b) = &self.backup {
            s.push_str(&crate::t!("install.backup_at", path = b.display()));
        }
        s
    }
}

#[derive(Debug, Clone)]
pub struct Installer {
    pub addons_dir: PathBuf,
    /// 取得元の基準 URL (テスト以外では [`CODELOAD`])。
    pub base: String,
    pub offline: bool,
}

impl Installer {
    pub fn new(addons_dir: PathBuf, offline: bool) -> Self {
        Installer {
            addons_dir,
            base: CODELOAD.into(),
            offline,
        }
    }

    fn fetch(&self, source: &Source) -> Result<Fetched, String> {
        match source {
            Source::Bundled(name) => {
                let files = BUNDLED
                    .iter()
                    .find(|b| b.0 == name)
                    .ok_or_else(|| {
                        crate::t!(
                            "install.err.bundled",
                            name = clean(name),
                            list = bundled_names().join(", ")
                        )
                    })?
                    .1
                    .iter()
                    .map(|(n, b)| (n.to_string(), b.to_vec()))
                    .collect();
                Ok(Fetched {
                    files,
                    commit: None,
                    path: String::new(),
                })
            }
            Source::Local(dir) => {
                let inside =
                    std::fs::canonicalize(&self.addons_dir).is_ok_and(|a| dir.starts_with(a));
                if inside {
                    return Err(crate::t!("install.err.inside"));
                }
                Ok(Fetched {
                    files: read_local(dir)?,
                    commit: None,
                    path: String::new(),
                })
            }
            Source::GitHub {
                owner,
                repo,
                path,
                git_ref,
            } => {
                if self.offline {
                    return Err(crate::t!("install.err.offline"));
                }
                let r = git_ref.as_deref().unwrap_or("HEAD");
                let body = download_blocking(format!("{}/{owner}/{repo}/zip/{r}", self.base))?;
                let label = match git_ref {
                    Some(r) => format!("{}@{r}", source.key()),
                    None => source.key(),
                };
                unpack(&body, path, &label)
            }
        }
    }

    /// 取得して検査し、入れられる状態にする。`expect` は更新する対象の名前。
    fn prepare(&self, source: Source, expect: Option<&str>) -> Result<Outcome, String> {
        let got = self.fetch(&source)?;
        let text = got
            .files
            .get(MANIFEST)
            .ok_or_else(|| crate::t!("install.err.no_manifest"))?;
        let text = std::str::from_utf8(text).map_err(|e| crate::t!("addon.err.manifest", e = e))?;
        let manifest = parse_manifest(text)?;
        let name = manifest.name.clone();
        if !valid_name(&name) || !safe_segment(&name) {
            return Err(crate::t!("addon.err.name", name = clean(&name)));
        }
        if let Some(e) = expect
            && e != name
        {
            return Err(crate::t!("install.err.renamed", new = clean(&name)));
        }
        if !got.files.contains_key(ENTRY) {
            return Err(crate::t!("install.err.no_entry"));
        }
        let source = match source {
            Source::GitHub {
                owner,
                repo,
                git_ref,
                ..
            } => Source::GitHub {
                owner,
                repo,
                path: got.path.clone(),
                git_ref,
            },
            s => s,
        };
        let record = Record {
            source: source.key(),
            git_ref: source.git_ref().map(str::to_string),
            commit: got.commit.clone(),
            version: clean(&manifest.version),
            files: got
                .files
                .iter()
                .map(|(n, b)| (n.clone(), hash(b)))
                .collect(),
        };
        let target = self.addons_dir.join(&name);
        let previous = match std::fs::symlink_metadata(&target) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(crate::t!("install.err.write", e = e)),
            Ok(m) => {
                let old = read_record(&target)
                    .filter(|_| m.is_dir())
                    .ok_or_else(|| crate::t!("install.err.handmade", name = name))?;
                if !source.same(&old.source) {
                    return Err(crate::t!(
                        "install.err.other_source",
                        name = name,
                        source = clean(&old.source)
                    ));
                }
                Some(old)
            }
        };
        let mut changes = Vec::new();
        if let Some(old) = &previous {
            changes = local_changes(&target, old);
            let same_files = old.files == record.files;
            let latest = if expect.is_some() {
                same_files || (old.commit.is_some() && old.commit == record.commit)
            } else {
                same_files && old.git_ref == record.git_ref && changes.is_empty()
            };
            if latest {
                return Ok(Outcome::Latest(name));
            }
        }
        Ok(Outcome::Ready(Box::new(Plan {
            manifest,
            record,
            files: got.files,
            previous,
            changes,
        })))
    }

    pub fn plan(&self, source: Source) -> Outcome {
        let label = source.key();
        self.prepare(source, None)
            .unwrap_or_else(|e| Outcome::Failed(label, e))
    }

    /// 記録のあるアドオン (名前順)。
    pub fn installed(&self) -> Vec<(String, Record)> {
        discover(&self.addons_dir)
            .into_iter()
            .filter_map(|(n, p)| Some((n, read_record(&p)?)))
            .collect()
    }

    /// 更新を調べる。1 つが失敗しても残りは続ける。
    pub fn plan_updates(&self, name: Option<&str>) -> Vec<Outcome> {
        let all = self.installed();
        if let Some(n) = name
            && !all.iter().any(|a| a.0 == n)
        {
            let e = crate::t!("install.err.no_record");
            return vec![Outcome::Failed(n.to_string(), e)];
        }
        all.into_iter()
            .filter(|a| name.is_none_or(|n| n == a.0))
            .map(|(n, record)| {
                if record.pinned() {
                    let c = record.commit.clone().unwrap_or_default();
                    return Outcome::Pinned(n, c);
                }
                record
                    .to_source()
                    .and_then(|s| self.prepare(s, Some(&n)))
                    .unwrap_or_else(|e| Outcome::Failed(n, e))
            })
            .collect()
    }

    /// 確認された内容を書き込む。古いフォルダは `addons_backup` へ移す。
    pub fn apply(&self, plan: &Plan) -> Result<Applied, String> {
        let fail = |e: std::io::Error| crate::t!("install.err.write", e = e);
        let name = plan.name();
        let target = self.addons_dir.join(name);
        let now = match std::fs::symlink_metadata(&target) {
            Ok(m) => Some(read_record(&target).filter(|_| m.is_dir())),
            Err(_) => None,
        };
        if now != plan.previous.clone().map(Some) {
            return Err(crate::t!("install.err.changed", name = name));
        }
        std::fs::create_dir_all(&self.addons_dir).map_err(fail)?;
        // 名前が "." で始まるフォルダは読み込まれない
        let stage = self
            .addons_dir
            .join(format!(".install-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&stage);
        std::fs::create_dir(&stage).map_err(fail)?;
        let result = write_stage(&stage, plan).map_err(fail).and_then(|()| {
            let backup = match plan.previous {
                Some(_) => Some(self.backup_path(name)?),
                None => None,
            };
            swap(&stage, &target, backup.as_deref()).map_err(fail)?;
            Ok(backup)
        });
        if result.is_err() {
            let _ = std::fs::remove_dir_all(&stage);
        }
        let backup = result?;
        if backup.is_some() {
            self.prune(name);
        }
        Ok(Applied {
            name: name.to_string(),
            version: plan.record.version.clone(),
            backup,
        })
    }

    fn backup_root(&self) -> Result<PathBuf, String> {
        std::path::absolute(&self.addons_dir)
            .ok()
            .and_then(|a| Some(a.parent()?.join(BACKUP_DIR)))
            .ok_or_else(|| crate::t!("install.err.write", e = BACKUP_DIR))
    }

    fn backup_path(&self, name: &str) -> Result<PathBuf, String> {
        let root = self.backup_root()?;
        std::fs::create_dir_all(&root).map_err(|e| crate::t!("install.err.write", e = e))?;
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let base = format!("{name}-{}", crate::update::utc_stamp(secs));
        // 同じ秒に作った場合は、いまある番号の次にする
        let next = backups(&root, name)
            .iter()
            .filter(|b| b.1.starts_with(&base))
            .map(|b| b.0.1 + 1)
            .max();
        Ok(match next {
            Some(n) => root.join(format!("{base}-{n}")),
            None => root.join(base),
        })
    }

    fn prune(&self, name: &str) {
        let Ok(root) = self.backup_root() else {
            return;
        };
        let list = backups(&root, name);
        for (_, dir) in list.iter().take(list.len().saturating_sub(KEEP_BACKUPS)) {
            let _ = std::fs::remove_dir_all(root.join(dir));
        }
    }
}

/// このプログラムが作った名前 (`<name>-YYYYMMDD-HHMMSS[-N]`) のバックアップ (古い順)。
fn backups(root: &Path, name: &str) -> Vec<((String, u32), String)> {
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    let mut out: Vec<_> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let dir = e.file_name().into_string().ok()?;
            let rest = dir.strip_prefix(name)?.strip_prefix('-')?;
            let parts: Vec<&str> = rest.split('-').collect();
            let n = match parts.as_slice() {
                [_, _] => 1,
                [_, _, n] => n.parse::<u32>().ok()?,
                _ => return None,
            };
            (digits(parts[0], 8) && digits(parts[1], 6))
                .then(|| ((format!("{}-{}", parts[0], parts[1]), n), dir.clone()))
        })
        .collect();
    out.sort();
    out
}

/// 一時フォルダへ書き出す (実行権限は付けない)。
fn write_stage(stage: &Path, plan: &Plan) -> std::io::Result<()> {
    use std::io::Write;
    for (rel, body) in &plan.files {
        let path = rel.split('/').fold(stage.to_path_buf(), |p, s| p.join(s));
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?
            .write_all(body)?;
    }
    let record = toml::to_string(&plan.record).map_err(std::io::Error::other)?;
    std::fs::write(stage.join(RECORD), record)
}

/// `stage` を `target` にする。失敗したら元に戻す。
fn swap(stage: &Path, target: &Path, backup: Option<&Path>) -> std::io::Result<()> {
    if let Some(b) = backup {
        std::fs::rename(target, b)?;
    }
    let r = std::fs::rename(stage, target);
    if r.is_err()
        && let Some(b) = backup
    {
        std::fs::rename(b, target)?;
    }
    r
}

// ---------- 画面からの非同期実行 ----------

#[derive(Debug)]
pub enum Job {
    Install(Installer, Source),
    Update(Installer, Option<String>),
    Apply(Installer, Box<Plan>),
}

#[derive(Debug)]
pub enum Done {
    Planned(Vec<Outcome>),
    Applied(Result<Applied, String>),
}

pub fn run_job(job: Job) -> Done {
    match job {
        Job::Install(i, s) => Done::Planned(vec![i.plan(s)]),
        Job::Update(i, n) => Done::Planned(i.plan_updates(n.as_deref())),
        Job::Apply(i, p) => Done::Applied(i.apply(&p)),
    }
}

// ---------- コマンドライン ----------

/// `--install-addon` / `--update-addons`。すべて成功 (または取消) なら true。
pub fn cli(
    installer: &Installer,
    sources: &[String],
    update: Option<Option<&str>>,
    confirm: &mut dyn FnMut() -> bool,
    out: &mut dyn FnMut(&str),
) -> bool {
    let mut ok = true;
    let mut handle = |outcome: Outcome| {
        let plan = match outcome {
            Outcome::Ready(p) => p,
            o => {
                if let Some((msg, err)) = o.message() {
                    ok &= !err;
                    out(&msg);
                }
                return;
            }
        };
        for line in plan.summary() {
            out(&line);
        }
        if !confirm() {
            out(&crate::t!("install.cancelled"));
            return;
        }
        match installer.apply(&plan) {
            Ok(a) => out(&a.message()),
            Err(e) => {
                ok = false;
                out(&format!("{}: {e}", plan.name()));
            }
        }
    };
    for s in sources {
        match parse_source(s, true) {
            Ok(src) => handle(installer.plan(src)),
            Err(e) => handle(Outcome::Failed(s.clone(), e)),
        }
    }
    if let Some(name) = update {
        let list = installer.plan_updates(name);
        let empty = list.is_empty();
        list.into_iter().for_each(&mut handle);
        if empty {
            out(&crate::t!("install.err.none"));
        }
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    #[test]
    fn sources() {
        let gh = |path: &str, r: Option<&str>| Source::GitHub {
            owner: "Some-One".into(),
            repo: "my.repo".into(),
            path: path.into(),
            git_ref: r.map(str::to_string),
        };
        for (input, want) in [
            ("Some-One/my.repo", gh("", None)),
            ("Some-One/my.repo/a/b@v1.0", gh("a/b", Some("v1.0"))),
            ("Some-One/my.repo@feature/x", gh("", Some("feature/x"))),
            ("https://github.com/Some-One/my.repo.git", gh("", None)),
            ("https://github.com/Some-One/my.repo/", gh("", None)),
            (
                "https://github.com/Some-One/my.repo/tree/main/a/b",
                gh("a/b", Some("main")),
            ),
            ("kubejs", Source::Bundled("kubejs".into())),
        ] {
            assert_eq!(parse_source(input, true), Ok(want), "{input}");
        }
        for bad in [
            "nope",
            "kubejs@v1",
            "http://github.com/a/b",
            "https://example.com/a/b",
            "https://github.com.evil.example/a/b",
            "git@github.com:a/b.git",
            "file:///etc",
            "a/..",
            "a/b/../c",
            "a/b//c",
            "a b/c",
            "a/b?x=1",
            "a/b@",
            "a/b@../x",
            "a/b@x?y",
            "a/b@-x",
            "a/b/c\\d",
            "https://github.com/a/b/blob/main/x",
        ] {
            assert!(parse_source(bad, true).is_err(), "{bad}");
        }
        assert!(parse_source("./x", false).is_err());
        for p in ["./x", "../x", "/x", "C:\\x", "c:/x"] {
            assert!(is_local_syntax(p), "{p}");
        }
    }

    fn zip_of(entries: &[(&str, &[u8])], links: &[&str]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let o = SimpleFileOptions::default();
        for (name, body) in entries {
            w.start_file(*name, o).unwrap();
            w.write_all(body).unwrap();
        }
        for name in links {
            w.add_symlink(*name, "/etc/passwd", o).unwrap();
        }
        w.set_comment("0123456789abcdef0123456789abcdef01234567")
            .unwrap();
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn archive_checks() {
        let ok = unpack(
            &zip_of(
                &[
                    ("r-1/addon.toml", b"x"),
                    ("r-1/init.lua", b"y"),
                    ("r-1/.MCSRV-install.toml", b"forged"),
                ],
                &[],
            ),
            "",
            "o/r",
        )
        .unwrap();
        assert_eq!(
            ok.files.keys().collect::<Vec<_>>(),
            ["addon.toml", "init.lua"]
        );
        assert_eq!(ok.commit.unwrap().len(), 40);

        for bad in [
            "r-1/../evil",
            "../evil",
            "/abs",
            "r-1/a\\b",
            "r-1/C:/x",
            "r-1/con",
            "r-1/sub/LPT1.txt",
            "r-1/a\0b",
            "r-1/trailing.",
            "other/x",
        ] {
            let z = zip_of(&[("r-1/addon.toml", b"x"), (bad, b"y")], &[]);
            assert!(unpack(&z, "", "o/r").is_err(), "{bad:?}");
        }
        for dup in [
            ["r-1/A.lua", "r-1/a.lua"],
            ["r-1/Lib/a", "r-1/lib/b"],
            ["r-1/x", "r-1/X/y"],
        ] {
            let z = zip_of(
                &[("r-1/addon.toml", b"x"), (dup[0], b""), (dup[1], b"")],
                &[],
            );
            assert!(unpack(&z, "", "o/r").is_err(), "{dup:?}");
        }
        let z = zip_of(&[("r-1/addon.toml", b"x")], &["r-1/link"]);
        assert!(unpack(&z, "", "o/r").is_err());

        // 上限: 件数と、展開した実際の大きさ
        let names: Vec<String> = (0..MAX_FILES).map(|i| format!("r-1/{i}")).collect();
        let mut many: Vec<(&str, &[u8])> = vec![("r-1/addon.toml", b"x")];
        many.extend(names.iter().map(|n| (n.as_str(), b"".as_slice())));
        assert!(unpack(&zip_of(&many, &[]), "", "o/r").is_err());
        let big = vec![0u8; MAX_TOTAL as usize];
        let z = zip_of(&[("r-1/addon.toml", b"x"), ("r-1/big", &big)], &[]);
        assert!(z.len() < MAX_DOWNLOAD && unpack(&z, "", "o/r").is_err());
    }

    #[test]
    fn which_folder() {
        let z = zip_of(
            &[
                ("r-1/a/addon.toml", b"a"),
                ("r-1/addons/b/addon.toml", b"b"),
            ],
            &[],
        );
        let e = unpack(&z, "", "o/r@v1").err().unwrap();
        assert!(
            e.contains("o/r/a@v1") && e.contains("o/r/addons/b@v1"),
            "{e}"
        );
        assert_eq!(unpack(&z, "a", "o/r/a").unwrap().path, "a");
        let z = zip_of(&[("r-1/addons/b/addon.toml", b"b")], &[]);
        assert_eq!(unpack(&z, "", "o/r").unwrap().path, "addons/b");
        let z = zip_of(&[("r-1/README", b"b")], &[]);
        assert!(unpack(&z, "", "o/r").is_err());
    }

    #[test]
    fn swap_rolls_back() {
        let t = tempfile::tempdir().unwrap();
        let (target, backup) = (t.path().join("a"), t.path().join("b"));
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("f"), "old").unwrap();
        assert!(swap(&t.path().join("missing"), &target, Some(&backup)).is_err());
        assert_eq!(std::fs::read_to_string(target.join("f")).unwrap(), "old");
        assert!(!backup.exists());
    }
}
