//! `server.properties` の読み書き (Java の `.properties` 形式)。
//!
//! 変更していない行は元のバイト列のまま書き戻す (コメント・空行・順序・未知キー・
//! 区切り文字・エスケープ・継続行を保つ)。変更した行だけ `key=value` で書き直す。

use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    /// コメント・空行
    Other,
    Entry {
        key: String,
        value: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    /// 元のテキスト (改行を含む。継続行なら複数の物理行)。
    raw: String,
    kind: Kind,
}

/// 読み込んだ設定ファイル。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Props {
    items: Vec<Item>,
    /// UTF-8 として読めたか (そうでなければ Latin-1 として扱う)。
    utf8: bool,
}

fn decode(bytes: &[u8]) -> (String, bool) {
    match std::str::from_utf8(bytes) {
        Ok(s) => (s.to_string(), true),
        Err(_) => (bytes.iter().map(|&b| b as char).collect(), false),
    }
}

fn is_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\u{c}')
}

/// 末尾の連続するバックスラッシュが奇数個か (継続行)。
fn continues(line: &str) -> bool {
    let n = line.chars().rev().take_while(|&c| c == '\\').count();
    n % 2 == 1
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('f') => out.push('\u{c}'),
            Some('u') => {
                let hex: String = it.clone().take(4).collect();
                if hex.len() == 4
                    && hex.chars().all(|c| c.is_ascii_hexdigit())
                    && let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                {
                    out.push(ch);
                    for _ in 0..4 {
                        it.next();
                    }
                } else {
                    out.push('u');
                }
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// 論理行 (継続行を連結済み) から (key, value) を取り出す。
fn split_entry(logical: &str) -> Option<(String, String)> {
    let s = logical.trim_start_matches(is_ws);
    if s.is_empty() || s.starts_with('#') || s.starts_with('!') {
        return None;
    }
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut key = String::new();
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            key.push(c);
            if i + 1 < chars.len() {
                key.push(chars[i + 1]);
            }
            i += 2;
            continue;
        }
        if c == '=' || c == ':' || is_ws(c) {
            break;
        }
        key.push(c);
        i += 1;
    }
    // 区切り: 空白* [=:]? 空白*
    while i < chars.len() && is_ws(chars[i]) {
        i += 1;
    }
    if i < chars.len() && (chars[i] == '=' || chars[i] == ':') {
        i += 1;
    }
    while i < chars.len() && is_ws(chars[i]) {
        i += 1;
    }
    let value: String = chars[i.min(chars.len())..].iter().collect();
    Some((unescape(&key), unescape(&value)))
}

/// 値 / キーを `.properties` 用にエスケープする。
pub fn escape(s: &str, is_key: bool, utf8: bool) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for (i, c) in s.chars().enumerate() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{c}' => out.push_str("\\f"),
            ' ' if is_key || i == 0 => out.push_str("\\ "),
            '=' | ':' | '#' | '!' => {
                out.push('\\');
                out.push(c);
            }
            c if !utf8 && (c as u32) > 0xFF => out.push_str(&format!("\\u{:04X}", c as u32)),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

impl Props {
    pub fn parse(bytes: &[u8]) -> Props {
        let (text, utf8) = decode(bytes);
        let mut items = Vec::new();
        let mut cur = String::new();
        let mut logical = String::new();
        let mut in_cont = false;
        for seg in text.split_inclusive('\n') {
            let body = seg.trim_end_matches(['\n', '\r']);
            cur.push_str(seg);
            if in_cont {
                logical.push_str(body.trim_start_matches(is_ws));
            } else {
                logical.clear();
                logical.push_str(body);
            }
            // 継続行の判定: コメント行・空行は継続しない
            let first_is_comment = !in_cont && {
                let t = body.trim_start_matches(is_ws);
                t.starts_with('#') || t.starts_with('!')
            };
            if !first_is_comment && continues(body) {
                logical.pop(); // 末尾の `\` を落とす
                in_cont = true;
                continue;
            }
            in_cont = false;
            let kind = match split_entry(&logical) {
                Some((key, value)) => Kind::Entry { key, value },
                None => Kind::Other,
            };
            items.push(Item {
                raw: std::mem::take(&mut cur),
                kind,
            });
        }
        if !cur.is_empty() {
            // 末尾が継続行のまま終わっている
            let kind = match split_entry(&logical) {
                Some((key, value)) => Kind::Entry { key, value },
                None => Kind::Other,
            };
            items.push(Item { raw: cur, kind });
        }
        Props { items, utf8 }
    }

    /// 空の設定 (ファイルが無いとき)。
    pub fn empty() -> Props {
        Props {
            items: Vec::new(),
            utf8: true,
        }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut text = String::new();
        for it in &self.items {
            text.push_str(&it.raw);
        }
        if self.utf8 {
            text.into_bytes()
        } else {
            text.chars().map(|c| c as u32 as u8).collect()
        }
    }

    /// キー一覧 (ファイル内の初出順、重複は 1 つ)。
    pub fn keys(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for it in &self.items {
            if let Kind::Entry { key, .. } = &it.kind
                && seen.insert(key.clone())
            {
                out.push(key.clone());
            }
        }
        out
    }

    /// 値 (同じキーが複数あれば最後のもの。Java と同じ)。
    pub fn get(&self, key: &str) -> Option<String> {
        self.items.iter().rev().find_map(|it| match &it.kind {
            Kind::Entry { key: k, value } if k == key => Some(value.clone()),
            _ => None,
        })
    }

    pub fn contains(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// 値を設定する。同じ値なら何もしない。
    pub fn set(&mut self, key: &str, value: &str) {
        let utf8 = self.utf8;
        let pos = self
            .items
            .iter()
            .rposition(|it| matches!(&it.kind, Kind::Entry { key: k, .. } if k == key));
        let line = |eol: &str| {
            format!(
                "{}={}{}",
                escape(key, true, utf8),
                escape(value, false, utf8),
                eol
            )
        };
        match pos {
            Some(i) => {
                if matches!(&self.items[i].kind, Kind::Entry { value: v, .. } if v == value) {
                    return;
                }
                let raw = &self.items[i].raw;
                let eol = if raw.ends_with("\r\n") {
                    "\r\n"
                } else if raw.ends_with('\n') {
                    "\n"
                } else {
                    ""
                };
                // 末尾に改行が無い最終行は、後続の行が増えるときだけ改行を補う
                self.items[i] = Item {
                    raw: line(eol),
                    kind: Kind::Entry {
                        key: key.to_string(),
                        value: value.to_string(),
                    },
                };
            }
            None => {
                if let Some(last) = self.items.last_mut()
                    && !last.raw.ends_with('\n')
                {
                    let eol = if last.raw.contains("\r\n") {
                        "\r\n"
                    } else {
                        "\n"
                    };
                    last.raw.push_str(eol);
                }
                self.items.push(Item {
                    raw: line("\n"),
                    kind: Kind::Entry {
                        key: key.to_string(),
                        value: value.to_string(),
                    },
                });
            }
        }
    }

    /// キー → 値 (最後の定義)。
    pub fn map(&self) -> HashMap<String, String> {
        let mut m = HashMap::new();
        for it in &self.items {
            if let Kind::Entry { key, value } = &it.kind {
                m.insert(key.clone(), value.clone());
            }
        }
        m
    }
}

// ---------- 既知キー ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    Bool,
    Int { min: i64, max: i64 },
    Enum(&'static [&'static str]),
    Str,
}

#[derive(Debug, Clone, Copy)]
pub struct KeyDef {
    pub key: &'static str,
    pub ty: Ty,
    pub default: &'static str,
}

const DIFFICULTY: &[&str] = &["peaceful", "easy", "normal", "hard"];
const GAMEMODE: &[&str] = &["survival", "creative", "adventure", "spectator"];
const LEVEL_TYPE: &[&str] = &[
    "minecraft:normal",
    "minecraft:flat",
    "minecraft:large_biomes",
    "minecraft:amplified",
    "minecraft:single_biome_surrounding",
];
const COMPRESSION: &[&str] = &["deflate", "lz4", "none"];

macro_rules! kd {
    ($k:expr, $t:expr, $d:expr) => {
        KeyDef {
            key: $k,
            ty: $t,
            default: $d,
        }
    };
}

fn int(min: i64, max: i64) -> Ty {
    Ty::Int { min, max }
}

/// 既知キー (表示順)。
pub fn known_keys() -> Vec<KeyDef> {
    vec![
        kd!("motd", Ty::Str, "A Minecraft Server"),
        kd!("server-port", int(1, 65535), "25565"),
        kd!("max-players", int(0, 2_147_483_647), "20"),
        kd!("difficulty", Ty::Enum(DIFFICULTY), "easy"),
        kd!("gamemode", Ty::Enum(GAMEMODE), "survival"),
        kd!("force-gamemode", Ty::Bool, "false"),
        kd!("hardcore", Ty::Bool, "false"),
        kd!("pvp", Ty::Bool, "true"),
        kd!("online-mode", Ty::Bool, "true"),
        kd!("white-list", Ty::Bool, "false"),
        kd!("enforce-whitelist", Ty::Bool, "false"),
        kd!("view-distance", int(3, 32), "10"),
        kd!("simulation-distance", int(3, 32), "10"),
        kd!("spawn-protection", int(0, 2_147_483_647), "16"),
        kd!("level-name", Ty::Str, "world"),
        kd!("level-seed", Ty::Str, ""),
        kd!("level-type", Ty::Enum(LEVEL_TYPE), "minecraft:normal"),
        kd!("allow-flight", Ty::Bool, "false"),
        kd!("allow-nether", Ty::Bool, "true"),
        kd!("enable-command-block", Ty::Bool, "false"),
        kd!("max-world-size", int(1, 29_999_984), "29999984"),
        kd!(
            "network-compression-threshold",
            int(-1, 2_147_483_647),
            "256"
        ),
        kd!("player-idle-timeout", int(0, 2_147_483_647), "0"),
        kd!("enable-rcon", Ty::Bool, "false"),
        kd!("rcon.port", int(1, 65535), "25575"),
        kd!("rcon.password", Ty::Str, ""),
        kd!("enable-query", Ty::Bool, "false"),
        kd!("query.port", int(1, 65535), "25565"),
        kd!("enable-status", Ty::Bool, "true"),
        kd!("resource-pack", Ty::Str, ""),
        kd!("resource-pack-sha1", Ty::Str, ""),
        kd!("require-resource-pack", Ty::Bool, "false"),
        kd!("sync-chunk-writes", Ty::Bool, "true"),
        kd!("op-permission-level", int(0, 4), "4"),
        kd!("function-permission-level", int(1, 4), "2"),
        kd!("generate-structures", Ty::Bool, "true"),
        kd!("spawn-monsters", Ty::Bool, "true"),
        kd!("spawn-animals", Ty::Bool, "true"),
        kd!("spawn-npcs", Ty::Bool, "true"),
        kd!("max-tick-time", int(-1, i64::MAX), "60000"),
        kd!("entity-broadcast-range-percentage", int(10, 1000), "100"),
        kd!("use-native-transport", Ty::Bool, "true"),
        kd!("hide-online-players", Ty::Bool, "false"),
        kd!("prevent-proxy-connections", Ty::Bool, "false"),
        kd!("enforce-secure-profile", Ty::Bool, "true"),
        kd!("accepts-transfers", Ty::Bool, "false"),
        kd!("region-file-compression", Ty::Enum(COMPRESSION), "deflate"),
        kd!("log-ips", Ty::Bool, "true"),
        kd!("broadcast-console-to-ops", Ty::Bool, "true"),
        kd!("broadcast-rcon-to-ops", Ty::Bool, "true"),
        kd!("rate-limit", int(0, 2_147_483_647), "0"),
        kd!("text-filtering-config", Ty::Str, ""),
        kd!("initial-enabled-packs", Ty::Str, "vanilla"),
        kd!("initial-disabled-packs", Ty::Str, ""),
        kd!("pause-when-empty-seconds", int(-1, 2_147_483_647), "60"),
    ]
}

pub fn find_def(key: &str) -> Option<KeyDef> {
    known_keys().into_iter().find(|d| d.key == key)
}

/// 入力値を検証して正規化した値を返す。
pub fn validate(def: Option<&KeyDef>, input: &str) -> Result<String, String> {
    let Some(def) = def else {
        return Ok(input.to_string());
    };
    match def.ty {
        Ty::Str => Ok(input.to_string()),
        Ty::Bool => match input.trim().to_ascii_lowercase().as_str() {
            "true" => Ok("true".into()),
            "false" => Ok("false".into()),
            _ => Err(crate::t!("props.expect_bool")),
        },
        Ty::Int { min, max } => {
            let n: i64 = input
                .trim()
                .parse()
                .map_err(|_| crate::t!("props.expect_int"))?;
            if n < min || n > max {
                return Err(crate::t!("props.expect_range", min = min, max = max));
            }
            Ok(n.to_string())
        }
        Ty::Enum(opts) => {
            let v = input.trim();
            if let Some(o) = opts.iter().find(|o| o.eq_ignore_ascii_case(v)) {
                Ok((*o).to_string())
            } else {
                Err(crate::t!("props.expect_one_of", list = opts.join(", ")))
            }
        }
    }
}

/// 型の説明 (下部の説明欄用)。
pub fn ty_label(ty: Ty) -> String {
    match ty {
        Ty::Bool => crate::t!("props.ty_bool"),
        Ty::Int { min, max } => {
            if max == i64::MAX || max >= 2_147_483_647 {
                crate::t!("props.ty_int_min", min = min)
            } else {
                crate::t!("props.ty_int_range", min = min, max = max)
            }
        }
        Ty::Enum(o) => crate::t!("props.ty_choice", list = o.join(" / ")),
        Ty::Str => crate::t!("props.ty_str"),
    }
}
