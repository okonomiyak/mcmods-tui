//! ワールドタブ (ワールド一覧・バックアップ・復元・データパック)。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};

use super::{DrawCtx, Out, Pane, ShellEffect, nav, scroll_into_view};
use crate::server::worlds::{
    BackupFile, Datapack, OpError, Progress, RestoreReport, WorldInfo, delete_backup,
    toggle_datapack,
};
use crate::server::{fmt_size, fmt_utc};

/// バックグラウンドからの結果。
#[derive(Debug)]
pub enum WorldsMsg {
    /// 一覧 (世代 = 再読込の番号)。
    Quick {
        level: String,
        worlds: Vec<WorldInfo>,
        backups: Vec<BackupFile>,
        packs: Vec<Datapack>,
    },
    /// フォルダごとのサイズ (世代 = 再読込の番号)。
    Sizes(Vec<(String, u64)>),
    /// 以下は操作番号 (`op`) で照合する。
    BackupProgress(Progress),
    BackupDone(Result<PathBuf, OpError>),
    RestoreProgress(Progress),
    RestoreDone(Result<RestoreReport, OpError>),
}

impl WorldsMsg {
    pub fn is_op(&self) -> bool {
        !matches!(self, WorldsMsg::Quick { .. } | WorldsMsg::Sizes(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Worlds,
    Backups,
    Datapacks,
}

#[derive(Debug, Clone)]
pub enum Action {
    Backup,
    DeleteBackup(PathBuf),
    Restore { backup: PathBuf, stamp: String },
}

#[derive(Debug, Clone)]
pub struct Confirm {
    pub prompt: String,
    pub action: Action,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusyKind {
    Backup,
    Restore,
}

#[derive(Debug)]
pub struct Busy {
    pub kind: BusyKind,
    pub progress: Progress,
    pub cancel: Arc<AtomicBool>,
}

#[derive(Debug)]
pub struct WorldsTab {
    /// 再読込の世代。
    pub generation: u64,
    /// バックアップ・復元の操作番号。
    pub op: u64,
    pub loaded: bool,
    pub level: String,
    pub worlds: Vec<WorldInfo>,
    pub backups: Vec<BackupFile>,
    pub packs: Vec<Datapack>,
    pub sizes: Option<HashMap<String, u64>>,
    pub section: Section,
    pub cursors: [usize; 3],
    tops: [usize; 3],
    pub confirm: Option<Confirm>,
    pending_d: bool,
    pub busy: Option<Busy>,
    /// 起動中のバックアップ: save-off / save-all flush を送り、保存の完了を待っている。
    waiting: Option<std::time::Instant>,
    /// `save-off` を送って `save-on` をまだ送っていない。
    saves_paused: bool,
    /// 保存の完了を待つ上限。
    pub save_wait_cap: std::time::Duration,
    rows: usize,
}

impl Default for WorldsTab {
    fn default() -> Self {
        Self::new()
    }
}

fn now_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    crate::update::utc_stamp(secs)
}

impl WorldsTab {
    pub fn new() -> Self {
        Self {
            generation: 1,
            op: 0,
            loaded: false,
            level: "world".into(),
            worlds: Vec::new(),
            backups: Vec::new(),
            packs: Vec::new(),
            sizes: None,
            section: Section::Worlds,
            cursors: [0; 3],
            tops: [0; 3],
            confirm: None,
            pending_d: false,
            busy: None,
            waiting: None,
            saves_paused: false,
            save_wait_cap: std::time::Duration::from_secs(15),
            rows: 10,
        }
    }

    fn idx(s: Section) -> usize {
        match s {
            Section::Worlds => 0,
            Section::Backups => 1,
            Section::Datapacks => 2,
        }
    }

    fn len_of(&self, s: Section) -> usize {
        match s {
            Section::Worlds => self.worlds.len(),
            Section::Backups => self.backups.len(),
            Section::Datapacks => self.packs.len(),
        }
    }

    fn cursor(&self) -> usize {
        self.cursors[Self::idx(self.section)]
    }

    fn clamp(&mut self) {
        for s in [Section::Worlds, Section::Backups, Section::Datapacks] {
            let n = self.len_of(s);
            let c = &mut self.cursors[Self::idx(s)];
            if *c >= n {
                *c = n.saturating_sub(1);
            }
        }
    }

    pub fn refresh(&mut self, out: &mut Out) {
        self.generation += 1;
        self.sizes = None;
        self.loaded = true;
        out.effects.push(ShellEffect::LoadWorlds {
            generation: self.generation,
            dir: out.dir.clone(),
        });
    }

    /// 終了時に実行中のバックアップなどを中止させる。
    pub fn cancel_running(&self) {
        if let Some(b) = &self.busy {
            b.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn apply(&mut self, generation: u64, msg: WorldsMsg, out: &mut Out) {
        if msg.is_op() {
            if generation != self.op {
                return;
            }
        } else if generation != self.generation {
            return;
        }
        match msg {
            WorldsMsg::Quick {
                level,
                worlds,
                backups,
                packs,
            } => {
                self.level = level;
                self.worlds = worlds;
                self.backups = backups;
                self.packs = packs;
                self.clamp();
            }
            WorldsMsg::Sizes(v) => self.sizes = Some(v.into_iter().collect()),
            WorldsMsg::BackupProgress(p) | WorldsMsg::RestoreProgress(p) => {
                if let Some(b) = &mut self.busy {
                    b.progress = p;
                }
            }
            WorldsMsg::BackupDone(r) => {
                self.busy = None;
                self.resume_saves(out);
                match r {
                    Ok(p) => {
                        let n = p
                            .file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        out.info(crate::i18n::tr_args(
                            "worlds.backup_created_backups",
                            &[("n", (n).to_string())],
                        ));
                        self.section = Section::Backups;
                        self.cursors[1] = 0;
                    }
                    Err(OpError::Cancelled) => {
                        out.info(crate::t!("worlds.backup_cancelled_the_partial"))
                    }
                    Err(e) => out.error(crate::i18n::tr_args(
                        "worlds.backup_failed",
                        &[("e", (e).to_string())],
                    )),
                }
                self.refresh(out);
            }
            WorldsMsg::RestoreDone(r) => {
                self.busy = None;
                match r {
                    Ok(rep) => out.info(crate::i18n::tr_args(
                        "worlds.restored_the_original_world",
                        &[("0", (rep.moved_aside.join(", ")).to_string())],
                    )),
                    Err(OpError::Cancelled) => {
                        out.info(crate::t!("worlds.restore_cancelled_the_world"))
                    }
                    Err(e) => out.error(crate::i18n::tr_args(
                        "worlds.restore_failed_the_current",
                        &[("e", (e).to_string())],
                    )),
                }
                self.refresh(out);
            }
        }
    }

    fn start_backup(&mut self, out: &mut Out) {
        self.op += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.busy = Some(Busy {
            kind: BusyKind::Backup,
            progress: Progress::default(),
            cancel: cancel.clone(),
        });
        out.effects.push(ShellEffect::StartBackup {
            op: self.op,
            dir: out.dir.clone(),
            level: self.level.clone(),
            stamp: now_stamp(),
            cancel,
        });
        out.info(crate::t!("worlds.backup_started_esc_to"));
    }

    /// `save-off` を送ったまま (終了時に `save-on` を送る必要があるか)。
    pub fn saves_paused(&self) -> bool {
        self.saves_paused
    }

    /// 自動保存を再開する (バックアップの成功・失敗・中止のどれでも必ず)。
    fn resume_saves(&mut self, out: &mut Out) {
        if std::mem::take(&mut self.saves_paused) {
            out.effects.push(ShellEffect::Send {
                lines: vec!["save-on".into()],
            });
        }
    }

    /// 起動中でコマンドを送れるとき: 保存を止めて書き出しを待ち、そのあとでバックアップする。
    fn begin_paused_backup(&mut self, out: &mut Out) {
        self.waiting = Some(std::time::Instant::now());
        self.saves_paused = true;
        out.effects.push(ShellEffect::Send {
            lines: vec!["save-off".into(), "save-all flush".into()],
        });
        out.info(crate::t!("worlds.paused_autosave_save_off"));
    }

    fn begin_backup_after_save(&mut self, note: &str, out: &mut Out) {
        self.waiting = None;
        self.start_backup(out);
        out.info(crate::i18n::tr_args(
            "worlds.backup_started_esc_to_2",
            &[("note", (note).to_string())],
        ));
    }

    /// サーバーの出力・RCON の応答 1 行: 保存の完了を待っているときだけ見る。
    pub fn on_console(&mut self, line: &str, out: &mut Out) {
        if self.waiting.is_some()
            && (line.contains("Saved the game") || line.contains("Saved the world"))
        {
            self.begin_backup_after_save("", out);
        }
    }

    /// コマンドを送れなかった: 保存の完了待ちならバックアップを取りやめ、自動保存を戻す。
    pub fn on_command_failed(&mut self, out: &mut Out) {
        if self.waiting.take().is_some() {
            self.resume_saves(out);
            out.error(crate::t!("worlds.could_not_send_the"));
        }
    }

    /// 定期処理: 保存の完了が確認できなくても、上限で先へ進む。
    pub fn tick(&mut self, out: &mut Out) {
        if self
            .waiting
            .is_some_and(|t| t.elapsed() >= self.save_wait_cap)
        {
            self.begin_backup_after_save(&crate::t!("worlds.could_not_confirm_the"), out);
        }
    }

    fn request_backup(&mut self, out: &mut Out) {
        if self.busy.is_some() || self.waiting.is_some() {
            out.error(crate::t!("worlds.an_operation_is_already"));
            return;
        }
        if out.running && out.sender.available() {
            self.begin_paused_backup(out);
        } else if out.running {
            self.confirm = Some(Confirm {
                prompt: crate::t!("worlds.the_server_is_running"),
                action: Action::Backup,
            });
        } else {
            self.start_backup(out);
        }
    }

    fn cancel_op(&mut self, out: &mut Out) {
        if self.waiting.take().is_some() {
            self.resume_saves(out);
            out.info(crate::t!("worlds.backup_cancelled_autosave_resu"));
            return;
        }
        match &self.busy {
            Some(b) => {
                b.cancel.store(true, Ordering::Relaxed);
                out.info(crate::t!("worlds.cancelling"));
            }
            None => out.info(crate::t!("worlds.no_operation_is_running")),
        }
    }

    fn request_restore(&mut self, out: &mut Out) {
        let Some(b) = self.backups.get(self.cursors[1]).cloned() else {
            return;
        };
        if self.busy.is_some() {
            out.error(crate::t!("worlds.an_operation_is_already"));
            return;
        }
        if out.running {
            out.error(crate::t!("worlds.cannot_restore_while_the"));
            return;
        }
        let stamp = now_stamp();
        self.confirm = Some(Confirm {
            prompt: crate::i18n::tr_args(
                "worlds.restore_to_the_state",
                &[
                    ("0", (self.level).to_string()),
                    ("1", (b.name).to_string()),
                    ("2", (self.level).to_string()),
                    ("stamp", (stamp).to_string()),
                ],
            ),
            action: Action::Restore {
                backup: b.path,
                stamp,
            },
        });
    }

    fn request_delete_backup(&mut self, out: &mut Out) {
        let Some(b) = self.backups.get(self.cursors[1]) else {
            return;
        };
        if self.busy.is_some() {
            out.error(crate::t!("worlds.an_operation_is_already"));
            return;
        }
        self.confirm = Some(Confirm {
            prompt: crate::t!("worlds.delete_this_backup_permanently"),
            action: Action::DeleteBackup(b.path.clone()),
        });
    }

    fn run_confirmed(&mut self, c: Confirm, out: &mut Out) {
        match c.action {
            Action::Backup => self.start_backup(out),
            Action::DeleteBackup(p) => match delete_backup(&out.dir, &p) {
                Ok(()) => {
                    out.info(crate::t!("worlds.backup_deleted"));
                    self.refresh(out);
                }
                Err(e) => out.error(e),
            },
            Action::Restore { backup, stamp } => {
                if out.running {
                    out.error(crate::t!("worlds.cannot_restore_while_the_2"));
                    return;
                }
                self.op += 1;
                let cancel = Arc::new(AtomicBool::new(false));
                self.busy = Some(Busy {
                    kind: BusyKind::Restore,
                    progress: Progress::default(),
                    cancel: cancel.clone(),
                });
                out.effects.push(ShellEffect::StartRestore {
                    op: self.op,
                    dir: out.dir.clone(),
                    level: self.level.clone(),
                    backup,
                    stamp,
                    cancel,
                });
                out.info(crate::t!("worlds.restore_started_esc_to"));
            }
        }
    }

    fn toggle_pack(&mut self, out: &mut Out) {
        let Some(p) = self.packs.get(self.cursors[2]).cloned() else {
            return;
        };
        match toggle_datapack(&out.dir, &self.level, &p) {
            Ok(()) => {
                out.info(crate::i18n::tr_args(
                    "worlds.applies_after_a_restart",
                    &[
                        ("0", (p.name).to_string()),
                        (
                            "1",
                            (if p.enabled {
                                crate::t!("app.disabled")
                            } else {
                                crate::t!("app.enabled")
                            })
                            .to_string(),
                        ),
                    ],
                ));
                let name = p.name.clone();
                self.packs = crate::server::worlds::list_datapacks(&out.dir, &self.level);
                if let Some(i) = self.packs.iter().position(|x| x.name == name) {
                    self.cursors[2] = i;
                }
                self.clamp();
            }
            Err(e) => out.error(e),
        }
    }

    fn step_section(&mut self, forward: bool) {
        let all = [Section::Worlds, Section::Backups, Section::Datapacks];
        let i = Self::idx(self.section);
        self.section = all[if forward { (i + 1) % 3 } else { (i + 2) % 3 }];
    }
}

impl Pane for WorldsTab {
    fn prompting(&self) -> bool {
        self.confirm.is_some()
    }

    fn captures_input(&self) -> bool {
        self.confirm.is_some()
    }

    fn on_key(&mut self, key: KeyEvent, count: Option<usize>, out: &mut Out) {
        if let Some(c) = self.confirm.take() {
            if matches!(key.code, KeyCode::Char('y' | 'Y')) {
                self.run_confirmed(c, out);
            } else {
                out.info(crate::t!("app.cancelled"));
            }
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let was_d = std::mem::take(&mut self.pending_d);
        if key.code == KeyCode::Esc {
            if self.busy.is_some() || self.waiting.is_some() {
                self.cancel_op(out);
            }
            return;
        }
        let s = self.section;
        if let Some(c) = nav(self.cursor(), self.len_of(s), self.rows, &key, count) {
            self.cursors[Self::idx(s)] = c;
            return;
        }
        match key.code {
            KeyCode::Char('[') => self.step_section(false),
            KeyCode::Char(']') => self.step_section(true),
            KeyCode::Char('b') if !ctrl => self.request_backup(out),
            KeyCode::Char('r') if !ctrl => {
                self.refresh(out);
                out.info(crate::t!("overview.reloading"));
            }
            KeyCode::Char('R') if s == Section::Backups => self.request_restore(out),
            KeyCode::Char('d') if s == Section::Backups && !ctrl => {
                if was_d {
                    self.request_delete_backup(out);
                } else {
                    self.pending_d = true;
                }
            }
            KeyCode::Char(' ') if s == Section::Datapacks => self.toggle_pack(out),
            _ => {}
        }
    }

    fn goto_line(&mut self, n: usize) {
        let l = self.len_of(self.section);
        if l > 0 {
            self.cursors[Self::idx(self.section)] = n.saturating_sub(1).min(l - 1);
        }
    }

    fn command(&mut self, cmd: &str, out: &mut Out) -> bool {
        match cmd.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["backup"] => self.request_backup(out),
            ["backup", "cancel"] => self.cancel_op(out),
            ["e" | "reload" | "refresh"] => self.refresh(out),
            _ => return false,
        }
        true
    }

    fn on_activate(&mut self, out: &mut Out) {
        if !self.loaded {
            self.refresh(out);
        }
    }

    fn hint(&self) -> String {
        if let Some(c) = &self.confirm {
            return c.prompt.clone();
        }
        match self.section {
            Section::Worlds => crate::t!("worlds.backup_section_reload_q"),
            Section::Backups => crate::t!("worlds.backup_restore_delete_section"),
            Section::Datapacks => crate::t!("worlds.enable_disable_backup_section"),
        }
    }

    fn ruler(&self) -> String {
        let n = self.len_of(self.section);
        if n == 0 {
            "0/0".into()
        } else {
            format!("{}/{}", self.cursor() + 1, n)
        }
    }

    fn help_lines(&self) -> Vec<String> {
        vec![
            crate::t!("worlds.worlds_tab"),
            crate::t!("worlds.backup_back_up_the"),
            crate::t!("worlds.backup_cancel_abort_a"),
            crate::t!("worlds.while_running_with_a"),
            crate::t!("worlds.restore_refused_while_running"),
            crate::t!("worlds.datapack_on_off_datapacks"),
            crate::t!("worlds.times_are_utc"),
        ]
    }

    fn draw(&mut self, f: &mut Frame, area: Rect, _ctx: &DrawCtx) {
        let world_h = (self.worlds.len().max(1) as u16 + 3).min(9);
        let [wa, ba, da] = Layout::vertical([
            Constraint::Length(world_h),
            Constraint::Fill(1),
            Constraint::Fill(1),
        ])
        .areas(area);
        let dim = Style::new().fg(Color::DarkGray);
        let cur_section = self.section;
        let active = move |s: Section| {
            if cur_section == s {
                Style::new().fg(Color::Yellow)
            } else {
                Style::new()
            }
        };
        self.rows = (ba.height as usize).saturating_sub(2).max(1);
        self.clamp();

        // ワールド
        let mut lines = Vec::new();
        for (i, w) in self.worlds.iter().enumerate() {
            let size = match &self.sizes {
                None => crate::t!("overview.calculating").to_string(),
                Some(m) => m.get(&w.dir_name).map(|n| fmt_size(*n)).unwrap_or_default(),
            };
            let (name, ver, played) = match &w.level {
                Some(l) => (
                    l.level_name
                        .clone()
                        .unwrap_or_else(|| crate::t!("overview.unknown")),
                    l.version
                        .clone()
                        .unwrap_or_else(|| crate::t!("overview.unknown")),
                    l.last_played_ms
                        .filter(|ms| *ms > 0)
                        .map(|ms| format!("{} UTC", fmt_utc((ms / 1000) as u64)))
                        .unwrap_or_else(|| crate::t!("overview.unknown")),
                ),
                None => (
                    crate::t!("overview.unknown"),
                    crate::t!("overview.unknown"),
                    crate::t!("overview.unknown"),
                ),
            };
            let mark = if w.main { "* " } else { "  " };
            let room = usize::from(wa.width.saturating_sub(2));
            let full = format!(
                "{mark}{:<18} {} {} {} {size}",
                w.dir_name,
                crate::t!("worlds.row_name", name = format!("{name:<14}")),
                crate::t!("worlds.row_version", ver = format!("{ver:<10}")),
                crate::t!("worlds.row_played", played = format!("{played:<21}")),
            );
            // 広いときは今までどおり。狭いときは入る項目だけを並べる
            let line = if room >= 100 {
                full
            } else {
                let mut line = format!("{mark}{}  {size}", w.dir_name);
                for extra in [
                    crate::t!("worlds.row_version", ver = ver),
                    crate::t!("worlds.row_name", name = name),
                    crate::t!("worlds.row_played", played = played),
                ] {
                    if crate::wrap::width(&line) + crate::wrap::width(&extra) + 2 <= room {
                        line.push_str("  ");
                        line.push_str(&extra);
                    }
                }
                crate::wrap::truncate(&line, room)
            };
            let st = if self.section == Section::Worlds && i == self.cursors[0] {
                Style::new().add_modifier(Modifier::REVERSED)
            } else {
                Style::new()
            };
            lines.push(Line::from(Span::styled(line, st)));
        }
        if lines.is_empty() {
            lines.push(Line::from(Span::styled(
                crate::i18n::tr_args(
                    "worlds.world_folder_does_not",
                    &[("0", (self.level).to_string())],
                ),
                dim,
            )));
        }
        let top = scroll_into_view(
            self.tops[0],
            self.cursors[0],
            (wa.height as usize).saturating_sub(2).max(1),
            lines.len(),
        );
        self.tops[0] = top;
        let lines: Vec<Line> = lines.into_iter().skip(top).collect();
        f.render_widget(
            Paragraph::new(lines).block(
                Block::bordered()
                    .title(crate::t!("worlds.worlds_level_name"))
                    .border_style(active(Section::Worlds)),
            ),
            wa,
        );

        // バックアップ
        let title = match &self.busy {
            _ if self.waiting.is_some() => crate::t!("worlds.waiting_for_the_save").to_string(),
            Some(b) => {
                let p = b.progress;
                crate::i18n::tr_args(
                    "worlds.files_esc_to_cancel",
                    &[
                        (
                            "0",
                            (if b.kind == BusyKind::Backup {
                                crate::t!("worlds.creating_backup")
                            } else {
                                crate::t!("worlds.restoring")
                            })
                            .to_string(),
                        ),
                        ("1", (p.files).to_string()),
                        ("2", (p.total_files).to_string()),
                        ("3", (fmt_size(p.bytes)).to_string()),
                        ("4", (fmt_size(p.total_bytes)).to_string()),
                    ],
                ) + &if self.saves_paused {
                    crate::t!("worlds.autosave_paused")
                } else {
                    String::new()
                }
            }
            None => crate::t!("worlds.backups_backups_times_are").to_string(),
        };
        let rows = (ba.height as usize).saturating_sub(2).max(1);
        self.tops[1] = scroll_into_view(self.tops[1], self.cursors[1], rows, self.backups.len());
        let mut lines: Vec<Line> = self
            .backups
            .iter()
            .enumerate()
            .skip(self.tops[1])
            .take(rows)
            .map(|(i, b)| {
                let room = usize::from(ba.width.saturating_sub(2));
                let size = fmt_size(b.size);
                let date = b.modified.map(crate::server::fmt_time).unwrap_or_default();
                let t = if room >= 76 {
                    format!("  {:<42} {size:>10}  {date}", b.name)
                } else {
                    // 名前は末尾 (日時) が見えるように縮め、日付は落とす
                    let name = room.saturating_sub(crate::wrap::width(&size) + 3);
                    format!("  {} {size}", crate::wrap::short_path(&b.name, name))
                };
                let st = if self.section == Section::Backups && i == self.cursors[1] {
                    Style::new().add_modifier(Modifier::REVERSED)
                } else {
                    Style::new()
                };
                Line::from(Span::styled(t, st))
            })
            .collect();
        if lines.is_empty() {
            lines.push(Line::from(Span::styled(
                crate::t!("worlds.no_backups_b_to"),
                dim,
            )));
        }
        f.render_widget(
            Paragraph::new(lines).block(
                Block::bordered()
                    .title(crate::wrap::truncate(
                        &title,
                        ba.width.saturating_sub(2).into(),
                    ))
                    .border_style(active(Section::Backups)),
            ),
            ba,
        );

        // データパック
        let rows = (da.height as usize).saturating_sub(2).max(1);
        self.tops[2] = scroll_into_view(self.tops[2], self.cursors[2], rows, self.packs.len());
        let mut lines: Vec<Line> = self
            .packs
            .iter()
            .enumerate()
            .skip(self.tops[2])
            .take(rows)
            .map(|(i, p)| {
                let t = format!(
                    "  [{}] {}{}",
                    if p.enabled {
                        crate::t!("app.enabled")
                    } else {
                        crate::t!("app.disabled")
                    },
                    p.name,
                    p.description
                        .as_ref()
                        .map(|d| format!("  - {d}"))
                        .unwrap_or_default()
                );
                let mut st = if p.enabled { Style::new() } else { dim };
                if self.section == Section::Datapacks && i == self.cursors[2] {
                    st = st.add_modifier(Modifier::REVERSED);
                }
                let t = crate::wrap::truncate(&t, da.width.saturating_sub(2).into());
                Line::from(Span::styled(t, st))
            })
            .collect();
        if lines.is_empty() {
            lines.push(Line::from(Span::styled(
                crate::t!("worlds.no_datapacks"),
                dim,
            )));
        }
        f.render_widget(
            Paragraph::new(lines).block(
                Block::bordered()
                    .title(crate::wrap::truncate(
                        &crate::i18n::tr_args(
                            "worlds.datapacks_datapacks_space_to",
                            &[("0", (self.level).to_string())],
                        ),
                        da.width.saturating_sub(2).into(),
                    ))
                    .border_style(active(Section::Datapacks)),
            ),
            da,
        );
    }
}

/// 一覧を集める (バックグラウンドで呼ぶ)。サイズは別 (`load_sizes`)。
pub fn load_quick(dir: &std::path::Path) -> WorldsMsg {
    let (level, _) = crate::server::overview::read_props_basics(dir);
    WorldsMsg::Quick {
        worlds: crate::server::worlds::find_worlds(dir, &level),
        backups: crate::server::worlds::list_backups(dir),
        packs: crate::server::worlds::list_datapacks(dir, &level),
        level,
    }
}

pub fn load_sizes(dir: &std::path::Path, msg: &WorldsMsg) -> WorldsMsg {
    let names: Vec<String> = match msg {
        WorldsMsg::Quick { worlds, .. } => worlds.iter().map(|w| w.dir_name.clone()).collect(),
        _ => Vec::new(),
    };
    WorldsMsg::Sizes(
        names
            .into_iter()
            .map(|n| {
                let s = crate::server::worlds::world_size(dir, &n);
                (n, s)
            })
            .collect(),
    )
}
