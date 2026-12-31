//! アドオンと Shell の接続: 読み込み、イベントとタイマー、タブ、`:addons`、確認と入力。
//!
//! Lua から出た副作用は `addons.fx` にためて、イベント処理の最後にまとめて返す。

use super::wget::Phase;
use crate::addon::install::{self, Done, Installer, Job, Outcome, Plan};
use std::collections::{BTreeSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use mlua::MultiValue;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::{Popup, PopupKind, Shell, ShellEffect};
use crate::addon::api::{self, Call, Piece, State, TabFn};
use crate::addon::logevent::{self, LogEvent};
use crate::addon::{self, Tail, sanitize};
use crate::keymap::{Key, notation_seq};
use crate::lua::{Cmd, LuaHost};
use crate::tabs::server::ServerMsg;
use crate::tabs::{DrawCtx, Out, Pane, Sender, TabId, nav};

const LOG_EVENTS: &[&str] = &["log_line", "player_join", "player_leave", "chat"];
/// 1 回の処理で配る `tab_change` の上限 (ハンドラがタブを切り替え続けても止まる)。
const MAX_TAB_EVENTS: usize = 8;
const MAX_PROMPTS: usize = 8;

#[derive(Debug)]
enum Event {
    Ready,
    Start,
    Stop,
    Line(String),
    TabChange(String),
    Quit,
}

#[derive(Debug, Clone)]
pub struct Prompt {
    id: u64,
    pub message: String,
    /// Some なら文字入力、None なら y/n の確認。
    pub input: Option<String>,
    /// 内容の長い確認は枠で出す。そのときの問いかけ。
    pub question: Option<String>,
    /// 最初に表示した時刻。
    shown: Option<Instant>,
}

/// 確認を出した直後のキーを捨てる時間。タイマーやイベントから急に出た確認に、
/// 別の操作のつもりで打った `y` が答えてしまわないように。
const CONFIRM_GUARD: Duration = Duration::from_millis(500);

#[derive(Default)]
pub struct Addons {
    /// アドオンの場所 (None なら読み込まない)。
    dir: Option<PathBuf>,
    state_dir: Option<PathBuf>,
    /// 無効にしたアドオン (状態ファイルがあれば保存する)。
    disabled: BTreeSet<String>,
    /// 失敗が続いて、このセッションの間だけ無効にしたもの。
    session_disabled: BTreeSet<String>,
    /// 読み直すたびに増える。古い非同期の結果を捨てる。
    epoch: u64,
    pub tabs: Vec<AddonTab>,
    events: VecDeque<Event>,
    fx: Vec<ShellEffect>,
    deferred: Vec<ServerMsg>,
    prompts: VecDeque<Prompt>,
    tail: Option<Tail>,
    tail_inflight: bool,
    running: Option<bool>,
    quit_fired: bool,
    /// 確認を待っているインストール (Lua を読み直しても残す)。
    installs: VecDeque<PendingInstall>,
    /// 別スレッドで実行中の取得・書き込みの数。
    jobs: usize,
    /// 直前の Tab 補完: (結果, 候補の行, 選んでいる番号)。
    completion: Option<(String, Vec<String>, usize)>,
}

enum PromptKind {
    Lua,
    Install,
    Wget,
    WgetInput,
}

struct PendingInstall {
    plan: Box<Plan>,
    shown: Option<Instant>,
}

/// アドオンのタブ (表示は `render` の結果を覚えておく)。
#[derive(Default)]
pub struct AddonTab {
    reg: u64,
    /// `アドオン名:id`
    pub key: String,
    pub title: String,
    hint: String,
    rows: Vec<Vec<Piece>>,
    cursor: usize,
    scroll: crate::wrap::Scroll,
    width: u16,
    height: u16,
    size: (u16, u16),
    dirty: bool,
    pattern: String,
    forward: bool,
    /// このタブが使わなかったキー (`on_key` に渡す)。
    unhandled: Option<(KeyEvent, Option<usize>)>,
}

impl AddonTab {
    fn text(&self, i: usize) -> String {
        self.rows[i].iter().map(|p| p.text.as_str()).collect()
    }

    /// `i` 番目の行を折り返した表示行。`ctx.row` は折り返し前の行のまま。
    fn wrapped(&self, i: usize) -> Vec<Line<'static>> {
        let line = Line::from(
            self.rows[i]
                .iter()
                .map(|p| {
                    let mut st = Style::new();
                    if let Some(c) = p.fg.as_deref().and_then(color) {
                        st = st.fg(c);
                    }
                    if p.bold {
                        st = st.add_modifier(Modifier::BOLD);
                    }
                    Span::styled(p.text.clone(), st)
                })
                .collect::<Vec<_>>(),
        );
        crate::wrap::wrap_line(&line, self.width.into(), false)
    }

    fn find(&mut self, forward: bool, count: usize, out: &mut Out) {
        let n = self.rows.len();
        if self.pattern.is_empty() || n == 0 {
            return;
        }
        let pat = self.pattern.to_lowercase();
        for _ in 0..count.clamp(1, n) {
            let hit = (1..=n)
                .map(|d| {
                    if forward {
                        (self.cursor + d) % n
                    } else {
                        (self.cursor + n - d) % n
                    }
                })
                .find(|i| self.text(*i).to_lowercase().contains(&pat));
            match hit {
                Some(i) => self.cursor = i,
                None => {
                    out.error(crate::t!("addon.not_found", pattern = self.pattern.clone()));
                    return;
                }
            }
        }
    }
}

fn color(name: &str) -> Option<Color> {
    name.parse::<Color>().ok()
}

impl Pane for AddonTab {
    fn on_key(&mut self, key: KeyEvent, count: Option<usize>, _out: &mut Out) {
        // 画面より長い行は、先にその中を進む
        let h = usize::from(self.height);
        if self.cursor < self.rows.len()
            && let Some(delta) = crate::tabs::logview::within_delta(&key, count, h)
        {
            let n = self.wrapped(self.cursor).len();
            if self.scroll.within(self.cursor, h, delta, n) {
                return;
            }
        }
        match nav(
            self.cursor,
            self.rows.len(),
            self.height as usize,
            &key,
            count,
        ) {
            Some(c) => self.cursor = c,
            None => self.unhandled = Some((key, count)),
        }
    }
    fn goto_line(&mut self, n: usize) {
        self.cursor = n.saturating_sub(1).min(self.rows.len().saturating_sub(1));
    }
    fn search(&mut self, pat: &str, forward: bool, out: &mut Out) {
        self.pattern = pat.to_string();
        self.forward = forward;
        self.find(forward, 1, out);
    }
    fn search_next(&mut self, reverse: bool, count: usize, out: &mut Out) {
        self.find(self.forward != reverse, count, out);
    }
    fn searchable(&self) -> bool {
        true
    }
    fn hint(&self) -> String {
        self.hint.clone()
    }
    fn ruler(&self) -> String {
        if self.rows.is_empty() {
            "0/0".into()
        } else {
            format!("{}/{}", self.cursor + 1, self.rows.len())
        }
    }
    fn help_lines(&self) -> Vec<String> {
        vec![self.title.clone(), format!("  {}", self.hint)]
    }
    fn draw(&mut self, f: &mut Frame, area: Rect, _ctx: &DrawCtx) {
        self.height = area.height;
        self.width = area.width;
        self.cursor = self.cursor.min(self.rows.len().saturating_sub(1));
        let h = usize::from(area.height);
        let mut scroll = self.scroll;
        scroll.place(self.cursor, self.rows.len(), h, false, |i| {
            self.wrapped(i).len()
        });
        self.scroll = scroll;
        let mut lines: Vec<Line> = Vec::new();
        let mut skip = scroll.sub;
        for i in scroll.top..self.rows.len() {
            for mut line in self.wrapped(i).into_iter().skip(skip) {
                if i == self.cursor {
                    line = line.style(Style::new().add_modifier(Modifier::REVERSED));
                }
                lines.push(line);
            }
            skip = 0;
            if lines.len() >= h {
                break;
            }
        }
        f.render_widget(Paragraph::new(lines), area);
    }
}

fn state_label(s: &State) -> String {
    match s {
        State::Loaded => crate::t!("addon.state.loaded"),
        State::Disabled => crate::t!("addon.state.disabled"),
        State::Failed => crate::t!("addon.state.failed"),
        State::AutoDisabled => crate::t!("addon.state.auto"),
    }
}

impl Shell {
    /// アドオンの場所と状態の保存先を指定する (`load_config` の前に呼ぶ)。
    pub fn set_addons(&mut self, dir: Option<PathBuf>, state_dir: Option<PathBuf>) {
        self.addons.disabled = state_dir
            .as_deref()
            .map(addon::load_disabled)
            .unwrap_or_default();
        self.addons.dir = dir.map(|d| std::path::absolute(&d).unwrap_or(d));
        self.addons.state_dir = state_dir;
    }

    pub fn tab_label(&self, id: TabId) -> String {
        match id {
            TabId::Addon(i) => self
                .addons
                .tabs
                .get(i as usize)
                .map(|t| t.title.clone())
                .unwrap_or_default(),
            id => id.label(),
        }
    }

    /// Lua から見たタブの名前。
    pub(super) fn tab_name(&self, id: TabId) -> String {
        match id {
            TabId::Addon(i) => self
                .addons
                .tabs
                .get(i as usize)
                .map(|t| t.key.clone())
                .unwrap_or_default(),
            id => super::luacfg::tab_key(id).to_string(),
        }
    }

    pub(super) fn addon_tab(&self, i: u8) -> Option<&AddonTab> {
        self.addons.tabs.get(i as usize)
    }

    pub(super) fn addon_tab_mut(&mut self, i: u8) -> Option<&mut AddonTab> {
        self.addons.tabs.get_mut(i as usize)
    }

    // ---------- 読み込み ----------

    /// init.lua を読んだあと、有効なアドオンを名前順に読み込む。
    pub(super) fn load_addons(&mut self, host: &mut LuaHost) {
        let Some(dir) = self.addons.dir.clone() else {
            return;
        };
        for (name, path) in addon::discover(&dir) {
            let mut owner = api::Owner::new(sanitize(&name), path.clone());
            let manifest = addon::read_manifest(&path);
            match &manifest {
                Ok(m) => {
                    owner.version = sanitize(&m.version);
                    owner.description = sanitize(&m.description);
                    owner.author = sanitize(&m.author);
                }
                Err(e) => {
                    owner.state = State::Failed;
                    owner.error = Some(e.clone());
                }
            }
            if self.addons.disabled.contains(&name) {
                owner.state = State::Disabled;
            } else if self.addons.session_disabled.contains(&name) {
                owner.state = State::AutoDisabled;
            }
            let load = owner.state == State::Loaded;
            let mut sh = host.shared.borrow_mut();
            let idx = sh.reg.owners.len();
            if owner.state == State::Failed
                && let Some(e) = &owner.error
            {
                let msg = format!("{}: {e}", owner.name);
                sh.errors.push(msg);
            }
            sh.reg.owners.push(owner);
            drop(sh);
            if load && let Err(e) = host.load_addon(idx) {
                let mut sh = host.shared.borrow_mut();
                let o = &mut sh.reg.owners[idx];
                o.state = State::Failed;
                o.error = Some(sanitize(&e));
                let msg = format!("{}: {}", o.name, sanitize(&e));
                sh.errors.push(msg);
            }
        }
    }

    /// 読み込み前の準備 (読み込み中の `mcsrv.server` などのため)。
    pub(super) fn prepare_host(&mut self, host: &mut LuaHost) {
        self.addons.epoch += 1;
        self.addons.tail = None;
        self.addons.tail_inflight = false;
        self.addons.events.clear();
        self.addons.prompts.clear();
        let snapshot = self.snapshot();
        let mut sh = host.shared.borrow_mut();
        sh.reg.offline = self.offline;
        sh.reg.store_dir = self.addons.state_dir.clone();
        sh.reg.snapshot = snapshot;
        sh.sender_ok = self.sender() != Sender::None;
    }

    /// 読み込み後: タブを作り直し、`ready` を配り、ログの追従を始める。
    pub(super) fn addons_loaded(&mut self) {
        let queue = self
            .lua
            .as_ref()
            .map(|h| std::mem::take(&mut h.shared.borrow_mut().queue))
            .unwrap_or_default();
        self.sync_addon_tabs();
        self.run_queue(queue);
        self.addons.events.push_back(Event::Ready);
        self.addon_pump();
    }

    fn sync_addon_tabs(&mut self) {
        if !self.multi_tab() {
            return;
        }
        let defs: Vec<(u64, String, String, String)> = match &self.lua {
            Some(h) => {
                let sh = h.shared.borrow();
                sh.reg
                    .tabs
                    .iter()
                    .map(|t| {
                        let name = &sh.reg.owners[t.owner].name;
                        (
                            t.reg,
                            format!("{name}:{}", t.id),
                            t.title.clone(),
                            t.hint.clone(),
                        )
                    })
                    .collect()
            }
            None => Vec::new(),
        };
        if defs
            .iter()
            .map(|d| d.0)
            .eq(self.addons.tabs.iter().map(|t| t.reg))
        {
            return;
        }
        let active = self.tab_name(self.active_tab());
        let mut old = std::mem::take(&mut self.addons.tabs);
        for (reg, key, title, hint) in defs {
            let mut tab = match old.iter().position(|t| t.key == key) {
                Some(i) => old.swap_remove(i),
                None => AddonTab::default(),
            };
            tab.dirty |= tab.reg != reg;
            (tab.reg, tab.key, tab.title, tab.hint) = (reg, key, title, hint);
            self.addons.tabs.push(tab);
        }
        self.tabs.retain(|t| !matches!(t, TabId::Addon(_)));
        for i in 0..self.addons.tabs.len() {
            self.tabs.push(TabId::Addon(i as u8));
        }
        self.active = (0..self.tabs.len())
            .find(|i| self.tab_name(self.tabs[*i]) == active)
            .unwrap_or_else(|| self.active.min(self.tabs.len() - 1));
    }

    // ---------- Lua の呼び出し ----------

    fn snapshot(&self) -> api::Snapshot {
        if !self.multi_tab() {
            return api::Snapshot::default();
        }
        let items = |app: &crate::app::App| {
            app.entries
                .iter()
                .map(|e| api::ItemSnap {
                    name: sanitize(&e.name),
                    version: sanitize(&e.version),
                    file: e.file_name.clone(),
                    enabled: e.enabled,
                    update: match &e.update {
                        crate::api::UpdateStatus::Available { latest, .. } => {
                            Some(sanitize(latest))
                        }
                        _ => None,
                    },
                })
                .collect()
        };
        api::Snapshot {
            server: Some(api::ServerSnap {
                dir: std::path::absolute(&self.dir)
                    .unwrap_or_else(|_| self.dir.clone())
                    .display()
                    .to_string(),
                kind: self.server.kind.label(),
                mc_version: self.server.mc_version.clone(),
                port: Some(crate::server::overview::read_props_basics(&self.dir).1),
                running: self.running(),
            }),
            mods: items(&self.mods),
            plugins: items(&self.plugins),
        }
    }

    /// Lua を呼ぶ前後の状態の受け渡し。
    pub(super) fn with_lua<R>(&mut self, f: impl FnOnce(&mut LuaHost) -> R) -> Option<R> {
        let mut host = self.lua.take()?;
        let snapshot = self.snapshot();
        let tabs = self.tabs.iter().map(|t| self.tab_name(*t)).collect();
        {
            let mut sh = host.shared.borrow_mut();
            sh.km = self.km.clone();
            sh.sender_ok = self.sender() != Sender::None;
            sh.tabs = tabs;
            sh.reg.snapshot = snapshot;
        }
        let r = f(&mut host);
        let queue = std::mem::take(&mut host.shared.borrow_mut().queue);
        let auto: Vec<String> = host
            .shared
            .borrow()
            .reg
            .owners
            .iter()
            .filter(|o| o.state == State::AutoDisabled)
            .map(|o| o.name.clone())
            .collect();
        self.addons.session_disabled.extend(auto);
        self.pull_lua(&host);
        self.lua = Some(host);
        self.sync_addon_tabs();
        self.run_queue(queue);
        Some(r)
    }

    fn run_queue(&mut self, queue: Vec<Cmd>) {
        for cmd in queue {
            match cmd {
                Cmd::Send(line) => {
                    let fx = self.route(vec![ShellEffect::Send { lines: vec![line] }]);
                    self.addons.fx.extend(fx);
                }
                Cmd::Notify(msg, err) => {
                    let msg = sanitize(&msg);
                    self.log_message(msg.clone(), err);
                    self.set_message(msg, err);
                }
                Cmd::Action(name, c) => {
                    let fx = self.run_action(&name, c);
                    self.addons.fx.extend(fx);
                }
                Cmd::Tab(i) => {
                    let fx = self.goto_tab(i);
                    self.addons.fx.extend(fx);
                }
                Cmd::Refresh(reg) => {
                    if let Some(t) = self.addons.tabs.iter_mut().find(|t| t.reg == reg) {
                        t.dirty = true;
                    }
                }
                Cmd::Popup(title, lines) => {
                    self.popup = Some(Popup {
                        title: format!(" {} ", if title.is_empty() { "Lua" } else { &title }),
                        // 先頭を空白にして見出しの色を付けない
                        lines: lines.into_iter().map(|l| format!(" {l}")).collect(),
                        scroll: 0,
                        kind: PopupKind::Text,
                        cursor: 0,
                        pending_d: false,
                    });
                }
                Cmd::Select(reg, row) => {
                    if let Some(t) = self.addons.tabs.iter_mut().find(|t| t.reg == reg) {
                        t.cursor = row;
                    }
                }
                Cmd::Edit(id, path, line) => {
                    let epoch = self.addons.epoch;
                    // 入力中や確認の表示中は、画面を横取りしない
                    let busy = self.quit_confirm
                        || self.popup.is_some()
                        || self.mclogs_confirm_text().is_some()
                        || self.raw_state()
                        || self.prompt_pending();
                    if busy {
                        let res = Err(crate::t!("addon.err.edit_busy"));
                        self.addons
                            .deferred
                            .push(ServerMsg::AddonEdit { epoch, id, res });
                    } else {
                        self.addons.fx.push(ShellEffect::AddonEdit {
                            epoch,
                            id,
                            path,
                            line,
                        });
                    }
                }
                Cmd::Confirm(id, message) => self.push_prompt(id, message, None),
                Cmd::Input(id, message) => self.push_prompt(id, message, Some(String::new())),
                Cmd::Http(id, req) => {
                    let epoch = self.addons.epoch;
                    self.addons
                        .fx
                        .push(ShellEffect::AddonHttp { epoch, id, req });
                }
                Cmd::HttpDone(id, res) => {
                    let epoch = self.addons.epoch;
                    self.addons
                        .deferred
                        .push(ServerMsg::AddonHttp { epoch, id, res });
                }
                Cmd::Exec(id, argv) => {
                    let cwd = self.lua.as_ref().and_then(|h| {
                        let sh = h.shared.borrow();
                        let owner = sh.reg.pending_owner(id)?;
                        let dir = sh.reg.owners[owner].dir.clone();
                        Some(if dir.as_os_str().is_empty() {
                            sh.reg.config_dir.clone()
                        } else {
                            dir
                        })
                    });
                    if let Some(cwd) = cwd {
                        let epoch = self.addons.epoch;
                        self.addons.fx.push(ShellEffect::AddonExec {
                            epoch,
                            id,
                            argv,
                            cwd,
                        });
                    }
                }
            }
        }
    }

    fn push_prompt(&mut self, id: u64, message: String, input: Option<String>) {
        if self.addons.prompts.len() < MAX_PROMPTS {
            self.addons.prompts.push_back(Prompt {
                id,
                message,
                input,
                question: None,
                shown: None,
            });
        }
    }

    fn invoke_event<A: mlua::IntoLuaMulti>(&mut self, call: Call, arg: A) {
        self.with_lua(|h| {
            h.invoke(call, true, arg);
        });
    }

    fn dispatch(&mut self, ev: Event) {
        let mut list: Vec<(&str, Vec<(&str, String)>)> = Vec::new();
        match ev {
            Event::Ready => list.push(("ready", Vec::new())),
            Event::Start => list.push(("server_start", Vec::new())),
            Event::Stop => list.push(("server_stop", Vec::new())),
            Event::Quit => list.push(("quit", Vec::new())),
            Event::TabChange(tab) => list.push(("tab_change", vec![("tab", tab)])),
            Event::Line(line) => {
                match logevent::parse(&line) {
                    Some(LogEvent::Join(name)) => list.push(("player_join", vec![("name", name)])),
                    Some(LogEvent::Leave(name)) => {
                        list.push(("player_leave", vec![("name", name)]))
                    }
                    Some(LogEvent::Chat { name, message }) => {
                        list.push(("chat", vec![("name", name), ("message", message)]))
                    }
                    None => {}
                }
                list.insert(0, ("log_line", vec![("line", line)]));
            }
        }
        for (event, fields) in list {
            let calls = match &self.lua {
                Some(h) => api::event_calls(h.lua(), &h.shared.borrow(), event),
                None => Vec::new(),
            };
            for call in calls {
                // 直前のハンドラで無効になった持ち主は呼ばない
                if !self.owner_alive(call.owner) {
                    continue;
                }
                let Some(table) = self.lua.as_ref().and_then(|h| {
                    let t = h.lua().create_table().ok()?;
                    for (k, v) in &fields {
                        t.set(*k, v.as_str()).ok()?;
                    }
                    Some(t)
                }) else {
                    continue;
                };
                self.invoke_event(call, table);
            }
        }
    }

    fn owner_alive(&self, owner: usize) -> bool {
        self.lua.as_ref().is_some_and(|h| {
            h.shared
                .borrow()
                .reg
                .owners
                .get(owner)
                .is_some_and(|o| o.state == State::Loaded)
        })
    }

    fn listens(&self, events: &[&str]) -> bool {
        self.lua
            .as_ref()
            .is_some_and(|h| h.shared.borrow().reg.has_listener(events))
    }

    pub(super) fn addon_tab_changed(&mut self) {
        let id = self.active_tab();
        if let TabId::Addon(i) = id
            && let Some(t) = self.addon_tab_mut(i)
        {
            t.dirty = true;
        }
        if self.listens(&["tab_change"]) {
            let name = self.tab_name(id);
            self.addons.events.push_back(Event::TabChange(name));
        }
    }

    /// 起動状態の変化を調べ、たまったイベントを配る。
    fn addon_pump(&mut self) {
        let alive = self.srv.alive();
        let known = self.multi_tab() && (alive || self.overview.data.status.is_some());
        if known {
            let now = self.running();
            match self.addons.running {
                Some(was) if was != now => {
                    self.addons
                        .events
                        .push_back(if now { Event::Start } else { Event::Stop });
                }
                None if alive => self.addons.events.push_back(Event::Start),
                _ => {}
            }
            self.addons.running = Some(now);
        }
        if self.should_quit && !self.addons.quit_fired {
            self.addons.quit_fired = true;
            self.addons.events.push_back(Event::Quit);
        }
        // 追従は購読されているときだけ。自分の子が動いている間は標準出力を使う
        if alive || !self.multi_tab() || !self.listens(LOG_EVENTS) {
            self.addons.tail = None;
            self.addons.tail_inflight = false;
        } else if self.addons.tail.is_none() {
            self.addons.tail = Some(Tail::at_end(&self.log_path()));
        }
        let mut tabs = 0;
        while let Some(ev) = self.addons.events.pop_front() {
            if matches!(ev, Event::TabChange(_)) {
                tabs += 1;
                if tabs > MAX_TAB_EVENTS {
                    continue;
                }
            }
            self.dispatch(ev);
        }
    }

    fn log_path(&self) -> PathBuf {
        self.dir.join("logs").join("latest.log")
    }

    /// イベント処理の最後に呼び、Lua から出た副作用を足す。
    pub(super) fn addon_finish(&mut self, fx: &mut Vec<ShellEffect>) {
        self.addon_pump();
        fx.append(&mut self.addons.fx);
        fx.append(&mut self.wget.fx);
    }

    pub(super) fn addon_tick(&mut self) {
        for msg in std::mem::take(&mut self.addons.deferred) {
            self.addon_message(msg);
        }
        let due = match &self.lua {
            Some(h) => {
                let mut sh = h.shared.borrow_mut();
                api::due_timers(h.lua(), &mut sh, Instant::now())
            }
            None => Vec::new(),
        };
        for call in due {
            if self.owner_alive(call.owner) {
                self.invoke_event(call, ());
            }
        }
        if let Some(tail) = &self.addons.tail
            && !self.addons.tail_inflight
        {
            let effect = ShellEffect::AddonTail {
                epoch: self.addons.epoch,
                path: self.log_path(),
                tail: tail.clone(),
            };
            self.addons.tail_inflight = true;
            self.addons.fx.push(effect);
        }
    }

    /// サーバーからの出力と、アドオンの非同期処理の結果。
    pub(super) fn addon_message(&mut self, msg: ServerMsg) {
        match msg {
            ServerMsg::Line { run, text } => {
                if run == self.srv.run && self.listens(LOG_EVENTS) {
                    self.addons.events.push_back(Event::Line(sanitize(&text)));
                }
            }
            ServerMsg::AddonTail { epoch, tail, lines } => {
                if epoch != self.addons.epoch || self.addons.tail.is_none() {
                    return;
                }
                self.addons.tail = Some(tail);
                self.addons.tail_inflight = false;
                for l in lines {
                    self.addons.events.push_back(Event::Line(sanitize(&l)));
                }
            }
            ServerMsg::AddonHttp { epoch, id, res } => {
                if let Some(call) = self.pending_call(epoch, id)
                    && let Some(v) = self
                        .lua
                        .as_ref()
                        .and_then(|h| api::http_value(h.lua(), &res).ok())
                {
                    self.invoke_event(call, v);
                }
            }
            ServerMsg::AddonInstall(done) => self.install_done(*done),
            ServerMsg::Wget { id, msg } => self.wget_message(id, *msg),
            ServerMsg::AddonEdit { epoch, id, res } => {
                if let Some(call) = self.pending_call(epoch, id) {
                    let (ok, err) = match res {
                        Ok(()) => (true, None),
                        Err(e) => (false, Some(e)),
                    };
                    self.with_lua(|h| {
                        h.invoke(call, false, (ok, err));
                    });
                }
            }
            ServerMsg::AddonExec { epoch, id, res } => {
                if let Some(call) = self.pending_call(epoch, id)
                    && let Some(v) = self
                        .lua
                        .as_ref()
                        .and_then(|h| api::exec_value(h.lua(), &res).ok())
                {
                    self.invoke_event(call, v);
                }
            }
            _ => {}
        }
    }

    fn pending_call(&mut self, epoch: u64, id: u64) -> Option<Call> {
        if epoch != self.addons.epoch {
            return None;
        }
        let h = self.lua.as_ref()?;
        let mut sh = h.shared.borrow_mut();
        api::take_pending(h.lua(), &mut sh, id)
    }

    // ---------- タブ ----------

    /// 描画の直前に呼ぶ。開いた・大きさが変わった・`refresh` のときだけ `render` する。
    pub fn prepare_addon_tab(&mut self, width: u16, height: u16) {
        let TabId::Addon(i) = self.active_tab() else {
            return;
        };
        let Some(t) = self.addon_tab_mut(i) else {
            return;
        };
        if !t.dirty && t.size == (width, height) {
            return;
        }
        t.dirty = false;
        t.size = (width, height);
        let reg = t.reg;
        let call = self
            .lua
            .as_ref()
            .and_then(|h| api::tab_call(h.lua(), &h.shared.borrow(), reg, TabFn::Render));
        let Some(call) = call else {
            return;
        };
        let rows = self.with_lua(|h| {
            let ctx = h.lua().create_table().ok()?;
            ctx.set("width", width).ok()?;
            ctx.set("height", height).ok()?;
            let ret: MultiValue = h.invoke(call, true, ctx)?;
            match ret.into_iter().next() {
                Some(mlua::Value::Table(t)) => api::parse_rows(&t).ok(),
                _ => Some(Vec::new()),
            }
        });
        if let Some(t) = self.addons.tabs.iter_mut().find(|t| t.reg == reg) {
            t.rows = rows.flatten().unwrap_or_else(|| {
                vec![vec![Piece {
                    text: crate::t!("addon.render_failed"),
                    fg: Some("red".into()),
                    bold: false,
                }]]
            });
        }
    }

    /// タブが使わなかったキーを `on_key` に渡す。
    pub(super) fn addon_key(&mut self, key: KeyEvent, count: Option<usize>) {
        let TabId::Addon(i) = self.active_tab() else {
            return;
        };
        let Some((reg, row)) = self.addon_tab(i).map(|t| {
            let row = (!t.rows.is_empty()).then(|| t.cursor.min(t.rows.len() - 1) + 1);
            (t.reg, row)
        }) else {
            return;
        };
        let call = self
            .lua
            .as_ref()
            .and_then(|h| api::tab_call(h.lua(), &h.shared.borrow(), reg, TabFn::OnKey));
        if let Some(call) = call {
            let name = notation_seq(&[Key::from_event(key)]);
            self.with_lua(|h| {
                let ctx = h.lua().create_table().ok()?;
                ctx.set("row", row).ok()?;
                ctx.set("count", count).ok()?;
                h.invoke(call, false, (name, ctx));
                Some(())
            });
        }
    }

    pub(super) fn addon_unhandled(&mut self) {
        if let TabId::Addon(i) = self.active_tab()
            && let Some((k, count)) = self.addon_tab_mut(i).and_then(|t| t.unhandled.take())
        {
            self.addon_key(k, count);
        }
    }

    // ---------- 確認・入力 ----------

    /// いま出すべき確認・入力の種類。いったん出した長い確認は、後から来たものに譲らない。
    fn prompt_kind(&self) -> Option<PromptKind> {
        let wget = match &self.wget.job {
            Some(a) => match &a.phase {
                Phase::Confirm { shown, .. } => Some(shown.is_some()),
                _ => None,
            },
            None => None,
        };
        let install = self.addons.installs.front().map(|p| p.shown.is_some());
        Some(if wget == Some(true) {
            PromptKind::Wget
        } else if install == Some(true) {
            PromptKind::Install
        } else if self.wget.input.is_some() {
            PromptKind::WgetInput
        } else if !self.addons.prompts.is_empty() {
            PromptKind::Lua
        } else if install.is_some() {
            PromptKind::Install
        } else if wget.is_some() {
            PromptKind::Wget
        } else {
            return None;
        })
    }

    /// 確認や入力が残っているか。
    pub(super) fn prompt_pending(&self) -> bool {
        self.prompt_kind().is_some()
    }

    /// いま表示している確認・入力。他の入力中は後回し。
    pub fn addon_prompt_active(&mut self) -> Option<Prompt> {
        let kind = self.prompt_kind()?;
        if self.quit_confirm
            || self.popup.is_some()
            || self.mclogs_confirm_text().is_some()
            || self.raw_state()
        {
            return None;
        }
        let boxed = |message: String, question: String, shown| Prompt {
            id: 0,
            message,
            input: None,
            question: Some(question),
            shown,
        };
        match kind {
            PromptKind::Install => {
                let p = self.addons.installs.front_mut()?;
                p.shown.get_or_insert_with(Instant::now);
                let text = p.plan.summary().join("\n");
                Some(boxed(text, crate::t!("install.question"), p.shown))
            }
            PromptKind::Wget => {
                let a = self.wget.job.as_mut()?;
                let Phase::Confirm { plan, shown } = &mut a.phase else {
                    return None;
                };
                shown.get_or_insert_with(Instant::now);
                Some(boxed(plan.text.clone(), crate::t!("wget.question"), *shown))
            }
            PromptKind::WgetInput => Some(Prompt {
                id: 0,
                message: crate::t!("wget.input"),
                input: self.wget.input.clone(),
                question: None,
                shown: None,
            }),
            PromptKind::Lua => {
                let p = self.addons.prompts.front_mut()?;
                p.shown.get_or_insert_with(Instant::now);
                Some(p.clone())
            }
        }
    }

    fn answer_install(&mut self, key: KeyEvent) {
        let guard = self.addons.installs.front().and_then(|p| p.shown);
        if guard.is_none_or(|t| t.elapsed() < CONFIRM_GUARD) {
            return;
        }
        let Some(p) = self.addons.installs.pop_front() else {
            return;
        };
        let yes = matches!(key.code, KeyCode::Char('y' | 'Y'))
            && !key.modifiers.contains(KeyModifiers::CONTROL);
        match self.installer() {
            Some(i) if yes => {
                self.set_message(crate::t!("install.installing"), false);
                self.start_job(Job::Apply(i, p.plan));
            }
            _ => self.set_message(crate::t!("install.cancelled"), false),
        }
    }

    fn installer(&self) -> Option<Installer> {
        Some(Installer {
            addons_dir: self.addons.dir.clone()?,
            base: self.addon_base.clone(),
            offline: self.offline,
        })
    }

    fn start_job(&mut self, job: Job) {
        self.addons.jobs += 1;
        self.addons
            .fx
            .push(ShellEffect::AddonInstall(Box::new(job)));
    }

    fn install_done(&mut self, done: Done) {
        self.addons.jobs = self.addons.jobs.saturating_sub(1);
        match done {
            Done::Planned(list) => {
                if list.is_empty() {
                    self.set_message(crate::t!("install.err.none"), false);
                }
                for o in list {
                    if let Some((msg, err)) = o.message() {
                        self.log_message(msg.clone(), err);
                        self.set_message(msg, err);
                    } else if let Outcome::Ready(plan) = o {
                        self.addons
                            .installs
                            .push_back(PendingInstall { plan, shown: None });
                    }
                }
            }
            Done::Applied(Err(e)) => {
                self.log_message(e.clone(), true);
                self.set_message(e, true);
            }
            Done::Applied(Ok(a)) => {
                // Lua を作り直して読み込む (有効・無効は名前で引き継がれる)
                self.source();
                let mut msg = a.message();
                let mut err = false;
                if let Some(o) = self.owners().iter().find(|o| o.name == a.name) {
                    match o.state {
                        State::Disabled => msg.push_str(&crate::t!("install.still_disabled")),
                        State::Failed => {
                            err = true;
                            msg = format!("{msg} / {}", o.error.clone().unwrap_or_default());
                        }
                        _ => {}
                    }
                }
                self.log_message(msg.clone(), err);
                self.set_message(msg, err);
            }
        }
    }

    fn install_command(&mut self, verb: &str, arg: Option<&str>) {
        if self.addons.jobs > 0 || !self.addons.installs.is_empty() {
            self.set_message(crate::t!("install.busy"), true);
            return;
        }
        let Some(installer) = self.installer() else {
            self.set_message(crate::t!("addon.none"), true);
            return;
        };
        let job = match (verb, arg) {
            ("install", Some(s)) => match install::parse_source(s, false) {
                Ok(src) => Job::Install(installer, src),
                Err(e) => {
                    self.log_message(e.clone(), true);
                    self.set_message(e, true);
                    return;
                }
            },
            ("update", name) => Job::Update(installer, name.map(str::to_string)),
            _ => {
                self.set_message(crate::t!("addon.usage"), true);
                return;
            }
        };
        self.set_message(crate::t!("install.fetching"), false);
        self.start_job(job);
    }

    /// `:addon …` の Tab 補完。同じ結果でもう一度押すと次の候補にする。
    pub(super) fn complete_command(&mut self, input: &str) -> Option<String> {
        if let Some((last, list, i)) = &mut self.addons.completion
            && last == input
        {
            *i = (*i + 1) % list.len();
            last.clone_from(&list[*i]);
            return Some(last.clone());
        }
        if let Some(rest) = input.strip_prefix("wget ") {
            let list = self.wget_candidates(rest);
            let first = list.first()?.clone();
            // 1 つだけなら、次の Tab で中へ進めるようにする
            self.addons.completion = (list.len() > 1).then(|| (first.clone(), list, 0));
            return Some(first);
        }
        if let Some(part) = input.strip_prefix("lang ") {
            let list: Vec<String> = self
                .lang_candidates(part)
                .into_iter()
                .map(|c| format!("lang {c}"))
                .collect();
            let first = list.first()?.clone();
            self.addons.completion = Some((first.clone(), list, 0));
            return Some(first);
        }
        let rest = input.strip_prefix("addon ")?;
        let (head, part, words): (String, &str, Vec<String>) = match rest.split_once(' ') {
            None => (
                "addon ".into(),
                rest,
                ["install", "update", "enable", "disable", "new", "reload"]
                    .map(String::from)
                    .to_vec(),
            ),
            Some((verb, part)) => {
                let words = match verb {
                    "install" => install::bundled_names()
                        .iter()
                        .map(|s| s.to_string())
                        .collect(),
                    "update" => self
                        .installer()
                        .map(|i| i.installed().into_iter().map(|a| a.0).collect())
                        .unwrap_or_default(),
                    "enable" | "disable" => self.owners().into_iter().map(|o| o.name).collect(),
                    _ => Vec::new(),
                };
                (format!("addon {verb} "), part, words)
            }
        };
        let list: Vec<String> = words
            .iter()
            .filter(|w| w.starts_with(part))
            .map(|w| format!("{head}{w}"))
            .collect();
        let first = list.first()?.clone();
        // 1 つに決まる操作名の後には、続きを打てるように空白を付ける
        if list.len() == 1 && head == "addon " {
            self.addons.completion = None;
            return Some(format!("{first} "));
        }
        self.addons.completion = Some((first.clone(), list, 0));
        Some(first)
    }

    pub(super) fn addon_prompt_key(&mut self, key: KeyEvent) {
        let typing = self
            .addon_prompt_active()
            .is_some_and(|p| p.input.is_some());
        // 枠に収まらない確認は j / k でスクロールする
        if !typing && self.box_scroll.key(key.code) {
            return;
        }
        self.box_scroll = Default::default();
        match self.prompt_kind() {
            Some(PromptKind::Install) => return self.answer_install(key),
            Some(PromptKind::Wget) => {
                let shown = match &self.wget.job {
                    Some(a) => match a.phase {
                        Phase::Confirm { shown, .. } => shown,
                        _ => None,
                    },
                    None => None,
                };
                if shown.is_some_and(|t| t.elapsed() >= CONFIRM_GUARD) {
                    self.wget_answer(key);
                }
                return;
            }
            Some(PromptKind::WgetInput) => return self.wget_input_key(key),
            _ => {}
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(p) = self.addons.prompts.front_mut() else {
            return;
        };
        if p.input.is_none() && p.shown.is_none_or(|t| t.elapsed() < CONFIRM_GUARD) {
            return;
        }
        let cancel = key.code == KeyCode::Esc || (ctrl && key.code == KeyCode::Char('c'));
        let answer: Option<Result<bool, String>> = match &mut p.input {
            None => Some(Ok(matches!(key.code, KeyCode::Char('y' | 'Y')) && !ctrl)),
            Some(text) => match key.code {
                _ if cancel => None,
                KeyCode::Enter => Some(Err(std::mem::take(text))),
                KeyCode::Backspace => {
                    text.pop();
                    return;
                }
                KeyCode::Char(c) if !ctrl => {
                    text.push(c);
                    return;
                }
                _ => return,
            },
        };
        let Some(p) = self.addons.prompts.pop_front() else {
            return;
        };
        let epoch = self.addons.epoch;
        let Some(call) = self.pending_call(epoch, p.id) else {
            return;
        };
        let value = self.lua.as_ref().and_then(|h| match &answer {
            Some(Ok(b)) => Some(mlua::Value::Boolean(*b)),
            Some(Err(s)) => h.lua().create_string(s).ok().map(mlua::Value::String),
            None => Some(mlua::Value::Nil),
        });
        if let Some(v) = value {
            self.with_lua(|h| {
                h.invoke(call, false, v);
            });
        }
    }

    // ---------- コマンド ----------

    /// アドオン関係の `:` コマンド。扱ったら Some。
    pub(super) fn addon_command(&mut self, cmd: &str) -> Option<Vec<ShellEffect>> {
        let (name, args) = match cmd.split_once(char::is_whitespace) {
            Some((n, a)) => (n, a.trim()),
            None => (cmd, ""),
        };
        match name {
            "addons" => self.show_addons(0),
            "addon" => self.manage_addon(args),
            _ => {
                let call = self
                    .lua
                    .as_ref()
                    .and_then(|h| api::command_call(h.lua(), &h.shared.borrow(), name))?;
                let args = args.to_string();
                self.with_lua(|h| {
                    h.invoke(call, false, args);
                });
            }
        }
        Some(Vec::new())
    }

    fn owners(&self) -> Vec<api::Owner> {
        self.lua
            .as_ref()
            .map(|h| h.shared.borrow().reg.owners[1..].to_vec())
            .unwrap_or_default()
    }

    fn manage_addon(&mut self, args: &str) {
        let mut it = args.split_whitespace();
        let (verb, name) = (it.next().unwrap_or(""), it.next());
        if !matches!(
            verb,
            "new" | "enable" | "disable" | "reload" | "install" | "update"
        ) {
            self.set_message(crate::t!("addon.usage"), true);
            return;
        }
        let Some(dir) = self.addons.dir.clone() else {
            self.set_message(crate::t!("addon.none"), true);
            return;
        };
        match (verb, name) {
            ("install" | "update", n) if it.next().is_none() => self.install_command(verb, n),
            ("reload", _) => {
                self.source();
                self.set_message(crate::t!("addon.reloaded"), false);
            }
            ("new", Some(n)) => match addon::create_template(&dir, n) {
                Ok(p) => {
                    self.source();
                    self.set_message(crate::t!("addon.created", path = p.display()), false);
                }
                Err(e) => self.set_message(e, true),
            },
            ("enable" | "disable", Some(n)) => {
                if !self.owners().iter().any(|o| o.name == n) {
                    self.set_message(crate::t!("addon.unknown", name = sanitize(n)), true);
                    return;
                }
                self.set_enabled(n, verb == "enable");
            }
            _ => self.set_message(crate::t!("addon.usage"), true),
        }
    }

    fn set_enabled(&mut self, name: &str, on: bool) {
        if on {
            self.addons.disabled.remove(name);
            self.addons.session_disabled.remove(name);
        } else {
            self.addons.disabled.insert(name.to_string());
        }
        let saved = self
            .addons
            .state_dir
            .as_deref()
            .map(|d| addon::save_disabled(d, &self.addons.disabled));
        self.source();
        match saved {
            Some(Err(e)) => self.set_message(crate::t!("addon.save_failed", e = e), true),
            _ => self.set_message(
                if on {
                    crate::t!("addon.enabled", name = name)
                } else {
                    crate::t!("addon.disabled", name = name)
                },
                false,
            ),
        }
    }

    // ---------- :addons ----------

    pub fn show_addons(&mut self, cursor: usize) {
        let owners = self.owners();
        let cursor = cursor.min(owners.len().saturating_sub(1));
        let mut lines: Vec<String> = owners
            .iter()
            .enumerate()
            .map(|(i, o)| {
                let mark = if i == cursor { '>' } else { ' ' };
                let err = o
                    .error
                    .as_ref()
                    .map(|e| format!("  {e}"))
                    .unwrap_or_default();
                let from = install::read_record(&o.dir)
                    .map(|r| format!("  {}", r.label()))
                    .unwrap_or_default();
                format!(
                    " {mark} {:<18} {:<8} {}{from}{err}",
                    o.name,
                    o.version,
                    state_label(&o.state)
                )
            })
            .collect();
        if lines.is_empty() {
            lines.push(format!(" {}", crate::t!("addon.none")));
        }
        lines.push(String::new());
        lines.push(format!("\u{1}{}", crate::t!("addon.popup_keys")));
        self.popup = Some(Popup {
            title: crate::t!("addon.popup_title"),
            lines,
            scroll: cursor.saturating_sub(8),
            kind: PopupKind::Addons,
            cursor,
            pending_d: false,
        });
    }

    pub(super) fn addons_popup_key(&mut self, key: KeyEvent) {
        let owners = self.owners();
        let Some(cur) = self.popup.as_ref().map(|p| p.cursor) else {
            return;
        };
        let last = owners.len().saturating_sub(1);
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => self.show_addons((cur + 1).min(last)),
            KeyCode::Char('k') | KeyCode::Up => self.show_addons(cur.saturating_sub(1)),
            KeyCode::Char('g') | KeyCode::Home => self.show_addons(0),
            KeyCode::Char('G') | KeyCode::End => self.show_addons(last),
            KeyCode::Char(' ') => {
                if let Some(o) = owners.get(cur) {
                    let on = matches!(o.state, State::Disabled | State::AutoDisabled);
                    self.set_enabled(&o.name, on);
                    self.show_addons(cur);
                }
            }
            KeyCode::Char('r') => {
                self.source();
                self.show_addons(cur);
            }
            KeyCode::Enter => {
                if !owners.is_empty() {
                    self.show_addon_details(cur + 1);
                }
            }
            _ => self.popup = None,
        }
    }

    fn show_addon_details(&mut self, idx: usize) {
        let Some(h) = &self.lua else {
            return;
        };
        let sh = h.shared.borrow();
        let Some(o) = sh.reg.owners.get(idx) else {
            return;
        };
        let none = || "-".to_string();
        let join = |v: Vec<String>| if v.is_empty() { none() } else { v.join(", ") };
        let mut keys: Vec<String> = sh
            .reg
            .keys
            .iter()
            .filter(|k| k.0 == idx)
            .map(|k| format!("{} ({})", notation_seq(&k.2), k.1))
            .collect();
        keys.sort();
        let commands = sh.reg.commands.iter().filter(|c| c.owner == idx);
        let events = sh.reg.events.iter().filter(|c| c.owner == idx);
        let tabs = sh.reg.tabs.iter().filter(|c| c.owner == idx);
        let row = |k: &str, v: String| format!("  {}: {v}", crate::i18n::tr(k));
        let lines = vec![
            format!("  {}", o.description),
            row("addon.d.version", o.version.clone()),
            row("addon.d.author", o.author.clone()),
            row("addon.d.state", state_label(&o.state)),
            row("addon.d.error", o.error.clone().unwrap_or_else(none)),
            row(
                "addon.d.commands",
                join(commands.map(|c| format!(":{}", c.name)).collect()),
            ),
            row("addon.d.keys", join(keys)),
            row(
                "addon.d.events",
                join(events.map(|e| e.event.clone()).collect()),
            ),
            row(
                "addon.d.tabs",
                join(tabs.map(|t| t.title.clone()).collect()),
            ),
            row("addon.d.dir", o.dir.display().to_string()),
        ];
        let title = format!(" {} ", o.name);
        drop(sh);
        self.popup = Some(Popup {
            title,
            lines,
            scroll: 0,
            kind: PopupKind::Text,
            cursor: 0,
            pending_d: false,
        });
    }

    /// ヘルプに載せるアドオンのコマンド。
    pub(super) fn addon_help(&self) -> Vec<String> {
        let Some(h) = &self.lua else {
            return Vec::new();
        };
        let sh = h.shared.borrow();
        sh.reg
            .commands
            .iter()
            .map(|c| {
                format!(
                    "  {:<27} {} ({})",
                    format!(":{}", c.name),
                    c.desc,
                    sh.reg.owners[c.owner].name
                )
            })
            .collect()
    }

    /// `:keymaps` でのキー割り当ての表示。
    pub(super) fn target_label(&self, t: usize) -> String {
        let owner = self.lua.as_ref().and_then(|h| {
            let sh = h.shared.borrow();
            let o = *sh.reg.handler_owner.get(&t)?;
            (o != 0).then(|| sh.reg.owners[o].name.clone())
        });
        match owner {
            Some(n) => format!("<Lua #{t}> ({n})"),
            None => format!("<Lua #{t}>"),
        }
    }
}
