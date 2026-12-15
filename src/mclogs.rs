//! mclo.gs へのログのアップロード (https://api.mclo.gs)。
//!
//! 送る前に必ず確認する。ログは URL を知っている人なら誰でも見られる。
//! サーバー側で IP アドレス・アクセストークン・OS のユーザー名は伏せられるが、
//! プレイヤー名は伏せられない。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const DEFAULT_API: &str = "https://api.mclo.gs";
pub const MAX_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_LINES: usize = 25_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub content: String,
    pub total_lines: usize,
    pub kept_lines: usize,
    pub truncated: bool,
}

/// 上限 (10 MiB / 25,000 行) を超えるときは、末尾の行を残して先頭に注記を 1 行足す。
pub fn prepare(lines: &[String]) -> Prepared {
    let total = lines.len();
    let bytes: usize = lines.iter().map(|l| l.len() + 1).sum();
    if total <= MAX_LINES && bytes <= MAX_BYTES {
        return Prepared {
            content: lines.join("\n"),
            total_lines: total,
            kept_lines: total,
            truncated: false,
        };
    }
    // 注記の分を空けて、後ろから詰める
    let marker_room = 128;
    let mut kept = 0usize;
    let mut size = 0usize;
    for l in lines.iter().rev() {
        if kept + 1 >= MAX_LINES || size + l.len() + 1 + marker_room > MAX_BYTES {
            break;
        }
        kept += 1;
        size += l.len() + 1;
    }
    let marker = format!("[mcsrv-tui] truncated: showing last {kept} of {total} lines");
    let mut content = String::with_capacity(size + marker.len() + 1);
    content.push_str(&marker);
    for l in &lines[total - kept..] {
        content.push('\n');
        content.push_str(l);
    }
    Prepared {
        content,
        total_lines: total,
        kept_lines: kept,
        truncated: true,
    }
}

#[derive(Debug, Clone, Default)]
pub struct Meta {
    pub server_type: Option<String>,
    pub mc_version: Option<String>,
    pub loader_version: Option<String>,
}

/// リクエスト本文 (JSON)。
pub fn build_body(content: &str, meta: &Meta) -> serde_json::Value {
    let mut md = Vec::new();
    let mut add = |key: &str, label: &str, value: &str| {
        md.push(serde_json::json!({
            "key": key, "value": value, "label": label, "visible": true
        }));
    };
    if let Some(v) = &meta.server_type {
        add("server_type", "Server type", v);
    }
    if let Some(v) = &meta.mc_version {
        add("minecraft_version", "Minecraft", v);
    }
    if let Some(v) = &meta.loader_version {
        add("loader_version", "Loader version", v);
    }
    add("mcsrv_tui", "mcsrv-tui", env!("CARGO_PKG_VERSION"));
    serde_json::json!({ "content": content, "source": "mcsrv-tui", "metadata": md })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Created {
    pub id: String,
    pub url: String,
    pub raw: String,
    pub token: String,
    pub created: i64,
    pub expires: i64,
}

/// 応答を読む。`success:false` や 2xx 以外はサーバーの `error` 文を返す。
pub fn parse_response(status: u16, body: &str) -> Result<Created, String> {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
    let ok = v.get("success").and_then(|s| s.as_bool()) == Some(true);
    if ok && (200..300).contains(&status) {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
        let n = |k: &str| v.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
        return match (s("id"), s("url")) {
            (Some(id), Some(url)) => Ok(Created {
                raw: s("raw").unwrap_or_default(),
                token: s("token").unwrap_or_default(),
                created: n("created"),
                expires: n("expires"),
                id,
                url,
            }),
            _ => Err(crate::t!("mclogs.err.bad_response")),
        };
    }
    match v.get("error").and_then(|e| e.as_str()) {
        Some(e) if !e.is_empty() => Err(e.to_string()),
        _ => Err(crate::t!("mclogs.err.http", status = status)),
    }
}

fn join(base: &str, path: &str) -> String {
    format!("{}{}", base.trim_end_matches('/'), path)
}

/// アップロードする。`body` は `build_body` の JSON 文字列。
pub async fn upload(base: &str, body: String) -> Result<Created, String> {
    let client = crate::api::build_client_with_timeout(base, 30)
        .map_err(|e| crate::t!("mclogs.err.net", e = e))?;
    let r = client
        .post(join(base, "/1/log"))
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|e| crate::t!("mclogs.err.net", e = e))?;
    let status = r.status().as_u16();
    let text = r.text().await.unwrap_or_default();
    parse_response(status, &text)
}

/// リモートのログを削除する。404 (もう無い) は成功として扱う。
pub async fn delete(base: &str, id: &str, token: &str) -> Result<(), String> {
    let client = crate::api::build_client_with_timeout(base, 30)
        .map_err(|e| crate::t!("mclogs.err.net", e = e))?;
    let r = client
        .delete(join(base, &format!("/1/log/{id}")))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .map_err(|e| crate::t!("mclogs.err.net", e = e))?;
    let status = r.status().as_u16();
    if status == 404 || (200..300).contains(&status) {
        return Ok(());
    }
    let text = r.text().await.unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
    Err(v
        .get("error")
        .and_then(|e| e.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| crate::t!("mclogs.err.http", status = status)))
}

/// バックグラウンドの結果。
#[derive(Debug)]
pub enum MclogsMsg {
    Uploaded {
        file: String,
        result: Result<Created, String>,
    },
    Deleted {
        id: String,
        result: Result<(), String>,
    },
}

// ---------------------------------------------------------------- 履歴

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    pub url: String,
    pub raw: String,
    pub token: String,
    pub file: String,
    pub server_dir: String,
    pub created: i64,
    pub expires: i64,
}

pub fn default_state_path(env: &dyn Fn(&str) -> Option<String>, windows: bool) -> Option<PathBuf> {
    let ne = |k: &str| env(k).filter(|v| !v.is_empty());
    let base = if windows {
        ne("LOCALAPPDATA").map(PathBuf::from)
    } else {
        ne("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| ne("HOME").map(|h| PathBuf::from(h).join(".local").join("state")))
    }?;
    Some(base.join("mcsrv-tui").join("uploads.json"))
}

pub fn system_state_path() -> Option<PathBuf> {
    default_state_path(&|k| std::env::var(k).ok(), cfg!(windows))
}

pub fn load_history(path: &Path) -> Vec<HistoryEntry> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// 一時ファイルに書いてから置き換える (Unix では 0600)。
pub fn save_history(path: &Path, entries: &[HistoryEntry]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(entries).map_err(std::io::Error::other)?;
    {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.sync_all()?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path)
}

// ---------------------------------------------------------------- クリップボード (OSC 52)

pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

pub fn osc52(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", base64(text.as_bytes()))
}

/// ANSI のエスケープを取り除く。
pub fn strip_ansi(s: &str) -> String {
    crate::tabs::server::parse_ansi(s)
        .into_iter()
        .map(|(t, _)| t)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn small_logs_are_untouched() {
        let l: Vec<String> = (0..3).map(|i| format!("l{i}")).collect();
        let p = prepare(&l);
        assert_eq!(p.content, "l0\nl1\nl2");
        assert!(!p.truncated);
    }

    #[test]
    fn line_limit_keeps_the_last_lines_and_a_marker() {
        let l: Vec<String> = (0..30_000).map(|i| format!("line {i}")).collect();
        let p = prepare(&l);
        assert!(p.truncated);
        let n = p.content.lines().count();
        assert!(n <= MAX_LINES, "{n}");
        assert!(
            p.content
                .starts_with("[mcsrv-tui] truncated: showing last ")
        );
        assert!(p.content.ends_with("line 29999"));
        assert_eq!(p.kept_lines, n - 1);
        assert!(p.content.lines().nth(1).unwrap().starts_with("line "));
    }

    #[test]
    fn byte_limit_is_respected() {
        let big = "x".repeat(1000);
        let l: Vec<String> = (0..12_000).map(|_| big.clone()).collect();
        let p = prepare(&l);
        assert!(p.truncated);
        assert!(p.content.len() <= MAX_BYTES, "{}", p.content.len());
        assert!(p.kept_lines < 12_000 && p.kept_lines > 9_000);
    }

    #[test]
    fn responses_are_parsed() {
        let ok = r#"{"success":true,"id":"abc","url":"https://mclo.gs/abc","raw":"https://api.mclo.gs/1/raw/abc","token":"t","created":1,"expires":2}"#;
        let c = parse_response(200, ok).unwrap();
        assert_eq!(
            (c.id.as_str(), c.token.as_str(), c.expires),
            ("abc", "t", 2)
        );
        assert_eq!(
            parse_response(400, r#"{"success":false,"error":"Content is required."}"#),
            Err("Content is required.".to_string())
        );
        assert!(
            parse_response(429, "slow down")
                .unwrap_err()
                .contains("429")
        );
    }

    #[test]
    fn state_path_per_os() {
        let env = |k: &str| match k {
            "XDG_STATE_HOME" => Some("/s".to_string()),
            "HOME" => Some("/h".to_string()),
            "LOCALAPPDATA" => Some("L".to_string()),
            _ => None,
        };
        assert_eq!(
            default_state_path(&env, false).unwrap(),
            Path::new("/s/mcsrv-tui/uploads.json")
        );
        let e2 = |k: &str| (k == "HOME").then(|| "/h".to_string());
        assert_eq!(
            default_state_path(&e2, false).unwrap(),
            Path::new("/h/.local/state/mcsrv-tui/uploads.json")
        );
        assert!(default_state_path(&env, true).unwrap().starts_with("L"));
    }
}
