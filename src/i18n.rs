//! 表示文字列のカタログ。`ja` が既定、`en` も内蔵。
//!
//! - 引く順: ユーザーの上書き (`mcsrv.strings`) → 現在の言語 (自作言語は未定義なら ja) → ja → ID そのもの。
//! - プレースホルダは `{name}` (名前つき)。`t!("id", name = value)` で埋める。
//! - 言語の状態はスレッドごと (UI スレッドが持つ)。`install_global` で他スレッドの既定にもできる。

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};

use crate::keymap::ActionDef;

mod catalog;
pub use catalog::CATALOG;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lang {
    /// "ja" / "en" / 自作言語名。
    pub name: String,
    /// `mcsrv.strings` による上書き (言語によらず最優先)。
    pub overrides: HashMap<String, String>,
    /// `mcsrv.define_lang` で作った言語の表。
    pub custom: HashMap<String, HashMap<String, String>>,
}

impl Lang {
    pub fn named(name: &str) -> Self {
        Lang {
            name: name.into(),
            ..Default::default()
        }
    }

    /// 文字列を引く (見つからなければ ID そのもの)。
    pub fn get(&self, id: &str) -> String {
        self.lookup(id).unwrap_or_else(|| id.to_string())
    }

    pub fn lookup(&self, id: &str) -> Option<String> {
        if let Some(s) = self.overrides.get(id) {
            return Some(s.clone());
        }
        match self.name.as_str() {
            "ja" | "" => {}
            "en" => {
                if let Some(s) = builtin(id, true) {
                    return Some(s.to_string());
                }
            }
            other => {
                if let Some(s) = self.custom.get(other).and_then(|m| m.get(id)) {
                    return Some(s.clone());
                }
            }
        }
        builtin(id, false).map(str::to_string)
    }

    /// 指定された名前を言語名にする。自作言語はそのまま、内蔵は別名も受ける。
    pub fn resolve(&self, name: &str) -> Option<String> {
        if self.custom.contains_key(name) {
            return Some(name.to_string());
        }
        builtin_alias(name).map(str::to_string)
    }
}

/// `en_US`・`ja_JP.UTF-8` などを内蔵言語の名前にする (大文字小文字は問わない)。
pub fn builtin_alias(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    let base = lower.split(['.', '@']).next().unwrap_or_default();
    let (lang, region) = match base.split_once(['-', '_']) {
        Some((l, r)) => (l, Some(r)),
        None => (base, None),
    };
    let region_ok = region.is_none_or(|r| {
        (r.len() == 2 && r.bytes().all(|b| b.is_ascii_alphabetic()))
            || (r.len() == 3 && r.bytes().all(|b| b.is_ascii_digit()))
    });
    BUILTIN_LANGS
        .iter()
        .map(|(code, _)| *code)
        .find(|c| *c == lang && region_ok)
}

/// 選んだ言語を覚えておくファイル (状態フォルダの中)。
const SAVED_FILE: &str = "lang";

/// `:lang` で選んだ言語を読む。
pub fn load_saved(state_dir: &std::path::Path) -> Option<String> {
    let s = std::fs::read_to_string(state_dir.join(SAVED_FILE)).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// `:lang` で選んだ言語を覚える。
pub fn save(state_dir: &std::path::Path, name: &str) -> std::io::Result<()> {
    crate::addon::write_atomic(&state_dir.join(SAVED_FILE), name.as_bytes())
}

static INDEX: LazyLock<HashMap<&str, (&str, &str)>> = LazyLock::new(|| {
    CATALOG
        .iter()
        .map(|(id, ja, en)| (*id, (*ja, *en)))
        .collect()
});

fn builtin(id: &str, en: bool) -> Option<&'static str> {
    let &(ja, english) = INDEX.get(id)?;
    if en {
        (!english.is_empty()).then_some(english)
    } else {
        Some(ja)
    }
}

thread_local! {
    static LOCAL: RefCell<Option<Lang>> = const { RefCell::new(None) };
}
static GLOBAL: RwLock<Option<Lang>> = RwLock::new(None);

/// このスレッド (UI スレッド) の言語を設定する。
pub fn install(l: Lang) {
    LOCAL.with(|c| *c.borrow_mut() = Some(l));
}

/// 他のスレッドから引くときの既定 (main が呼ぶ)。
pub fn install_global(l: Lang) {
    if let Ok(mut g) = GLOBAL.write() {
        *g = Some(l);
    }
}

pub fn current() -> Lang {
    LOCAL
        .with(|c| c.borrow().clone())
        .or_else(|| GLOBAL.read().ok().and_then(|g| g.clone()))
        .unwrap_or_default()
}

pub fn tr(id: &str) -> String {
    let local = LOCAL.with(|c| c.borrow().as_ref().map(|l| l.get(id)));
    if let Some(s) = local {
        return s;
    }
    if let Ok(g) = GLOBAL.read()
        && let Some(l) = g.as_ref()
    {
        return l.get(id);
    }
    Lang::default().get(id)
}

/// `{name}` を埋める。未知の名前はそのまま残す。
pub fn tr_args(id: &str, args: &[(&str, String)]) -> String {
    fill(&tr(id), args)
}

pub fn fill(text: &str, args: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        if let Some(j) = rest[i..].find('}') {
            let name = &rest[i + 1..i + j];
            if let Some((_, v)) = args.iter().find(|(k, _)| *k == name) {
                out.push_str(v);
            } else {
                out.push_str(&rest[i..i + j + 1]);
            }
            rest = &rest[i + j + 1..];
        } else {
            out.push_str(&rest[i..]);
            rest = "";
        }
    }
    out.push_str(rest);
    out
}

/// `t!("id")` / `t!("id", name = value, ...)`
#[macro_export]
macro_rules! t {
    ($id:expr) => {
        $crate::i18n::tr($id)
    };
    ($id:expr, $($k:ident = $v:expr),+ $(,)?) => {
        $crate::i18n::tr_args($id, &[$((stringify!($k), ($v).to_string())),+])
    };
}

/// アクションの説明 (現在の言語。`action.<name>` を上書きできる)。
pub fn action_desc(d: &ActionDef) -> String {
    let id = format!("action.{}", d.name);
    let l = current();
    if let Some(s) = l.overrides.get(&id) {
        return s.clone();
    }
    if let Some(s) = l.custom.get(&l.name).and_then(|m| m.get(&id)) {
        return s.clone();
    }
    if l.name == "en" {
        d.en.to_string()
    } else {
        d.ja.to_string()
    }
}

/// 内蔵言語の名前と、その言語での呼び名。
pub const BUILTIN_LANGS: &[(&str, &str)] = &[("ja", "日本語"), ("en", "English")];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_chain_and_placeholders() {
        let mut l = Lang::named("en");
        assert_eq!(l.get("no.such.id"), "no.such.id");
        l.overrides.insert("x".into(), "over {n}".into());
        assert_eq!(fill(&l.get("x"), &[("n", "5".into())]), "over 5");
        // unknown placeholder stays
        assert_eq!(fill("a {zz} b", &[("n", "1".into())]), "a {zz} b");
        // custom language falls back to ja for missing ids
        let mut c = Lang::named("xx");
        c.custom.insert(
            "xx".into(),
            HashMap::from([("tab.logs".into(), "LOG".into())]),
        );
        assert_eq!(c.get("tab.logs"), "LOG");
        assert_eq!(c.get("tab.mods"), "MOD");
        assert_eq!(c.get("tab.overview"), "概要");
        // en is complete enough to differ
        assert_eq!(Lang::named("en").get("tab.overview"), "Overview");
    }

    #[test]
    fn every_catalog_entry_has_matching_placeholders() {
        fn names(s: &str) -> Vec<String> {
            let mut v: Vec<String> = Vec::new();
            let mut rest = s;
            while let Some(i) = rest.find('{') {
                if let Some(j) = rest[i..].find('}') {
                    let n = &rest[i + 1..i + j];
                    if n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                        && !v.contains(&n.to_string())
                    {
                        v.push(n.to_string());
                    }
                    rest = &rest[i + j + 1..];
                } else {
                    break;
                }
            }
            v.sort();
            v
        }
        for (id, ja, en) in CATALOG {
            if !en.is_empty() {
                assert_eq!(names(ja), names(en), "placeholders differ in {id}");
            }
        }
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;

    /// ソース中の `t!("id")` / `tr_args("id", ..)` / `tr("id")` がすべてカタログにあること。
    #[test]
    fn every_referenced_id_exists() {
        let mut missing = Vec::new();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![root];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("i18n.rs") {
                    let s = std::fs::read_to_string(&p).unwrap();
                    for pat in ["crate::t!(\"", "tr_args(\"", "i18n::tr(\""] {
                        for part in s.split(pat).skip(1) {
                            if let Some(id) = part.split('"').next()
                                && !CATALOG.iter().any(|(i, _, _)| *i == id)
                            {
                                missing.push(format!("{id} ({})", p.display()));
                            }
                        }
                    }
                }
            }
        }
        assert!(
            missing.is_empty(),
            "ids missing from the catalog: {missing:?}"
        );
    }

    /// ひらがな・カタカナ・漢字・全角記号。
    fn japanese(s: &str) -> bool {
        s.chars().any(|c| {
            matches!(c, '\u{3000}'..='\u{30ff}' | '\u{4e00}'..='\u{9fff}' | '\u{ff01}'..='\u{ff60}')
        })
    }

    #[test]
    fn every_entry_has_both_languages_and_no_japanese_in_english() {
        for (id, ja, en) in CATALOG {
            assert!(!ja.is_empty() && !en.is_empty(), "empty text: {id}");
            assert!(!japanese(en), "Japanese left in en: {id}: {en}");
        }
        for d in crate::keymap::ACTIONS {
            assert!(!d.en.is_empty() && !japanese(d.en), "action {}", d.name);
        }
        for k in crate::server::props::known_keys() {
            let id = format!("prop.{}", k.key);
            assert!(INDEX.contains_key(id.as_str()), "missing {id}");
        }
    }

    /// Rust のソースから文字列リテラルを (行番号つきで) 取り出す。コメントは飛ばす。
    fn literals(src: &str) -> Vec<(usize, String)> {
        let c: Vec<char> = src.chars().collect();
        let at = |i: usize| c.get(i).copied().unwrap_or('\0');
        let (mut i, mut line, mut out) = (0, 1, Vec::new());
        while i < c.len() {
            match c[i] {
                '\n' => line += 1,
                '/' if at(i + 1) == '/' => {
                    while i < c.len() && c[i] != '\n' {
                        i += 1;
                    }
                    continue;
                }
                '/' if at(i + 1) == '*' => {
                    i += 2;
                    while i < c.len() && !(c[i] == '*' && at(i + 1) == '/') {
                        line += usize::from(c[i] == '\n');
                        i += 1;
                    }
                    i += 1;
                }
                // 文字リテラル ('"' を文字列の始まりにしない)
                '\'' if at(i + 1) == '\\' => {
                    i += 3;
                    while i < c.len() && c[i] != '\'' {
                        i += 1;
                    }
                }
                '\'' if at(i + 2) == '\'' => {
                    if japanese(&at(i + 1).to_string()) {
                        out.push((line, at(i + 1).to_string()));
                    }
                    i += 2;
                }
                'r' if (at(i + 1) == '"' || at(i + 1) == '#')
                    && !(i > 0
                        && c[i - 1] != 'b'
                        && (c[i - 1].is_alphanumeric() || c[i - 1] == '_')) =>
                {
                    let hashes = c[i + 1..].iter().take_while(|&&x| x == '#').count();
                    let mut j = i + 1 + hashes;
                    if at(j) == '"' {
                        j += 1;
                        let (start, first) = (j, line);
                        while j < c.len()
                            && !(c[j] == '"' && (1..=hashes).all(|k| at(j + k) == '#'))
                        {
                            line += usize::from(c[j] == '\n');
                            j += 1;
                        }
                        out.push((first, c[start..j.min(c.len())].iter().collect()));
                        i = j + hashes;
                    }
                }
                '"' => {
                    let (start, first) = (i + 1, line);
                    i += 1;
                    while i < c.len() && c[i] != '"' {
                        if c[i] == '\\' {
                            i += 1;
                        }
                        line += usize::from(at(i) == '\n');
                        i += 1;
                    }
                    out.push((first, c[start..i.min(c.len())].iter().collect()));
                }
                _ => {}
            }
            i += 1;
        }
        out
    }

    #[test]
    fn literal_scanner_skips_comments() {
        let src =
            "// \"あ\"\n/* \"い\" */ let q = '\"'; let a = \"x//y\"; let b = r#\"う\"#; // え";
        let got: Vec<String> = literals(src).into_iter().map(|(_, s)| s).collect();
        assert_eq!(got, ["x//y", "う"]);
    }

    /// 画面に出る日本語はカタログに置く。テスト以外のソースに直書きがあれば落ちる。
    #[test]
    fn no_japanese_literals_outside_the_catalog() {
        // アドオンのひな形 (利用者が書き換える Lua) だけは日本語のまま
        const TEMPLATE: &[&str] = &["-- @NAME@", "-- イベント: 参加", "-- タブ"];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![root.clone()];
        let mut bad = Vec::new();
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                let rel = p
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if !rel.ends_with(".rs") || rel == "i18n/catalog.rs" {
                    continue;
                }
                let s = std::fs::read_to_string(&p).unwrap().replace("\r\n", "\n");
                let code = s.split("#[cfg(test)]\nmod ").next().unwrap_or_default();
                for (line, text) in literals(code) {
                    let allowed = match rel.as_str() {
                        // キー操作の説明は日英の表そのもの
                        "keymap.rs" => crate::keymap::ACTIONS.iter().any(|d| d.ja == text),
                        "i18n.rs" => BUILTIN_LANGS.iter().any(|(_, n)| *n == text),
                        "addon/mod.rs" => TEMPLATE.iter().any(|t| text.contains(t)),
                        _ => false,
                    };
                    if japanese(&text) && !allowed {
                        bad.push(format!("src/{rel}:{line}: {text}"));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "Japanese literals:\n{}", bad.join("\n"));
    }

    #[test]
    fn builtin_aliases() {
        for (name, want) in [
            ("ja", "ja"),
            ("JA_jp.UTF-8", "ja"),
            ("en_US", "en"),
            ("en-GB", "en"),
            ("En", "en"),
        ] {
            assert_eq!(builtin_alias(name), Some(want), "{name}");
        }
        for name in ["", "C", "fr", "english", "en-pirate", "jaa"] {
            assert_eq!(builtin_alias(name), None, "{name}");
        }
    }

    #[test]
    fn catalog_ids_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for (id, _, _) in CATALOG {
            assert!(seen.insert(*id), "duplicate id {id}");
        }
    }
}
