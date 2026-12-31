//! 狭い画面向けの共通部品: 表示幅での折り返し、行単位のスクロール、切り詰め。
//!
//! 幅は ratatui と同じく書記素ごとに数える (全角は 2 桁で、途中では切らない)。

use std::ops::Range;

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// 表示幅 (桁数)。
pub fn width(s: &str) -> usize {
    s.width()
}

/// 折り返した行の字下げ幅 (狭すぎるときは下げない)。
pub fn indent_for(width: usize) -> usize {
    if width >= 20 { 2 } else { 0 }
}

/// 長い行の折り返し位置は、描くたびに数え直さないように覚えておく。
const CACHE_OVER: usize = 16 * 1024;

type Cached = (usize, usize, bool, String, std::rc::Rc<[usize]>);

thread_local! {
    static CACHE: std::cell::RefCell<Vec<Cached>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// 各表示行の開始バイト位置。2 行目からは `indent` 桁ぶん狭い。
/// `words` なら、行の後ろ半分に空白があればそこで折る。
pub fn breaks(text: &str, width: usize, indent: usize, words: bool) -> Vec<usize> {
    if text.len() <= CACHE_OVER {
        return count_breaks(text, width, indent, words);
    }
    CACHE.with_borrow_mut(|c| {
        if let Some(hit) = c
            .iter()
            .find(|e| e.0 == width && e.1 == indent && e.2 == words && e.3 == text)
        {
            return hit.4.to_vec();
        }
        let v = count_breaks(text, width, indent, words);
        if c.len() >= 4 {
            c.remove(0);
        }
        c.push((width, indent, words, text.to_string(), v.as_slice().into()));
        v
    })
}

fn count_breaks(text: &str, width: usize, indent: usize, words: bool) -> Vec<usize> {
    let width = width.max(1);
    let indent = indent.min(width.saturating_sub(2));
    // 速い道: ASCII は 1 文字 1 桁
    if !words && text.is_ascii() && !text.bytes().any(|b| b.is_ascii_control()) {
        let mut v = vec![0];
        let mut at = width;
        while at < text.len() {
            v.push(at);
            at += width - indent;
        }
        return v;
    }
    let mut v = vec![0];
    let mut used = 0;
    let mut room = width;
    // 直近の空白の直後 (位置, そこまでの幅)
    let mut space: Option<(usize, usize)> = None;
    for (at, g) in text.grapheme_indices(true) {
        let w = g.width();
        if used + w > room && used > 0 {
            match space.filter(|s| words && s.1 * 2 >= room && g != " ") {
                Some((b, upto)) => {
                    v.push(b);
                    used -= upto;
                }
                None => {
                    v.push(at);
                    used = 0;
                }
            }
            space = None;
            room = width - indent;
        }
        used += w;
        if g == " " {
            space = Some((at + 1, used));
        }
    }
    v
}

/// 文字列とそのスタイル区間 (連続) から、`range` の部分の Span を作る。
pub fn slice(text: &str, segs: &[(usize, Style)], range: Range<usize>) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut start = 0;
    for &(end, style) in segs {
        let (a, b) = (start.max(range.start), end.min(range.end));
        if a < b {
            out.push(Span::styled(text[a..b].to_string(), style));
        }
        start = end;
        if start >= range.end {
            break;
        }
    }
    out
}

/// スタイル付きの 1 行を表示行に分ける。
pub fn wrap_line(line: &Line<'_>, width: usize, words: bool) -> Vec<Line<'static>> {
    let mut text = String::new();
    let mut segs = Vec::new();
    for s in &line.spans {
        text.push_str(&s.content);
        segs.push((text.len(), line.style.patch(s.style)));
    }
    let lead = text.len() - text.trim_start_matches(' ').len();
    let indent = (lead + indent_for(width)).min(width / 2);
    let starts = breaks(&text, width, indent, words);
    (0..starts.len())
        .map(|i| {
            let end = starts.get(i + 1).copied().unwrap_or(text.len());
            let mut spans = Vec::new();
            if i > 0 && indent > 0 {
                spans.push(Span::raw(" ".repeat(indent)));
            }
            spans.extend(slice(&text, &segs, starts[i]..end));
            Line::from(spans)
        })
        .collect()
}

pub fn wrap_lines(lines: &[Line<'_>], width: usize, words: bool) -> Vec<Line<'static>> {
    lines
        .iter()
        .flat_map(|l| wrap_line(l, width, words))
        .collect()
}

/// 行単位のカーソルを持つ一覧の、画面の先頭位置。
#[derive(Debug, Default, Clone, Copy)]
pub struct Scroll {
    /// 先頭に出る行。
    pub top: usize,
    /// その行の何番目の表示行から出すか。
    pub sub: usize,
    last_cursor: usize,
}

impl Scroll {
    /// `(line, end)` (その行の `end` 表示行目の手前) で画面が終わる先頭位置。
    fn back(line: usize, end: usize, h: usize, rows: &impl Fn(usize) -> usize) -> (usize, usize) {
        let (mut line, mut have) = (line, end);
        while have < h && line > 0 {
            line -= 1;
            have += rows(line);
        }
        (line, have.saturating_sub(h))
    }

    /// カーソル行が見えるように先頭位置を決める。`follow` なら末尾を下に合わせる。
    pub fn place(
        &mut self,
        cursor: usize,
        len: usize,
        h: usize,
        follow: bool,
        rows: impl Fn(usize) -> usize,
    ) {
        if len == 0 {
            (self.top, self.sub) = (0, 0);
            return;
        }
        let h = h.max(1);
        let cursor = cursor.min(len - 1);
        let max = Self::back(len - 1, rows(len - 1), h, &rows);
        let mut at = (self.top.min(len - 1), self.sub);
        at.1 = at.1.min(rows(at.0).saturating_sub(1));
        let n = rows(cursor);
        if follow {
            at = max;
        } else if n <= h {
            if (cursor, 0) < at {
                at = (cursor, 0);
            } else {
                at = at.max(Self::back(cursor, n, h, &rows));
            }
        } else if at.0 == cursor {
            at.1 = at.1.min(n - h);
        } else {
            // 画面より長い行: 上から来たら先頭、下から来たら末尾を見せる
            at = (cursor, if cursor < self.last_cursor { n - h } else { 0 });
        }
        (self.top, self.sub) = at.min(max);
        self.last_cursor = cursor;
    }

    /// カーソル行が画面より長いとき、行の中を `delta` 表示行動かす。動いたら true。
    pub fn within(&mut self, cursor: usize, h: usize, delta: isize, rows: usize) -> bool {
        if rows <= h || self.top != cursor {
            return false;
        }
        let new = self.sub.saturating_add_signed(delta).min(rows - h);
        let moved = new != self.sub;
        self.sub = new;
        moved
    }
}

/// 収まらないときは末尾を `…` にする。
pub fn truncate(s: &str, max: usize) -> String {
    if width(s) <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for g in s.graphemes(true) {
        used += g.width();
        if used > max - 1 {
            break;
        }
        out.push_str(g);
    }
    out.push('…');
    out
}

/// 収まらないときは先頭を `…` にする。
pub fn tail(s: &str, max: usize) -> String {
    if width(s) <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut used = 0;
    let mut start = s.len();
    for (at, g) in s.grapheme_indices(true).rev() {
        used += g.width();
        if used > max - 1 {
            break;
        }
        start = at;
    }
    format!("…{}", &s[start..])
}

/// パスを末尾 (役に立つ側) が残るように縮める: `…/srv/mods`。
pub fn short_path(path: &str, max: usize) -> String {
    if width(path) <= max {
        return path.to_string();
    }
    for (at, c) in path.char_indices() {
        if at > 0 && matches!(c, '/' | '\\') && width(&path[at..]) < max {
            return format!("…{}", &path[at..]);
        }
    }
    tail(path, max)
}

/// ヒントを項目 (`キー:説明`) の区切りで、後ろから落として収める。ヘルプは残す。
pub fn fit_hint(hint: &str, max: usize) -> String {
    if width(hint) <= max {
        return hint.to_string();
    }
    let keyed = hint.contains(':');
    let mut items: Vec<String> = Vec::new();
    for t in hint.split_whitespace() {
        match items.last_mut() {
            Some(last) if keyed && !t.contains(':') => {
                last.push(' ');
                last.push_str(t);
            }
            _ => items.push(t.to_string()),
        }
    }
    let is_help = |s: &str| s.starts_with(":h ") || s.starts_with("?:") || s == ":h";
    let help = items.iter().position(|s| is_help(s));
    let reserved = help.map_or(0, |i| width(&items[i]));
    let mut used = reserved;
    let mut keep = 0;
    for (i, it) in items.iter().enumerate() {
        if Some(i) == help {
            continue;
        }
        let need = width(it) + usize::from(used > 0);
        if used + need > max {
            break;
        }
        used += need;
        keep = i + 1;
    }
    let out: Vec<&str> = items
        .iter()
        .enumerate()
        .filter(|(i, _)| *i < keep || Some(*i) == help)
        .map(|(_, s)| s.as_str())
        .collect();
    if out.is_empty() {
        return truncate(items.first().map_or("", |s| s), max);
    }
    truncate(&out.join(" "), max)
}

/// 枠の上下に左右 2 つの見出しを置くとき、重ならないように縮める。
pub fn titles(area_width: u16, left: &str, right: &str) -> (String, String) {
    let room = usize::from(area_width.saturating_sub(2));
    if width(left) + width(right) <= room {
        return (left.to_string(), right.to_string());
    }
    if width(right) == 0 {
        return (truncate(left, room), String::new());
    }
    // 左を優先し、右は残りに入るときだけ
    let r = if width(left) + 8 <= room {
        truncate(right, room - width(left))
    } else {
        String::new()
    };
    (truncate(left, room - width(&r)), r)
}

/// 中身が入りきらない確認の枠などのスクロール。
#[derive(Debug, Default, Clone, Copy)]
pub struct BoxScroll {
    pub at: usize,
    pub max: usize,
}

impl BoxScroll {
    /// スクロールのキーなら動かして true (はみ出していないときは扱わない)。
    pub fn key(&mut self, code: ratatui::crossterm::event::KeyCode) -> bool {
        use ratatui::crossterm::event::KeyCode as K;
        if self.max == 0 {
            return false;
        }
        match code {
            K::Char('j') | K::Down => self.at = (self.at + 1).min(self.max),
            K::Char('k') | K::Up => self.at = self.at.saturating_sub(1),
            K::PageDown => self.at = (self.at + 5).min(self.max),
            K::PageUp => self.at = self.at.saturating_sub(5),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str, w: usize, indent: usize) -> Vec<String> {
        let s = breaks(text, w, indent, false);
        (0..s.len())
            .map(|i| text[s[i]..s.get(i + 1).copied().unwrap_or(text.len())].to_string())
            .collect()
    }

    #[test]
    fn breaks_by_display_width() {
        assert_eq!(rows("abcdefgh", 3, 0), ["abc", "def", "gh"]);
        assert_eq!(rows("abcdefgh", 4, 2), ["abcd", "ef", "gh"]);
        // 全角は割らない
        assert_eq!(rows("aあいうえ", 4, 0), ["aあ", "いう", "え"]);
        assert_eq!(rows("あい", 1, 0), ["あ", "い"]);
        assert_eq!(rows("", 5, 2), [""]);
        for r in rows(&"日本語abc".repeat(30), 11, 2).iter().skip(1) {
            assert!(width(r) <= 9, "{r}");
        }
        let w = breaks("hello brave world", 12, 0, true);
        assert_eq!(w, [0, 12]);
    }

    #[test]
    fn styles_survive_wrapping() {
        use ratatui::style::Color;
        let red = Style::new().fg(Color::Red);
        let line = Line::from(vec![Span::raw("abc"), Span::styled("defg", red)]);
        let v = wrap_line(&line, 4, false);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].spans[1].content, "d");
        assert_eq!(v[1].spans.last().unwrap().style, red);
    }

    #[test]
    fn scroll_keeps_the_cursor_line_visible() {
        let n = [1, 3, 1, 10, 1];
        let r = |i: usize| n[i];
        let mut s = Scroll::default();
        s.place(4, 5, 4, true, r);
        assert_eq!((s.top, s.sub), (3, 7));
        s.place(1, 5, 4, false, r);
        assert_eq!((s.top, s.sub), (1, 0));
        s.place(2, 5, 4, false, r);
        assert_eq!((s.top, s.sub), (1, 0));
        // 画面より長い行は先頭から見せ、中を進める
        s.place(3, 5, 4, false, r);
        assert_eq!((s.top, s.sub), (3, 0));
        assert!(s.within(3, 4, 100, 10));
        assert_eq!(s.sub, 6);
        assert!(!s.within(3, 4, 1, 10));
        // 下から戻ると末尾
        s.place(4, 5, 4, false, r);
        s.place(3, 5, 4, false, r);
        assert_eq!((s.top, s.sub), (3, 6));
    }

    #[test]
    fn scroll_is_cheap_on_long_lists() {
        let calls = std::cell::Cell::new(0);
        let mut s = Scroll::default();
        s.place(99_999, 100_000, 40, true, |_| {
            calls.set(calls.get() + 1);
            1
        });
        assert_eq!(s.top, 99_960);
        assert!(calls.get() < 200);
        let long = "あ".repeat(350_000);
        let t = std::time::Instant::now();
        assert!(breaks(&long, 80, 2, false).len() > 8000);
        assert!(t.elapsed().as_secs() < 2);
    }

    #[test]
    fn hints_drop_whole_items_and_keep_help() {
        let h = "Space:切替 U:更新 gm:Modrinth :h ヘルプ q:終了";
        assert_eq!(fit_hint(h, 200), h);
        assert_eq!(fit_hint(h, 30), "Space:切替 U:更新 :h ヘルプ");
        assert_eq!(fit_hint(h, 18), ":h ヘルプ");
        assert_eq!(fit_hint("gt/Tab:next tab x:y", 17), "gt/Tab:next tab");
        assert_eq!(fit_hint("abc:defgh", 5), "abc:…");
    }

    #[test]
    fn truncation() {
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(tail("abcdef", 4), "…def");
        assert_eq!(tail("あいう", 4), "…う");
        assert_eq!(short_path("/home/u/srv/mods", 11), "…/srv/mods");
        let (l, r) = titles(20, " loading........ ", " 12 total ");
        assert!(width(&l) + width(&r) <= 18);
    }
}
