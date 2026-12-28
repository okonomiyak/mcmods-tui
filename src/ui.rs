//! ratatui による描画。

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Clear, Paragraph, Row, Table};

use crate::api::UpdateStatus;
use crate::app::{App, Mode};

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
    draw_bottom(f, app, bottom);
    if app.show_help {
        match &app.help_text {
            Some(h) => draw_help_lines(f, area, h),
            None => draw_help(f, area, extra_help, HELP_LINES),
        }
    }
}

/// タブ付きの全体を描く。
pub fn draw_shell(f: &mut Frame, sh: &mut crate::shell::Shell) {
    use crate::tabs::{Pane, TabId};
    let area = f.area();
    sh.sync_overrides();
    if !sh.multi_tab() {
        // mods フォルダだけを開いたとき: 従来どおり MOD 一覧のみ
        draw_with(f, &mut sh.mods, area, &[]);
        if let Some(p) = &sh.popup {
            draw_popup(f, area, &p.title, &p.lines, p.scroll);
        }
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
                f.render_widget(
                    Paragraph::new(vec![
                        Line::from(""),
                        Line::from(crate::i18n::tr_args(
                            "ui.the_folder_does_not",
                            &[
                                ("name", (name).to_string()),
                                ("0", (mdir.display()).to_string()),
                            ],
                        )),
                        Line::from(crate::t!("ui.create_the_folder_then")),
                    ])
                    .block(Block::bordered().title(if plugin {
                        crate::t!("ui.plugins")
                    } else {
                        " MOD ".to_string()
                    })),
                    main,
                );
                let msg = app.message.clone();
                let (text, style) = match msg {
                    Some(m) if m.error => (m.text, Style::new().fg(Color::Red)),
                    Some(m) => (m.text, Style::new()),
                    None => (
                        crate::t!("ui.r_reload_q_quit").to_string(),
                        Style::new().fg(Color::DarkGray),
                    ),
                };
                let [left, tab, _, _] = bottom_layout(bottom, 0, Some(app.tab_hint_text.as_str()));
                f.render_widget(Paragraph::new(text).style(style), left);
                render_tab_hint(f, tab, &app.tab_hint_text);
                if app.show_help {
                    match &app.help_text {
                        Some(h) => draw_help_lines(f, body, h),
                        None => draw_help(f, body, crate::shell::GLOBAL_HELP, HELP_LINES),
                    }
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
            let tick_hint;
            let (hint, ruler, captures) = {
                let p = sh.pane_ref(id).expect("pane");
                tick_hint = sh.expand_hint(&p.hint());
                (tick_hint.clone(), p.ruler(), p.captures_input())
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
            draw_pane_bottom(
                f, bottom, &hint, &ruler, &showcmd, &tab_hint, captures, input, message,
            );
            if help {
                draw_help_lines(f, body, &help_lines);
            }
        }
    }
    if let Some(p) = &sh.popup {
        draw_popup(f, body, &p.title, &p.lines, p.scroll);
    }
    if let Some(text) = sh.mclogs_confirm_text() {
        draw_wrapped_box(f, body, &text);
    }
    draw_addon_prompt(f, sh, body);
}

fn draw_addon_prompt(f: &mut Frame, sh: &mut crate::shell::Shell, area: Rect) {
    if let Some(p) = sh.addon_prompt_active() {
        if let Some(q) = &p.question {
            return draw_boxed_confirm(f, area, &p.message, q);
        }
        let text = match &p.input {
            Some(t) => format!("{}  > {t}_", p.message),
            None => format!("{} (y/N)", p.message),
        };
        draw_wrapped_box(f, area, &text);
    }
}

/// 内容の長い確認 (インストール・ダウンロード)。`(y/N)` は枠の下辺に出すので、内容が長くても隠れない。
fn draw_boxed_confirm(f: &mut Frame, area: Rect, text: &str, question: &str) {
    use ratatui::widgets::Wrap;
    let w = 80u16.min(area.width);
    let inner = w.saturating_sub(2).max(1);
    let body = Paragraph::new(text.to_string()).wrap(Wrap { trim: false });
    let rows: usize = text
        .lines()
        .map(|l| Span::raw(l).width().div_ceil(inner.into()).max(1))
        .sum();
    let h = (rows as u16).saturating_add(3).min(area.height);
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
    f.render_widget(
        body.block(
            Block::bordered()
                .border_style(Style::new().fg(Color::Yellow))
                .title_bottom(format!(" {question} (y/N) ")),
        ),
        popup,
    );
}

/// 長い確認文をメッセージ行に入りきらないので、折り返した枠で表示する。
pub(crate) fn draw_wrapped_box(f: &mut Frame, area: Rect, text: &str) {
    use ratatui::widgets::Wrap;
    let w = 76u16.min(area.width);
    let inner = w.saturating_sub(2).max(1) as usize;
    // ratatui の折り返し (単語単位。長すぎる語は文字単位) に近い形で行数を数える
    let mut rows = 1usize;
    let mut col = 0usize;
    for word in text.split_inclusive(' ') {
        let ww = Span::raw(word).width();
        if ww <= inner {
            if col + ww > inner && col > 0 {
                rows += 1;
                col = 0;
            }
            col += ww;
        } else {
            if col > 0 {
                rows += 1;
                col = 0;
            }
            for c in word.chars() {
                let cw = Span::raw(c.to_string()).width();
                if col + cw > inner {
                    rows += 1;
                    col = 0;
                }
                col += cw;
            }
        }
    }
    let h = (rows as u16 + 3).min(area.height);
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
    f.render_widget(
        Paragraph::new(text.to_string())
            .wrap(Wrap { trim: false })
            .block(Block::bordered().border_style(Style::new().fg(Color::Yellow))),
        popup,
    );
}

fn draw_tab_bar(f: &mut Frame, sh: &crate::shell::Shell, area: Rect) {
    let mut spans = Vec::new();
    for (i, t) in sh.tabs.iter().enumerate() {
        let mut label = format!(" {}:{}", i + 1, sh.tab_label(*t));
        if *t == crate::tabs::TabId::Settings && sh.settings.is_dirty() {
            label.push_str(" [+]");
        }
        label.push(' ');
        let style = if i == sh.active {
            Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else {
            Style::new().fg(Color::DarkGray)
        };
        spans.push(Span::styled(label, style));
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled(
        format!(" {}", sh.dir.display()),
        Style::new().fg(Color::DarkGray),
    ));
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

#[allow(clippy::too_many_arguments)]
fn draw_pane_bottom(
    f: &mut Frame,
    area: Rect,
    hint: &str,
    ruler: &str,
    showcmd: &str,
    tab_hint: &str,
    captures: bool,
    input: Option<crate::shell::InputState>,
    message: Option<crate::shell::ShellMessage>,
) {
    let ruler_w = ruler.chars().count() as u16 + 2;
    // 入力・確認中 (長い確認文が出る) はヒントを譲る
    let [left, tab, mid, right] = bottom_layout(area, ruler_w, (!captures).then_some(tab_hint));
    render_tab_hint(f, tab, tab_hint);
    let mut cursor_x = None;
    let (text, style) = if captures {
        (
            hint.to_string(),
            Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        )
    } else if let Some(inp) = input {
        let lead = match inp.kind {
            crate::shell::InputKind::Command => ':',
            crate::shell::InputKind::Search { forward: true } => '/',
            crate::shell::InputKind::Search { forward: false } => '?',
        };
        let s = format!("{lead}{}", inp.text);
        cursor_x = Some(Line::from(s.clone()).width());
        (s, Style::new())
    } else if let Some(m) = message {
        (
            m.text,
            if m.error {
                Style::new().fg(Color::Red)
            } else {
                Style::new()
            },
        )
    } else {
        (hint.to_string(), Style::new().fg(Color::DarkGray))
    };
    f.render_widget(Paragraph::new(text).style(style), left);
    f.render_widget(Paragraph::new(showcmd.to_string()), mid);
    f.render_widget(Paragraph::new(ruler.to_string()).right_aligned(), right);
    if let Some(w) = cursor_x
        && left.width > 0
    {
        f.set_cursor_position((left.x + (w as u16).min(left.width - 1), left.y));
    }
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

fn draw_table(f: &mut Frame, app: &mut App, area: Rect) {
    let block = Block::bordered()
        .title_top(
            Line::from(format!(
                " {}: {} ",
                if app.plugin { "plugins" } else { "mods" },
                app.dir.display()
            ))
            .left_aligned(),
        )
        .title_top(
            Line::from(crate::i18n::tr_args(
                "ui.filter_sort",
                &[
                    ("0", (app.filter.label()).to_string()),
                    ("1", (app.sort.label()).to_string()),
                ],
            ))
            .left_aligned(),
        )
        .title_top(Line::from(app.target_title()).right_aligned())
        .title_bottom(Line::from(format!(" {} ", app.progress)).left_aligned())
        .title_bottom(Line::from(app.counts_title()).right_aligned());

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
            let mut row = Row::new(vec![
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
            ]);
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

    let header = Row::new([
        String::new(),
        String::new(),
        crate::t!("ui.name"),
        crate::t!("ui.version"),
        crate::t!("ui.update_2"),
        crate::t!("ui.source"),
        crate::t!("ui.file"),
    ])
    .style(Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED));
    let table = Table::new(
        rows,
        [
            Constraint::Length(1),
            Constraint::Length(2),
            Constraint::Fill(3),
            Constraint::Fill(2),
            Constraint::Length(16),
            Constraint::Length(2),
            Constraint::Fill(3),
        ],
    )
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

/// 下部バーの分割: (本文, タブのヒント, 入力中のキー, ルーラー)。狭いときは本文から削る。
fn bottom_layout(area: Rect, ruler_w: u16, tab_hint: Option<&str>) -> [Rect; 4] {
    let tab_w = if let Some(t) = tab_hint {
        (Line::from(t).width() as u16 + 1).min(area.width)
    } else {
        0
    };
    let rest = area.width - tab_w;
    let ruler_w = ruler_w.min(rest);
    let show_w = 6u16.min(rest - ruler_w);
    let [left, tab, mid, right] = Layout::horizontal([
        Constraint::Min(0),
        Constraint::Length(tab_w),
        Constraint::Length(show_w),
        Constraint::Length(ruler_w),
    ])
    .areas(area);
    [left, tab, mid, right]
}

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

fn draw_bottom(f: &mut Frame, app: &App, area: Rect) {
    let showcmd = app.showcmd();
    let ruler = app.ruler();
    let ruler_w = ruler.chars().count() as u16 + 2;
    // y/n の確認文は長いことがあるので、確認中だけヒントを譲る
    let show_hint = app.tab_hint && app.confirm.is_none();
    let [left, tab, mid, right] = bottom_layout(
        area,
        ruler_w,
        show_hint.then_some(app.tab_hint_text.as_str()),
    );
    if show_hint {
        render_tab_hint(f, tab, &app.tab_hint_text);
    }

    let (text, style, cursor_x): (Line, Style, Option<usize>) = if let Some(c) = &app.confirm {
        (
            Line::from(c.prompt.clone()),
            Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            None,
        )
    } else {
        match app.mode {
            Mode::Command => {
                let s = format!(":{}", app.input);
                let w = Line::from(s.clone()).width();
                (Line::from(s), Style::new(), Some(w))
            }
            Mode::Search { forward, .. } => {
                let s = format!("{}{}", if forward { '/' } else { '?' }, app.input);
                let w = Line::from(s.clone()).width();
                (Line::from(s), Style::new(), Some(w))
            }
            _ => {
                if let Some(m) = &app.message {
                    let st = if m.error {
                        Style::new().fg(Color::Red)
                    } else {
                        Style::new()
                    };
                    (Line::from(m.text.clone()), st, None)
                } else if let Some(UpdateStatus::Error(msg)) =
                    app.current_entry().map(|e| &e.update)
                {
                    (Line::from(msg.clone()), Style::new().fg(Color::Red), None)
                } else if let Some(e) = app.current_entry().filter(|e| !e.missing_deps.is_empty()) {
                    (
                        Line::from(crate::i18n::tr_args(
                            "ui.missing_deps_2",
                            &[("0", (e.missing_deps.join(", ")).to_string())],
                        )),
                        Style::new().fg(Color::Yellow),
                        None,
                    )
                } else if matches!(app.mode, Mode::Visual { .. }) {
                    (
                        Line::from(crate::t!("ui.visual_space_toggle_esc")),
                        Style::new().add_modifier(Modifier::BOLD),
                        None,
                    )
                } else {
                    (
                        Line::from(
                            app.hint_override
                                .clone()
                                .unwrap_or_else(|| HINT.to_string()),
                        ),
                        Style::new().fg(Color::DarkGray),
                        None,
                    )
                }
            }
        }
    };
    f.render_widget(Paragraph::new(text).style(style), left);
    f.render_widget(Paragraph::new(showcmd), mid);
    f.render_widget(Paragraph::new(ruler).right_aligned(), right);

    if let Some(w) = cursor_x
        && left.width > 0
    {
        let x = left.x + (w as u16).min(left.width - 1);
        f.set_cursor_position((x, left.y));
    }
}

pub fn draw_help(f: &mut Frame, area: Rect, first: &[&str], second: &[&str]) {
    let all: Vec<String> = first
        .iter()
        .chain(second.iter())
        .map(|s| s.to_string())
        .collect();
    draw_help_lines(f, area, &all);
}

pub fn draw_help_lines(f: &mut Frame, area: Rect, all: &[String]) {
    draw_popup(f, area, &crate::t!("ui.help_title"), all, 0);
}

/// 中央に出す枠つきのポップアップ。`scroll` は先頭からの行数。
pub fn draw_popup(f: &mut Frame, area: Rect, title: &str, all: &[String], scroll: usize) {
    let w = 86u16.min(area.width);
    let h = (all.len() as u16 + 2).min(area.height);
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
    let lines: Vec<Line> = all
        .iter()
        .map(|l| {
            if let Some(rest) = l.strip_prefix('\u{1}') {
                Line::from(Span::styled(rest, Style::new().fg(Color::DarkGray)))
            } else if l.starts_with(' ') || l.is_empty() {
                Line::from(l.as_str())
            } else {
                Line::from(Span::styled(
                    l.as_str(),
                    Style::new().fg(Color::Yellow).bold(),
                ))
            }
        })
        .collect();
    let max_scroll = all
        .len()
        .saturating_sub(popup.height.saturating_sub(2) as usize);
    f.render_widget(
        Paragraph::new(lines)
            .scroll((scroll.min(max_scroll) as u16, 0))
            .block(Block::bordered().title(title.to_string())),
        popup,
    );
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
