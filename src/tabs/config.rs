//! コンフィグタブ (config/ ・ <world>/serverconfig/ ・ defaultconfigs/ の閲覧)。
//!
//! 基本は読み取り専用。`e` で外部エディタを開く (端末の退避・復帰は main が行う)。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};

use super::{DrawCtx, Out, Pane, ShellEffect, nav, scroll_into_view};
use crate::server::config::{
    Content, FileView, Kind, Root, Row, build_rows, find_name, highlight, load_file, roots,
    walk_all,
};
use crate::server::{fmt_size, fmt_time};

pub const NO_FOLDERS: &str = "コンフィグフォルダが見つかりません";
pub const RUNNING_NOTE: &str = "サーバー起動中: 再起動するまで反映されないことがあります";

/// バックグラウンドからの結果。
#[derive(Debug)]
pub enum ConfigMsg {
    /// エディタが終了した (失敗なら理由)。
    EditorDone(Result<(), String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Tree,
    Viewer,
}

#[derive(Debug)]
struct Open {
    path: PathBuf,
    rel: String,
    ext: String,
    view: Result<FileView, String>,
}

impl Open {
    fn lines(&self) -> &[String] {
        match &self.view {
            Ok(FileView {
                content: Content::Text(l),
                ..
            }) => l,
            _ => &[],
        }
    }
}

#[derive(Debug)]
pub struct ConfigTab {
    dir: PathBuf,
    roots: Vec<Root>,
    expanded: HashSet<PathBuf>,
    rows: Vec<Row>,
    cursor: usize,
    top: usize,
    tree_rows: usize,
    pub focus: Focus,
    open: Option<Open>,
    vcursor: usize,
    vtop: usize,
    view_rows: usize,
    xoff: usize,
    /// 狭いのでツリーかビューアの片方だけを出している。
    narrow: bool,
    tree_search: Option<String>,
    view_search: Option<String>,
    /// 名前検索用の全エントリ (再スキャンで捨てる)。
    all: Option<Vec<(PathBuf, String)>>,
    ctrl_w: bool,
    /// エディタ実行中: 開始時にサーバーが起動中だったか。
    editing: Option<bool>,
    scanned: bool,
}

impl Default for ConfigTab {
    fn default() -> Self {
        Self::new()
    }
}

impl ConfigTab {
    pub fn new() -> Self {
        Self {
            dir: PathBuf::new(),
            roots: Vec::new(),
            expanded: HashSet::new(),
            rows: Vec::new(),
            cursor: 0,
            top: 0,
            tree_rows: 10,
            focus: Focus::Tree,
            open: None,
            vcursor: 0,
            vtop: 0,
            view_rows: 10,
            xoff: 0,
            narrow: false,
            tree_search: None,
            view_search: None,
            all: None,
            ctrl_w: false,
            editing: None,
            scanned: false,
        }
    }

    // ---------- ツリー ----------

    /// ルートを探し直し、ツリーと開いているファイルを読み直す。
    pub fn rescan(&mut self, dir: &Path) {
        self.dir = dir.to_path_buf();
        let (level, _) = crate::server::overview::read_props_basics(dir);
        let first = !self.scanned;
        self.scanned = true;
        self.roots = roots(dir, &level);
        if first {
            self.expanded = self.roots.iter().map(|r| r.path.clone()).collect();
        }
        self.expanded.retain(|p| p.is_dir());
        // ルートは新しく現れたら展開しておく
        for r in &self.roots {
            if first {
                self.expanded.insert(r.path.clone());
            }
        }
        let keep = self.rows.get(self.cursor).map(|r| r.path.clone());
        self.all = None;
        self.rebuild(keep.as_deref());
        self.reload_open();
    }

    fn rebuild(&mut self, select: Option<&Path>) {
        self.rows = build_rows(&self.roots, &self.expanded);
        if let Some(p) = select
            && let Some(i) = self.rows.iter().position(|r| r.path == p)
        {
            self.cursor = i;
        }
        self.cursor = self.cursor.min(self.rows.len().saturating_sub(1));
    }

    pub fn row_names(&self) -> Vec<String> {
        self.rows
            .iter()
            .map(|r| format!("{}{}", "  ".repeat(r.depth), r.name))
            .collect()
    }

    pub fn selected_path(&self) -> Option<&Path> {
        self.rows.get(self.cursor).map(|r| r.path.as_path())
    }

    pub fn open_path(&self) -> Option<&Path> {
        self.open.as_ref().map(|o| o.path.as_path())
    }

    pub fn viewer_lines(&self) -> &[String] {
        self.open.as_ref().map(|o| o.lines()).unwrap_or(&[])
    }

    pub fn viewer_info(&self) -> Option<String> {
        match &self.open.as_ref()?.view {
            Ok(FileView {
                content: Content::Skipped(why),
                ..
            }) => Some(why.clone()),
            Err(e) => Some(e.clone()),
            _ => None,
        }
    }

    fn expand(&mut self, path: &Path) {
        self.expanded.insert(path.to_path_buf());
        self.rebuild(Some(path));
    }

    fn collapse(&mut self, path: &Path) {
        self.expanded.remove(path);
        self.rebuild(Some(path));
    }

    /// 検索で見つけたエントリの親をすべて開いて選択する。
    fn reveal(&mut self, target: &Path) {
        let mut cur = target.parent();
        while let Some(p) = cur {
            if self.roots.iter().any(|r| r.path == p) {
                self.expanded.insert(p.to_path_buf());
                break;
            }
            if self.roots.iter().any(|r| target.starts_with(&r.path)) {
                self.expanded.insert(p.to_path_buf());
            }
            cur = p.parent();
        }
        self.rebuild(Some(target));
    }

    fn parent_row(&self) -> Option<usize> {
        let row = self.rows.get(self.cursor)?;
        if row.depth == 0 {
            return None;
        }
        (0..self.cursor)
            .rev()
            .find(|&i| self.rows[i].depth < row.depth)
    }

    // ---------- ビューア ----------

    fn open_file(&mut self, path: &Path) {
        let rel = path
            .strip_prefix(&self.dir)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        self.open = Some(Open {
            path: path.to_path_buf(),
            rel,
            ext: path
                .extension()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_default(),
            view: load_file(path),
        });
        self.vcursor = 0;
        self.vtop = 0;
        self.xoff = 0;
    }

    fn reload_open(&mut self) {
        if let Some(o) = self.open.as_mut() {
            o.view = load_file(&o.path);
            let n = o.lines().len();
            self.vcursor = self.vcursor.min(n.saturating_sub(1));
        }
    }

    fn set_focus(&mut self, f: Focus) {
        if f == Focus::Viewer && self.open.is_none() {
            return;
        }
        self.focus = f;
    }

    fn find_line(&self, from: usize, forward: bool, pat: &str) -> Option<usize> {
        let lines = self.viewer_lines();
        let n = lines.len();
        if n == 0 {
            return None;
        }
        let pat = pat.to_ascii_lowercase();
        (1..=n)
            .map(|s| {
                if forward {
                    (from + s) % n
                } else {
                    (from + n - (s % n)) % n
                }
            })
            .find(|&i| lines[i].to_ascii_lowercase().contains(&pat))
    }

    fn walk(&mut self) -> &[(PathBuf, String)] {
        if self.all.is_none() {
            self.all = Some(walk_all(&self.roots));
        }
        self.all.as_deref().unwrap_or(&[])
    }

    fn tree_find(&mut self, pat: &str, forward: bool, out: &mut Out) {
        let from = self.selected_path().map(Path::to_path_buf);
        let all = self.walk().to_vec();
        match find_name(&all, from.as_deref(), forward, pat) {
            Some(p) => self.reveal(&p),
            None => out.error(crate::i18n::tr_args(
                "app.e486_pattern_not_found",
                &[("pat", (pat).to_string())],
            )),
        }
    }

    fn start_edit(&mut self, out: &mut Out) {
        let path = match self.focus {
            Focus::Tree => self
                .rows
                .get(self.cursor)
                .filter(|r| !r.is_dir)
                .map(|r| r.path.clone()),
            Focus::Viewer => self.open.as_ref().map(|o| o.path.clone()),
        };
        match path {
            Some(path) if path.is_file() => {
                self.editing = Some(out.running);
                out.effects.push(ShellEffect::RunEditor { path });
            }
            Some(_) => out.error(crate::t!("config.file_not_found_r")),
            None => out.error(crate::t!("config.select_a_file")),
        }
    }

    pub fn apply(&mut self, msg: ConfigMsg, out: &mut Out) {
        match msg {
            ConfigMsg::EditorDone(res) => {
                let running = self.editing.take().unwrap_or(false);
                let dir = self.dir.clone();
                self.rescan(&dir);
                match res {
                    Err(e) => out.error(e),
                    Ok(()) if running => out.info(crate::t!("config.server_is_running_changes")),
                    Ok(()) => out.info(crate::t!("config.editor_exited_contents_reloade")),
                }
            }
        }
    }

    fn tree_key(&mut self, key: KeyEvent, count: Option<usize>, out: &mut Out) {
        if let Some(c) = nav(self.cursor, self.rows.len(), self.tree_rows, &key, count) {
            self.cursor = c;
            return;
        }
        let Some(row) = self.rows.get(self.cursor).cloned() else {
            return;
        };
        match key.code {
            KeyCode::Char('l') | KeyCode::Right => {
                if row.is_dir {
                    if row.expanded {
                        if self
                            .rows
                            .get(self.cursor + 1)
                            .is_some_and(|r| r.depth > row.depth)
                        {
                            self.cursor += 1;
                        }
                    } else {
                        self.expand(&row.path);
                    }
                } else {
                    self.open_file(&row.path);
                    if self.narrow {
                        self.set_focus(Focus::Viewer);
                    }
                }
            }
            KeyCode::Enter => {
                if row.is_dir {
                    if row.expanded {
                        self.collapse(&row.path);
                    } else {
                        self.expand(&row.path);
                    }
                } else {
                    self.open_file(&row.path);
                    self.set_focus(Focus::Viewer);
                }
            }
            KeyCode::Char('h') | KeyCode::Left => {
                if row.is_dir && row.expanded && !row.path.as_os_str().is_empty() {
                    self.collapse(&row.path);
                } else if let Some(i) = self.parent_row() {
                    self.cursor = i;
                }
            }
            _ => {
                let _ = out;
            }
        }
    }

    fn viewer_key(&mut self, key: KeyEvent, count: Option<usize>) {
        let n = self.viewer_lines().len();
        if let Some(c) = nav(self.vcursor, n, self.view_rows, &key, count) {
            self.vcursor = c;
            return;
        }
        match key.code {
            KeyCode::Char('h') if self.narrow => self.set_focus(Focus::Tree),
            KeyCode::Left if self.narrow && self.xoff == 0 => self.set_focus(Focus::Tree),
            KeyCode::Char('0') => self.xoff = 0,
            KeyCode::Right => self.xoff += 8 * count.unwrap_or(1),
            KeyCode::Left => self.xoff = self.xoff.saturating_sub(8 * count.unwrap_or(1)),
            _ => {}
        }
    }
}

fn kind_style(k: Kind) -> Style {
    match k {
        Kind::Comment => Style::new().fg(Color::DarkGray),
        Kind::Key => Style::new().fg(Color::Cyan),
        Kind::Section => Style::new().fg(Color::Magenta).add_modifier(Modifier::BOLD),
        Kind::Str => Style::new().fg(Color::Green),
        Kind::Num => Style::new().fg(Color::LightBlue),
        Kind::Bool => Style::new().fg(Color::LightRed),
    }
}

/// 1 行を色つきの Span にする (横スクロール・検索ハイライト込み)。
pub fn render_code_line(
    line: &str,
    ext: &str,
    xoff: usize,
    search: Option<&str>,
) -> Vec<Span<'static>> {
    let toks = highlight(ext, line);
    let mut marks: Vec<(usize, usize)> = Vec::new();
    if let Some(p) = search.filter(|p| !p.is_empty()) {
        let lower = line.to_ascii_lowercase();
        let pl = p.to_ascii_lowercase();
        let mut pos = 0;
        while let Some(off) = lower[pos..].find(&pl) {
            marks.push((pos + off, pos + off + pl.len()));
            pos += off + pl.len();
        }
    }
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut cur = String::new();
    let mut cur_style = Style::new();
    for (bi, ch) in line.char_indices().skip(xoff).take(4000) {
        let mut st = toks
            .iter()
            .find(|t| t.0 <= bi && bi < t.1)
            .map_or(Style::new(), |t| kind_style(t.2));
        if marks.iter().any(|m| m.0 <= bi && bi < m.1) {
            st = st.add_modifier(Modifier::REVERSED).fg(Color::Yellow);
        }
        if st != cur_style && !cur.is_empty() {
            spans.push(Span::styled(std::mem::take(&mut cur), cur_style));
        }
        cur_style = st;
        cur.push(ch);
    }
    if !cur.is_empty() {
        spans.push(Span::styled(cur, cur_style));
    }
    spans
}

impl Pane for ConfigTab {
    fn on_key(&mut self, key: KeyEvent, count: Option<usize>, out: &mut Out) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if std::mem::take(&mut self.ctrl_w) {
            match key.code {
                KeyCode::Char('h') => self.set_focus(Focus::Tree),
                KeyCode::Char('l') => self.set_focus(Focus::Viewer),
                KeyCode::Char('w') => {
                    let to = if self.focus == Focus::Tree {
                        Focus::Viewer
                    } else {
                        Focus::Tree
                    };
                    self.set_focus(to);
                }
                _ => {}
            }
            return;
        }
        if ctrl && key.code == KeyCode::Char('w') {
            self.ctrl_w = true;
            return;
        }
        match key.code {
            KeyCode::Esc => {
                self.focus = Focus::Tree;
                return;
            }
            KeyCode::Char('e') if !ctrl => {
                self.start_edit(out);
                return;
            }
            KeyCode::Char('r') if !ctrl => {
                let dir = self.dir.clone();
                self.rescan(&dir);
                out.info(crate::t!("config.reloaded"));
                return;
            }
            _ => {}
        }
        match self.focus {
            Focus::Tree => self.tree_key(key, count, out),
            Focus::Viewer => self.viewer_key(key, count),
        }
    }

    fn goto_line(&mut self, n: usize) {
        match self.focus {
            Focus::Tree => {
                self.cursor = n.saturating_sub(1).min(self.rows.len().saturating_sub(1));
            }
            Focus::Viewer => {
                let len = self.viewer_lines().len();
                self.vcursor = n.saturating_sub(1).min(len.saturating_sub(1));
            }
        }
    }

    fn searchable(&self) -> bool {
        true
    }

    fn search(&mut self, pat: &str, forward: bool, out: &mut Out) {
        match self.focus {
            Focus::Tree => {
                self.tree_search = Some(pat.to_string());
                self.tree_find(pat, forward, out);
            }
            Focus::Viewer => {
                self.view_search = Some(pat.to_string());
                match self.find_line(self.vcursor, forward, pat) {
                    Some(i) => self.vcursor = i,
                    None => out.error(crate::i18n::tr_args(
                        "app.e486_pattern_not_found",
                        &[("pat", (pat).to_string())],
                    )),
                }
            }
        }
    }

    fn search_next(&mut self, reverse: bool, count: usize, out: &mut Out) {
        let pat = match self.focus {
            Focus::Tree => self.tree_search.clone(),
            Focus::Viewer => self.view_search.clone(),
        };
        let Some(pat) = pat else {
            out.error(crate::t!("config.e35_no_previous_search"));
            return;
        };
        for _ in 0..count.max(1) {
            match self.focus {
                Focus::Tree => self.tree_find(&pat, !reverse, out),
                Focus::Viewer => {
                    if let Some(i) = self.find_line(self.vcursor, !reverse, &pat) {
                        self.vcursor = i;
                    } else {
                        out.error(crate::i18n::tr_args(
                            "app.e486_pattern_not_found",
                            &[("pat", (pat).to_string())],
                        ));
                        return;
                    }
                }
            }
        }
    }

    fn on_prefixed(&mut self, prefix: char, key: KeyEvent, count: Option<usize>) {
        if prefix != 'z' {
            return;
        }
        let n = 8 * count.unwrap_or(1).max(1);
        match key.code {
            KeyCode::Char('h') => self.xoff = self.xoff.saturating_sub(n),
            KeyCode::Char('l') => self.xoff += n,
            _ => {}
        }
    }

    fn on_activate(&mut self, out: &mut Out) {
        let dir = out.dir.clone();
        self.rescan(&dir);
    }

    fn hint(&self) -> String {
        match self.focus {
            Focus::Tree => crate::t!("config.move_open_back_editor"),
            Focus::Viewer => crate::t!("config.move_search_scroll_editor"),
        }
    }

    fn ruler(&self) -> String {
        match self.focus {
            Focus::Tree if self.rows.is_empty() => "0/0".into(),
            Focus::Tree => format!("{}/{}", self.cursor + 1, self.rows.len()),
            Focus::Viewer => {
                let n = self.viewer_lines().len();
                format!("{}/{}", (self.vcursor + 1).min(n), n)
            }
        }
    }

    fn help_lines(&self) -> Vec<String> {
        vec![
            crate::t!("config.config_tab_config_world"),
            crate::t!("config.there_are_two_panes"),
            crate::t!("config.e_opens_visual_editor"),
            crate::t!("config.files_over_2_mb"),
            crate::t!("config.note_this_tab_never"),
        ]
    }

    fn draw(&mut self, f: &mut Frame, area: Rect, _ctx: &DrawCtx) {
        if self.roots.is_empty() {
            f.render_widget(
                Paragraph::new(vec![
                    Line::from(""),
                    Line::from(format!(
                        "  {}",
                        crate::t!("config.config_folders_not_found")
                    )),
                    Line::from(crate::t!("config.config_world_serverconfig_defa")),
                    Line::from(crate::t!("ui.create_the_folder_then")),
                ])
                .block(Block::bordered().title(crate::t!("config.config"))),
                area,
            );
            return;
        }
        self.narrow = area.width < 70;
        if self.narrow {
            match self.focus {
                Focus::Tree => self.draw_tree(f, area),
                Focus::Viewer => self.draw_viewer(f, area),
            }
            return;
        }
        let tree_w = (area.width / 3).clamp(10, 40).min(area.width);
        let [left, right] =
            Layout::horizontal([Constraint::Length(tree_w), Constraint::Min(0)]).areas(area);
        self.draw_tree(f, left);
        self.draw_viewer(f, right);
    }
}

fn border(focused: bool) -> Style {
    if focused {
        Style::new().fg(Color::Cyan)
    } else {
        Style::new().fg(Color::DarkGray)
    }
}

impl ConfigTab {
    fn draw_tree(&mut self, f: &mut Frame, area: Rect) {
        let focused = self.focus == Focus::Tree;
        let block = Block::bordered()
            .title(crate::t!("config.config"))
            .border_style(border(focused));
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.tree_rows = (inner.height as usize).max(1);
        self.cursor = self.cursor.min(self.rows.len().saturating_sub(1));
        self.top = scroll_into_view(self.top, self.cursor, self.tree_rows, self.rows.len());
        let pat = self.tree_search.as_deref().map(str::to_lowercase);
        let lines: Vec<Line> = self
            .rows
            .iter()
            .enumerate()
            .skip(self.top)
            .take(self.tree_rows)
            .map(|(i, r)| {
                let mark = if r.is_dir {
                    if r.expanded { "v " } else { "> " }
                } else {
                    "  "
                };
                let suffix = if r.is_dir && !r.is_root { "/" } else { "" };
                let text = format!("{}{mark}{}{suffix}", "  ".repeat(r.depth), r.name);
                let mut st = if r.is_dir {
                    Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD)
                } else {
                    Style::new()
                };
                if let Some(p) = &pat
                    && !r.is_root
                    && r.name.to_lowercase().contains(p.as_str())
                {
                    st = st.fg(Color::Yellow);
                }
                if i == self.cursor {
                    st = if focused {
                        st.add_modifier(Modifier::REVERSED)
                    } else {
                        st.add_modifier(Modifier::UNDERLINED)
                    };
                }
                Line::from(Span::styled(text, st))
            })
            .collect();
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn draw_viewer(&mut self, f: &mut Frame, area: Rect) {
        let focused = self.focus == Focus::Viewer;
        let title = match &self.open {
            None => crate::t!("config.no_file_selected").to_string(),
            Some(o) => match &o.view {
                Ok(v) => format!(
                    " {} | {}{} ",
                    o.rel,
                    fmt_size(v.size),
                    v.modified
                        .map(|t| format!(" | {}", fmt_time(t)))
                        .unwrap_or_default()
                ),
                Err(_) => format!(" {} ", o.rel),
            },
        };
        let room = usize::from(area.width.saturating_sub(2));
        let title = match &self.open {
            // パスは末尾を残して縮める
            Some(o) if crate::wrap::width(&title) > room => {
                let rest =
                    room.saturating_sub(crate::wrap::width(&title) - crate::wrap::width(&o.rel));
                let short =
                    title.replacen(&o.rel, &crate::wrap::short_path(&o.rel, rest.max(12)), 1);
                crate::wrap::truncate(&short, room)
            }
            _ => title,
        };
        let block = Block::bordered().title(title).border_style(border(focused));
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.view_rows = (inner.height as usize).max(1);
        let Some(o) = &self.open else {
            f.render_widget(
                Paragraph::new(vec![
                    Line::from(""),
                    Line::from(crate::t!("config.select_a_file_in")),
                ])
                .style(Style::new().fg(Color::DarkGray)),
                inner,
            );
            return;
        };
        match &o.view {
            Err(e) => {
                f.render_widget(
                    Paragraph::new(vec![
                        Line::from(""),
                        Line::from(Span::styled(
                            crate::i18n::tr_args("config.cannot_read", &[("e", (e).to_string())]),
                            Style::new().fg(Color::Red),
                        )),
                    ]),
                    inner,
                );
            }
            Ok(FileView {
                content: Content::Skipped(why),
                size,
                modified,
            }) => {
                f.render_widget(
                    Paragraph::new(vec![
                        Line::from(""),
                        Line::from(format!(" {why}")),
                        Line::from(crate::i18n::tr_args(
                            "config.size",
                            &[("0", (fmt_size(*size)).to_string())],
                        )),
                        Line::from(crate::i18n::tr_args(
                            "config.modified",
                            &[(
                                "0",
                                (modified
                                    .map(fmt_time)
                                    .unwrap_or_else(|| crate::t!("overview.unknown")))
                                .to_string(),
                            )],
                        )),
                    ]),
                    inner,
                );
            }
            Ok(FileView {
                content: Content::Text(lines),
                ..
            }) => {
                let n = lines.len();
                self.vcursor = self.vcursor.min(n.saturating_sub(1));
                self.vtop = scroll_into_view(self.vtop, self.vcursor, self.view_rows, n);
                let w = n.max(1).to_string().len();
                let search = self.view_search.as_deref();
                let rows: Vec<Line> = lines
                    .iter()
                    .enumerate()
                    .skip(self.vtop)
                    .take(self.view_rows)
                    .map(|(i, l)| {
                        let g = if i == self.vcursor {
                            Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD)
                        } else {
                            Style::new().fg(Color::DarkGray)
                        };
                        let mut spans = vec![Span::styled(format!("{:>w$} ", i + 1), g)];
                        spans.extend(render_code_line(l, &o.ext, self.xoff, search));
                        Line::from(spans)
                    })
                    .collect();
                if rows.is_empty() {
                    f.render_widget(
                        Paragraph::new(crate::t!("config.empty_file"))
                            .style(Style::new().fg(Color::DarkGray)),
                        inner,
                    );
                } else {
                    f.render_widget(Paragraph::new(rows), inner);
                }
            }
        }
    }
}
