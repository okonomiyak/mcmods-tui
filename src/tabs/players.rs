//! プレイヤータブ (ホワイトリスト / OP / BAN / IP BAN)。

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Paragraph, Row, Table};
use serde_json::Value;

use super::{DrawCtx, Out, Pane, ShellEffect, nav, scroll_into_view};
use crate::server::players::{
    Applied, Change, ListKind, MOJANG_API, PlayerList, apply_change, load_list, new_entry,
    offline_uuid, op_permission_level, prop_bool, usercache_lookup, valid_player_name,
};

pub const RUNNING_PROMPT: &str = "サーバー起動中: コンソール / RCON が使えるときは変更をコマンドとして送ります。このファイル書き込みは送信手段がないときの代替で、サーバーが変更を上書きする可能性があります。続けますか? (y/n)";

#[derive(Debug)]
pub enum PlayersMsg {
    /// Mojang API の結果: Ok(Some((uuid, 名前))) / Ok(None)=存在しない。
    Lookup(Result<Option<(String, String)>, String>),
}

#[derive(Debug, Clone)]
enum Stage {
    Name,
    Reason { name: String },
}

#[derive(Debug, Clone)]
pub struct Prompt {
    stage: Stage,
    pub buf: String,
}

#[derive(Debug, Clone)]
pub struct Confirm {
    pub prompt: String,
    kind: ListKind,
    change: Change,
}

#[derive(Debug, Clone)]
struct PendingAdd {
    kind: ListKind,
    name: String,
    reason: String,
}

#[derive(Debug)]
pub struct PlayersTab {
    /// 切り替え欄の左端。
    tab_scroll: usize,
    pub kind: ListKind,
    pub lists: Vec<Result<PlayerList, String>>,
    cursors: [usize; 4],
    tops: [usize; 4],
    pub prompt: Option<Prompt>,
    pub confirm: Option<Confirm>,
    pending_d: bool,
    bak_done: [bool; 4],
    /// Mojang API への問い合わせの操作番号。
    pub op: u64,
    lookup: Option<PendingAdd>,
    pub mojang_base: String,
    pub online_mode: bool,
    pub whitelist_on: bool,
    pub loaded: bool,
    /// コマンドで変更したあとのファイルの読み直し時刻。
    reload_at: Option<std::time::Instant>,
    rows: usize,
}

impl Default for PlayersTab {
    fn default() -> Self {
        Self::new()
    }
}

fn idx(k: ListKind) -> usize {
    ListKind::ALL.iter().position(|x| *x == k).unwrap_or(0)
}

impl PlayersTab {
    pub fn new() -> Self {
        Self {
            tab_scroll: 0,
            kind: ListKind::Whitelist,
            lists: Vec::new(),
            cursors: [0; 4],
            tops: [0; 4],
            prompt: None,
            confirm: None,
            pending_d: false,
            bak_done: [false; 4],
            op: 0,
            lookup: None,
            mojang_base: MOJANG_API.to_string(),
            online_mode: true,
            whitelist_on: false,
            loaded: false,
            reload_at: None,
            rows: 10,
        }
    }

    pub fn reload(&mut self, dir: &std::path::Path) {
        self.lists = ListKind::ALL.iter().map(|k| load_list(dir, *k)).collect();
        self.online_mode = prop_bool(dir, "online-mode", true);
        self.whitelist_on = prop_bool(dir, "white-list", false);
        self.loaded = true;
        for k in ListKind::ALL {
            let n = self.entries(k).len();
            let c = &mut self.cursors[idx(k)];
            if *c >= n {
                *c = n.saturating_sub(1);
            }
        }
    }

    pub fn list(&self, k: ListKind) -> Option<&PlayerList> {
        self.lists.get(idx(k)).and_then(|r| r.as_ref().ok())
    }

    pub fn entries(&self, k: ListKind) -> &[crate::server::players::Entry] {
        self.list(k).map(|l| l.entries.as_slice()).unwrap_or(&[])
    }

    fn cur_key(&self) -> Option<String> {
        let l = self.list(self.kind)?;
        l.entries
            .get(self.cursors[idx(self.kind)])
            .map(|e| l.key_of(e))
    }

    /// サーバーが動いていてコマンドを送れるとき、変更はファイルではなくコマンドで行う。
    fn via_command(&mut self, kind: ListKind, change: &Change, out: &mut Out) {
        match command_for(kind, change) {
            Some(cmd) => {
                out.info(crate::i18n::tr_args(
                    "players.command_sent",
                    &[("cmd", (cmd).to_string())],
                ));
                out.effects.push(ShellEffect::Send { lines: vec![cmd] });
                // サーバーがファイルを書き換えるのを少し待ってから読み直す
                self.reload_at =
                    Some(std::time::Instant::now() + std::time::Duration::from_millis(1500));
            }
            None => out.error(crate::t!("players.op_level_bypass_cannot")),
        }
    }

    /// 定期処理: コマンドで変更したあとの読み直し。
    pub fn tick(&mut self, out: &mut Out) {
        if self
            .reload_at
            .is_some_and(|t| std::time::Instant::now() >= t)
        {
            self.reload_at = None;
            let dir = out.dir.clone();
            self.reload(&dir);
        }
    }

    /// 変更を実行する。起動中 (推定) なら先に確認する。
    fn commit(&mut self, kind: ListKind, change: Change, confirmed: bool, out: &mut Out) {
        if out.running && out.sender.available() {
            self.via_command(kind, &change, out);
            return;
        }
        if out.running && !confirmed {
            self.confirm = Some(Confirm {
                prompt: crate::t!("players.the_server_is_running").to_string(),
                kind,
                change,
            });
            return;
        }
        match apply_change(&out.dir, kind, &change, &mut self.bak_done[idx(kind)]) {
            Ok(Applied::Done(m)) => out.info(m),
            Ok(Applied::Nothing(m)) => out.error(m),
            Err(e) => out.error(e),
        }
        let dir = out.dir.clone();
        self.reload(&dir);
    }

    fn start_add(&mut self) {
        self.prompt = Some(Prompt {
            stage: Stage::Name,
            buf: String::new(),
        });
    }

    fn submit_prompt(&mut self, out: &mut Out) {
        let Some(p) = self.prompt.take() else { return };
        let kind = self.kind;
        match p.stage {
            Stage::Name => {
                let name = p.buf.trim().to_string();
                let ok = if kind == ListKind::IpBans {
                    name.parse::<std::net::IpAddr>().is_ok()
                } else {
                    valid_player_name(&name)
                };
                if !ok {
                    out.error(if kind == ListKind::IpBans {
                        crate::t!("players.invalid_ip_address")
                    } else {
                        crate::t!("players.invalid_player_name_1")
                    });
                    return;
                }
                if self.list(kind).is_some_and(|l| l.position(&name).is_some()) {
                    out.error(crate::i18n::tr_args(
                        "players.is_already_listed",
                        &[("name", (name).to_string())],
                    ));
                    return;
                }
                if matches!(kind, ListKind::Bans | ListKind::IpBans) {
                    self.prompt = Some(Prompt {
                        stage: Stage::Reason { name },
                        buf: String::new(),
                    });
                } else {
                    self.resolve(
                        PendingAdd {
                            kind,
                            name,
                            reason: String::new(),
                        },
                        out,
                    );
                }
            }
            Stage::Reason { name } => {
                self.resolve(
                    PendingAdd {
                        kind,
                        name,
                        reason: p.buf,
                    },
                    out,
                );
            }
        }
    }

    /// UUID を決めて追加へ進む (usercache → Mojang API / オフライン UUID)。
    fn resolve(&mut self, add: PendingAdd, out: &mut Out) {
        if out.running && out.sender.available() {
            // コマンドならサーバーが UUID を解決する
            let e = new_entry(add.kind, &add.name, "", &add.reason, 0);
            self.commit(add.kind, Change::Add(e), false, out);
            return;
        }
        if add.kind == ListKind::IpBans {
            let e = new_entry(add.kind, &add.name, "", &add.reason, 0);
            self.commit(add.kind, Change::Add(e), false, out);
            return;
        }
        if let Some((uuid, exact)) = usercache_lookup(&out.dir, &add.name) {
            self.finish_add(&add, &uuid, &exact, out);
        } else if prop_bool(&out.dir, "online-mode", true) {
            self.op += 1;
            out.effects.push(ShellEffect::LookupPlayer {
                op: self.op,
                name: add.name.clone(),
                base: self.mojang_base.clone(),
            });
            self.lookup = Some(add);
            out.info(crate::t!("players.looking_up_the_uuid"));
        } else {
            let uuid = offline_uuid(&add.name);
            let name = add.name.clone();
            self.finish_add(&add, &uuid, &name, out);
        }
    }

    fn finish_add(&mut self, add: &PendingAdd, uuid: &str, name: &str, out: &mut Out) {
        let level = op_permission_level(&out.dir);
        let e = new_entry(add.kind, name, uuid, &add.reason, level);
        self.commit(add.kind, Change::Add(e), false, out);
    }

    pub fn apply(&mut self, generation: u64, msg: PlayersMsg, out: &mut Out) {
        if generation != self.op {
            return;
        }
        let Some(add) = self.lookup.take() else {
            return;
        };
        match msg {
            PlayersMsg::Lookup(Ok(Some((uuid, name)))) => self.finish_add(&add, &uuid, &name, out),
            PlayersMsg::Lookup(Ok(None)) => out.error(crate::t!("players.player_not_found")),
            PlayersMsg::Lookup(Err(e)) => out.error(e),
        }
    }

    fn prompt_key(&mut self, key: KeyEvent, out: &mut Out) {
        match key.code {
            KeyCode::Esc => {
                self.prompt = None;
                out.info(crate::t!("app.cancelled"));
            }
            KeyCode::Enter => self.submit_prompt(out),
            KeyCode::Backspace => {
                if let Some(p) = &mut self.prompt {
                    p.buf.pop();
                }
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some(p) = &mut self.prompt {
                    p.buf.clear();
                }
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some(p) = &mut self.prompt {
                    p.buf.push(c);
                }
            }
            _ => {}
        }
    }

    fn set_kind(&mut self, forward: bool) {
        let i = idx(self.kind);
        self.kind = ListKind::ALL[if forward { (i + 1) % 4 } else { (i + 3) % 4 }];
    }
}

/// 制御文字 (改行など) を除く: コマンドを複数行に分けて注入されないように。
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

/// 変更に対応するサーバーコマンド。コマンドで表せない変更は None。
pub fn command_for(kind: ListKind, change: &Change) -> Option<String> {
    Some(match (kind, change) {
        (ListKind::Whitelist, Change::Add(e)) => format!("whitelist add {}", clean(&s(e, "name"))),
        (ListKind::Whitelist, Change::Remove(k)) => format!("whitelist remove {}", clean(k)),
        (ListKind::Ops, Change::Add(e)) => format!("op {}", clean(&s(e, "name"))),
        (ListKind::Ops, Change::Remove(k)) => format!("deop {}", clean(k)),
        (ListKind::Bans, Change::Add(e)) => {
            let reason = clean(&s(e, "reason"));
            let base = format!("ban {}", clean(&s(e, "name")));
            if reason.is_empty() {
                base
            } else {
                format!("{base} {reason}")
            }
        }
        (ListKind::Bans, Change::Remove(k)) => format!("pardon {}", clean(k)),
        (ListKind::IpBans, Change::Add(e)) => {
            let reason = clean(&s(e, "reason"));
            let base = format!("ban-ip {}", clean(&s(e, "ip")));
            if reason.is_empty() {
                base
            } else {
                format!("{base} {reason}")
            }
        }
        (ListKind::IpBans, Change::Remove(k)) => format!("pardon-ip {}", clean(k)),
        (_, Change::SetLevel(..) | Change::ToggleBypass(_)) => return None,
    })
}

fn s(e: &crate::server::players::Entry, k: &str) -> String {
    match e.get(k) {
        Some(Value::String(x)) => x.clone(),
        Some(Value::Null) | None => String::new(),
        Some(v) => v.to_string(),
    }
}

impl Pane for PlayersTab {
    fn prompting(&self) -> bool {
        self.confirm.is_some() || self.prompt.is_some()
    }

    fn captures_input(&self) -> bool {
        self.prompt.is_some() || self.confirm.is_some()
    }

    fn on_key(&mut self, key: KeyEvent, count: Option<usize>, out: &mut Out) {
        if self.prompt.is_some() {
            self.prompt_key(key, out);
            return;
        }
        if let Some(c) = self.confirm.take() {
            if matches!(key.code, KeyCode::Char('y' | 'Y')) {
                self.commit(c.kind, c.change, true, out);
            } else {
                out.info(crate::t!("app.cancelled"));
            }
            return;
        }
        let was_d = std::mem::take(&mut self.pending_d);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let i = idx(self.kind);
        let len = self.entries(self.kind).len();
        if let Some(c) = nav(self.cursors[i], len, self.rows, &key, count) {
            self.cursors[i] = c;
            return;
        }
        let kind = self.kind;
        match key.code {
            KeyCode::Char('[') => self.set_kind(false),
            KeyCode::Char(']') => self.set_kind(true),
            KeyCode::Char('a') if !ctrl => {
                if self.lookup.is_some() {
                    out.error(crate::t!("players.a_uuid_lookup_is"));
                } else if self.lists.get(i).is_some_and(|r| r.is_err()) {
                    out.error(crate::t!("players.cannot_add_the_file"));
                } else {
                    self.start_add();
                }
            }
            KeyCode::Char('r') if !ctrl => {
                let dir = out.dir.clone();
                self.reload(&dir);
                out.info(crate::t!("players.reloaded"));
            }
            KeyCode::Enter if kind == ListKind::Ops => {
                if let Some(name) = self.cur_key() {
                    let cur = self
                        .entries(kind)
                        .get(self.cursors[i])
                        .and_then(|e| e.get("level"))
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    let next = if (1..4).contains(&cur) { cur + 1 } else { 1 };
                    self.commit(kind, Change::SetLevel(name, next), false, out);
                }
            }
            KeyCode::Char('p') if kind == ListKind::Ops && !ctrl => {
                if let Some(name) = self.cur_key() {
                    self.commit(kind, Change::ToggleBypass(name), false, out);
                }
            }
            KeyCode::Char('d') if !ctrl => {
                if !was_d {
                    self.pending_d = true;
                } else if let Some(name) = self.cur_key() {
                    let prompt = if out.running && !out.sender.available() {
                        crate::t!("players.the_server_is_running").to_string()
                    } else {
                        crate::i18n::tr_args(
                            "players.remove_from_are_you",
                            &[
                                ("name", (name).to_string()),
                                ("0", (kind.label()).to_string()),
                            ],
                        )
                    };
                    self.confirm = Some(Confirm {
                        prompt,
                        kind,
                        change: Change::Remove(name),
                    });
                }
            }
            _ => {}
        }
    }

    fn goto_line(&mut self, n: usize) {
        let len = self.entries(self.kind).len();
        if len > 0 {
            self.cursors[idx(self.kind)] = n.saturating_sub(1).min(len - 1);
        }
    }

    fn command(&mut self, cmd: &str, out: &mut Out) -> bool {
        match cmd {
            "e" | "reload" | "refresh" => {
                let dir = out.dir.clone();
                self.reload(&dir);
                true
            }
            _ => false,
        }
    }

    fn on_activate(&mut self, out: &mut Out) {
        if !self.loaded {
            let dir = out.dir.clone();
            self.reload(&dir);
        }
    }

    fn hint(&self) -> String {
        if let Some(c) = &self.confirm {
            return c.prompt.clone();
        }
        if let Some(p) = &self.prompt {
            let label = match (&p.stage, self.kind) {
                (Stage::Reason { .. }, _) => crate::t!("players.reason_empty_to_skip"),
                (_, ListKind::IpBans) => crate::t!("players.ip_address"),
                _ => crate::t!("players.player_name"),
            };
            return crate::i18n::tr_args(
                "players.enter_ok_esc_cancel",
                &[("label", (label).to_string()), ("0", (p.buf).to_string())],
            );
        }
        match self.kind {
            ListKind::Ops => crate::t!("players.add_level_bypass_limit"),
            _ => crate::t!("players.add_delete_switch_list"),
        }
    }

    fn ruler(&self) -> String {
        let n = self.entries(self.kind).len();
        if n == 0 {
            "0/0".into()
        } else {
            format!("{}/{}", self.cursors[idx(self.kind)] + 1, n)
        }
    }

    fn help_lines(&self) -> Vec<String> {
        vec![
            crate::t!("players.players_tab"),
            crate::t!("players.add_a_player_name"),
            crate::t!("players.uuid_usercache_json_online"),
            crate::t!("players.the_original_file_is"),
            crate::t!("players.while_the_server_is"),
            crate::t!("players.whitelist_add_remove_op"),
        ]
    }

    fn draw(&mut self, f: &mut Frame, area: Rect, _ctx: &DrawCtx) {
        let [tabs_a, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(area);
        let labels: Vec<(String, String)> = ListKind::ALL
            .iter()
            .enumerate()
            .map(|(n, &k)| {
                (
                    format!(" {} ({}) ", k.label(), self.entries(k).len()),
                    format!(" {} ", n + 1),
                )
            })
            .collect();
        let active = ListKind::ALL
            .iter()
            .position(|&k| k == self.kind)
            .unwrap_or(0);
        let width = usize::from(tabs_a.width);
        let mut spans = crate::ui::strip(&labels, active, width, &mut self.tab_scroll);
        let note = format!(
            " online-mode: {}  white-list: {}",
            self.online_mode, self.whitelist_on
        );
        let used: usize = spans.iter().map(Span::width).sum();
        // 広いときは今までどおり (端で切れる)
        if width >= 100 || used + crate::wrap::width(&note) <= width {
            spans.push(Span::styled(note, Style::new().fg(Color::DarkGray)));
        }
        f.render_widget(Paragraph::new(Line::from(spans)), tabs_a);

        let i = idx(self.kind);
        let mut block = Block::bordered().title(format!(" {} ", self.kind.file_name()));
        match self.lists.get(i) {
            Some(Err(e)) => block = block.title_bottom(format!(" {e} ")),
            Some(Ok(l)) if !l.exists => {
                block = block.title_bottom(crate::t!("players.no_file_created_when"))
            }
            _ => {}
        }
        let rows_n = (body.height as usize).saturating_sub(3).max(1);
        self.rows = rows_n;
        let entries: Vec<_> = self.entries(self.kind).to_vec();
        self.tops[i] = scroll_into_view(self.tops[i], self.cursors[i], rows_n, entries.len());
        let (header, widths): (Vec<String>, Vec<Constraint>) = match self.kind {
            ListKind::Whitelist => (
                vec![crate::t!("ui.name"), "UUID".to_string()],
                vec![Constraint::Length(18), Constraint::Fill(1)],
            ),
            ListKind::Ops => (
                vec![
                    crate::t!("ui.name"),
                    crate::t!("players.level"),
                    crate::t!("players.bypass_limit"),
                    "UUID".to_string(),
                ],
                vec![
                    Constraint::Length(18),
                    Constraint::Length(8),
                    Constraint::Length(14),
                    Constraint::Fill(1),
                ],
            ),
            ListKind::Bans => (
                vec![
                    crate::t!("ui.name"),
                    crate::t!("players.reason"),
                    crate::t!("players.expires"),
                    crate::t!("players.source"),
                    crate::t!("players.created"),
                ],
                vec![
                    Constraint::Length(18),
                    Constraint::Fill(1),
                    Constraint::Length(10),
                    Constraint::Length(12),
                    Constraint::Length(26),
                ],
            ),
            ListKind::IpBans => (
                vec![
                    "IP".to_string(),
                    crate::t!("players.reason"),
                    crate::t!("players.expires"),
                    crate::t!("players.source"),
                    crate::t!("players.created"),
                ],
                vec![
                    Constraint::Length(40),
                    Constraint::Fill(1),
                    Constraint::Length(10),
                    Constraint::Length(12),
                    Constraint::Length(26),
                ],
            ),
        };
        // 狭いときは右の付加情報から列を落とす
        let inner = area.width.saturating_sub(2);
        let show: Vec<bool> = match self.kind {
            ListKind::Whitelist => vec![true, inner >= 56],
            ListKind::Ops => vec![true, true, inner >= 44, inner >= 76],
            ListKind::Bans | ListKind::IpBans => {
                vec![true, true, inner >= 46, inner >= 60, inner >= 90]
            }
        };
        let mut widths = widths;
        if self.kind == ListKind::IpBans && inner < 100 {
            widths[0] = Constraint::Length((inner / 2).min(40));
        }
        let widths = crate::ui::columns(widths, &show);
        let header = crate::ui::columns(header, &show);
        let rows: Vec<Row> = entries
            .iter()
            .enumerate()
            .skip(self.tops[i])
            .take(rows_n)
            .map(|(n, e)| {
                let cells: Vec<String> = match self.kind {
                    ListKind::Whitelist => vec![s(e, "name"), s(e, "uuid")],
                    ListKind::Ops => vec![
                        s(e, "name"),
                        s(e, "level"),
                        if e.get("bypassesPlayerLimit").and_then(|v| v.as_bool()) == Some(true) {
                            crate::t!("ui.yes")
                        } else {
                            crate::t!("players.no")
                        },
                        s(e, "uuid"),
                    ],
                    ListKind::Bans => vec![
                        s(e, "name"),
                        s(e, "reason"),
                        s(e, "expires"),
                        s(e, "source"),
                        s(e, "created"),
                    ],
                    ListKind::IpBans => vec![
                        s(e, "ip"),
                        s(e, "reason"),
                        s(e, "expires"),
                        s(e, "source"),
                        s(e, "created"),
                    ],
                };
                let row = Row::new(crate::ui::columns(cells, &show).into_iter().map(Cell::from));
                if n == self.cursors[i] {
                    row.style(Style::new().add_modifier(Modifier::REVERSED))
                } else {
                    row
                }
            })
            .collect();
        let table = Table::new(rows, widths)
            .header(
                Row::new(header)
                    .style(Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)),
            )
            .block(block)
            .column_spacing(1);
        f.render_widget(table, body);
    }
}
