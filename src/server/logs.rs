//! ログの読み込み・レベル解析・追従。

use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// 保持する最大行数。
pub const MAX_LINES: usize = 100_000;
/// 大きなファイルは末尾のこのバイト数だけ読む。
pub const MAX_READ_BYTES: u64 = 32 * 1024 * 1024;
/// 1 回の追従で読む最大バイト数。
const MAX_POLL_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Fatal,
}

impl Level {
    pub fn parse(s: &str) -> Option<Level> {
        match s {
            "TRACE" | "FINEST" | "FINER" | "ALL" => Some(Level::Trace),
            "DEBUG" | "FINE" | "CONFIG" => Some(Level::Debug),
            "INFO" => Some(Level::Info),
            "WARN" | "WARNING" => Some(Level::Warn),
            "ERROR" | "SEVERE" => Some(Level::Error),
            "FATAL" => Some(Level::Fatal),
            _ => None,
        }
    }
}

/// 絞込。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogFilter {
    #[default]
    All,
    Warn,
    Error,
}

impl LogFilter {
    pub fn next(self) -> Self {
        match self {
            LogFilter::All => LogFilter::Warn,
            LogFilter::Warn => LogFilter::Error,
            LogFilter::Error => LogFilter::All,
        }
    }
    pub fn label(self) -> String {
        match self {
            LogFilter::All => "ALL".to_string(),
            LogFilter::Warn => crate::t!("logfilter.warn_and_above"),
            LogFilter::Error => "ERROR".to_string(),
        }
    }
    pub fn accepts(self, l: Level) -> bool {
        match self {
            LogFilter::All => true,
            LogFilter::Warn => l >= Level::Warn,
            LogFilter::Error => l >= Level::Error,
        }
    }
}

/// 行頭の `[...]` グループからレベルを探す。
///
/// - `[12:34:56] [Server thread/INFO]: msg` (Vanilla / Fabric)
/// - `[15Mar2024 12:34:56.789] [main/INFO] [logger/]: msg` (Forge / NeoForge)
/// - `[12:34:56 INFO]: msg` (Paper)
pub fn parse_level(line: &str) -> Option<Level> {
    let mut rest = line;
    for _ in 0..3 {
        let s = rest.strip_prefix('[')?;
        let end = s.find(']')?;
        let group = &s[..end];
        let cand = if let Some((_, after)) = group.rsplit_once('/') {
            after
        } else if let Some((_, last)) = group.rsplit_once(' ') {
            last
        } else {
            group
        };
        if let Some(l) = Level::parse(cand) {
            return Some(l);
        }
        rest = s[end + 1..].trim_start();
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub text: String,
    pub level: Level,
}

/// 行の列にレベルを付ける (レベルの無い行は直前の行を引き継ぐ)。
#[derive(Debug, Clone, Default)]
pub struct Classifier {
    last: Option<Level>,
}

impl Classifier {
    pub fn classify(&mut self, text: String) -> LogLine {
        let level = match parse_level(&text) {
            Some(l) => {
                self.last = Some(l);
                l
            }
            None => self.last.unwrap_or(Level::Info),
        };
        LogLine { text, level }
    }
}

fn clean(mut s: String) -> String {
    while s.ends_with(['\n', '\r']) {
        s.pop();
    }
    s
}

fn decode_line(bytes: &[u8]) -> String {
    clean(String::from_utf8_lossy(bytes).into_owned())
}

/// ログの取得元。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogSource {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub gz: bool,
}

impl LogSource {
    pub fn from_path(path: &Path, name: &str) -> LogSource {
        let md = fs::metadata(path).ok();
        LogSource {
            path: path.to_path_buf(),
            name: name.to_string(),
            size: md.as_ref().map(|m| m.len()).unwrap_or(0),
            modified: md.and_then(|m| m.modified().ok()),
            gz: path.extension().is_some_and(|e| e == "gz"),
        }
    }
    pub fn is_latest(&self) -> bool {
        self.name == "logs/latest.log"
    }
}

/// `logs/latest.log` (先頭) と、新しい順の `logs/*.log` `logs/*.log.gz` `crash-reports/*.txt`。
pub fn list_sources(dir: &Path) -> Vec<LogSource> {
    let mut latest = None;
    let mut others = Vec::new();
    let mut scan = |sub: &str, ok: &dyn Fn(&str) -> bool| {
        let Ok(rd) = fs::read_dir(dir.join(sub)) else {
            return;
        };
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if !e.path().is_file() || !ok(&n) {
                continue;
            }
            let name = format!("{sub}/{n}");
            let src = LogSource::from_path(&e.path(), &name);
            if name == "logs/latest.log" {
                latest = Some(src);
            } else {
                others.push(src);
            }
        }
    };
    scan("logs", &|n| n.ends_with(".log") || n.ends_with(".log.gz"));
    scan("crash-reports", &|n| n.ends_with(".txt"));
    others.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| b.name.cmp(&a.name))
    });
    let mut v = Vec::new();
    v.extend(latest);
    v.extend(others);
    v
}

/// 読み込み結果。
#[derive(Debug, Clone, Default)]
pub struct Loaded {
    pub lines: Vec<LogLine>,
    /// 古い部分を捨てたか。
    pub truncated: bool,
    /// 追従の起点 (プレーンファイルのみ)。
    pub follow: Option<FollowState>,
}

/// 追従のための状態。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowState {
    pub path: PathBuf,
    /// 読み終えたバイト位置。
    pub offset: u64,
    pub id: FileId,
    /// 改行待ちの途中の行。
    pub partial: Vec<u8>,
    pub classifier_last: Option<Level>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileId {
    pub ino: Option<u64>,
    pub created: Option<SystemTime>,
}

pub fn file_id(md: &fs::Metadata) -> FileId {
    #[cfg(unix)]
    let ino = {
        use std::os::unix::fs::MetadataExt;
        Some(md.ino())
    };
    #[cfg(not(unix))]
    let ino = None;
    FileId {
        ino,
        created: if ino.is_some() {
            None
        } else {
            md.created().ok()
        },
    }
}

fn push_capped(lines: &mut VecDeque<LogLine>, l: LogLine, truncated: &mut bool) {
    lines.push_back(l);
    if lines.len() > MAX_LINES {
        lines.pop_front();
        *truncated = true;
    }
}

/// ファイルを読み込む。大きいファイルは末尾だけ、行数は最大 `MAX_LINES`。
pub fn load(path: &Path) -> std::io::Result<Loaded> {
    if path.extension().is_some_and(|e| e == "gz") {
        return load_gz(path);
    }
    let mut f = fs::File::open(path)?;
    let md = f.metadata()?;
    let len = md.len();
    let mut truncated = false;
    let mut start = 0;
    if len > MAX_READ_BYTES {
        start = len - MAX_READ_BYTES;
        truncated = true;
        f.seek(SeekFrom::Start(start))?;
    }
    let mut buf = Vec::new();
    f.take(len - start).read_to_end(&mut buf)?;
    // 途中から読んだときは最初の不完全な行を捨てる
    if start > 0
        && let Some(p) = buf.iter().position(|&b| b == b'\n')
    {
        buf.drain(..=p);
    }
    let mut classifier = Classifier::default();
    let mut lines = VecDeque::new();
    let mut partial = Vec::new();
    let mut it = buf.split(|&b| b == b'\n').peekable();
    while let Some(seg) = it.next() {
        if it.peek().is_none() {
            // 最後の区切りの後ろ: 改行で終わっていなければ途中の行。
            // 表示はするが、レベルの引き継ぎは行が完成してから
            partial = seg.to_vec();
            if !partial.is_empty() {
                let line = classifier.clone().classify(decode_line(seg));
                push_capped(&mut lines, line, &mut truncated);
            }
        } else {
            push_capped(
                &mut lines,
                classifier.classify(decode_line(seg)),
                &mut truncated,
            );
        }
    }
    Ok(Loaded {
        lines: lines.into(),
        truncated,
        follow: Some(FollowState {
            path: path.to_path_buf(),
            offset: len,
            id: file_id(&md),
            partial,
            classifier_last: classifier.last,
        }),
    })
}

fn load_gz(path: &Path) -> std::io::Result<Loaded> {
    let f = fs::File::open(path)?;
    let dec = flate2::read::MultiGzDecoder::new(f);
    let mut rd = BufReader::new(dec);
    let mut classifier = Classifier::default();
    let mut lines = VecDeque::new();
    let mut truncated = false;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = rd.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        push_capped(
            &mut lines,
            classifier.classify(decode_line(&buf)),
            &mut truncated,
        );
    }
    Ok(Loaded {
        lines: lines.into(),
        truncated,
        follow: None,
    })
}

/// 追従の 1 回分の結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Poll {
    /// 変化なし。
    Unchanged,
    /// 追記された (新しい状態と完成した行)。
    Appended {
        state: FollowState,
        lines: Vec<LogLine>,
        /// `lines` の先頭は、前回出した途中の行の続き (置き換える)。
        replace: bool,
    },
    /// 切り詰め・ローテーションなどで読み直しが必要。
    Reset,
    /// ファイルが読めない。
    Gone,
}

/// 追記を確認する (UI スレッドの外で呼ぶ)。
pub fn poll(state: &FollowState) -> Poll {
    let Ok(md) = fs::metadata(&state.path) else {
        return Poll::Gone;
    };
    let len = md.len();
    if file_id(&md) != state.id || len < state.offset {
        return Poll::Reset;
    }
    if len == state.offset {
        return Poll::Unchanged;
    }
    let Ok(mut f) = fs::File::open(&state.path) else {
        return Poll::Gone;
    };
    if f.seek(SeekFrom::Start(state.offset)).is_err() {
        return Poll::Gone;
    }
    let want = (len - state.offset).min(MAX_POLL_BYTES);
    let mut buf = Vec::new();
    if f.take(want).read_to_end(&mut buf).is_err() {
        return Poll::Gone;
    }
    let mut next = state.clone();
    next.offset = state.offset + buf.len() as u64;
    let mut data = std::mem::take(&mut next.partial);
    data.extend_from_slice(&buf);
    let mut classifier = Classifier {
        last: state.classifier_last,
    };
    let mut lines = Vec::new();
    let mut it = data.split(|&b| b == b'\n').peekable();
    while let Some(seg) = it.next() {
        if it.peek().is_none() {
            next.partial = seg.to_vec();
        } else {
            lines.push(classifier.classify(decode_line(seg)));
        }
    }
    next.classifier_last = classifier.last;
    if !next.partial.is_empty() {
        lines.push(classifier.classify(decode_line(&next.partial)));
    }
    Poll::Appended {
        state: next,
        lines,
        replace: !state.partial.is_empty(),
    }
}

/// 先頭から数えて `lines` 行を上限に、古い方を捨てる。捨てたら true。
pub fn cap_lines(lines: &mut Vec<LogLine>) -> bool {
    if lines.len() > MAX_LINES {
        let n = lines.len() - MAX_LINES;
        lines.drain(..n);
        true
    } else {
        false
    }
}
