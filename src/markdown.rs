//! Modrinth の説明文 (Markdown + HTML) を、端末向けに簡易表示する。
//!
//! 見出しは太字、リストは `•`、コードは暗く、リンクは文字だけ、HTML タグは除去、画像は `[画像]`。
//! どんな入力でも panic しない (文字単位でしか切らない)。

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

/// 処理する本文の上限 (文字数)。
const MAX_CHARS: usize = 200_000;

fn width_of(c: char) -> usize {
    Span::raw(c.to_string()).width()
}

/// HTML タグ・コメントを取り除く (`<br>` は改行、`<img>` は画像、`<li>` は行頭の印)。
pub fn strip_html(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '<' {
            // コメント
            if chars[i..].starts_with(&['<', '!', '-', '-']) {
                let found_at =
                    (i + 4..chars.len()).find(|&j| chars[j..].starts_with(&['-', '-', '>']));
                let (found, j) = (found_at.is_some(), found_at.unwrap_or(0));
                i = if found { j + 3 } else { chars.len() };
                continue;
            }
            // タグらしいものだけ (`a < b` は残す)
            let next = chars.get(i + 1).copied().unwrap_or(' ');
            if (next.is_ascii_alphabetic() || next == '/' || next == '!')
                && let Some(rel) = chars[i..].iter().position(|&x| x == '>')
            {
                let tag: String = chars[i + 1..i + rel].iter().collect();
                let name: String = tag
                    .trim_start_matches('/')
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric())
                    .collect::<String>()
                    .to_ascii_lowercase();
                let closing = tag.starts_with('/');
                match name.as_str() {
                    "img" => out.push_str(&crate::t!("markdown.image")),
                    "br" | "hr" => out.push('\n'),
                    "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol"
                    | "table" | "tr" | "details" | "summary" | "blockquote"
                        if closing || name == "hr" =>
                    {
                        out.push('\n')
                    }
                    "li" if !closing => out.push_str("\n- "),
                    _ => {}
                }
                i += rel + 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// インラインの印 (`**bold**` `` `code` `` `[t](u)` `![a](u)`) を解釈して (文字列, スタイル) の列にする。
fn inline(s: &str, base: Style) -> Vec<(String, Style)> {
    let chars: Vec<char> = s.chars().collect();
    let mut out: Vec<(String, Style)> = Vec::new();
    let mut cur = String::new();
    let mut bold = false;
    let flush = |cur: &mut String, out: &mut Vec<(String, Style)>, bold: bool| {
        if !cur.is_empty() {
            let st = if bold {
                base.add_modifier(Modifier::BOLD)
            } else {
                base
            };
            out.push((std::mem::take(cur), st));
        }
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // 画像 ![alt](url)
        if c == '!'
            && chars.get(i + 1) == Some(&'[')
            && let Some((_, end)) = link_at(&chars, i + 1)
        {
            cur.push_str(&crate::t!("markdown.image"));
            i = end;
            continue;
        }
        // リンク [text](url) → text
        if c == '['
            && let Some((text, end)) = link_at(&chars, i)
        {
            cur.push_str(&text);
            i = end;
            continue;
        }
        // コード `x`
        if c == '`'
            && let Some(rel) = chars[i + 1..].iter().position(|&x| x == '`')
        {
            flush(&mut cur, &mut out, bold);
            let code: String = chars[i + 1..i + 1 + rel].iter().collect();
            out.push((code, Style::new().fg(Color::DarkGray)));
            i += rel + 2;
            continue;
        }
        // 太字
        if (c == '*' || c == '_') && chars.get(i + 1) == Some(&c) {
            flush(&mut cur, &mut out, bold);
            bold = !bold;
            i += 2;
            continue;
        }
        cur.push(c);
        i += 1;
    }
    flush(&mut cur, &mut out, bold);
    out
}

/// `[text](url)` が `start` から始まるなら (text, 次の位置)。
fn link_at(chars: &[char], start: usize) -> Option<(String, usize)> {
    if chars.get(start) != Some(&'[') {
        return None;
    }
    let close = chars[start + 1..].iter().position(|&x| x == ']')? + start + 1;
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let end = chars[close + 2..].iter().position(|&x| x == ')')? + close + 2;
    Some((chars[start + 1..close].iter().collect(), end + 1))
}

/// 幅で折り返す。
fn wrap(segs: Vec<(String, Style)>, width: usize, indent: &str, first: &str) -> Vec<Line<'static>> {
    let width = width.max(4);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut spans: Vec<Span<'static>> = vec![Span::raw(first.to_string())];
    let mut col: usize = first.chars().map(width_of).sum();
    for (text, st) in segs {
        let mut buf = String::new();
        for c in text.chars() {
            let w = width_of(c);
            if col + w > width && col > indent.chars().count().min(width) {
                if !buf.is_empty() {
                    spans.push(Span::styled(std::mem::take(&mut buf), st));
                }
                lines.push(Line::from(std::mem::take(&mut spans)));
                spans.push(Span::raw(indent.to_string()));
                col = indent.chars().map(width_of).sum();
            }
            buf.push(c);
            col += w;
        }
        if !buf.is_empty() {
            spans.push(Span::styled(buf, st));
        }
    }
    lines.push(Line::from(spans));
    lines
}

/// 本文を表示用の行にする。`width` は折り返し幅 (桁)。
pub fn render(src: &str, width: usize) -> Vec<Line<'static>> {
    let src: String = src.chars().take(MAX_CHARS).collect();
    let src = src.replace("\r\n", "\n").replace('\r', "\n");
    let src = strip_html(&src);
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut in_code = false;
    let mut blank = true;
    for raw in src.lines() {
        let t = raw.trim_end();
        let trimmed = t.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            let st = Style::new().fg(Color::DarkGray);
            out.extend(wrap(vec![(t.to_string(), st)], width, "  ", "  "));
            blank = false;
            continue;
        }
        if trimmed.is_empty() {
            if !blank {
                out.push(Line::from(""));
                blank = true;
            }
            continue;
        }
        blank = false;
        // 見出し
        let hashes = trimmed.chars().take_while(|&c| c == '#').count();
        if (1..=6).contains(&hashes) && trimmed.chars().nth(hashes) == Some(' ') {
            let text: String = trimmed.chars().skip(hashes + 1).collect();
            let st = Style::new().add_modifier(Modifier::BOLD).fg(Color::Yellow);
            out.extend(wrap(inline(text.trim(), st), width, "", ""));
            continue;
        }
        // 区切り線
        if trimmed.len() >= 3
            && trimmed.chars().all(|c| matches!(c, '-' | '*' | '_' | ' '))
            && trimmed.chars().filter(|c| !c.is_whitespace()).count() >= 3
        {
            out.push(Line::from(Span::styled(
                "─".repeat(width.clamp(1, 40)),
                Style::new().fg(Color::DarkGray),
            )));
            continue;
        }
        // 引用
        if let Some(rest) = trimmed.strip_prefix('>') {
            let st = Style::new().fg(Color::DarkGray);
            out.extend(wrap(inline(rest.trim(), st), width, "│ ", "│ "));
            continue;
        }
        // リスト
        let lead = t.chars().take_while(|c| *c == ' ').count().min(12);
        let pad = " ".repeat(lead);
        let item = ["- ", "* ", "+ "]
            .iter()
            .find_map(|m| {
                trimmed
                    .strip_prefix(m)
                    .map(|r| (r.to_string(), "• ".to_string()))
            })
            .or_else(|| {
                let digits = trimmed.chars().take_while(|c| c.is_ascii_digit()).count();
                (digits > 0 && digits < 6)
                    .then(|| trimmed.chars().skip(digits).collect::<String>())
                    .and_then(|r| {
                        r.strip_prefix(". ")
                            .map(|r| (r.to_string(), format!("{}. ", &trimmed[..digits])))
                    })
            });
        if let Some((text, mark)) = item {
            let first = format!("{pad}{mark}");
            let indent = " ".repeat(first.chars().count());
            out.extend(wrap(inline(&text, Style::new()), width, &indent, &first));
            continue;
        }
        out.extend(wrap(inline(trimmed, Style::new()), width, "", ""));
    }
    while out.last().is_some_and(|l| l.width() == 0) {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line]) -> String {
        lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn basics() {
        let l = render(
            "# Title\n\nSome **bold** and `code` with [a link](http://x) and ![pic](http://i.png).\n\n- one\n- two\n\n```\nfn main() {}\n```\n",
            60,
        );
        let t = text(&l);
        assert!(t.contains("Title"));
        assert!(
            t.contains("Some bold and code with a link and [画像]."),
            "{t}"
        );
        assert!(t.contains("• one") && t.contains("• two"), "{t}");
        assert!(t.contains("fn main() {}"));
        assert!(!t.contains("http://x"));
        assert!(!t.contains('#') && !t.contains('`') && !t.contains('*'));
    }

    #[test]
    fn html_is_stripped() {
        let t = text(&render(
            "<h1 align=\"center\">Hi</h1><p><img src=\"a.png\" width=1> text<br>more</p><!-- hidden --><a href=\"x\">link</a> 1 < 2",
            60,
        ));
        assert!(
            t.contains("Hi") && t.contains("[画像]") && t.contains("more") && t.contains("link"),
            "{t}"
        );
        assert!(
            !t.contains("hidden") && !t.contains("<h1") && !t.contains("href"),
            "{t}"
        );
        assert!(t.contains("1 < 2"), "{t}");
    }

    #[test]
    fn odd_input_never_panics() {
        let cases = [
            "",
            "<",
            "<!--",
            "<!-- x",
            "<a",
            "[",
            "[x](",
            "![",
            "![x](y",
            "`",
            "``",
            "**",
            "****",
            "# ",
            "#######",
            "- ",
            "1. ",
            "99999999. x",
            ">",
            "```",
            "<img",
            "\u{0}\u{7}\r\r\n",
            "日本語の**太字**とリンク[こ](x)と絵文字🎉🎉🎉",
            "<<<<>>>>",
            "[]()",
            "![]()",
            &"a".repeat(5000),
            &"[".repeat(3000),
            &"<".repeat(3000),
            &"**".repeat(3001),
        ];
        for w in [0usize, 1, 2, 4, 10, 80] {
            for c in cases {
                let _ = render(c, w);
            }
        }
    }

    #[test]
    fn wraps_wide_chars() {
        let l = render(&"あ".repeat(30), 20);
        assert!(l.len() >= 3);
        assert!(l.iter().all(|x| x.width() <= 20));
    }
}
