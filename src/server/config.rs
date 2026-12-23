//! コンフィグビューア用の読み取り専用ロジック (ツリー・ファイル判定・簡易ハイライト)。

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// これより大きいファイルは中身を読まない。
pub const MAX_VIEW_BYTES: u64 = 2 * 1024 * 1024;
/// 1 フォルダで表示するエントリの上限 (巨大フォルダでの固まり防止)。
const MAX_DIR_ENTRIES: usize = 3000;
/// 名前検索で調べるエントリの総数の上限と深さ。
const MAX_WALK: usize = 30_000;
const MAX_DEPTH: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    /// 表示名 (`config` / `world/serverconfig` など)。
    pub name: String,
    pub path: PathBuf,
}

/// 存在するルートだけを返す: `config/`、`<level>/serverconfig/`、`defaultconfigs/`。
pub fn roots(dir: &Path, level: &str) -> Vec<Root> {
    let mut v = Vec::new();
    let mut add = |name: String, path: PathBuf| {
        if path.is_dir() {
            v.push(Root { name, path });
        }
    };
    add("config".into(), dir.join("config"));
    let safe_level = !level.is_empty() && level != ".." && !level.contains(['/', '\\']);
    if safe_level {
        add(
            format!("{level}/serverconfig"),
            dir.join(level).join("serverconfig"),
        );
    }
    add("defaultconfigs".into(), dir.join("defaultconfigs"));
    v
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub expanded: bool,
    pub is_root: bool,
}

/// フォルダの中身: フォルダが先、そのあと大文字小文字を区別しない名前順。
pub fn list_dir(path: &Path) -> Vec<(String, PathBuf, bool)> {
    let Ok(rd) = fs::read_dir(path) else {
        return Vec::new();
    };
    let mut v: Vec<(String, PathBuf, bool)> = rd
        .flatten()
        .take(MAX_DIR_ENTRIES)
        .map(|e| {
            let p = e.path();
            let is_dir = fs::metadata(&p).map(|m| m.is_dir()).unwrap_or(false);
            (e.file_name().to_string_lossy().into_owned(), p, is_dir)
        })
        .collect();
    v.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
            .then_with(|| a.0.cmp(&b.0))
    });
    v
}

/// 展開状態からツリーの表示行を作る。
pub fn build_rows(roots: &[Root], expanded: &HashSet<PathBuf>) -> Vec<Row> {
    fn walk(path: &Path, depth: usize, expanded: &HashSet<PathBuf>, out: &mut Vec<Row>) {
        for (name, p, is_dir) in list_dir(path) {
            let open = is_dir && expanded.contains(&p);
            out.push(Row {
                path: p.clone(),
                name,
                depth,
                is_dir,
                expanded: open,
                is_root: false,
            });
            if open && depth < MAX_DEPTH {
                walk(&p, depth + 1, expanded, out);
            }
        }
    }
    let mut out = Vec::new();
    for r in roots {
        let open = expanded.contains(&r.path);
        out.push(Row {
            path: r.path.clone(),
            name: r.name.clone(),
            depth: 0,
            is_dir: true,
            expanded: open,
            is_root: true,
        });
        if open {
            walk(&r.path, 1, expanded, &mut out);
        }
    }
    out
}

/// 折りたたまれた部分も含めた全エントリ (表示順)。名前検索用。
pub fn walk_all(roots: &[Root]) -> Vec<(PathBuf, String)> {
    fn rec(path: &Path, depth: usize, out: &mut Vec<(PathBuf, String)>) {
        if depth > MAX_DEPTH {
            return;
        }
        for (name, p, is_dir) in list_dir(path) {
            if out.len() >= MAX_WALK {
                return;
            }
            out.push((p.clone(), name));
            if is_dir {
                rec(&p, depth + 1, out);
            }
        }
    }
    let mut out = Vec::new();
    for r in roots {
        out.push((r.path.clone(), r.name.clone()));
        rec(&r.path, 1, &mut out);
    }
    out
}

/// `from` の次 (または前) にある、名前が `pat` を含むエントリ。端で折り返す。
pub fn find_name(
    all: &[(PathBuf, String)],
    from: Option<&Path>,
    forward: bool,
    pat: &str,
) -> Option<PathBuf> {
    let n = all.len();
    if n == 0 || pat.is_empty() {
        return None;
    }
    let pat = pat.to_lowercase();
    let start = from
        .and_then(|f| all.iter().position(|(p, _)| p == f))
        .unwrap_or(if forward { n - 1 } else { 0 });
    (1..=n)
        .map(|s| {
            if forward {
                (start + s) % n
            } else {
                (start + n - (s % n)) % n
            }
        })
        .find(|&i| all[i].1.to_lowercase().contains(&pat))
        .map(|i| all[i].0.clone())
}

// ---------- ファイルの読み込み ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Text(Vec<String>),
    /// 中身は出さない (理由つき)。
    Skipped(String),
}

#[derive(Debug, Clone)]
pub struct FileView {
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub content: Content,
}

/// バイト列を表示用の文字列にする。バイナリらしければ Err(理由)。
pub fn decode(bytes: &[u8]) -> Result<String, String> {
    if bytes.contains(&0) {
        return Err(crate::t!("cfgfile.binary_file_contains_nul"));
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Ok(s.to_string()),
        Err(_) => {
            let s = String::from_utf8_lossy(bytes).into_owned();
            let total = s.chars().count().max(1);
            let bad = s.chars().filter(|&c| c == '\u{FFFD}').count();
            // 少しの不正バイトは許す (Latin-1 混じりのコメントなど)
            if bad * 50 > total {
                Err(crate::t!("cfgfile.cannot_read_as_text"))
            } else {
                Ok(s)
            }
        }
    }
}

/// 表示用に整える: タブは空白 4 つ、制御文字は除く。
pub fn sanitize(l: &str) -> String {
    l.chars()
        .flat_map(|c| match c {
            '\t' => vec![' '; 4],
            c if (c as u32) < 0x20 || c as u32 == 0x7f => vec![],
            c => vec![c],
        })
        .collect()
}

pub fn split_lines(s: &str) -> Vec<String> {
    let mut v: Vec<String> = s
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
        .collect();
    if v.last().is_some_and(|l| l.is_empty()) {
        v.pop();
    }
    v
}

pub fn load_file(path: &Path) -> Result<FileView, String> {
    let md = fs::metadata(path).map_err(|e| e.to_string())?;
    let size = md.len();
    let modified = md.modified().ok();
    let content = if size > MAX_VIEW_BYTES {
        Content::Skipped(crate::i18n::tr_args(
            "cfgfile.too_large_to_show",
            &[("0", (crate::server::fmt_size(size)).to_string())],
        ))
    } else {
        let bytes = fs::read(path).map_err(|e| e.to_string())?;
        match decode(&bytes) {
            Ok(s) => Content::Text(split_lines(&s).iter().map(|l| sanitize(l)).collect()),
            Err(why) => Content::Skipped(why),
        }
    };
    Ok(FileView {
        size,
        modified,
        content,
    })
}

// ---------- 簡易シンタックスハイライト ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Comment,
    Key,
    Section,
    Str,
    Num,
    Bool,
}

/// 行内の色付け範囲 (バイト範囲)。重ならず、順に並ぶ。
pub type Token = (usize, usize, Kind);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fmt {
    Toml,
    Props,
    Json,
    Yaml,
    Snbt,
    Text,
}

fn fmt_of(ext: &str) -> Option<Fmt> {
    Some(match ext.to_ascii_lowercase().as_str() {
        "toml" => Fmt::Toml,
        "json" | "json5" | "mcmeta" => Fmt::Json,
        "properties" | "cfg" | "conf" | "ini" => Fmt::Props,
        "yml" | "yaml" => Fmt::Yaml,
        "snbt" => Fmt::Snbt,
        "txt" => Fmt::Text,
        _ => return None,
    })
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '+')
}

fn looks_numeric(w: &str, snbt: bool) -> bool {
    let mut w = w;
    if snbt {
        // 1b 2s 3L 1.5f 2d
        if let Some(c) = w.chars().last()
            && matches!(c.to_ascii_lowercase(), 'b' | 's' | 'l' | 'f' | 'd')
            && w.len() > 1
        {
            w = &w[..w.len() - 1];
        }
    }
    let w = w.strip_prefix(['-', '+']).unwrap_or(w);
    if let Some(h) = w.strip_prefix("0x").or_else(|| w.strip_prefix("0X")) {
        return !h.is_empty() && h.chars().all(|c| c.is_ascii_hexdigit() || c == '_');
    }
    let mut digits = 0;
    for c in w.chars() {
        match c {
            '0'..='9' => digits += 1,
            '_' | '.' | 'e' | 'E' | '+' | '-' => {}
            _ => return false,
        }
    }
    digits > 0
        && w.chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit() || c == '.')
}

fn word_kind(w: &str, fmt: Fmt) -> Option<Kind> {
    match w {
        "true" | "false" | "null" | "True" | "False" | "TRUE" | "FALSE" => Some(Kind::Bool),
        _ if looks_numeric(w, fmt == Fmt::Snbt) => Some(Kind::Num),
        _ => None,
    }
}

/// 次の空白でない文字が `:` か。
fn followed_by_colon(line: &str, at: usize) -> bool {
    line[at..].trim_start().starts_with(':')
}

/// `from` 以降の値の部分を走査する。
fn scan_values(line: &str, from: usize, fmt: Fmt, out: &mut Vec<Token>) {
    let mut it = line[from..].char_indices().peekable();
    let mut prev: Option<char> = line[..from].chars().last();
    while let Some((i, c)) = it.next() {
        let at = from + i;
        let boundary = prev.is_none_or(|p| p.is_whitespace() || matches!(p, '[' | '{' | ',' | '='));
        match c {
            '#' if matches!(fmt, Fmt::Toml | Fmt::Props | Fmt::Text)
                || (fmt == Fmt::Yaml && boundary) =>
            {
                out.push((at, line.len(), Kind::Comment));
                return;
            }
            '/' if fmt == Fmt::Json && line[at..].starts_with("//") => {
                out.push((at, line.len(), Kind::Comment));
                return;
            }
            '/' if fmt == Fmt::Json && line[at..].starts_with("/*") => {
                let end = line[at + 2..]
                    .find("*/")
                    .map_or(line.len(), |e| at + 2 + e + 2);
                out.push((at, end, Kind::Comment));
                while it.peek().is_some_and(|(j, _)| from + j < end) {
                    it.next();
                }
                prev = Some('/');
                continue;
            }
            '"' | '\'' => {
                let literal = c == '\'' && fmt == Fmt::Toml;
                let mut end = line.len();
                let mut esc = false;
                for (j, d) in line[at + 1..].char_indices() {
                    if esc {
                        esc = false;
                    } else if d == '\\' && !literal {
                        esc = true;
                    } else if d == c {
                        end = at + 1 + j + d.len_utf8();
                        break;
                    }
                }
                let kind = if matches!(fmt, Fmt::Json | Fmt::Snbt | Fmt::Yaml)
                    && followed_by_colon(line, end)
                {
                    Kind::Key
                } else {
                    Kind::Str
                };
                out.push((at, end, kind));
                while it.peek().is_some_and(|(j, _)| from + j < end) {
                    it.next();
                }
                prev = Some(c);
                continue;
            }
            c if is_word_char(c) && prev.is_none_or(|p| !is_word_char(p)) => {
                let mut end = at + c.len_utf8();
                while let Some(&(j, d)) = it.peek() {
                    if is_word_char(d) {
                        end = from + j + d.len_utf8();
                        it.next();
                    } else {
                        break;
                    }
                }
                let w = &line[at..end];
                if matches!(fmt, Fmt::Json | Fmt::Snbt) && followed_by_colon(line, end) {
                    out.push((at, end, Kind::Key));
                } else if let Some(k) = word_kind(w, fmt) {
                    out.push((at, end, k));
                }
                prev = line[..end].chars().last();
                continue;
            }
            _ => {}
        }
        prev = Some(c);
    }
}

/// 1 行を色付けする。拡張子が未知なら空 (無着色)。行ごとに独立して解析する。
pub fn highlight(ext: &str, line: &str) -> Vec<Token> {
    let Some(fmt) = fmt_of(ext) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let trimmed = line.trim_start();
    let ind = line.len() - trimmed.len();
    match fmt {
        Fmt::Toml => {
            if trimmed.starts_with('#') {
                out.push((ind, line.len(), Kind::Comment));
            } else if trimmed.starts_with('[') {
                let end = trimmed.find('#').map_or(line.len(), |c| ind + c);
                let end = ind + line[ind..end].trim_end().len();
                out.push((ind, end, Kind::Section));
                if end < line.len() {
                    scan_values(line, end, fmt, &mut out);
                }
            } else if let Some(eq) = find_unquoted(line, '=') {
                let key = line[..eq].trim_end();
                if key.len() > ind {
                    out.push((ind, key.len(), Kind::Key));
                }
                scan_values(line, eq + 1, fmt, &mut out);
            } else {
                scan_values(line, 0, fmt, &mut out);
            }
        }
        Fmt::Props => {
            if trimmed.starts_with('#') || trimmed.starts_with('!') {
                out.push((ind, line.len(), Kind::Comment));
            } else if let Some(sep) = line.find('=').or_else(|| line.find(':')) {
                let key = line[..sep].trim_end();
                if key.len() > ind {
                    out.push((ind, key.len(), Kind::Key));
                }
                let rest = &line[sep + 1..];
                let v = rest.trim();
                if !v.is_empty() {
                    let start = sep + 1 + (rest.len() - rest.trim_start().len());
                    let end = start + v.len();
                    if v.starts_with('#') {
                        out.push((start, end, Kind::Comment));
                    } else if let Some(k) = word_kind(v, fmt) {
                        out.push((start, end, k));
                    } else if v.starts_with('"') {
                        scan_values(line, sep + 1, fmt, &mut out);
                    } else {
                        out.push((start, end, Kind::Str));
                    }
                }
            } else if trimmed.trim_end().ends_with('{')
                || (trimmed.starts_with('[') && trimmed.trim_end().ends_with(']'))
            {
                out.push((ind, ind + trimmed.trim_end().len(), Kind::Section));
            }
        }
        Fmt::Yaml => {
            if trimmed.starts_with('#') {
                out.push((ind, line.len(), Kind::Comment));
            } else if trimmed == "---" || trimmed == "..." {
                out.push((ind, line.len(), Kind::Section));
            } else {
                let mut start = ind;
                while line[start..].starts_with("- ") {
                    start += 2;
                    start += line[start..].len() - line[start..].trim_start().len();
                }
                let colon = yaml_colon(line, start);
                match colon {
                    Some(c) => {
                        let key = line[start..c].trim_end();
                        if !key.is_empty() {
                            out.push((start, start + key.len(), Kind::Key));
                        }
                        scan_values(line, c + 1, fmt, &mut out);
                    }
                    None => scan_values(line, start, fmt, &mut out),
                }
            }
        }
        Fmt::Text => {
            if trimmed.starts_with('#') {
                out.push((ind, line.len(), Kind::Comment));
            }
        }
        Fmt::Json | Fmt::Snbt => scan_values(line, 0, fmt, &mut out),
    }
    out.sort_by_key(|t| t.0);
    // 念のため重なりを除く
    let mut last = 0;
    out.retain(|t| {
        let ok = t.0 >= last && t.1 > t.0 && t.1 <= line.len();
        if ok {
            last = t.1;
        }
        ok
    });
    out
}

/// 引用符の外にある最初の `ch`。
fn find_unquoted(line: &str, ch: char) -> Option<usize> {
    let mut q: Option<char> = None;
    let mut esc = false;
    for (i, c) in line.char_indices() {
        match q {
            Some(open) => {
                if esc {
                    esc = false;
                } else if c == '\\' && open == '"' {
                    esc = true;
                } else if c == open {
                    q = None;
                }
            }
            None => {
                if c == '"' || c == '\'' {
                    q = Some(c);
                } else if c == ch {
                    return Some(i);
                } else if c == '#' {
                    return None;
                }
            }
        }
    }
    None
}

/// YAML のキーの `:` (後ろが空白か行末)。
fn yaml_colon(line: &str, start: usize) -> Option<usize> {
    let mut q: Option<char> = None;
    for (i, c) in line[start..].char_indices() {
        let at = start + i;
        match q {
            Some(open) => {
                if c == open {
                    q = None;
                }
            }
            None => {
                if (c == '"' || c == '\'') && i == 0 {
                    q = Some(c);
                } else if c == ':' {
                    let next = line[at + 1..].chars().next();
                    if next.is_none_or(char::is_whitespace) {
                        return Some(at);
                    }
                } else if c == '#' && line[..at].ends_with(' ') {
                    return None;
                }
            }
        }
    }
    None
}

// ---------- エディタ ----------

/// 使うエディタのコマンド: `$VISUAL` > `$EDITOR` > `vi` (Windows は `notepad`)。空の値は無視する。
pub fn editor_command(get: &dyn Fn(&str) -> Option<String>) -> String {
    for k in ["VISUAL", "EDITOR"] {
        if let Some(v) = get(k)
            && !v.trim().is_empty()
        {
            return v.trim().to_string();
        }
    }
    if cfg!(windows) { "notepad" } else { "vi" }.to_string()
}

/// `code -w` や `"/path with space/ed" -x` のような文字列を引数に分ける (二重引用符のみ対応)。
pub fn split_command(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_q = false;
    let mut has = false;
    for c in s.chars() {
        match c {
            '"' => {
                in_q = !in_q;
                has = true;
            }
            c if c.is_whitespace() && !in_q => {
                if has {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => {
                cur.push(c);
                has = true;
            }
        }
    }
    if has {
        out.push(cur);
    }
    out
}

/// エディタを起動して終了を待つ (端末の退避・復帰は呼び出し側)。
pub fn run_editor(command: &str, path: &Path) -> Result<(), String> {
    run_editor_at(command, path, None)
}

/// 行の指定を受け付けるとわかっているエディタにだけ行番号を渡す。
pub fn editor_target(program: &str, path: &Path, line: Option<usize>) -> Vec<OsString> {
    // Windows の区切りも、どの OS でも扱えるようにする
    let base = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let name = base.to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    match (line, name) {
        (Some(n), "vi" | "vim" | "nvim" | "nano" | "emacs") => {
            vec![format!("+{n}").into(), path.into()]
        }
        (Some(n), "hx") => {
            let mut a = OsString::from(path);
            a.push(format!(":{n}"));
            vec![a]
        }
        _ => vec![path.into()],
    }
}

pub fn run_editor_at(command: &str, path: &Path, line: Option<usize>) -> Result<(), String> {
    let parts = split_command(command);
    let Some((prog, args)) = parts.split_first() else {
        return Err(crate::t!("cfgfile.no_editor_specified"));
    };
    let status = std::process::Command::new(prog)
        .args(args)
        .args(editor_target(prog, path, line))
        .status()
        .map_err(|e| {
            crate::i18n::tr_args(
                "cfgfile.cannot_start_the_editor",
                &[("prog", (prog).to_string()), ("e", (e).to_string())],
            )
        })?;
    if status.success() {
        Ok(())
    } else {
        Err(crate::i18n::tr_args(
            "cfgfile.the_editor_exited_abnormally",
            &[
                ("prog", (prog).to_string()),
                ("status", (status).to_string()),
            ],
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_is_passed_only_to_known_editors() {
        let p = Path::new("/s/a.js");
        let got = |prog: &str, line| {
            editor_target(prog, p, line)
                .into_iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        for prog in ["vi", "/usr/bin/nvim", "C:\\tools\\VIM.EXE", "nano", "emacs"] {
            assert_eq!(got(prog, Some(7)), ["+7", "/s/a.js"], "{prog}");
        }
        assert_eq!(got("hx", Some(7)), ["/s/a.js:7"]);
        assert_eq!(got("code", Some(7)), ["/s/a.js"]);
        assert_eq!(got("notepad", Some(7)), ["/s/a.js"]);
        assert_eq!(got("vim", None), ["/s/a.js"]);
    }

    fn kinds(ext: &str, line: &str) -> Vec<(String, Kind)> {
        highlight(ext, line)
            .into_iter()
            .map(|(a, b, k)| (line[a..b].to_string(), k))
            .collect()
    }

    #[test]
    fn toml_tokens() {
        assert_eq!(
            kinds("toml", "[general]"),
            vec![("[general]".into(), Kind::Section)]
        );
        assert_eq!(
            kinds("toml", "  size = 12 # note"),
            vec![
                ("size".into(), Kind::Key),
                ("12".into(), Kind::Num),
                ("# note".into(), Kind::Comment)
            ]
        );
        assert_eq!(
            kinds("toml", r#"name = "a # b""#),
            vec![("name".into(), Kind::Key), (r#""a # b""#.into(), Kind::Str)]
        );
        assert_eq!(
            kinds("toml", "on = true"),
            vec![("on".into(), Kind::Key), ("true".into(), Kind::Bool)]
        );
    }

    #[test]
    fn json_tokens() {
        assert_eq!(
            kinds("json", r#"  "a": [1, "x", null], // c"#),
            vec![
                (r#""a""#.into(), Kind::Key),
                ("1".into(), Kind::Num),
                (r#""x""#.into(), Kind::Str),
                ("null".into(), Kind::Bool),
                ("// c".into(), Kind::Comment)
            ]
        );
        // json5: 引用符なしのキー、ブロックコメント
        assert_eq!(
            kinds("json5", "a: 1 /* x */"),
            vec![
                ("a".into(), Kind::Key),
                ("1".into(), Kind::Num),
                ("/* x */".into(), Kind::Comment)
            ]
        );
    }

    #[test]
    fn properties_and_cfg_tokens() {
        assert_eq!(
            kinds("properties", "motd=hello world"),
            vec![
                ("motd".into(), Kind::Key),
                ("hello world".into(), Kind::Str)
            ]
        );
        assert_eq!(
            kinds("properties", "pvp=true"),
            vec![("pvp".into(), Kind::Key), ("true".into(), Kind::Bool)]
        );
        assert_eq!(
            kinds("cfg", "# comment"),
            vec![("# comment".into(), Kind::Comment)]
        );
        assert_eq!(
            kinds("cfg", "general {"),
            vec![("general {".into(), Kind::Section)]
        );
        assert_eq!(
            kinds("cfg", "    I:count=5"),
            vec![("I:count".into(), Kind::Key), ("5".into(), Kind::Num)]
        );
    }

    #[test]
    fn yaml_and_snbt_tokens() {
        assert_eq!(
            kinds("yml", "  - name: \"x\" # c"),
            vec![
                ("name".into(), Kind::Key),
                ("\"x\"".into(), Kind::Str),
                ("# c".into(), Kind::Comment)
            ]
        );
        assert_eq!(
            kinds("yaml", "url: http://a/b#c"),
            vec![("url".into(), Kind::Key)]
        );
        assert_eq!(
            kinds("snbt", "{ key: 1b, name: \"n\", f: 2.5f }"),
            vec![
                ("key".into(), Kind::Key),
                ("1b".into(), Kind::Num),
                ("name".into(), Kind::Key),
                ("\"n\"".into(), Kind::Str),
                ("f".into(), Kind::Key),
                ("2.5f".into(), Kind::Num)
            ]
        );
    }

    #[test]
    fn unknown_and_odd_input_never_panics() {
        assert!(highlight("bin", "a = 1").is_empty());
        for ext in ["toml", "json", "properties", "yml", "snbt", "txt", "cfg"] {
            for line in [
                "",
                "\"",
                "'",
                "[",
                "= =",
                "\"日本語\": '値' # コメント",
                "/*",
                "a: \"unterminated",
                "ー: ー",
                "\\",
            ] {
                let t = highlight(ext, line);
                for (a, b, _) in t {
                    assert!(line.is_char_boundary(a) && line.is_char_boundary(b));
                }
            }
        }
    }

    #[test]
    fn binary_and_encoding_detection() {
        assert!(decode(b"a\0b").is_err());
        assert_eq!(decode("日本語".as_bytes()).unwrap(), "日本語");
        // 少しの不正バイトは許す
        let mut ok = vec![b'a'; 200];
        ok.push(0xE9);
        assert!(decode(&ok).is_ok());
        // ほとんど不正なら拒否
        assert!(decode(&[0xff, 0xfe, 0xfd, 0xfc, b'a']).is_err());
        assert_eq!(split_lines("a\r\nb\n"), vec!["a", "b"]);
        assert_eq!(split_lines(""), Vec::<String>::new());
    }

    #[test]
    fn editor_precedence() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert_eq!(
            editor_command(&env(&[("VISUAL", "nano"), ("EDITOR", "vim")])),
            "nano"
        );
        assert_eq!(editor_command(&env(&[("EDITOR", "vim")])), "vim");
        assert_eq!(
            editor_command(&env(&[("VISUAL", "  "), ("EDITOR", "vim")])),
            "vim"
        );
        let fallback = editor_command(&env(&[]));
        assert!(fallback == "vi" || fallback == "notepad");
        assert_eq!(split_command("code -w"), vec!["code", "-w"]);
        assert_eq!(
            split_command(r#""/a b/ed" -x  "y z""#),
            vec!["/a b/ed", "-x", "y z"]
        );
    }
}
