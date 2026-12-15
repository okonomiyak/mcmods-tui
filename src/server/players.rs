//! プレイヤー関連の JSON (whitelist / ops / banned-players / banned-ips) と UUID の解決。
//!
//! 書き込みは「直前にディスクから読み直す → 1 件だけ変更 → 元ファイルを `.bak` に退避 →
//! 一時ファイルに書いて rename」の順で行い、知らないフィールドはそのまま残す。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use md5::{Digest, Md5};
use serde_json::{Map, Value};

pub type Entry = Map<String, Value>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Whitelist,
    Ops,
    Bans,
    IpBans,
}

impl ListKind {
    pub const ALL: [ListKind; 4] = [
        ListKind::Whitelist,
        ListKind::Ops,
        ListKind::Bans,
        ListKind::IpBans,
    ];

    pub fn file_name(self) -> &'static str {
        match self {
            ListKind::Whitelist => "whitelist.json",
            ListKind::Ops => "ops.json",
            ListKind::Bans => "banned-players.json",
            ListKind::IpBans => "banned-ips.json",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ListKind::Whitelist => "ホワイトリスト",
            ListKind::Ops => "OP",
            ListKind::Bans => "BAN",
            ListKind::IpBans => "IP BAN",
        }
    }

    /// 識別に使うフィールド。
    pub fn key_field(self) -> &'static str {
        match self {
            ListKind::IpBans => "ip",
            _ => "name",
        }
    }
}

/// 読み込んだ 1 つのリスト。
#[derive(Debug, Clone)]
pub struct PlayerList {
    pub kind: ListKind,
    pub path: PathBuf,
    pub entries: Vec<Entry>,
    pub exists: bool,
}

pub fn load_list(dir: &Path, kind: ListKind) -> Result<PlayerList, String> {
    let path = dir.join(kind.file_name());
    let (entries, exists) = match fs::read(&path) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            let text = text.trim_start_matches('\u{feff}');
            if text.trim().is_empty() {
                (Vec::new(), true)
            } else {
                let v: Value = serde_json::from_str(text)
                    .map_err(|e| format!("{} を解析できません: {e}", kind.file_name()))?;
                let Value::Array(a) = v else {
                    return Err(format!("{} が配列ではありません", kind.file_name()));
                };
                let mut entries = Vec::new();
                for item in a {
                    match item {
                        Value::Object(o) => entries.push(o),
                        _ => {
                            return Err(format!("{} に想定外の要素があります", kind.file_name()));
                        }
                    }
                }
                (entries, true)
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Vec::new(), false),
        Err(e) => return Err(format!("{} を読めません: {e}", kind.file_name())),
    };
    Ok(PlayerList {
        kind,
        path,
        entries,
        exists,
    })
}

impl PlayerList {
    pub fn key_of(&self, e: &Entry) -> String {
        e.get(self.kind.key_field())
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    }

    /// 名前 (IP) の大文字小文字を無視した位置。
    pub fn position(&self, key: &str) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| self.key_of(e).eq_ignore_ascii_case(key))
    }

    pub fn position_uuid(&self, uuid: &str) -> Option<usize> {
        let norm = |s: &str| s.replace('-', "").to_lowercase();
        self.entries.iter().position(|e| {
            e.get("uuid")
                .and_then(|v| v.as_str())
                .is_some_and(|u| norm(u) == norm(uuid))
        })
    }

    /// Minecraft と同じ 2 スペースの整形。
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(&self.entries).unwrap_or_else(|_| "[]".into())
    }
}

/// 1 件の変更。
#[derive(Debug, Clone)]
pub enum Change {
    Add(Entry),
    Remove(String),
    SetLevel(String, i64),
    ToggleBypass(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Applied {
    Done(String),
    /// 変更なし (メッセージ)。
    Nothing(String),
}

/// 直前にディスクから読み直して `change` を適用し、保存する。
/// `bak_done` が false なら、保存前に元のファイルを `<file>.bak` へコピーする。
pub fn apply_change(
    dir: &Path,
    kind: ListKind,
    change: &Change,
    bak_done: &mut bool,
) -> Result<Applied, String> {
    let mut list = load_list(dir, kind)?;
    let msg = match change {
        Change::Add(e) => {
            let key = list.key_of(e);
            let dup = list.position(&key).is_some()
                || e.get("uuid")
                    .and_then(|v| v.as_str())
                    .is_some_and(|u| list.position_uuid(u).is_some());
            if dup {
                return Ok(Applied::Nothing(format!("{key} は既に登録されています")));
            }
            list.entries.push(e.clone());
            format!("{key} を追加しました")
        }
        Change::Remove(key) => match list.position(key) {
            Some(i) => {
                list.entries.remove(i);
                format!("{key} を削除しました")
            }
            None => return Ok(Applied::Nothing(format!("{key} が見つかりません"))),
        },
        Change::SetLevel(key, lv) => match list.position(key) {
            Some(i) => {
                list.entries[i].insert("level".into(), Value::from(*lv));
                format!("{key} の権限レベルを {lv} にしました")
            }
            None => return Ok(Applied::Nothing(format!("{key} が見つかりません"))),
        },
        Change::ToggleBypass(key) => match list.position(key) {
            Some(i) => {
                let cur = list.entries[i]
                    .get("bypassesPlayerLimit")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                list.entries[i].insert("bypassesPlayerLimit".into(), Value::Bool(!cur));
                format!("{key} の bypassesPlayerLimit を {} にしました", !cur)
            }
            None => return Ok(Applied::Nothing(format!("{key} が見つかりません"))),
        },
    };
    write_list(&list, bak_done)?;
    Ok(Applied::Done(msg))
}

fn write_list(list: &PlayerList, bak_done: &mut bool) -> Result<(), String> {
    if list.exists && !*bak_done {
        let bak = list
            .path
            .with_file_name(format!("{}.bak", list.kind.file_name()));
        fs::copy(&list.path, &bak).map_err(|e| format!("バックアップを作れません: {e}"))?;
        *bak_done = true;
    }
    let tmp = list
        .path
        .with_file_name(format!("{}.tmp", list.kind.file_name()));
    let res = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(list.to_json().as_bytes())?;
        f.sync_all()?;
        fs::rename(&tmp, &list.path)
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("保存に失敗しました: {e}"));
    }
    Ok(())
}

// ---------- 新しいエントリ ----------

/// `yyyy-MM-dd HH:mm:ss Z` (UTC)。
pub fn created_stamp(secs: u64) -> String {
    let s = crate::update::utc_stamp(secs); // YYYYMMDD-HHMMSS
    format!(
        "{}-{}-{} {}:{}:{} +0000",
        &s[0..4],
        &s[4..6],
        &s[6..8],
        &s[9..11],
        &s[11..13],
        &s[13..15]
    )
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub const SOURCE: &str = "mcsrv-tui";

fn obj(pairs: Vec<(&str, Value)>) -> Entry {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

pub fn new_entry(kind: ListKind, name: &str, uuid: &str, reason: &str, op_level: i64) -> Entry {
    let created = Value::from(created_stamp(now_secs()));
    match kind {
        ListKind::Whitelist => obj(vec![("uuid", uuid.into()), ("name", name.into())]),
        ListKind::Ops => obj(vec![
            ("uuid", uuid.into()),
            ("name", name.into()),
            ("level", op_level.into()),
            ("bypassesPlayerLimit", false.into()),
        ]),
        ListKind::Bans => obj(vec![
            ("uuid", uuid.into()),
            ("name", name.into()),
            ("created", created),
            ("source", SOURCE.into()),
            ("expires", "forever".into()),
            ("reason", reason.into()),
        ]),
        ListKind::IpBans => obj(vec![
            ("ip", name.into()),
            ("created", created),
            ("source", SOURCE.into()),
            ("expires", "forever".into()),
            ("reason", reason.into()),
        ]),
    }
}

// ---------- UUID ----------

/// オフラインモードの UUID (Minecraft と同じ: "OfflinePlayer:<名前>" の MD5 から作る UUID v3)。
pub fn offline_uuid(name: &str) -> String {
    let mut h = Md5::new();
    h.update(format!("OfflinePlayer:{name}").as_bytes());
    let mut b: [u8; 16] = h.finalize().into();
    b[6] = (b[6] & 0x0f) | 0x30;
    b[8] = (b[8] & 0x3f) | 0x80;
    dashed(&hex::encode(b))
}

/// 32 桁の 16 進数をハイフン区切りの UUID にする。
pub fn dashed(hex32: &str) -> String {
    let h = hex32.replace('-', "").to_lowercase();
    if h.len() != 32 {
        return hex32.to_string();
    }
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// `usercache.json` から (uuid, 正しい大文字小文字の名前) を探す。
pub fn usercache_lookup(dir: &Path, name: &str) -> Option<(String, String)> {
    let text = fs::read_to_string(dir.join("usercache.json")).ok()?;
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    v.as_array()?.iter().find_map(|e| {
        let n = e.get("name")?.as_str()?;
        let u = e.get("uuid")?.as_str()?;
        n.eq_ignore_ascii_case(name)
            .then(|| (dashed(u), n.to_string()))
    })
}

pub const MOJANG_API: &str = "https://api.mojang.com";

/// Mojang API で名前から UUID を引く。見つからなければ Ok(None)。
pub async fn mojang_lookup(base: &str, name: &str) -> Result<Option<(String, String)>, String> {
    let client = crate::api::build_client_with_timeout(base, 10).map_err(|e| e.to_string())?;
    let url = format!(
        "{}/users/profiles/minecraft/{}",
        base.trim_end_matches('/'),
        name
    );
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Mojang API に接続できません: {e}"))?;
    let status = resp.status();
    if status.as_u16() == 404 || status.as_u16() == 204 {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(format!(
            "Mojang API が HTTP {} を返しました",
            status.as_u16()
        ));
    }
    let v: Value = resp
        .json()
        .await
        .map_err(|e| format!("Mojang API の応答を読めません: {e}"))?;
    let id = v.get("id").and_then(|x| x.as_str());
    match id {
        Some(id) if id.replace('-', "").len() == 32 => Ok(Some((
            dashed(id),
            v.get("name")
                .and_then(|x| x.as_str())
                .unwrap_or(name)
                .to_string(),
        ))),
        _ => Err("Mojang API の応答が不正です".into()),
    }
}

/// プレイヤー名として妥当か (1〜16 文字の英数字・`_`・`.`)。
pub fn valid_player_name(s: &str) -> bool {
    (1..=16).contains(&s.chars().count())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
}

/// server.properties の真偽値。
pub fn prop_bool(dir: &Path, key: &str, default: bool) -> bool {
    fs::read(dir.join("server.properties"))
        .ok()
        .and_then(|b| super::props::Props::parse(&b).get(key))
        .map(|v| v.trim().eq_ignore_ascii_case("true"))
        .unwrap_or(default)
}

pub fn op_permission_level(dir: &Path) -> i64 {
    fs::read(dir.join("server.properties"))
        .ok()
        .and_then(|b| super::props::Props::parse(&b).get("op-permission-level"))
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|n| (1..=4).contains(n))
        .unwrap_or(4)
}
