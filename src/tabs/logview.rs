//! ログタブ (latest.log の追従・過去ログ・クラッシュレポート)。

use std::path::Path;

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};

use super::{DrawCtx, Out, Pane, ShellEffect, nav, scroll_into_view};
use crate::server::logs::{
    FollowState, Level, Loaded, LogFilter, LogLine, LogSource, MAX_LINES, Poll, cap_lines,
    list_sources,
};
use crate::server::{fmt_size, fmt_time};

/// バックグラウンドからの結果。
#[derive(Debug)]
pub enum LogMsg {
    Sources(Vec<LogSource>),
    Loaded(Result<Loaded, String>),
    Polled(Poll),
}

#[derive(Debug)]
struct SourcePicker {
    items: Vec<LogSource>,
    sel: usize,
    loading: bool,
}

#[derive(Debug, Default)]
pub struct LogsTab {
    pub source: Option<LogSource>,
    pub lines: Vec<LogLine>,
    pub truncated: bool,
    pub follow_state: Option<FollowState>,
    pub following: bool,
    pub filter: LogFilter,
    visible: Vec<usize>,
    pub cursor: usize,
    top: usize,
    view_rows: usize,
    pub xoff: usize,
    pub generation: u64,
    pub loading: bool,
    pub poll_inflight: bool,
    picker: Option<SourcePicker>,
    pub search: Option<String>,
    pub error: Option<String>,
    /// 一覧から最初のファイルを選ぶ待ち。
    want_default: bool,
    /// 一度でも読み込みを始めたか。
    pub started: bool,
}

pub(crate) fn lstyle(l: Level) -> Style {
    match l {
        Level::Error | Level::Fatal => Style::new().fg(Color::Red),
        Level::Warn => Style::new().fg(Color::Yellow),
        Level::Info => Style::new(),
        Level::Debug | Level::Trace => Style::new().fg(Color::DarkGray),
    }
}

/// 表示用に制御文字を除く。
fn printable(s: &str) -> String {
    s.chars()
        .flat_map(|c| match c {
            '\t' => vec![' '; 4],
            c if (c as u32) < 0x20 || c as u32 == 0x7f => vec![],
            c => vec![c],
        })
        .collect()
}

impl LogsTab {
    pub fn new() -> Self {
        Self {
            generation: 1,
            view_rows: 10,
            ..Default::default()
        }
    }

    pub fn visible_len(&self) -> usize {
        self.visible.len()
    }

    /// 絞込後に表示される行。
    pub fn visible_lines(&self) -> Vec<&LogLine> {
        self.visible.iter().map(|&i| &self.lines[i]).collect()
    }

    pub fn current_line(&self) -> Option<&LogLine> {
        self.visible.get(self.cursor).map(|&i| &self.lines[i])
    }

    fn rebuild_visible(&mut self) {
        let f = self.filter;
        self.visible = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| f.accepts(l.level))
            .map(|(i, _)| i)
            .collect();
        self.clamp();
    }

    fn clamp(&mut self) {
        if self.cursor >= self.visible.len() {
            self.cursor = self.visible.len().saturating_sub(1);
        }
    }

    fn jump_end(&mut self) {
        self.cursor = self.visible.len().saturating_sub(1);
    }

    /// ファイルの読み込みを始める。
    pub fn open(&mut self, source: LogSource, out: &mut Out) {
        self.generation += 1;
        self.loading = true;
        self.poll_inflight = false;
        self.started = true;
        self.error = None;
        self.source = Some(source.clone());
        out.effects.push(ShellEffect::LoadLog {
            generation: self.generation,
            source,
        });
    }

    /// 最初に開くとき: latest.log があればそれ、無ければ一覧の先頭。
    fn open_default(&mut self, out: &mut Out) {
        let latest = out.dir.join("logs").join("latest.log");
        if latest.is_file() {
            let s = LogSource::from_path(&latest, "logs/latest.log");
            self.open(s, out);
        } else {
            self.started = true;
            self.want_default = true;
            self.generation += 1;
            out.effects.push(ShellEffect::ListLogs {
                generation: self.generation,
                dir: out.dir.clone(),
            });
        }
    }

    /// 定期的に呼ぶ: 追従中なら追記を確認する。
    pub fn tick(&mut self, out: &mut Out) {
        if self.loading || self.poll_inflight {
            return;
        }
        if let Some(st) = &self.follow_state {
            self.poll_inflight = true;
            out.effects.push(ShellEffect::PollLog {
                generation: self.generation,
                state: st.clone(),
            });
        }
    }

    pub fn apply(&mut self, generation: u64, msg: LogMsg, out: &mut Out) {
        if generation != self.generation {
            return;
        }
        match msg {
            LogMsg::Sources(list) => {
                if self.want_default {
                    self.want_default = false;
                    match list.into_iter().next() {
                        Some(s) => self.open(s, out),
                        None => self.error = Some(crate::t!("logs.no_log_files")),
                    }
                } else if let Some(p) = &mut self.picker {
                    p.items = list;
                    p.sel = 0;
                    p.loading = false;
                }
            }
            LogMsg::Loaded(res) => {
                self.loading = false;
                match res {
                    Err(e) => {
                        self.error = Some(crate::i18n::tr_args(
                            "logs.cannot_read",
                            &[("e", (e).to_string())],
                        ));
                        self.lines.clear();
                        self.follow_state = None;
                        self.following = false;
                        self.rebuild_visible();
                    }
                    Ok(l) => {
                        self.lines = l.lines;
                        self.truncated = l.truncated;
                        self.follow_state = l.follow;
                        self.following = self.source.as_ref().is_some_and(|s| s.is_latest())
                            && self.follow_state.is_some();
                        self.xoff = 0;
                        self.rebuild_visible();
                        self.jump_end();
                    }
                }
            }
            LogMsg::Polled(p) => {
                self.poll_inflight = false;
                match p {
                    Poll::Unchanged => {}
                    Poll::Appended { state, lines } => {
                        self.follow_state = Some(state);
                        self.error = None;
                        let base = self.lines.len();
                        let f = self.filter;
                        for (i, l) in lines.iter().enumerate() {
                            if f.accepts(l.level) {
                                self.visible.push(base + i);
                            }
                        }
                        self.lines.extend(lines);
                        if cap_lines(&mut self.lines) {
                            self.truncated = true;
                            self.rebuild_visible();
                        }
                        if self.following {
                            self.jump_end();
                        }
                    }
                    Poll::Reset => {
                        // 切り詰め / ローテーション: 読み直す
                        if let Some(s) = self.source.clone() {
                            let s = LogSource::from_path(&s.path, &s.name);
                            let was = self.following;
                            self.open(s, out);
                            self.following = was;
                        }
                    }
                    Poll::Gone => {
                        self.error = Some(crate::t!("logs.cannot_read_the_log"));
                    }
                }
            }
        }
    }

    fn pause_if_up(&mut self, before: usize) {
        if self.cursor < before {
            self.following = false;
        }
    }

    fn matches(&self, i: usize, pat: &str) -> bool {
        self.lines[self.visible[i]]
            .text
            .to_ascii_lowercase()
            .contains(&pat.to_ascii_lowercase())
    }

    fn find(&self, from: usize, forward: bool, pat: &str) -> Option<usize> {
        let n = self.visible.len();
        if n == 0 {
            return None;
        }
        (1..=n)
            .map(|s| {
                if forward {
                    (from + s) % n
                } else {
                    (from + n - (s % n)) % n
                }
            })
            .find(|&i| self.matches(i, pat))
    }

    fn picker_key(&mut self, key: KeyEvent, out: &mut Out) {
        let Some(p) = self.picker.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('o') => self.picker = None,
            KeyCode::Char('j') | KeyCode::Down => {
                p.sel = (p.sel + 1).min(p.items.len().saturating_sub(1))
            }
            KeyCode::Char('k') | KeyCode::Up => p.sel = p.sel.saturating_sub(1),
            KeyCode::Char('g') | KeyCode::Home => p.sel = 0,
            KeyCode::Char('G') | KeyCode::End => p.sel = p.items.len().saturating_sub(1),
            KeyCode::Enter => {
                if let Some(s) = p.items.get(p.sel).cloned() {
                    self.picker = None;
                    self.open(s, out);
                }
            }
            _ => {}
        }
    }

    pub fn picker_open(&self) -> bool {
        self.picker.is_some()
    }

    pub fn picker_names(&self) -> Vec<String> {
        self.picker
            .as_ref()
            .map(|p| p.items.iter().map(|s| s.name.clone()).collect())
            .unwrap_or_default()
    }

    fn render_line(&self, l: &LogLine, selected: bool) -> Line<'static> {
        let text = printable(&l.text);
        let shown: String = text.chars().skip(self.xoff).collect();
        let base = lstyle(l.level);
        let mut spans: Vec<Span<'static>> = Vec::new();
        match self.search.as_deref().filter(|p| !p.is_empty()) {
            Some(p) => {
                let lower = shown.to_ascii_lowercase();
                let pl = p.to_ascii_lowercase();
                let mut pos = 0;
                while let Some(off) = lower[pos..].find(&pl) {
                    let s = pos + off;
                    if s > pos {
                        spans.push(Span::styled(shown[pos..s].to_string(), base));
                    }
                    spans.push(Span::styled(
                        shown[s..s + pl.len()].to_string(),
                        base.add_modifier(Modifier::REVERSED).fg(Color::Yellow),
                    ));
                    pos = s + pl.len();
                }
                spans.push(Span::styled(shown[pos..].to_string(), base));
            }
            None => spans.push(Span::styled(shown, base)),
        }
        let line = Line::from(spans);
        if selected {
            line.style(Style::new().add_modifier(Modifier::REVERSED))
        } else {
            line
        }
    }
}

impl Pane for LogsTab {
    fn captures_input(&self) -> bool {
        self.picker.is_some()
    }

    fn upload_source(&self) -> Option<(String, Vec<String>)> {
        let name = self.source.as_ref()?.name.clone();
        Some((name, self.lines.iter().map(|l| l.text.clone()).collect()))
    }

    fn on_key(&mut self, key: KeyEvent, count: Option<usize>, out: &mut Out) {
        if self.picker.is_some() {
            self.picker_key(key, out);
            return;
        }
        let before = self.cursor;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if let Some(c) = nav(self.cursor, self.visible.len(), self.view_rows, &key, count) {
            self.cursor = c;
            if key.code == KeyCode::Char('G') || key.code == KeyCode::End {
                // G / End: 末尾へ移動して追従を再開 (行番号つきの G は対象外)
                if count.is_none() && self.follow_state.is_some() && !self.loading {
                    self.following = self.source.as_ref().is_some_and(|s| s.is_latest());
                }
            }
            self.pause_if_up(before);
            return;
        }
        match key.code {
            KeyCode::Char('f') if !ctrl => {
                self.filter = self.filter.next();
                self.rebuild_visible();
                if self.following {
                    self.jump_end();
                }
                out.info(crate::i18n::tr_args(
                    "logs.filter",
                    &[("0", (self.filter.label()).to_string())],
                ));
            }
            KeyCode::Char('o') if !ctrl => {
                self.picker = Some(SourcePicker {
                    items: Vec::new(),
                    sel: 0,
                    loading: true,
                });
                // 世代は進めない (読み込み・追従の結果を捨てないため)
                out.effects.push(ShellEffect::ListLogs {
                    generation: self.generation,
                    dir: out.dir.clone(),
                });
            }
            KeyCode::Char('0') => self.xoff = 0,
            KeyCode::Right => self.xoff += 8 * count.unwrap_or(1),
            KeyCode::Left => self.xoff = self.xoff.saturating_sub(8 * count.unwrap_or(1)),
            KeyCode::Char('r') if !ctrl => {
                if let Some(s) = self.source.clone() {
                    let s = LogSource::from_path(&s.path, &s.name);
                    self.open(s, out);
                }
            }
            _ => {}
        }
    }

    fn goto_line(&mut self, n: usize) {
        let before = self.cursor;
        if !self.visible.is_empty() {
            self.cursor = n.saturating_sub(1).min(self.visible.len() - 1);
        }
        self.pause_if_up(before);
    }

    fn command(&mut self, cmd: &str, out: &mut Out) -> bool {
        match cmd {
            "e" | "reload" => {
                if let Some(s) = self.source.clone() {
                    let s = LogSource::from_path(&s.path, &s.name);
                    self.open(s, out);
                }
                true
            }
            "set wrap" | "set nowrap" => {
                out.info(crate::t!("logs.wrapping_is_unavailable_scroll"));
                true
            }
            _ => false,
        }
    }

    fn search(&mut self, pat: &str, forward: bool, out: &mut Out) {
        self.search = Some(pat.to_string());
        let before = self.cursor;
        match self.find(self.cursor, forward, pat) {
            Some(i) => {
                self.cursor = i;
                self.pause_if_up(before);
            }
            None => out.error(crate::i18n::tr_args(
                "app.e486_pattern_not_found",
                &[("pat", (pat).to_string())],
            )),
        }
    }

    fn search_next(&mut self, reverse: bool, count: usize, out: &mut Out) {
        let Some(p) = self.search.clone() else {
            out.error(crate::t!("config.e35_no_previous_search"));
            return;
        };
        let before = self.cursor;
        for _ in 0..count.max(1) {
            if let Some(i) = self.find(self.cursor, !reverse, &p) {
                self.cursor = i;
            }
        }
        self.pause_if_up(before);
    }

    fn searchable(&self) -> bool {
        true
    }

    fn on_prefixed(&mut self, prefix: char, key: KeyEvent, count: Option<usize>) {
        if prefix == 'z' {
            self.z_key(key.code, count);
        }
    }

    fn on_activate(&mut self, out: &mut Out) {
        if !self.started || (self.source.is_none() && !self.loading) {
            self.error = None;
            self.open_default(out);
        } else {
            self.tick(out);
        }
    }

    fn hint(&self) -> String {
        if self.picker.is_some() {
            return crate::t!("logs.j_k_select_enter");
        }
        crate::t!("logs.end_follow_filter_pick")
    }

    fn ruler(&self) -> String {
        if self.visible.is_empty() {
            "0/0".into()
        } else {
            format!("{}/{}", self.cursor + 1, self.visible.len())
        }
    }

    fn help_lines(&self) -> Vec<String> {
        vec![
            crate::t!("logs.logs_tab"),
            crate::t!("logs.only_the_latest_100000"),
        ]
    }

    fn draw(&mut self, f: &mut Frame, area: Rect, _ctx: &DrawCtx) {
        let name = self
            .source
            .as_ref()
            .map(|s| s.name.clone())
            .unwrap_or_else(|| crate::t!("logs.none"));
        let follow = if self.follow_state.is_some() {
            if self.following {
                crate::t!("logs.following")
            } else {
                crate::t!("logs.paused")
            }
        } else {
            String::new()
        };
        let mut block = Block::bordered().title(crate::i18n::tr_args(
            "logs.log_filter",
            &[
                ("name", (name).to_string()),
                ("follow", (follow).to_string()),
                ("0", (self.filter.label()).to_string()),
            ],
        ));
        if self.truncated {
            block = block.title_bottom(crate::i18n::tr_args(
                "logs.older_lines_omitted_showing",
                &[("MAX_LINES", (MAX_LINES).to_string())],
            ));
        }
        if let Some(e) = &self.error {
            block = block.title_bottom(Line::from(format!(" {e} ")).right_aligned());
        } else if self.loading {
            block = block.title_bottom(Line::from(crate::t!("logs.loading")).right_aligned());
        }
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.view_rows = (inner.height as usize).max(1);
        self.clamp();
        self.top = scroll_into_view(self.top, self.cursor, self.view_rows, self.visible.len());
        let lines: Vec<Line> = self
            .visible
            .iter()
            .enumerate()
            .skip(self.top)
            .take(self.view_rows)
            .map(|(vi, &li)| self.render_line(&self.lines[li], vi == self.cursor))
            .collect();
        f.render_widget(Paragraph::new(lines), inner);

        if let Some(p) = &self.picker {
            let h = (p.items.len() as u16 + 2)
                .clamp(3, area.height.max(3))
                .min(area.height);
            let w = 76u16.min(area.width);
            let popup = Rect::new(
                area.x + area.width.saturating_sub(w) / 2,
                area.y + area.height.saturating_sub(h) / 2,
                w,
                h,
            );
            f.render_widget(Clear, popup);
            let rows = (h as usize).saturating_sub(2);
            let start = scroll_into_view(0, p.sel, rows, p.items.len());
            let mut ls: Vec<Line> = if p.loading {
                vec![Line::from(crate::t!("logs.loading_2"))]
            } else {
                p.items
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(rows)
                    .map(|(i, s)| {
                        let t = format!(
                            " {:<34} {:>9}  {}",
                            s.name,
                            fmt_size(s.size),
                            s.modified.map(fmt_time).unwrap_or_default()
                        );
                        let st = if i == p.sel {
                            Style::new().add_modifier(Modifier::REVERSED)
                        } else {
                            Style::new()
                        };
                        Line::from(Span::styled(t, st))
                    })
                    .collect()
            };
            if !p.loading && p.items.is_empty() {
                ls = vec![Line::from(crate::t!("logs.no_log_files_2"))];
            }
            f.render_widget(
                Paragraph::new(ls)
                    .block(Block::bordered().title(crate::t!("logs.pick_a_file_newest"))),
                popup,
            );
        }
    }
}

impl LogsTab {
    /// `z` プレフィックスの 2 文字目 (zh / zl)。
    pub fn z_key(&mut self, code: KeyCode, count: Option<usize>) {
        let n = 8 * count.unwrap_or(1).max(1);
        match code {
            KeyCode::Char('h') => self.xoff = self.xoff.saturating_sub(n),
            KeyCode::Char('l') => self.xoff += n,
            _ => {}
        }
    }
}

/// テスト用: ファイル一覧を同期で取得する。
pub fn sources_of(dir: &Path) -> Vec<LogSource> {
    list_sources(dir)
}
