//! 設定タブ (server.properties の編集)。

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Clear, Paragraph, Row, Table};

use super::{DrawCtx, Out, Pane, nav, scroll_into_view};
use crate::server::props::{KeyDef, Props, Ty, find_def, known_keys, ty_label, validate};

pub const E37: &str = "E37: 変更が保存されていません (:q! で破棄)";

#[derive(Debug, Clone)]
pub struct Editor {
    pub key: String,
    pub buf: Vec<char>,
    pub cur: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Picker {
    pub key: String,
    pub opts: Vec<String>,
    pub sel: usize,
}

#[derive(Debug, Clone)]
struct RowInfo {
    key: String,
    in_file: bool,
}

#[derive(Debug)]
pub struct SettingsTab {
    pub path: PathBuf,
    pub props: Props,
    /// ディスク上 (読み込み時 / 保存時) の内容。
    pub base_bytes: Vec<u8>,
    base_map: HashMap<String, String>,
    pub file_exists: bool,
    rows: Vec<RowInfo>,
    pub cursor: usize,
    top: usize,
    view_rows: usize,
    undo: Vec<Props>,
    redo: Vec<Props>,
    pub edit: Option<Editor>,
    pub picker: Option<Picker>,
    pub search: Option<String>,
    bak_done: bool,
    pub load_error: Option<String>,
}

impl SettingsTab {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("server.properties");
        let (bytes, exists, err) = match std::fs::read(&path) {
            Ok(b) => (b, true, None),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Vec::new(), false, None),
            Err(e) => (
                Vec::new(),
                false,
                Some(crate::i18n::tr_args(
                    "logs.cannot_read",
                    &[("e", (e).to_string())],
                )),
            ),
        };
        let props = if exists {
            Props::parse(&bytes)
        } else {
            Props::empty()
        };
        let mut t = Self {
            path,
            base_map: props.map(),
            props,
            base_bytes: bytes,
            file_exists: exists,
            rows: Vec::new(),
            cursor: 0,
            top: 0,
            view_rows: 10,
            undo: Vec::new(),
            redo: Vec::new(),
            edit: None,
            picker: None,
            search: None,
            bak_done: false,
            load_error: err,
        };
        t.rebuild_rows();
        t
    }

    /// ディスクから読み直す (未保存の編集は捨てる)。
    pub fn reload(&mut self) {
        let dir = self
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let bak = self.bak_done;
        *self = Self::load(&dir);
        self.bak_done = bak;
    }

    fn rebuild_rows(&mut self) {
        let mut rows: Vec<RowInfo> = self
            .props
            .keys()
            .into_iter()
            .map(|k| RowInfo {
                key: k,
                in_file: true,
            })
            .collect();
        for d in known_keys() {
            if !self.props.contains(d.key) {
                rows.push(RowInfo {
                    key: d.key.to_string(),
                    in_file: false,
                });
            }
        }
        self.rows = rows;
        if self.cursor >= self.rows.len() {
            self.cursor = self.rows.len().saturating_sub(1);
        }
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub fn keys(&self) -> Vec<String> {
        self.rows.iter().map(|r| r.key.clone()).collect()
    }

    pub fn current_key(&self) -> Option<&str> {
        self.rows.get(self.cursor).map(|r| r.key.as_str())
    }

    /// 表示上の値 (ファイルに無ければ既定値)。
    pub fn value_of(&self, key: &str) -> String {
        self.props
            .get(key)
            .or_else(|| find_def(key).map(|d| d.default.to_string()))
            .unwrap_or_default()
    }

    pub fn is_modified(&self, key: &str) -> bool {
        self.props.get(key) != self.base_map.get(key).cloned()
    }

    pub fn is_default(&self, key: &str) -> bool {
        find_def(key).is_some_and(|d| self.value_of(key) == d.default)
    }

    pub fn is_dirty(&self) -> bool {
        self.props.to_bytes() != self.base_bytes
    }

    /// 値の表示 (rcon.password は伏せ字)。
    pub fn display_value(&self, key: &str) -> String {
        let v = self.value_of(key);
        if key == "rcon.password" && !v.is_empty() {
            "****".into()
        } else {
            v
        }
    }

    fn move_to_key(&mut self, key: &str) {
        if let Some(i) = self.rows.iter().position(|r| r.key == key) {
            self.cursor = i;
        }
    }

    /// 値を設定する (undo 用の履歴つき)。
    pub fn set_value(&mut self, key: &str, value: &str) {
        if self.props.get(key).as_deref() == Some(value) {
            return;
        }
        self.undo.push(self.props.clone());
        self.redo.clear();
        self.props.set(key, value);
        self.rebuild_rows();
        self.move_to_key(key);
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo.pop() else {
            return false;
        };
        self.redo.push(std::mem::replace(&mut self.props, prev));
        self.rebuild_rows();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(std::mem::replace(&mut self.props, next));
        self.rebuild_rows();
        true
    }

    fn open_editor(&mut self) {
        let Some(key) = self.current_key().map(str::to_string) else {
            return;
        };
        let buf: Vec<char> = self.value_of(&key).chars().collect();
        let cur = buf.len();
        self.edit = Some(Editor {
            key,
            buf,
            cur,
            error: None,
        });
    }

    fn open_picker(&mut self, opts: &[&str]) {
        let Some(key) = self.current_key().map(str::to_string) else {
            return;
        };
        let cur = self.value_of(&key);
        let sel = opts.iter().position(|o| *o == cur).unwrap_or(0);
        self.picker = Some(Picker {
            key,
            opts: opts.iter().map(|s| s.to_string()).collect(),
            sel,
        });
    }

    fn edit_current(&mut self) {
        let Some(key) = self.current_key().map(str::to_string) else {
            return;
        };
        match find_def(&key).map(|d| d.ty) {
            Some(Ty::Enum(opts)) => self.open_picker(opts),
            _ => self.open_editor(),
        }
    }

    fn handle_editor_key(&mut self, key: KeyEvent, out: &mut Out) {
        let Some(ed) = self.edit.as_mut() else { return };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                self.edit = None;
                out.info(crate::t!("settings.edit_cancelled"));
            }
            KeyCode::Enter => {
                let text: String = ed.buf.iter().collect();
                let k = ed.key.clone();
                match validate(find_def(&k).as_ref(), &text) {
                    Ok(v) => {
                        self.edit = None;
                        self.set_value(&k, &v);
                    }
                    Err(e) => ed.error = Some(e),
                }
            }
            KeyCode::Backspace => {
                if ed.cur > 0 {
                    ed.cur -= 1;
                    ed.buf.remove(ed.cur);
                }
                ed.error = None;
            }
            KeyCode::Delete => {
                if ed.cur < ed.buf.len() {
                    ed.buf.remove(ed.cur);
                }
                ed.error = None;
            }
            KeyCode::Left => ed.cur = ed.cur.saturating_sub(1),
            KeyCode::Right => ed.cur = (ed.cur + 1).min(ed.buf.len()),
            KeyCode::Home => ed.cur = 0,
            KeyCode::End => ed.cur = ed.buf.len(),
            KeyCode::Char('u') if ctrl => {
                ed.buf.drain(..ed.cur);
                ed.cur = 0;
                ed.error = None;
            }
            KeyCode::Char('a') if ctrl => ed.cur = 0,
            KeyCode::Char('e') if ctrl => ed.cur = ed.buf.len(),
            KeyCode::Char(c) if !ctrl => {
                ed.buf.insert(ed.cur, c);
                ed.cur += 1;
                ed.error = None;
            }
            _ => {}
        }
    }

    fn handle_picker_key(&mut self, key: KeyEvent) {
        let Some(p) = self.picker.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.picker = None,
            KeyCode::Char('j') | KeyCode::Down => p.sel = (p.sel + 1).min(p.opts.len() - 1),
            KeyCode::Char('k') | KeyCode::Up => p.sel = p.sel.saturating_sub(1),
            KeyCode::Enter => {
                let (k, v) = (p.key.clone(), p.opts[p.sel].clone());
                self.picker = None;
                self.set_value(&k, &v);
            }
            _ => {}
        }
    }

    /// 保存する。初回は元のファイルを `.bak` に退避する。
    pub fn save(&mut self, out: &mut Out) -> bool {
        if self.file_exists && !self.is_dirty() {
            out.info(crate::t!("settings.no_changes"));
            return true;
        }
        let bytes = self.props.to_bytes();
        if self.file_exists && !self.bak_done {
            let bak = self.path.with_file_name("server.properties.bak");
            if let Err(e) = std::fs::copy(&self.path, &bak) {
                out.error(crate::i18n::tr_args(
                    "settings.cannot_create_the_backup",
                    &[("e", (e).to_string())],
                ));
                return false;
            }
            self.bak_done = true;
        }
        let tmp = self.path.with_file_name("server.properties.tmp");
        let res = (|| -> std::io::Result<()> {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
            std::fs::rename(&tmp, &self.path)
        })();
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp);
            out.error(crate::i18n::tr_args(
                "settings.save_failed",
                &[("e", (e).to_string())],
            ));
            return false;
        }
        let created = !self.file_exists;
        self.file_exists = true;
        self.base_bytes = bytes;
        self.base_map = self.props.map();
        let mut msg = if created {
            crate::t!("settings.created_server_properties").to_string()
        } else {
            crate::t!("settings.saved_server_properties_origin").to_string()
        };
        if out.running {
            msg.push_str(&crate::t!("settings.server_is_running_applies"));
        }
        out.info(msg);
        true
    }

    fn find_key(&self, pat: &str, from: usize, forward: bool) -> Option<usize> {
        let pat = pat.to_lowercase();
        let n = self.rows.len();
        if n == 0 {
            return None;
        }
        for step in 1..=n {
            let i = if forward {
                (from + step) % n
            } else {
                (from + n - (step % n)) % n
            };
            if self.rows[i].key.to_lowercase().contains(&pat) {
                return Some(i);
            }
        }
        None
    }

    fn describe(&self, key: &str) -> Vec<Line<'static>> {
        let dim = Style::new().fg(Color::DarkGray);
        let def: Option<KeyDef> = find_def(key);
        let mut v = vec![Line::from(vec![
            Span::styled(key.to_string(), Style::new().add_modifier(Modifier::BOLD)),
            Span::styled(
                if self.rows.get(self.cursor).is_some_and(|r| !r.in_file) {
                    crate::t!("settings.not_set_in_the")
                } else {
                    String::new()
                },
                dim,
            ),
        ])];
        match def {
            Some(d) => {
                let pid = format!("prop.{}", d.key);
                let text = crate::i18n::tr(&pid);
                v.push(Line::from(if text == pid {
                    d.desc.to_string()
                } else {
                    text
                }));
                v.push(Line::from(vec![
                    Span::styled(crate::t!("settings.type"), dim),
                    Span::raw(ty_label(d.ty)),
                    Span::styled(crate::t!("settings.default"), dim),
                    Span::raw(if d.default.is_empty() {
                        crate::t!("settings.empty").to_string()
                    } else {
                        d.default.to_string()
                    }),
                ]));
            }
            None => v.push(Line::from(Span::styled(
                crate::t!("settings.unknown_key_treated_as"),
                dim,
            ))),
        }
        v
    }
}

impl Pane for SettingsTab {
    fn captures_input(&self) -> bool {
        self.edit.is_some() || self.picker.is_some()
    }

    fn on_key(&mut self, key: KeyEvent, count: Option<usize>, out: &mut Out) {
        if self.edit.is_some() {
            self.handle_editor_key(key, out);
            return;
        }
        if self.picker.is_some() {
            self.handle_picker_key(key);
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if let Some(c) = nav(self.cursor, self.rows.len(), self.view_rows, &key, count) {
            self.cursor = c;
            return;
        }
        match key.code {
            KeyCode::Char(' ') => {
                let Some(k) = self.current_key().map(str::to_string) else {
                    return;
                };
                match find_def(&k).map(|d| d.ty) {
                    Some(Ty::Bool) => {
                        let nv = if self.value_of(&k) == "true" {
                            "false"
                        } else {
                            "true"
                        };
                        self.set_value(&k, nv);
                    }
                    Some(Ty::Enum(opts)) => {
                        let cur = self.value_of(&k);
                        let i = opts.iter().position(|o| *o == cur).map_or(0, |i| i + 1);
                        self.set_value(&k, opts[i % opts.len()]);
                    }
                    _ => out.info(crate::t!("settings.press_enter_or_c")),
                }
            }
            KeyCode::Enter | KeyCode::Char('c') if !ctrl => self.edit_current(),
            KeyCode::Char('u') if !ctrl => {
                if !self.undo() {
                    out.info(crate::t!("app.nothing_more_to_undo"));
                }
            }
            KeyCode::Char('r') if ctrl && !self.redo() => {
                out.info(crate::t!("app.nothing_more_to_redo"));
            }
            _ => {}
        }
    }

    fn goto_line(&mut self, n: usize) {
        if !self.rows.is_empty() {
            self.cursor = n.saturating_sub(1).min(self.rows.len() - 1);
        }
    }

    fn command(&mut self, cmd: &str, out: &mut Out) -> bool {
        match cmd {
            "w" | "write" => {
                self.save(out);
                true
            }
            "e!" => {
                self.reload();
                out.info(crate::t!("settings.reloaded_unsaved_edits_discard"));
                true
            }
            _ => false,
        }
    }

    fn search(&mut self, pat: &str, forward: bool, out: &mut Out) {
        self.search = Some(pat.to_string());
        match self.find_key(pat, self.cursor, forward) {
            Some(i) => self.cursor = i,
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
        for _ in 0..count.max(1) {
            if let Some(i) = self.find_key(&p, self.cursor, !reverse) {
                self.cursor = i;
            }
        }
    }

    fn searchable(&self) -> bool {
        true
    }

    fn dirty(&self) -> bool {
        self.is_dirty()
    }

    fn hint(&self) -> String {
        if let Some(e) = &self.edit {
            return e
                .error
                .clone()
                .map(|m| crate::i18n::tr_args("settings.input_error", &[("m", (m).to_string())]))
                .unwrap_or_else(|| crate::t!("settings.enter_confirm_esc_cancel"));
        }
        if self.picker.is_some() {
            return crate::t!("settings.j_k_select_enter");
        }
        crate::t!("settings.toggle_edit_undo_search")
    }

    fn ruler(&self) -> String {
        if self.rows.is_empty() {
            "0/0".into()
        } else {
            format!("{}/{}", self.cursor + 1, self.rows.len())
        }
    }

    fn help_lines(&self) -> Vec<String> {
        vec![
            crate::t!("settings.settings_tab_server_properties"),
            crate::t!("settings.w_save_the_first"),
            crate::t!("settings.wq_x_save_and"),
            crate::t!("settings.q_discard_unsaved_edits"),
            crate::t!("settings.e_reload_from_disk"),
            crate::t!("settings.marks_unsaved_changes_dim"),
        ]
    }

    fn draw(&mut self, f: &mut Frame, area: Rect, _ctx: &DrawCtx) {
        let [table_area, desc_area] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(5)]).areas(area);
        let dirty = self.is_dirty();
        let mut title = crate::i18n::tr_args(
            "settings.settings",
            &[("0", (self.path.display()).to_string())],
        );
        if dirty {
            title.push_str("[+] ");
        }
        let room = usize::from(area.width.saturating_sub(2));
        if crate::wrap::width(&title) > room {
            let path = self.path.display().to_string();
            let rest = room.saturating_sub(crate::wrap::width(&title) - crate::wrap::width(&path));
            let short = title.replacen(&path, &crate::wrap::short_path(&path, rest.max(12)), 1);
            title = crate::wrap::truncate(&short, room);
        }
        let mut block = Block::bordered().title(title);
        if !self.file_exists {
            block = block.title_bottom(crate::t!("settings.no_file_w_to"));
        }
        if let Some(e) = &self.load_error {
            block = block.title_bottom(format!(" {e} "));
        }
        let inner_rows = (table_area.height as usize).saturating_sub(3).max(1);
        self.view_rows = inner_rows;
        self.top = scroll_into_view(self.top, self.cursor, inner_rows, self.rows.len());
        let pat = self.search.clone().map(|p| p.to_lowercase());
        let rows: Vec<Row> = self
            .rows
            .iter()
            .enumerate()
            .skip(self.top)
            .take(inner_rows)
            .map(|(i, r)| {
                let modified = self.is_modified(&r.key);
                let is_def = self.is_default(&r.key);
                let mut key_style = Style::new();
                let mut val_style = Style::new();
                if is_def || !r.in_file {
                    val_style = val_style.fg(Color::DarkGray);
                }
                if modified {
                    key_style = key_style.fg(Color::Yellow);
                    val_style = val_style.fg(Color::Yellow);
                }
                if let Some(p) = &pat
                    && r.key.to_lowercase().contains(p)
                {
                    key_style = key_style.add_modifier(Modifier::UNDERLINED);
                }
                let editing_this = self.edit.as_ref().is_some_and(|e| e.key == r.key);
                let value = if editing_this {
                    crate::t!("settings.editing").to_string()
                } else {
                    self.display_value(&r.key)
                };
                let row = Row::new(vec![
                    Cell::from(if modified { "*" } else { " " }),
                    Cell::from(Span::styled(r.key.clone(), key_style)),
                    Cell::from(Span::styled(value, val_style)),
                ]);
                if i == self.cursor {
                    row.style(Style::new().add_modifier(Modifier::REVERSED))
                } else {
                    row
                }
            })
            .collect();
        let header = Row::new(vec![
            String::new(),
            crate::t!("settings.key"),
            crate::t!("settings.value"),
        ])
        .style(Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED));
        let table = Table::new(
            rows,
            [
                Constraint::Length(1),
                Constraint::Length(if area.width >= 70 {
                    34
                } else {
                    area.width * 9 / 20
                }),
                Constraint::Fill(1),
            ],
        )
        .header(header)
        .block(block)
        .column_spacing(1);
        f.render_widget(table, table_area);

        // 説明 / 編集欄
        let desc_block = Block::bordered().title(crate::t!("settings.description"));
        let desc_inner = desc_block.inner(desc_area);
        f.render_widget(desc_block, desc_area);
        if let Some(ed) = &self.edit {
            let text: String = ed.buf.iter().collect();
            let mut lines = vec![Line::from(vec![
                Span::styled(
                    format!("{} = ", ed.key),
                    Style::new().add_modifier(Modifier::BOLD),
                ),
                Span::raw(text.clone()),
            ])];
            if let Some(e) = &ed.error {
                lines.push(Line::from(Span::styled(
                    e.clone(),
                    Style::new().fg(Color::Red),
                )));
            } else if let Some(d) = find_def(&ed.key) {
                lines.push(Line::from(Span::styled(
                    ty_label(d.ty),
                    Style::new().fg(Color::DarkGray),
                )));
            }
            let prefix_w = Line::from(format!("{} = ", ed.key)).width();
            let before: String = ed.buf[..ed.cur].iter().collect();
            // 長い値はカーソルが見える位置まで横にずらす
            let shift = (prefix_w + Line::from(before).width())
                .saturating_sub(desc_inner.width.saturating_sub(1).into());
            if let Some(first) = lines.first_mut() {
                let whole: String = first.spans.iter().map(|s| s.content.as_ref()).collect();
                let mut skipped = 0;
                let rest: String = whole
                    .chars()
                    .skip_while(|c| {
                        let skip = skipped < shift;
                        skipped += crate::wrap::width(&c.to_string());
                        skip
                    })
                    .collect();
                if shift > 0 {
                    *first = Line::from(rest);
                }
            }
            f.render_widget(Paragraph::new(lines), desc_inner);
            let prefix_w = Line::from(format!("{} = ", ed.key)).width();
            let before: String = ed.buf[..ed.cur].iter().collect();
            let x = desc_inner.x + (prefix_w + Line::from(before).width() - shift) as u16;
            if desc_inner.width > 0 && desc_inner.height > 0 {
                f.set_cursor_position((x.min(desc_inner.right().saturating_sub(1)), desc_inner.y));
            }
        } else if let Some(k) = self.current_key().map(str::to_string) {
            let mut lines = self.describe(&k);
            // 狭くて表の値が切れるときは、説明の先頭に全体を出す
            if area.width < 70 {
                lines.insert(0, Line::from(self.display_value(&k)));
            }
            let lines = crate::wrap::wrap_lines(&lines, desc_inner.width.into(), true);
            f.render_widget(Paragraph::new(lines), desc_inner);
        }

        // 選択式のピッカー
        if let Some(p) = &self.picker {
            let h = (p.opts.len() as u16 + 2).min(area.height);
            let w = 44u16.min(area.width);
            let popup = Rect::new(
                area.x + area.width.saturating_sub(w) / 2,
                area.y + area.height.saturating_sub(h) / 2,
                w,
                h,
            );
            f.render_widget(Clear, popup);
            let lines: Vec<Line> = p
                .opts
                .iter()
                .enumerate()
                .map(|(i, o)| {
                    let st = if i == p.sel {
                        Style::new().add_modifier(Modifier::REVERSED)
                    } else {
                        Style::new()
                    };
                    Line::from(Span::styled(format!(" {o}"), st))
                })
                .collect();
            f.render_widget(
                Paragraph::new(lines).block(Block::bordered().title(format!(" {} ", p.key))),
                popup,
            );
        }
    }
}
