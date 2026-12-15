//! ratatui による描画。

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Clear, Paragraph, Row, Table};

use crate::api::UpdateStatus;
use crate::app::{App, Mode};

const HINT: &str = "Space:切替 V:範囲 U:更新 F:絞込 s:並び /:検索 u:戻す r:再読込 :h ヘルプ q:終了";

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
    let [main, bottom] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);

    draw_table(f, app, main);
    draw_bottom(f, app, bottom);
    if app.show_help {
        draw_help(f, area);
    }
}

fn draw_table(f: &mut Frame, app: &mut App, area: Rect) {
    let block = Block::bordered()
        .title_top(Line::from(format!(" mods: {} ", app.dir.display())).left_aligned())
        .title_top(
            Line::from(format!(
                " 絞込:{} 並び:{} ",
                app.filter.label(),
                app.sort.label()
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

    let header = Row::new(["", "", "名前", "バージョン", "更新", "元", "ファイル"])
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

fn draw_bottom(f: &mut Frame, app: &App, area: Rect) {
    let showcmd = app.showcmd();
    let ruler = app.ruler();
    let ruler_w = (ruler.chars().count() as u16 + 2).min(area.width);
    let show_w = 6u16.min(area.width.saturating_sub(ruler_w));
    let [left, mid, right] = Layout::horizontal([
        Constraint::Min(0),
        Constraint::Length(show_w),
        Constraint::Length(ruler_w),
    ])
    .areas(area);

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
                        Line::from(format!("依存不足: {}", e.missing_deps.join(", "))),
                        Style::new().fg(Color::Yellow),
                        None,
                    )
                } else if matches!(app.mode, Mode::Visual { .. }) {
                    (
                        Line::from("-- 範囲選択 --  Space:切替 Esc:解除"),
                        Style::new().add_modifier(Modifier::BOLD),
                        None,
                    )
                } else {
                    (Line::from(HINT), Style::new().fg(Color::DarkGray), None)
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

fn draw_help(f: &mut Frame, area: Rect) {
    let w = 86u16.min(area.width);
    let h = (HELP_LINES.len() as u16 + 2).min(area.height);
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
    let lines: Vec<Line> = HELP_LINES
        .iter()
        .map(|l| {
            if l.starts_with(' ') || l.is_empty() {
                Line::from(*l)
            } else {
                Line::from(Span::styled(*l, Style::new().fg(Color::Yellow).bold()))
            }
        })
        .collect();
    f.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(" ヘルプ ")),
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
