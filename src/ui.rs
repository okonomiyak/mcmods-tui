//! ratatui による描画。

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Clear, Paragraph, Row, Table};

use crate::api::UpdateStatus;
use crate::app::{App, Mode};
use crate::wrap::{self, BoxScroll};

const HINT: &str =
    "Space:切替 V:範囲 U:更新 F:絞込 s:並び i:詳細 /:検索 u:戻す r:再読込 :h ヘルプ q:終了";

pub const HELP_LINES: &[&str] = &[
    "移動",
    "  j / k / ↓ / ↑        1 行移動 (数字を前置: 5j)",
    "  gg / G               先頭 / 末尾 (12G, 3gg で 12/3 行目へ)",
    "  Ctrl-d / Ctrl-u      半ページ下 / 上",
    "  Ctrl-f / Ctrl-b      1 ページ下 / 上 (PageDown / PageUp)",
    "  H / M / L            画面の上 / 中 / 下",
    "  Home / End           先頭 / 末尾",
    "操作",
    "  Space / Enter        有効/無効を切り替え",
    "  v / V                範囲選択 (Space/Enter で一括切替、Esc で解除)",
    "  u / Ctrl-r           切替・更新を元に戻す / やり直す",
    "  r                    再読込 (更新チェックも再実行)",
    "  dd / {n}dd / 範囲選択で d   削除 (確認あり。mods_backup へ移動し、u で戻せる)",
    "  i                    プレビュー欄 (アイコン・詳細) の表示/非表示 (幅80桁未満では自動で隠す)",
    "  U                    更新を適用 (選択行 / 範囲選択。確認あり。旧ファイルは mods_backup へ)",
    "  F                    絞込を切り替え (全て/更新あり/無効/未発見/依存不足/クライアント専用)",
    "  s                    並び順を切り替え (名前/状態/更新/元)",
    "  表の記号             C: クライアント専用  ⚠: 必須依存が不足 (選択中は下に詳細)",
    "検索",
    "  / ?                  前方 / 後方へインクリメンタル検索",
    "  n / N                次 / 前の一致へ",
    "  :noh                 検索ハイライトを消す",
    "コマンド",
    "  :q :q! :qa :wq :x    終了",
    "  :{数字} / :$         その行 / 最終行へ移動",
    "  :e :e! :reload       再読込",
    "  :filter all|update|disabled|notfound|deps|client   絞込",
    "  :sort name|status|update|source                    並び順",
    "  :d :delete           選択行を削除",
    "  :update / :update all   選択行 / 更新可能な全 MOD を更新",
    "  :export md|csv|json [パス]   表示中の行を書き出し (既定 ./mods-list.<拡張子>)",
    "  :h :help             このヘルプ",
    "その他",
    "  q / ZZ / ZQ / Ctrl-c 終了",
    "  Esc                  入力中の数字やプレフィックスを破棄",
    "  F1                   ヘルプ",
    "",
    "何かキーを押すと閉じます",
];

fn status_style(st: &UpdateStatus) -> Style {
    match st {
        UpdateStatus::Available { .. } => Style::new().fg(Color::Yellow).bold(),
        UpdateStatus::UpToDate(_) => Style::new().fg(Color::Green),
        UpdateStatus::Error(_) => Style::new().fg(Color::Red),
        _ => Style::new().fg(Color::DarkGray),
    }
}

/// 状態マーカー (C: クライアント専用 / ⚠: 依存不足)。
fn marker_line(e: &crate::mods::ModEntry) -> Line<'static> {
    let mut spans = Vec::new();
    if e.client_only {
        spans.push(Span::styled("C", Style::new().fg(Color::Cyan)));
    }
    if !e.missing_deps.is_empty() {
        spans.push(Span::styled("⚠", Style::new().fg(Color::Yellow)));
    }
    Line::from(spans)
}

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    if too_small(area) {
        return draw_too_small(f, area);
    }
    draw_with(f, app, area, &[]);
}

/// 指定した領域に MOD タブを描く。`extra_help` はヘルプの先頭に足す行。
pub fn draw_with(f: &mut Frame, app: &mut App, area: Rect, extra_help: &[&str]) {
    let [main, bottom] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);
    app.term_width = area.width;

    if app.pane_visible() {
        let pane_w = (area.width as u32 * 40 / 100).max(24) as u16;
        let [left, right] =
            Layout::horizontal([Constraint::Min(1), Constraint::Length(pane_w)]).areas(main);
        draw_table(f, app, left);
        draw_pane(f, app, right);
    } else {
        draw_table(f, app, main);
    }
    if let Some(text) = draw_bottom(f, app, bottom) {
        draw_box(f, main, &text, None, &mut app.box_scroll);
    }
    if app.show_help {
        let extra: Vec<String>;
        let lines = match &app.help_text {
            Some(h) => h,
            None => {
                extra = extra_help
                    .iter()
                    .chain(HELP_LINES)
                    .map(|s| s.to_string())
                    .collect();
                &extra
            }
        };
        draw_help_lines(f, area, lines, &mut app.help_scroll);
    }
}

/// この大きさに満たないと画面を組み立てられない。
pub fn too_small(area: Rect) -> bool {
    area.width < 30 || area.height < 8
}

fn draw_too_small(f: &mut Frame, area: Rect) {
    let lines = wrap::wrap_line(
        &Line::from(crate::t!("ui.too_small")),
        area.width.into(),
        false,
    );
    f.render_widget(Paragraph::new(lines), area);
}

/// タブ付きの全体を描く。
pub fn draw_shell(f: &mut Frame, sh: &mut crate::shell::Shell) {
    use crate::tabs::{Pane, TabId};
    let area = f.area();
    sh.too_small = too_small(area);
    if sh.too_small {
        return draw_too_small(f, area);
    }
    sh.sync_overrides();
    if !sh.multi_tab() {
        // mods フォルダだけを開いたとき: 従来どおり MOD 一覧のみ
        draw_with(f, &mut sh.mods, area, &[]);
        draw_shell_popup(f, sh, area);
        draw_addon_prompt(f, sh, area);
        return;
    }
    let [bar, body] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(area);
    draw_tab_bar(f, sh, bar);
    let ctx = sh.draw_ctx();
    match sh.active_tab() {
        id @ (TabId::Mods | TabId::Plugins) => {
            let plugin = id == TabId::Plugins;
            let (missing, mdir, name) = if plugin {
                (sh.plugins_missing, sh.plugins_dir.clone(), "plugins")
            } else {
                (sh.mods_missing, sh.mods_dir.clone(), "mods")
            };
            let app = if plugin {
                &mut sh.plugins
            } else {
                &mut sh.mods
            };
            if missing {
                let [main, bottom] =
                    Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(body);
                let room = usize::from(main.width.saturating_sub(2));
                let text = [
                    Line::from(""),
                    Line::from(crate::i18n::tr_args(
                        "ui.the_folder_does_not",
                        &[
                            ("name", (name).to_string()),
                            ("0", (mdir.display()).to_string()),
                        ],
                    )),
                    Line::from(crate::t!("ui.create_the_folder_then")),
                ];
                f.render_widget(
                    Paragraph::new(wrap::wrap_lines(&text, room, true)).block(
                        Block::bordered().title(if plugin {
                            crate::t!("ui.plugins")
                        } else {
                            " MOD ".to_string()
                        }),
                    ),
                    main,
                );
                let content = match app.message.clone() {
                    Some(m) => Bottom::Message(m.text, message_style(m.error)),
                    None => Bottom::Hint(
                        crate::t!("ui.r_reload_q_quit").to_string(),
                        Style::new().fg(Color::DarkGray),
                    ),
                };
                bottom_line(f, bottom, content, "", "", &app.tab_hint_text);
                if app.show_help {
                    let extra: Vec<String>;
                    let lines = match &app.help_text {
                        Some(h) => h,
                        None => {
                            extra = crate::shell::GLOBAL_HELP
                                .iter()
                                .chain(HELP_LINES)
                                .map(|s| s.to_string())
                                .collect();
                            &extra
                        }
                    };
                    draw_help_lines(f, body, lines, &mut app.help_scroll);
                }
            } else {
                app.tab_hint = true;
                draw_with(f, app, body, crate::shell::GLOBAL_HELP);
            }
        }
        id => {
            let [main, bottom] =
                Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(body);
            sh.prepare_addon_tab(main.width, main.height);
            let help = sh.help;
            let input = sh.input.clone();
            let message = sh.message.clone();
            let (hint, ruler, captures, prompting) = {
                let p = sh.pane_ref(id).expect("pane");
                (
                    sh.expand_hint(&p.hint()),
                    p.ruler(),
                    p.captures_input(),
                    p.prompting(),
                )
            };
            let help_lines = if help { sh.help_lines() } else { Vec::new() };
            let tab_hint = sh.tab_hint_text();
            let showcmd = sh.showcmd();
            match id {
                TabId::Overview => sh.overview.draw(f, main, &ctx),
                TabId::Settings => sh.settings.draw(f, main, &ctx),
                TabId::Logs => sh.logs.draw(f, main, &ctx),
                TabId::Worlds => sh.worlds.draw(f, main, &ctx),
                TabId::Players => sh.players.draw(f, main, &ctx),
                TabId::Config => sh.config.draw(f, main, &ctx),
                TabId::Server => sh.srv.draw(f, main, &ctx),
                TabId::Modrinth => sh.modrinth.draw(f, main, &ctx),
                TabId::Addon(i) => {
                    if let Some(t) = sh.addons.tabs.get_mut(i as usize) {
                        t.draw(f, main, &ctx);
                    }
                }
                TabId::Mods | TabId::Plugins => {}
            }
            let captures = captures || sh.addon_prompt_active().is_some();
            let content = if prompting {
                Bottom::Prompt(hint)
            } else if captures {
                Bottom::Hint(hint, prompt_style())
            } else if let Some(inp) = input {
                let lead = match inp.kind {
                    crate::shell::InputKind::Command => ':',
                    crate::shell::InputKind::Search { forward: true } => '/',
                    crate::shell::InputKind::Search { forward: false } => '?',
                };
                Bottom::Input(lead, inp.text)
            } else if let Some(m) = message {
                Bottom::Message(m.text, message_style(m.error))
            } else {
                Bottom::Hint(hint, Style::new().fg(Color::DarkGray))
            };
            let tab_hint = if captures { "" } else { &tab_hint };
            if let Some(text) = bottom_line(f, bottom, content, &ruler, &showcmd, tab_hint) {
                draw_box(f, body, &text, None, &mut BoxScroll::default());
            }
            if help {
                draw_help_lines(f, body, &help_lines, &mut sh.help_scroll);
            }
        }
    }
    draw_shell_popup(f, sh, body);
    if let Some(text) = sh.mclogs_confirm_text() {
        draw_box(f, body, &text, None, &mut sh.box_scroll);
    }
    draw_addon_prompt(f, sh, body);
}

fn draw_shell_popup(f: &mut Frame, sh: &mut crate::shell::Shell, area: Rect) {
    use crate::shell::PopupKind;
    if let Some(p) = &mut sh.popup {
        if p.kind == PopupKind::Text {
            draw_popup(f, area, &p.title, &p.lines, PopupAt::Row(&mut p.scroll));
        } else {
            draw_popup(f, area, &p.title, &p.lines, PopupAt::Line(p.scroll));
        }
    }
}

fn draw_addon_prompt(f: &mut Frame, sh: &mut crate::shell::Shell, area: Rect) {
    if let Some(p) = sh.addon_prompt_active() {
        if let Some(q) = &p.question {
            return draw_box(f, area, &p.message, Some(q), &mut sh.box_scroll);
        }
        let mut scroll = sh.box_scroll;
        let text = match &p.input {
            Some(t) => {
                // 入力欄は末尾 (打っている所) を見せる
                scroll.at = usize::MAX;
                format!("{}  > {t}_", p.message)
            }
            None => format!("{} (y/N)", p.message),
        };
        draw_box(f, area, &text, None, &mut scroll);
        if p.input.is_none() {
            sh.box_scroll = scroll;
        }
    }
}

/// 確認の枠。収まらないときはスクロールでき、下辺に `(y/N)` と続きの印を出す。
pub(crate) fn draw_box(
    f: &mut Frame,
    area: Rect,
    text: &str,
    question: Option<&str>,
    scroll: &mut BoxScroll,
) {
    let w = 80u16.min(area.width);
    let lines: Vec<Line> = text.lines().map(Line::from).collect();
    let rows = wrap::wrap_lines(&lines, w.saturating_sub(2).max(1).into(), true);
    let h = (rows.len() as u16).saturating_add(3).min(area.height);
    scroll.max = rows.len().saturating_sub(h.saturating_sub(2).into());
    scroll.at = scroll.at.min(scroll.max);
    let [_, mid, _] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(h),
        Constraint::Fill(1),
    ])
    .areas(area);
    let [_, popup, _] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length(w),
        Constraint::Fill(1),
    ])
    .areas(mid);
    let left = match question {
        Some(q) => format!(" {q} (y/N) "),
        None if scroll.max > 0 && text.contains("y/") => " (y/N) ".to_string(),
        None => String::new(),
    };
    let more = if scroll.max == 0 {
        String::new()
    } else if scroll.at < scroll.max {
        format!(" {} ", crate::t!("ui.more_below"))
    } else {
        " j/k ▲ ".to_string()
    };
    // 狭いときは続きの印を必ず残し、問いの方を縮める
    let room = usize::from(w.saturating_sub(2)).saturating_sub(wrap::width(&more));
    let left = if wrap::width(&left) <= room {
        left
    } else {
        " (y/N) ".to_string()
    };
    let shown: Vec<Line> = rows.into_iter().skip(scroll.at).collect();
    f.render_widget(Clear, popup);
    f.render_widget(
        Paragraph::new(shown).block(
            Block::bordered()
                .border_style(Style::new().fg(Color::Yellow))
                .title_bottom(left)
                .title_bottom(Line::from(more).right_aligned()),
        ),
        popup,
    );
}

/// タブの帯。`offset` は左端に出す番号 (前回のまま保ち、必要なときだけ動かす)。
/// 返すのは (出す範囲, 短い表示にするか)。
fn strip_window(
    full: &[usize],
    short: &[usize],
    active: usize,
    width: usize,
    offset: &mut usize,
) -> (std::ops::Range<usize>, bool) {
    let n = full.len();
    // 各項目の後ろの空白 1 桁も数える
    if full.iter().map(|w| w + 1).sum::<usize>() <= width {
        *offset = 0;
        return (0..n, false);
    }
    let w: Vec<usize> = (0..n)
        .map(|i| 1 + if i == active { full[i] } else { short[i] })
        .collect();
    if w.iter().sum::<usize>() <= width {
        *offset = 0;
        return (0..n, true);
    }
    let arrows = |a: usize, b: usize| 2 * usize::from(a > 0) + 2 * usize::from(b < n);
    let need = |a: usize, b: usize| w[a..b].iter().sum::<usize>() + arrows(a, b);
    *offset = (*offset).min(active);
    while *offset < active && need(*offset, active + 1) > width {
        *offset += 1;
    }
    let mut end = active + 1;
    while end < n && need(*offset, end + 1) <= width {
        end += 1;
    }
    // 末尾まで見えているなら、左に詰められるだけ詰める
    while end == n && *offset > 0 && need(*offset - 1, n) <= width {
        *offset -= 1;
    }
    (*offset..end, true)
}

/// タブ (や切り替え欄) の帯を作る。`labels` は (通常, 短い) の表示。
pub(crate) fn strip(
    labels: &[(String, String)],
    active: usize,
    width: usize,
    offset: &mut usize,
) -> Vec<Span<'static>> {
    let full: Vec<usize> = labels.iter().map(|l| wrap::width(&l.0)).collect();
    let short: Vec<usize> = labels.iter().map(|l| wrap::width(&l.1)).collect();
    let (range, shortened) = strip_window(&full, &short, active, width, offset);
    let dim = Style::new().fg(Color::DarkGray);
    let mut spans = Vec::new();
    if range.start > 0 {
        spans.push(Span::styled("‹ ", dim));
    }
    for i in range.clone() {
        let (label, style) = if i == active {
            (
                wrap::truncate(&labels[i].0, width.saturating_sub(4).max(1)),
                Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD),
            )
        } else if shortened {
            (labels[i].1.clone(), dim)
        } else {
            (labels[i].0.clone(), dim)
        };
        spans.push(Span::styled(label, style));
        spans.push(Span::raw(" "));
    }
    if range.end < labels.len() {
        spans.push(Span::styled(" ›", dim));
    }
    spans
}

fn draw_tab_bar(f: &mut Frame, sh: &mut crate::shell::Shell, area: Rect) {
    let labels: Vec<(String, String)> = sh
        .tabs
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let dirty = if *t == crate::tabs::TabId::Settings && sh.settings.is_dirty() {
                " [+]"
            } else {
                ""
            };
            (
                format!(" {}:{}{dirty} ", i + 1, sh.tab_label(*t)),
                format!(" {}{} ", i + 1, dirty.trim_start()),
            )
        })
        .collect();
    let width = usize::from(area.width);
    let mut spans = strip(&labels, sh.active, width, &mut sh.tab_scroll);
    // パスは残りに入るときだけ (末尾が分かるように縮める)
    let used: usize = spans.iter().map(Span::width).sum();
    let all_full = labels.iter().map(|l| wrap::width(&l.0) + 1).sum::<usize>() <= width;
    let room = width.saturating_sub(used + 1);
    let path = sh.dir.display().to_string();
    if all_full && (room >= wrap::width(&path) || room >= 12) {
        spans.push(Span::styled(
            format!(" {}", wrap::short_path(&path, room)),
            Style::new().fg(Color::DarkGray),
        ));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// 下の 1 行に出すもの。
enum Bottom {
    /// `:` `/` の入力中。
    Input(char, String),
    Message(String, Style),
    /// 返事の要る問いかけ (入らないときは枠で出す)。
    Prompt(String),
    Hint(String, Style),
}

fn message_style(error: bool) -> Style {
    if error {
        Style::new().fg(Color::Red)
    } else {
        Style::new()
    }
}

fn prompt_style() -> Style {
    Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD)
}

/// 下の行を描く。優先順位は 入力 > メッセージ > ルーラー > タブのヒント > キーのヒント。
/// 1 行に入らない問いかけは返す (呼び出し側が枠で出す)。
fn bottom_line(
    f: &mut Frame,
    area: Rect,
    content: Bottom,
    ruler: &str,
    showcmd: &str,
    tab_hint: &str,
) -> Option<String> {
    let total = usize::from(area.width);
    let ruler_w = if ruler.is_empty() {
        0
    } else {
        (wrap::width(ruler) + 2).min(total)
    };
    let show_w = if total >= 80 || !showcmd.is_empty() {
        6.min(total - ruler_w)
    } else {
        0
    };
    let tab_w = if tab_hint.is_empty() {
        0
    } else {
        wrap::width(tab_hint) + 1
    };
    let tab_fits = |w: usize| if ruler_w + show_w + w <= total { w } else { 0 };
    // 右側を (タブのヒント, 入力中のキー, ルーラー) の順に譲る
    let right_for = |need: usize| {
        let tab = tab_fits(tab_w);
        if need + tab + show_w + ruler_w <= total {
            (tab, show_w, ruler_w)
        } else if need + show_w + ruler_w <= total {
            (0, show_w, ruler_w)
        } else if need + ruler_w <= total {
            (0, 0, ruler_w)
        } else {
            (0, 0, 0)
        }
    };
    // メッセージとして出る確認 (終了など) も、返事の選択肢が切れないようにする
    let content = match content {
        Bottom::Message(m, _)
            if (m.contains("y/n") || m.contains("y/N")) && wrap::width(&m) + ruler_w > total =>
        {
            Bottom::Prompt(m)
        }
        c => c,
    };
    let mut overflow = None;
    let mut cursor = None;
    let (text, style, (tab, show, rule)) = match content {
        Bottom::Input(lead, input) => {
            let right = right_for(wrap::width(&input) + 2);
            let room = total - right.0 - right.1 - right.2;
            // 末尾 (カーソル) が見えるようにする
            let s = format!("{lead}{}", wrap::tail(&input, room.saturating_sub(2)));
            cursor = Some(wrap::width(&s));
            (s, Style::new(), right)
        }
        Bottom::Message(m, style) => {
            let right = right_for(wrap::width(&m));
            let room = total - right.0 - right.1 - right.2;
            (wrap::truncate(&m, room), style, right)
        }
        Bottom::Prompt(p) => {
            let right = if wrap::width(&p) + ruler_w <= total {
                let show = if wrap::width(&p) + show_w + ruler_w <= total {
                    show_w
                } else {
                    0
                };
                (0, show, ruler_w)
            } else {
                overflow = Some(p.clone());
                (0, show_w, ruler_w)
            };
            let p = if overflow.is_some() { String::new() } else { p };
            (p, prompt_style(), right)
        }
        Bottom::Hint(h, style) => {
            let tab = tab_fits(tab_w);
            let room = total - tab - show_w - ruler_w;
            (wrap::fit_hint(&h, room), style, (tab, show_w, ruler_w))
        }
    };
    let [left, tab_a, mid, right] = Layout::horizontal([
        Constraint::Min(0),
        Constraint::Length(tab as u16),
        Constraint::Length(show as u16),
        Constraint::Length(rule as u16),
    ])
    .areas(area);
    if tab > 0 {
        render_tab_hint(f, tab_a, tab_hint);
    }
    f.render_widget(Paragraph::new(text).style(style), left);
    f.render_widget(Paragraph::new(showcmd.to_string()), mid);
    f.render_widget(Paragraph::new(ruler.to_string()).right_aligned(), right);
    if let Some(w) = cursor
        && left.width > 0
    {
        f.set_cursor_position((left.x + (w as u16).min(left.width - 1), left.y));
    }
    overflow
}

/// プレビューペイン (アイコン + 詳細)。
fn draw_pane(f: &mut Frame, app: &mut App, area: Rect) {
    let block = Block::bordered().title(crate::t!("ui.preview"));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let Some(e) = app.current_entry().cloned() else {
        return;
    };
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    // アイコン領域 (正方形に近い)
    let mut text_area = inner;
    if let Some(picker) = &app.picker {
        let fs = picker.font_size();
        let (fw, fh) = (fs.width.max(1) as u32, fs.height.max(1) as u32);
        let max_rows = (inner.height as u32 / 2).clamp(1, 14);
        let rows_for_width = (inner.width as u32 * fw / fh).max(1);
        let h = max_rows.min(rows_for_width) as u16;
        let w = ((h as u32 * fh / fw).min(inner.width as u32)).max(1) as u16;
        let icon_area = Rect::new(inner.x + (inner.width - w) / 2, inner.y, w, h);
        draw_icon(f, app, &e, icon_area);
        let used = h.saturating_add(1).min(inner.height);
        text_area = Rect::new(inner.x, inner.y + used, inner.width, inner.height - used);
    }

    let label = |k: &str, v: String| {
        Line::from(vec![
            Span::styled(format!("{k}: "), Style::new().fg(Color::DarkGray)),
            Span::raw(v),
        ])
    };
    let mut lines = vec![Line::from(Span::styled(
        e.name.clone(),
        Style::new().add_modifier(Modifier::BOLD),
    ))];
    lines.push(label(&crate::t!("ui.version"), e.version.clone()));
    if !e.mod_ids.is_empty() {
        lines.push(label("ID", e.mod_ids.join(", ")));
    }
    lines.push(label(
        &crate::t!("ui.loader"),
        e.loader
            .map(|l| l.label().to_string())
            .unwrap_or("?".into()),
    ));
    if e.client_only {
        lines.push(label(&crate::t!("ui.client_only"), crate::t!("ui.yes")));
    }
    let st = match &e.update {
        UpdateStatus::Available { latest, .. } => {
            crate::i18n::tr_args("ui.text", &[("latest", (latest).to_string())])
        }
        other => other.label(),
    };
    lines.push(Line::from(vec![
        Span::styled(crate::t!("ui.update"), Style::new().fg(Color::DarkGray)),
        Span::styled(st, status_style(&e.update)),
    ]));
    if !e.missing_deps.is_empty() {
        lines.push(Line::from(vec![
            Span::styled(crate::t!("ui.missing_deps"), Style::new().fg(Color::Yellow)),
            Span::raw(e.missing_deps.join(", ")),
        ]));
    }
    lines.push(label(&crate::t!("ui.file"), e.file_name.clone()));
    let url = e
        .project
        .as_ref()
        .and_then(|p| p.page_url())
        .or_else(|| e.page_url.clone());
    if let Some(u) = url {
        lines.push(label("URL", u));
    }
    f.render_widget(
        Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: false }),
        text_area,
    );
}

fn draw_icon(f: &mut Frame, app: &mut App, e: &crate::mods::ModEntry, area: Rect) {
    use crate::icon::IconSlot;
    use ratatui_image::{FilterType, Resize, StatefulImage};
    if area.width == 0 || area.height == 0 {
        return;
    }
    let slot = app.icons.get(&e.sha1);
    if let (Some(IconSlot::Ready(img)), Some(picker)) = (slot, &app.picker) {
        let stale = app.protocol.as_ref().is_none_or(|(k, _)| k != &e.sha1);
        if stale {
            app.protocol = Some((e.sha1.clone(), picker.new_resize_protocol((*img).clone())));
        }
        if let Some((_, proto)) = app.protocol.as_mut() {
            f.render_stateful_widget(
                StatefulImage::default().resize(Resize::Scale(Some(FilterType::Nearest))),
                area,
                proto,
            );
            return;
        }
    }
    // 画像が無い・読み込み中: 頭文字のプレースホルダ
    let letter: String = e
        .name
        .chars()
        .find(|c| !c.is_whitespace())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".into());
    let block = Block::bordered().border_style(Style::new().fg(Color::DarkGray));
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.height > 0 && inner.width > 0 {
        let pad = inner.height.saturating_sub(1) / 2;
        let r = Rect::new(inner.x, inner.y + pad, inner.width, 1);
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                letter,
                Style::new().add_modifier(Modifier::BOLD),
            )))
            .centered(),
            r,
        );
    }
}

/// `show` が true の列だけ残す。
pub(crate) fn columns<T>(all: Vec<T>, show: &[bool]) -> Vec<T> {
    all.into_iter()
        .zip(show)
        .filter_map(|(c, &on)| on.then_some(c))
        .collect()
}

fn draw_table(f: &mut Frame, app: &mut App, area: Rect) {
    let room = usize::from(area.width.saturating_sub(2));
    let kind = if app.plugin { "plugins" } else { "mods" };
    let path = app.dir.display().to_string();
    let mut filter = crate::i18n::tr_args(
        "ui.filter_sort",
        &[
            ("0", (app.filter.label()).to_string()),
            ("1", (app.sort.label()).to_string()),
        ],
    );
    let mut target = app.target_title();
    let head = wrap::width(kind) + 4;
    let need = |a: &str, b: &str| head + wrap::width(a) + wrap::width(b);
    // 入らないときはパスを縮め、それでも足りなければ右から落とす
    if need(&filter, &target) + wrap::width(&path).min(14) > room {
        target.clear();
    }
    if need(&filter, &target) + wrap::width(&path).min(14) > room {
        filter.clear();
    }
    let path = wrap::short_path(&path, room.saturating_sub(need(&filter, &target)).max(1));
    let mut progress = format!(" {} ", app.progress);
    let counts = wrap::truncate(&app.counts_title(), room);
    if wrap::width(&progress) + wrap::width(&counts) > room {
        let rest = room - wrap::width(&counts);
        progress = if rest >= 8 {
            wrap::truncate(&progress, rest)
        } else {
            String::new()
        };
    }
    let block = Block::bordered()
        .title_top(Line::from(format!(" {kind}: {path} ")).left_aligned())
        .title_top(Line::from(filter).left_aligned())
        .title_top(Line::from(target).right_aligned())
        .title_bottom(Line::from(progress).left_aligned())
        .title_bottom(Line::from(counts).right_aligned());

    // 狭いときは ファイル → 元 → バージョン の順に列を落として、名前に場所を回す
    let inner = area.width.saturating_sub(2);
    let wide = app.term_width >= 100;
    let show = [
        true,
        true,
        true,
        wide || inner >= 44,
        true,
        wide || inner >= 60,
        wide || inner >= 76,
    ];
    let update_w = if wide || inner >= 70 {
        16
    } else if inner >= 44 {
        12
    } else {
        10
    };

    // 枠 2 行 + ヘッダー 1 行を除いた表示行数
    app.view_rows = (area.height as usize).saturating_sub(3).max(1);

    let visual = app.visual_range();
    let hl = app.search_pattern_active();
    let rows: Vec<Row> = app
        .view
        .iter()
        .enumerate()
        .map(|(i, &ei)| {
            let e = &app.entries[ei];
            let dot = if e.enabled {
                Span::styled("●", Style::new().fg(Color::Green))
            } else {
                Span::styled("○", Style::new().fg(Color::DarkGray))
            };
            let (name_hit, file_hit) = match &hl {
                Some(p) => (
                    e.name.to_lowercase().contains(p),
                    e.file_name.to_lowercase().contains(p),
                ),
                None => (false, false),
            };
            let hit = Style::new().bg(Color::Yellow).fg(Color::Black);
            let name_style = if name_hit { hit } else { Style::new() };
            let file_style = if file_hit {
                hit
            } else {
                Style::new().fg(Color::DarkGray)
            };
            let mut row = Row::new(columns(
                vec![
                    Cell::from(dot),
                    Cell::from(marker_line(e)),
                    Cell::from(Span::styled(e.name.clone(), name_style)),
                    Cell::from(e.version.clone()),
                    Cell::from(Span::styled(e.update.label(), status_style(&e.update))),
                    Cell::from(Span::styled(
                        e.update.source_label(),
                        Style::new().fg(Color::DarkGray),
                    )),
                    Cell::from(Span::styled(e.file_name.clone(), file_style)),
                ],
                &show,
            ));
            if !e.enabled {
                row = row.style(Style::new().add_modifier(Modifier::DIM));
            }
            if let Some((lo, hi)) = visual
                && (lo..=hi).contains(&i)
            {
                row = row.style(Style::new().bg(Color::Blue));
            }
            row
        })
        .collect();

    let header = Row::new(columns(
        vec![
            String::new(),
            String::new(),
            crate::t!("ui.name"),
            crate::t!("ui.version"),
            crate::t!("ui.update_2"),
            crate::t!("ui.source"),
            crate::t!("ui.file"),
        ],
        &show,
    ))
    .style(Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED));
    let widths = columns(
        vec![
            Constraint::Length(1),
            Constraint::Length(2),
            Constraint::Fill(3),
            Constraint::Fill(2),
            Constraint::Length(update_w),
            Constraint::Length(2),
            Constraint::Fill(3),
        ],
        &show,
    );
    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .column_spacing(1)
        .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED))
        .highlight_symbol("▶ ");

    app.table.select(if app.view.is_empty() {
        None
    } else {
        Some(app.cursor)
    });
    f.render_stateful_widget(table, area, &mut app.table);
}

/// 全タブ共通で下部に固定表示するタブ切り替えのヒント。
pub const TAB_HINT: &str = "gt/Tab:次のタブ";

fn render_tab_hint(f: &mut Frame, area: Rect, text: &str) {
    if area.width > 0 {
        f.render_widget(
            Paragraph::new(Line::from(text.to_string()))
                .style(Style::new().fg(Color::Cyan))
                .right_aligned(),
            area,
        );
    }
}

fn draw_bottom(f: &mut Frame, app: &App, area: Rect) -> Option<String> {
    let showcmd = app.showcmd();
    let ruler = app.ruler();
    let dim = Style::new().fg(Color::DarkGray);
    let content = if let Some(c) = &app.confirm {
        Bottom::Prompt(c.prompt.clone())
    } else {
        match app.mode {
            Mode::Command => Bottom::Input(':', app.input.clone()),
            Mode::Search { forward, .. } => {
                Bottom::Input(if forward { '/' } else { '?' }, app.input.clone())
            }
            _ => {
                if let Some(m) = &app.message {
                    Bottom::Message(m.text.clone(), message_style(m.error))
                } else if let Some(UpdateStatus::Error(msg)) =
                    app.current_entry().map(|e| &e.update)
                {
                    Bottom::Message(msg.clone(), message_style(true))
                } else if let Some(e) = app.current_entry().filter(|e| !e.missing_deps.is_empty()) {
                    Bottom::Message(
                        crate::i18n::tr_args(
                            "ui.missing_deps_2",
                            &[("0", (e.missing_deps.join(", ")).to_string())],
                        ),
                        Style::new().fg(Color::Yellow),
                    )
                } else if matches!(app.mode, Mode::Visual { .. }) {
                    Bottom::Hint(
                        crate::t!("ui.visual_space_toggle_esc"),
                        Style::new().add_modifier(Modifier::BOLD),
                    )
                } else {
                    Bottom::Hint(
                        app.hint_override
                            .clone()
                            .unwrap_or_else(|| HINT.to_string()),
                        dim,
                    )
                }
            }
        }
    };
    let tab_hint = if app.tab_hint && app.confirm.is_none() {
        app.tab_hint_text.as_str()
    } else {
        ""
    };
    bottom_line(f, area, content, &ruler, &showcmd, tab_hint)
}

pub fn draw_help_lines(f: &mut Frame, area: Rect, all: &[String], scroll: &mut BoxScroll) {
    let mut at = scroll.at;
    scroll.max = draw_popup(
        f,
        area,
        &crate::t!("ui.help_title"),
        all,
        PopupAt::Row(&mut at),
    );
    scroll.at = at;
}

/// ポップアップの表示位置。
pub enum PopupAt<'a> {
    /// 折り返した後の行数 (はみ出したら直して返す)。
    Row(&'a mut usize),
    /// 折り返す前の行番号。`>` の付いた選択行は必ず見えるようにする。
    Line(usize),
}

/// 中央に出す枠つきのポップアップ。長い行は折り返す。戻り値はスクロールの上限。
pub fn draw_popup(f: &mut Frame, area: Rect, title: &str, all: &[String], at: PopupAt) -> usize {
    let w = 86u16.min(area.width);
    let inner_w = usize::from(w.saturating_sub(2).max(1));
    let mut rows: Vec<Line> = Vec::new();
    let mut starts = Vec::with_capacity(all.len());
    let mut selected = None;
    for l in all {
        let line = if let Some(rest) = l.strip_prefix('\u{1}') {
            Line::from(Span::styled(rest, Style::new().fg(Color::DarkGray)))
        } else if l.starts_with(' ') || l.is_empty() {
            Line::from(l.as_str())
        } else {
            Line::from(Span::styled(
                l.as_str(),
                Style::new().fg(Color::Yellow).bold(),
            ))
        };
        starts.push(rows.len());
        let plain = l.trim_start_matches(['\u{1}', ' ']);
        let mut wrapped = if inner_w < 60 && l.contains("   ") {
            // 狭いときは桁揃えの空白を詰める
            let mut t: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            let lead = t.len() - t.trim_start().len();
            while t[lead..].contains("   ") {
                t = format!("{}{}", &t[..lead], t[lead..].replace("   ", "  "));
            }
            let style = line.spans.first().map(|s| s.style).unwrap_or_default();
            wrap::wrap_line(&Line::styled(t, style), inner_w, true)
        } else {
            wrap::wrap_line(&line, inner_w, true)
        };
        if plain.starts_with("> ") {
            selected = Some((rows.len(), rows.len() + wrapped.len()));
        }
        rows.append(&mut wrapped);
    }
    let h = (rows.len() as u16).saturating_add(2).min(area.height);
    let [_, mid, _] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(h),
        Constraint::Fill(1),
    ])
    .areas(area);
    let [_, popup, _] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length(w),
        Constraint::Fill(1),
    ])
    .areas(mid);
    f.render_widget(Clear, popup);
    let view = usize::from(popup.height.saturating_sub(2));
    let max = rows.len().saturating_sub(view);
    let scroll = match at {
        PopupAt::Row(r) => {
            *r = (*r).min(max);
            *r
        }
        PopupAt::Line(line) => {
            let mut s = starts.get(line).copied().unwrap_or(rows.len());
            if let Some((first, end)) = selected {
                s = s.min(first).max(end.saturating_sub(view));
            }
            s.min(max)
        }
    };
    let shown: Vec<Line> = rows.into_iter().skip(scroll).take(view).collect();
    f.render_widget(
        Paragraph::new(shown).block(Block::bordered().title(wrap::truncate(title, inner_w))),
        popup,
    );
    max
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Options;
    use crate::mods::scan_dir;
    use crate::mods::testutil::fabric_jar;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn render(app: &mut App, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| draw(f, app)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h)
            .map(|y| {
                let mut line = String::new();
                let mut skip = 0;
                for x in 0..w {
                    if skip > 0 {
                        skip -= 1;
                        continue;
                    }
                    let sym = buf[(x, y)].symbol();
                    skip = Line::from(sym).width().saturating_sub(1);
                    line.push_str(sym);
                }
                line
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn app_with(n: usize) -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..n {
            std::fs::write(
                dir.path().join(format!("mod{i}.jar")),
                fabric_jar(&format!("m{i}"), &format!("Mod {i}"), "1.0"),
            )
            .unwrap();
        }
        let mut app = App::new(dir.path().into(), None, None, Options::default());
        app.set_entries(scan_dir(dir.path()).unwrap());
        (dir, app)
    }

    #[test]
    fn renders_table_and_titles() {
        let (_d, mut app) = app_with(3);
        app.progress = "照合完了".into();
        app.detected_mc = Some("1.20.1".into());
        app.detected_loader = Some(crate::mods::Loader::Fabric);
        let out = render(&mut app, 100, 12);
        assert!(out.contains("mods:"));
        assert!(out.contains("MC 1.20.1 / Fabric (自動推定)"));
        assert!(out.contains("名前"));
        assert!(out.contains("Mod 0"));
        assert!(out.contains("mod2.jar"));
        assert!(out.contains("3件 | 有効 3 | 無効 0 | 更新 0"));
        assert!(out.contains("照合完了"));
        assert!(out.contains("Space:切替"));
        assert!(out.contains("1/3"));
        assert!(out.contains("●"));
    }

    #[test]
    fn disabled_marker_and_command_line() {
        let (_d, mut app) = app_with(2);
        app.handle_key(ratatui::crossterm::event::KeyEvent::from(
            ratatui::crossterm::event::KeyCode::Char(' '),
        ));
        app.handle_key(ratatui::crossterm::event::KeyEvent::from(
            ratatui::crossterm::event::KeyCode::Char(':'),
        ));
        app.input = "he".into();
        let out = render(&mut app, 80, 10);
        assert!(out.contains("○"));
        assert!(out.contains(":he"));
    }

    #[test]
    fn help_popup_and_tiny_terminals_do_not_panic() {
        let (_d, mut app) = app_with(5);
        app.show_help = true;
        let out = render(&mut app, 100, 40);
        assert!(out.contains("ヘルプ"));
        assert!(out.contains("インクリメンタル検索"));
        for (w, h) in [(1, 1), (5, 3), (10, 4), (20, 2), (30, 6), (3, 40), (200, 3)] {
            render(&mut app, w, h);
            app.show_help = !app.show_help;
        }
    }

    #[test]
    fn empty_list_renders() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::new(dir.path().into(), None, None, Options::default());
        let out = render(&mut app, 60, 8);
        assert!(out.contains("0件"));
        assert!(out.contains("0/0"));
    }

    #[test]
    fn selected_error_is_shown_in_message_line() {
        let (_d, mut app) = app_with(1);
        app.entries[0].update = UpdateStatus::Error("Modrinth: HTTP 500: boom".into());
        let out = render(&mut app, 100, 8);
        assert!(out.contains("エラー"));
        assert!(out.contains("HTTP 500: boom"));
    }

    #[test]
    fn view_rows_follow_terminal_height() {
        let (_d, mut app) = app_with(30);
        render(&mut app, 80, 13);
        assert_eq!(app.view_rows, 13 - 1 - 3);
    }
}
