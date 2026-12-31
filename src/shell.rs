//! タブ全体の状態とキー処理。端末に依存しないのでテストできる。
//!
//! MOD タブは従来の `App` をそのまま使う。それ以外のタブは `Pane` を実装した構造体。

use std::path::PathBuf;

mod addons;
mod keys;
mod lang;
mod luacfg;
mod mclogs_ui;
mod sdui;
mod wget;
pub use addons::{AddonTab, Addons, Prompt};
pub use keys::{Popup, PopupKind, expand_template};
pub use sdui::SdState;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{App, Effect, Mode, Options};
use crate::event::AppEvent;
use crate::mods::Loader;
use crate::server::{DirMode, ServerInfo, detect};
use crate::tabs::config::ConfigTab;
use crate::tabs::logview::LogsTab;
use crate::tabs::modrinth::ModrinthTab;
use crate::tabs::overview::OverviewTab;
use crate::tabs::players::PlayersTab;
use crate::tabs::server::{ServerMsg, ServerTab};
use crate::tabs::settings::SettingsTab;
use crate::tabs::worlds::WorldsTab;
use crate::tabs::{DrawCtx, Out, Pane, Sender, ShellEffect, TabId};

/// 非 MOD タブのコマンドライン入力。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputKind {
    Command,
    Search { forward: bool },
}

#[derive(Debug, Clone)]
pub struct InputState {
    pub kind: InputKind,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct ShellMessage {
    pub text: String,
    pub error: bool,
}

/// サーバーの種類・構成に合わせてタブを決める。
pub fn tabs_for(dir: &std::path::Path, server: &ServerInfo) -> Vec<TabId> {
    let has_plugins = server.kind.is_plugin_server() || dir.join("plugins").is_dir();
    let has_mods = dir.join("mods").is_dir() || !server.kind.is_plugin_server();
    let mut v = vec![TabId::Overview];
    if has_mods {
        v.push(TabId::Mods);
    }
    if has_plugins {
        v.push(TabId::Plugins);
    }
    v.push(TabId::Settings);
    v.push(TabId::Logs);
    v.push(TabId::Worlds);
    v.push(TabId::Players);
    v.push(TabId::Config);
    v.push(TabId::Server);
    v.push(TabId::Modrinth);
    v
}

/// グローバルなヘルプ (タブ切り替え)。
pub const GLOBAL_HELP: &[&str] = &[
    "タブ (全タブ共通)",
    "  gt / gT / Tab / Shift-Tab   次 / 前のタブ (3gt で 3 番目へ)",
    "  :tab N / :tabn / :tabp      タブを移動 (:tabfirst :tablast)",
    "  :h / F1 / ?(概要のみ)        このヘルプ",
    "  :q / :q! / :wq / :x         終了 (設定に未保存の変更があると :q は拒否)",
    "",
];

pub struct Shell {
    pub dir: PathBuf,
    pub mode: DirMode,
    pub tabs: Vec<TabId>,
    pub active: usize,
    pub mods: App,
    pub mods_dir: PathBuf,
    pub mods_missing: bool,
    /// プラグイン一覧 (`plugins/`。タブがあるときだけ使う)。
    pub plugins: App,
    pub plugins_dir: PathBuf,
    pub plugins_missing: bool,
    pub overview: OverviewTab,
    pub settings: SettingsTab,
    pub logs: LogsTab,
    pub worlds: WorldsTab,
    pub players: PlayersTab,
    pub config: ConfigTab,
    /// Modrinth の閲覧 (読み取り専用)。
    pub modrinth: ModrinthTab,
    /// サーバータブ (起動・停止・コンソール)。
    pub srv: ServerTab,
    /// 終了の確認 (サーバー起動中)。
    pub quit_confirm: bool,
    /// 停止が終わったら終了する。
    pub quit_after_stop: bool,
    pub server: ServerInfo,
    pub should_quit: bool,
    /// 非 MOD タブ用のヘルプ表示。
    pub help: bool,
    pub help_scroll: crate::wrap::BoxScroll,
    /// 確認の枠のスクロール。
    pub box_scroll: crate::wrap::BoxScroll,
    /// タブの帯の左端。
    pub tab_scroll: usize,
    /// 画面が小さすぎて何も出せていない。
    pub too_small: bool,
    pub input: Option<InputState>,
    pub count: Option<usize>,
    pub prefix: Option<char>,
    pub message: Option<ShellMessage>,
    pub tick: u64,
    /// 有効なキーマップとキー列エンジン。
    pub km: crate::keymap::Keymap,
    pub engine: crate::keymap::KeyEngine,
    /// `:keymaps` `:messages` のポップアップ。
    pub popup: Option<Popup>,
    /// 最近のメッセージ (`:messages`)。
    pub messages: Vec<(String, bool)>,
    /// Lua 設定 (読み込み後に作られる)。
    pub lua: Option<crate::lua::LuaHost>,
    pub lua_path: Option<PathBuf>,
    pub lua_explicit: bool,
    /// 言語を他のスレッドの既定にもする (main だけが立てる)。
    pub lang_global: bool,
    lang: lang::LangState,
    /// mclo.gs の API (Lua の `mclogs_api` で変えられる)。
    pub mclogs_api: String,
    /// systemd 連携と疎通確認の状態。
    pub sd: SdState,
    /// `--offline` (外部への通信をしない)。
    pub offline: bool,
    /// アップロード履歴のファイル (None なら記録しない)。
    pub history_path: Option<PathBuf>,
    /// アドオン (タブ・イベント・確認など)。
    pub addons: Addons,
    wget: wget::WgetState,
    /// アドオンの取得元の基準 URL (テストで差し替える)。
    pub addon_base: String,
    upload_confirm: Option<(String, String)>,
    upload_prompt: Option<String>,
    delete_confirm: Option<String>,
}

impl Shell {
    pub fn new(
        dir: PathBuf,
        mode: DirMode,
        cli_mc: Option<String>,
        cli_loader: Option<Loader>,
        opts: Options,
    ) -> Self {
        let (mods_dir, tabs, server) = match mode {
            DirMode::Server => {
                let server = detect(&dir);
                (dir.join("mods"), tabs_for(&dir, &server), server)
            }
            DirMode::ModsOnly => (dir.clone(), vec![TabId::Mods], ServerInfo::unknown()),
        };
        let mut mods = App::new(mods_dir.clone(), cli_mc.clone(), cli_loader, opts);
        if mode == DirMode::Server {
            mods.hint_mc = server.mc_version.clone();
            mods.hint_loader = server.kind.loader();
        }
        let sd = SdState::load(&dir);
        let plugins_dir = dir.join("plugins");
        let mut plugins = App::new(plugins_dir.clone(), cli_mc, None, opts);
        plugins.plugin = true;
        plugins.hint_mc = server.mc_version.clone();
        plugins.hint_loader = server.kind.plugin_loader();
        let plugins_missing = !plugins_dir.is_dir();
        let settings = if mode == DirMode::Server {
            SettingsTab::load(&dir)
        } else {
            SettingsTab::load(&mods_dir)
        };
        let mods_missing = mode == DirMode::Server && !mods_dir.is_dir();
        let modrinth = {
            let mut m = ModrinthTab::new();
            m.auto_load = !opts.offline;
            m.offline = opts.offline;
            m.has_mods = tabs.contains(&TabId::Mods);
            m.has_plugins = tabs.contains(&TabId::Plugins);
            m.set_defaults(server.kind.is_plugin_server());
            m
        };
        Self {
            dir,
            mode,
            tabs,
            active: 0,
            mods,
            mods_dir,
            mods_missing,
            plugins,
            plugins_dir,
            plugins_missing,
            overview: OverviewTab::new(),
            settings,
            logs: LogsTab::new(),
            worlds: WorldsTab::new(),
            players: PlayersTab::new(),
            config: ConfigTab::new(),
            modrinth,
            srv: ServerTab::new(),
            quit_confirm: false,
            quit_after_stop: false,
            server,
            should_quit: false,
            help: false,
            help_scroll: Default::default(),
            box_scroll: Default::default(),
            tab_scroll: 0,
            too_small: false,
            input: None,
            count: None,
            prefix: None,
            message: None,
            tick: 0,
            km: crate::keymap::Keymap::defaults(),
            engine: crate::keymap::KeyEngine::default(),
            popup: None,
            messages: Vec::new(),
            lua: None,
            lua_path: None,
            lua_explicit: false,
            lang_global: false,
            lang: Default::default(),
            mclogs_api: crate::mclogs::DEFAULT_API.to_string(),
            sd,
            offline: opts.offline,
            history_path: None,
            addons: Addons::default(),
            wget: Default::default(),
            addon_base: crate::addon::install::CODELOAD.into(),
            upload_confirm: None,
            upload_prompt: None,
            delete_confirm: None,
        }
    }

    pub fn multi_tab(&self) -> bool {
        self.mode == DirMode::Server
    }

    pub fn active_tab(&self) -> TabId {
        self.tabs[self.active]
    }

    /// 起動中か。自分の子プロセスがあれば確実、無ければ推定。
    pub fn running(&self) -> bool {
        self.srv.alive() || self.overview.running()
    }

    /// コマンドの送り先: 自分の子 (標準入力) > FIFO > RCON (別プロセスで起動中) > なし。
    pub fn sender(&self) -> Sender {
        if self.srv.ours().is_some() {
            Sender::Child
        } else if !self.srv.alive()
            && self.overview.running()
            && self
                .sd
                .cfg
                .fifo
                .as_deref()
                .is_some_and(crate::server::systemd::is_fifo)
        {
            Sender::Fifo
        } else if !self.srv.alive()
            && self.overview.running()
            && crate::server::rcon::settings(&self.dir).is_some()
        {
            Sender::Rcon
        } else {
            Sender::None
        }
    }

    fn out(&self) -> Out {
        let mut o = Out::new(self.dir.clone(), self.running());
        o.sender = self.sender();
        o.sd = self.sd.out();
        o
    }

    /// `Send` を送り先に応じた副作用へ置き換える。
    pub(crate) fn route(&mut self, effects: Vec<ShellEffect>) -> Vec<ShellEffect> {
        let mut v = Vec::with_capacity(effects.len());
        for e in effects {
            match e {
                ShellEffect::Send { lines } => match self.sender() {
                    Sender::Child => v.push(ShellEffect::ServerWrite { lines }),
                    Sender::Fifo => match self.sd.cfg.fifo.clone() {
                        Some(path) => v.push(ShellEffect::FifoWrite { path, lines }),
                        None => self.set_message(crate::t!("server.no_way_to_send"), true),
                    },
                    Sender::Rcon => match crate::server::rcon::settings(&self.dir) {
                        Some((port, password)) => v.push(ShellEffect::RconSend {
                            op: 0,
                            port,
                            password,
                            lines,
                        }),
                        None => self.set_message(crate::t!("server.no_way_to_send"), true),
                    },
                    Sender::None => self.set_message(crate::t!("server.no_way_to_send"), true),
                },
                e => v.push(e),
            }
        }
        v
    }

    /// 起動直後に実行する副作用。
    pub fn start(&mut self) -> Vec<ShellEffect> {
        let mut v = Vec::new();
        if self.tabs.contains(&TabId::Mods) && !self.mods_missing {
            v.push(ShellEffect::Mods(Effect::Reload));
        }
        if self.tabs.contains(&TabId::Plugins) && !self.plugins_missing {
            v.push(ShellEffect::Plugins(Effect::Reload));
        }
        if self.multi_tab() {
            v.push(ShellEffect::LoadOverview {
                generation: self.overview.generation,
                dir: self.dir.clone(),
            });
            let mut out = self.out();
            let (dir, info) = (self.dir.clone(), self.server.clone());
            self.srv.startup(&dir, &info, &mut out);
            v.extend(self.apply_out(out));
        }
        self.addon_finish(&mut v);
        v
    }

    pub fn draw_ctx(&self) -> DrawCtx {
        DrawCtx {
            server_ours: self.srv.ours(),
            java_text: self.srv.java_text(),
            java_warning: self.srv.java_warning(),
            mod_counts: self.mods.counts(),
            mods_missing: self.mods_missing,
            mods_loaded: !self.mods.progress.starts_with(&crate::t!("shell.loading")),
            plugin_counts: self.tabs.contains(&TabId::Plugins).then(|| {
                if self.plugins_missing {
                    None
                } else {
                    Some(self.plugins.counts())
                }
            }),
            sd: self.sd.view(),
            ping: self.sd.ping.clone(),
        }
    }

    /// Modrinth タブに、サーバーの MC バージョン・ローダー・導入済みのプロジェクトを渡す。
    pub fn sync_modrinth(&mut self) {
        let m = &mut self.modrinth;
        m.mc = if m.plugin {
            self.plugins.mc_display().or(self.mods.mc_display())
        } else {
            self.mods.mc_display().or(self.plugins.mc_display())
        }
        .map(String::from);
        m.mod_loader = self.mods.loader_display();
        m.plugin_loader = self.plugins.loader_display();
        let mut installed: std::collections::HashMap<
            String,
            Vec<crate::tabs::modrinth::InstalledRef>,
        > = Default::default();
        for e in self.mods.entries.iter().chain(self.plugins.entries.iter()) {
            if let Some(p) = &e.project {
                installed.entry(p.id.clone()).or_default().push(
                    crate::tabs::modrinth::InstalledRef {
                        path: e.path.clone(),
                        enabled: e.enabled,
                        version: e.version.clone(),
                    },
                );
            }
        }
        m.installed = installed;
        m.mods_dir = self.mods_dir.clone();
        m.plugins_dir = self.plugins_dir.clone();
    }

    /// MOD / プラグインの一覧から、選択中のものの Modrinth ページへ移る。
    /// 更新確認で識別できていればそのプロジェクトの詳細を、無ければ名前で検索する。
    pub fn jump_to_modrinth(&mut self) -> Vec<ShellEffect> {
        let id = self.active_tab();
        if !self.is_list_tab(id) {
            return Vec::new();
        }
        let plugin = id == TabId::Plugins;
        let (project_id, name) = match self.list_app(id).current_entry() {
            Some(e) => (e.project.as_ref().map(|p| p.id.clone()), e.name.clone()),
            None => {
                self.set_message(crate::t!("modrinth.no_selection"), true);
                return Vec::new();
            }
        };
        let Some(idx) = self.tabs.iter().position(|t| *t == TabId::Modrinth) else {
            self.set_message(crate::t!("modrinth.no_tab"), true);
            return Vec::new();
        };
        if self.modrinth.has_mods && self.modrinth.has_plugins {
            self.modrinth.plugin = plugin;
        }
        self.sync_modrinth();
        // 開いたときの自動読み込みと二重にならないよう、先に読み込み済みにする
        self.modrinth.loaded = true;
        let mut fx = self.goto_tab(idx);
        let mut out = self.out();
        match project_id {
            Some(pid) => self.modrinth.open_project(&pid, plugin, &mut out),
            None => {
                self.modrinth.search_for(&name, plugin, &mut out);
                out.info(crate::t!("modrinth.jump_search", name = name));
            }
        }
        fx.extend(self.apply_out(out));
        fx
    }

    /// `:mr <検索語>`: Modrinth タブへ移って検索する。
    fn modrinth_search(&mut self, query: &str) -> Vec<ShellEffect> {
        let Some(idx) = self.tabs.iter().position(|t| *t == TabId::Modrinth) else {
            self.set_message(crate::t!("modrinth.no_tab"), true);
            return Vec::new();
        };
        self.sync_modrinth();
        self.modrinth.query = query.to_string();
        // 開いたときの自動読み込みと二重にならないよう、先に読み込み済みにする
        self.modrinth.loaded = true;
        let mut fx = self.goto_tab(idx);
        let mut out = self.out();
        self.modrinth.begin_search(&mut out);
        fx.extend(self.apply_out(out));
        fx
    }

    fn pane_mut(&mut self, id: TabId) -> Option<&mut dyn Pane> {
        match id {
            TabId::Overview => Some(&mut self.overview),
            TabId::Settings => Some(&mut self.settings),
            TabId::Logs => Some(&mut self.logs),
            TabId::Worlds => Some(&mut self.worlds),
            TabId::Players => Some(&mut self.players),
            TabId::Config => Some(&mut self.config),
            TabId::Modrinth => {
                self.sync_modrinth();
                Some(&mut self.modrinth)
            }
            TabId::Server => Some(&mut self.srv),
            TabId::Addon(i) => self.addon_tab_mut(i).map(|t| t as &mut dyn Pane),
            TabId::Mods | TabId::Plugins => None,
        }
    }

    pub fn pane_ref(&self, id: TabId) -> Option<&dyn Pane> {
        match id {
            TabId::Overview => Some(&self.overview),
            TabId::Settings => Some(&self.settings),
            TabId::Logs => Some(&self.logs),
            TabId::Worlds => Some(&self.worlds),
            TabId::Players => Some(&self.players),
            TabId::Config => Some(&self.config),
            TabId::Modrinth => Some(&self.modrinth),
            TabId::Server => Some(&self.srv),
            TabId::Addon(i) => self.addon_tab(i).map(|t| t as &dyn Pane),
            TabId::Mods | TabId::Plugins => None,
        }
    }

    /// MOD / プラグインの一覧タブか。
    pub fn is_list_tab(&self, id: TabId) -> bool {
        matches!(id, TabId::Mods | TabId::Plugins)
    }

    pub fn list_app(&mut self, id: TabId) -> &mut App {
        if id == TabId::Plugins {
            &mut self.plugins
        } else {
            &mut self.mods
        }
    }

    fn wrap_effect(id: TabId, e: Effect) -> ShellEffect {
        if id == TabId::Plugins {
            ShellEffect::Plugins(e)
        } else {
            ShellEffect::Mods(e)
        }
    }

    pub fn set_message(&mut self, text: impl Into<String>, error: bool) {
        let text = text.into();
        let id = self.active_tab();
        if self.is_list_tab(id) {
            self.list_app(id).set_message(text, error);
        } else {
            self.message = Some(ShellMessage { text, error });
        }
    }

    fn apply_out(&mut self, out: Out) -> Vec<ShellEffect> {
        if let Some((t, e)) = out.message {
            self.log_message(t.clone(), e);
            self.set_message(t, e);
        }
        self.route(out.effects)
    }

    // ---------- タブ切り替え ----------

    pub fn goto_tab(&mut self, idx: usize) -> Vec<ShellEffect> {
        if !self.multi_tab() {
            return Vec::new();
        }
        let idx = idx.min(self.tabs.len() - 1);
        self.active = idx;
        self.count = None;
        self.prefix = None;
        self.engine.reset();
        self.input = None;
        self.message = None;
        let mut out = self.out();
        let id = self.active_tab();
        if let Some(p) = self.pane_mut(id) {
            p.on_activate(&mut out);
        }
        self.addon_tab_changed();
        self.apply_out(out)
    }

    /// `gt` / Tab。count があれば絶対位置 (1 始まり)、無ければ次。
    pub fn tab_next(&mut self, count: Option<usize>) -> Vec<ShellEffect> {
        let n = self.tabs.len();
        match count {
            Some(c) => self.goto_tab(c.saturating_sub(1)),
            None => self.goto_tab((self.active + 1) % n),
        }
    }

    /// `gT` / Shift-Tab。count 個ぶん戻る。
    pub fn tab_prev(&mut self, count: Option<usize>) -> Vec<ShellEffect> {
        let n = self.tabs.len();
        let k = count.unwrap_or(1).max(1) % n;
        self.goto_tab((self.active + n - k) % n)
    }

    /// `:tab...` コマンド。扱ったら Some。
    fn tab_command(&mut self, cmd: &str) -> Option<Vec<ShellEffect>> {
        if !cmd.starts_with("tab") || !self.multi_tab() {
            return None;
        }
        let (name, arg) = match cmd.split_once(char::is_whitespace) {
            Some((n, a)) => (n, a.trim()),
            None => (cmd, ""),
        };
        let num = |a: &str| a.parse::<usize>().ok().filter(|n| *n >= 1);
        let bad = |s: &mut Self| {
            s.set_message(crate::t!("shell.e474_invalid_argument_tab"), true);
            Vec::new()
        };
        Some(match name {
            "tab" => match num(arg) {
                Some(n) => self.goto_tab(n - 1),
                None if arg.is_empty() => {
                    self.set_message(crate::t!("shell.e471_argument_required_tab"), true);
                    Vec::new()
                }
                None => bad(self),
            },
            "tabn" | "tabnext" => {
                if arg.is_empty() {
                    self.tab_next(None)
                } else {
                    match num(arg) {
                        Some(n) => self.tab_next(Some(n)),
                        None => bad(self),
                    }
                }
            }
            "tabp" | "tabprevious" | "tabN" | "tabNext" => {
                if arg.is_empty() {
                    self.tab_prev(None)
                } else {
                    match num(arg) {
                        Some(n) => self.tab_prev(Some(n)),
                        None => bad(self),
                    }
                }
            }
            "tabfirst" | "tabfir" | "tabr" | "tabrewind" => self.goto_tab(0),
            "tabl" | "tablast" => self.goto_tab(self.tabs.len() - 1),
            _ => return None,
        })
    }

    // ---------- 終了 ----------

    /// 未保存の設定があるか。
    pub fn settings_dirty(&self) -> bool {
        self.multi_tab() && self.settings.is_dirty()
    }

    fn try_quit(&mut self) {
        if self.settings_dirty() {
            self.set_message(crate::t!("settings.e37_no_write_since"), true);
        } else if self.srv.alive() {
            if self.srv.stopping() {
                self.set_message(crate::t!("shell.waiting_for_the_server"), false);
            } else {
                self.quit_confirm = true;
                self.set_message(crate::t!("server.the_server_is_running"), false);
            }
        } else {
            self.should_quit = true;
        }
    }

    /// 終了確認への回答。
    fn quit_confirm_key(&mut self, key: KeyEvent) -> Vec<ShellEffect> {
        self.quit_confirm = false;
        if !matches!(key.code, KeyCode::Char('y' | 'Y')) {
            self.set_message(crate::t!("app.cancelled"), false);
            return Vec::new();
        }
        let mut out = self.out();
        self.srv.cancel_restart();
        if self.srv.alive() {
            if self.srv.begin_stop(&mut out) {
                self.quit_after_stop = true;
            }
        } else {
            self.should_quit = true;
        }
        self.apply_out(out)
    }

    /// 終了系・タブ系のコマンド。扱ったら Some。
    fn global_command(&mut self, cmd: &str) -> Option<Vec<ShellEffect>> {
        if let Some(v) = self.tab_command(cmd) {
            return Some(v);
        }
        if let Some(v) = self.addon_command(cmd) {
            return Some(v);
        }
        if let Some(v) = self.wget_command(cmd) {
            return Some(v);
        }
        if let Some(v) = self.lang_command(cmd) {
            return Some(v);
        }
        if !self.multi_tab() {
            return None;
        }
        match cmd {
            "source" | "so" => {
                self.source();
                Some(Vec::new())
            }
            c if c == "ping" || c.starts_with("ping ") => {
                Some(self.start_ping(Some(c[4..].trim())))
            }
            "upload" => {
                self.request_upload();
                Some(Vec::new())
            }
            c if c == "mr" || c.starts_with("mr ") => Some(self.modrinth_search(c[2..].trim())),
            "uploads" => {
                self.show_uploads(0);
                Some(Vec::new())
            }
            "keymaps" => {
                self.show_keymaps();
                Some(Vec::new())
            }
            "messages" | "mes" => {
                self.show_messages();
                Some(Vec::new())
            }
            "q" | "quit" | "qa" | "qall" => {
                self.try_quit();
                Some(Vec::new())
            }
            "q!" | "qa!" | "quit!" => {
                self.should_quit = true;
                Some(Vec::new())
            }
            "wq" | "x" | "xa" | "wqa" | "xit" | "exit" => {
                let mut out = self.out();
                let ok = !self.settings.is_dirty() || self.settings.save(&mut out);
                if ok {
                    self.should_quit = true;
                }
                Some(self.apply_out(out))
            }
            "w" | "write" if self.active_tab() == TabId::Settings => {
                let mut out = self.out();
                self.settings.save(&mut out);
                Some(self.apply_out(out))
            }
            _ => None,
        }
    }

    // ---------- イベント ----------

    pub fn handle_event(&mut self, ev: AppEvent) -> Vec<ShellEffect> {
        let mut fx = self.dispatch_event(ev);
        self.addon_finish(&mut fx);
        fx
    }

    fn dispatch_event(&mut self, ev: AppEvent) -> Vec<ShellEffect> {
        match ev {
            AppEvent::Key(k) => self.dispatch_key(k),
            AppEvent::Resize => Vec::new(),
            AppEvent::Tick => self.on_tick(),
            AppEvent::Overview { generation, msg } => {
                let is_quick = matches!(msg, crate::tabs::overview::OverviewMsg::Quick(_));
                self.overview.apply(generation, msg);
                let mut out = self.out();
                if is_quick {
                    self.overview.probe(&mut out);
                }
                self.apply_out(out)
            }
            AppEvent::Mclogs(msg) => self.on_mclogs(msg),
            AppEvent::Players { generation, msg } => {
                let mut out = self.out();
                self.players.apply(generation, msg, &mut out);
                self.apply_out(out)
            }
            AppEvent::Worlds { generation, msg } => {
                let mut out = self.out();
                self.worlds.apply(generation, msg, &mut out);
                self.apply_out(out)
            }
            AppEvent::Server(msg) => self.server_event(msg),
            AppEvent::Modrinth { generation, msg } => {
                let mut out = self.out();
                self.sync_modrinth();
                self.modrinth.apply(generation, msg, &mut out);
                let mut fx = self.apply_out(out);
                let (m, p) = self.modrinth.take_refresh();
                if m && let Some(e) = self.mods.request_reload() {
                    fx.push(ShellEffect::Mods(e));
                }
                if p && !self.plugins_missing
                    && let Some(e) = self.plugins.request_reload()
                {
                    fx.push(ShellEffect::Plugins(e));
                }
                fx
            }
            AppEvent::Config(msg) => {
                let mut out = self.out();
                self.config.apply(msg, &mut out);
                self.apply_out(out)
            }
            AppEvent::Log { generation, msg } => {
                let mut out = self.out();
                self.logs.apply(generation, msg, &mut out);
                self.apply_out(out)
            }
            AppEvent::Plugins(inner) => self
                .plugins
                .handle_event(*inner)
                .map(ShellEffect::Plugins)
                .into_iter()
                .collect(),
            other => self
                .mods
                .handle_event(other)
                .map(ShellEffect::Mods)
                .into_iter()
                .collect(),
        }
    }

    fn server_event(&mut self, msg: ServerMsg) -> Vec<ShellEffect> {
        let exited = matches!(msg, ServerMsg::Exited { run, .. } if run == self.srv.run);
        match msg {
            ServerMsg::AddonTail { .. }
            | ServerMsg::AddonHttp { .. }
            | ServerMsg::AddonExec { .. }
            | ServerMsg::AddonEdit { .. }
            | ServerMsg::AddonInstall(_)
            | ServerMsg::Wget { .. } => {
                self.addon_message(msg);
                return Vec::new();
            }
            ServerMsg::Line { run, ref text } => self.addon_message(ServerMsg::Line {
                run,
                text: text.clone(),
            }),
            _ => {}
        }
        if let Some(fx) = self.sd_message(&msg) {
            return self.route(fx);
        }
        let sd_done = matches!(msg, ServerMsg::SdDone { .. });
        let mut out = self.out();
        // 保存の完了待ち (ワールドのバックアップ) へ、出力と RCON の応答を渡す
        match &msg {
            ServerMsg::Line { run, text } if *run == self.srv.run => {
                self.worlds.on_console(text, &mut out);
            }
            ServerMsg::Rcon {
                op,
                result: Ok(list),
            } if *op != crate::completion::HELP_OP => {
                for (_, reply) in list {
                    for l in reply.lines() {
                        self.worlds.on_console(l, &mut out);
                    }
                }
            }
            ServerMsg::Rcon { op, result: Err(_) } if *op != crate::completion::HELP_OP => {
                self.worlds.on_command_failed(&mut out);
            }
            ServerMsg::Notice { .. } => {
                self.worlds.on_command_failed(&mut out);
            }
            _ => {}
        }
        self.srv.apply(msg, &mut out);
        let mut sd_fx = Vec::new();
        if sd_done {
            self.sd_after_action(&mut sd_fx);
            self.overview.probe(&mut out);
        }
        if exited {
            // 自分の子が終わった: 古い起動状態の推定を捨てて確認し直す
            self.overview.reset_status();
            self.overview.probe(&mut out);
            if self.quit_after_stop && !self.srv.alive() {
                self.should_quit = true;
            }
        }
        let mut fx = self.apply_out(out);
        fx.extend(sd_fx);
        fx
    }

    fn on_tick(&mut self) -> Vec<ShellEffect> {
        self.tick += 1;
        self.addon_tick();
        if !self.multi_tab() {
            return Vec::new();
        }
        let mut out = self.out();
        let active = self.active_tab() == TabId::Server;
        self.srv.tick(&mut out, active);
        self.worlds.tick(&mut out);
        self.players.tick(&mut out);
        if self.active_tab() == TabId::Logs {
            self.logs.tick(&mut out);
        }
        // 約 3 秒ごとに起動状態を確認する (tick は 500ms 想定)
        let mut sd_fx = Vec::new();
        if self.tick.is_multiple_of(6) {
            self.overview.probe(&mut out);
            self.sd_tick(&mut sd_fx);
        }
        let mut fx = self.apply_out(out);
        fx.extend(sd_fx);
        fx
    }

    /// 1 回のイベント処理のあとに呼ぶ (アイコンの要求など)。
    pub fn after_batch(&mut self) -> Vec<ShellEffect> {
        if self.active_tab() == TabId::Mods {
            self.mods
                .icon_request()
                .map(ShellEffect::Mods)
                .into_iter()
                .collect()
        } else {
            Vec::new()
        }
    }

    // ---------- キー ----------

    /// 従来のハンドラへ 1 キー渡す (キーマップを通した後の実処理)。
    pub(crate) fn legacy_key(&mut self, key: KeyEvent) -> Vec<ShellEffect> {
        let id = self.active_tab();
        if self.is_list_tab(id) {
            self.list_key(id, key)
        } else {
            self.pane_key(key)
        }
    }

    fn list_key(&mut self, id: TabId, key: KeyEvent) -> Vec<ShellEffect> {
        if key.code == KeyCode::Tab && self.list_app(id).mode == Mode::Command {
            let text = self.list_app(id).input.clone();
            if let Some(done) = self.complete_command(&text) {
                self.list_app(id).input = done;
            }
            return Vec::new();
        }
        if self.multi_tab() {
            let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
            let m = self.list_app(id);
            let idle = m.confirm.is_none() && !m.show_help;
            if idle && m.mode == Mode::Normal {
                match key.code {
                    KeyCode::Tab if !ctrl => {
                        m.count = None;
                        m.prefix = None;
                        return self.tab_next(None);
                    }
                    KeyCode::BackTab => {
                        m.count = None;
                        m.prefix = None;
                        return self.tab_prev(None);
                    }
                    KeyCode::Char(c @ ('t' | 'T')) if !ctrl && m.prefix == Some('g') => {
                        let count = m.count.take();
                        m.prefix = None;
                        return if c == 't' {
                            self.tab_next(count)
                        } else {
                            self.tab_prev(count)
                        };
                    }
                    KeyCode::F(1) => {
                        m.show_help = true;
                        return Vec::new();
                    }
                    _ => {}
                }
            }
            if idle && m.mode == Mode::Command && key.code == KeyCode::Enter {
                let cmd = m.input.trim().to_string();
                if let Some(v) = self.global_command(&cmd) {
                    let m = self.list_app(id);
                    m.input.clear();
                    m.mode = Mode::Normal;
                    return v;
                }
            }
        }
        if !self.multi_tab() {
            let m = self.list_app(id);
            if m.confirm.is_none() && m.mode == Mode::Command && key.code == KeyCode::Enter {
                let cmd = m.input.trim().to_string();
                if let Some(v) = self
                    .addon_command(&cmd)
                    .or_else(|| self.wget_command(&cmd))
                    .or_else(|| self.lang_command(&cmd))
                {
                    let m = self.list_app(id);
                    m.input.clear();
                    m.mode = Mode::Normal;
                    return v;
                }
            }
        }
        let mut effects = Vec::new();
        let missing = if id == TabId::Plugins {
            self.plugins_missing
        } else {
            self.mods_missing
        };
        let dir = if id == TabId::Plugins {
            self.plugins_dir.clone()
        } else {
            self.mods_dir.clone()
        };
        if let Some(e) = self.list_app(id).handle_key(key) {
            if matches!(e, Effect::Reload) && missing {
                if dir.is_dir() {
                    if id == TabId::Plugins {
                        self.plugins_missing = false;
                    } else {
                        self.mods_missing = false;
                    }
                    effects.push(Self::wrap_effect(id, e));
                } else {
                    let name = if id == TabId::Plugins {
                        "plugins"
                    } else {
                        "mods"
                    };
                    self.list_app(id).set_message(
                        crate::i18n::tr_args(
                            "shell.the_folder_does_not",
                            &[("name", (name).to_string())],
                        ),
                        true,
                    );
                }
            } else {
                effects.push(Self::wrap_effect(id, e));
            }
        }
        if self.list_app(id).should_quit {
            self.list_app(id).should_quit = false;
            self.try_quit();
        }
        effects
    }

    fn pane_key(&mut self, key: KeyEvent) -> Vec<ShellEffect> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if self.help {
            if !self.help_scroll.key(key.code) {
                self.help = false;
                self.help_scroll = Default::default();
            }
            return Vec::new();
        }
        let id = self.active_tab();
        let mut out = self.out();

        // 値の編集・ピッカーなどがキーを奪っている間
        if self.pane_mut(id).is_some_and(|p| p.captures_input()) {
            let k = if ctrl && key.code == KeyCode::Char('c') {
                KeyEvent::from(KeyCode::Esc)
            } else {
                key
            };
            if let Some(p) = self.pane_mut(id) {
                p.on_key(k, None, &mut out);
            }
            return self.apply_out(out);
        }

        if self.input.is_some() {
            return self.input_key(key, out);
        }

        if ctrl && key.code == KeyCode::Char('c') {
            self.try_quit();
            return Vec::new();
        }
        self.message = None;

        // プレフィックスの 2 文字目
        if let Some(p) = self.prefix.take() {
            let count = self.count.take();
            let effects = match (p, key.code) {
                ('g', KeyCode::Char('t')) => return self.tab_next(count),
                ('g', KeyCode::Char('T')) => return self.tab_prev(count),
                ('g', KeyCode::Char('g')) => {
                    if let Some(pn) = self.pane_mut(id) {
                        pn.goto_line(count.unwrap_or(1));
                    }
                    Vec::new()
                }
                ('Z', KeyCode::Char('Z' | 'Q')) => {
                    self.try_quit();
                    Vec::new()
                }
                ('z' | 'g', _) => {
                    if let Some(pn) = self.pane_mut(id) {
                        pn.on_prefixed(p, key, count);
                    }
                    Vec::new()
                }
                _ => Vec::new(),
            };
            return effects;
        }

        // カウント
        if let KeyCode::Char(c @ '0'..='9') = key.code
            && !ctrl
            && (c != '0' || self.count.is_some())
        {
            let d = c.to_digit(10).unwrap_or(0) as usize;
            self.count = Some(
                self.count
                    .unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(d)
                    .min(99_999_999),
            );
            return Vec::new();
        }

        let searchable = self.pane_ref(id).is_some_and(|p| p.searchable());
        match key.code {
            KeyCode::Tab if !ctrl => return self.tab_next(None),
            KeyCode::BackTab => return self.tab_prev(None),
            KeyCode::Esc => {
                self.count = None;
                // 実行中の処理の中止など (タブ側に任せる)
                if let Some(p) = self.pane_mut(id) {
                    p.on_key(key, None, &mut out);
                }
            }
            KeyCode::F(1) => self.help = true,
            KeyCode::Char('?') if !searchable && !ctrl => self.help = true,
            KeyCode::Char(c @ ('g' | 'z' | 'Z')) if !ctrl => {
                // z は横スクロールを持つタブだけ (他は 'z' を無視)
                self.prefix = Some(c);
            }
            KeyCode::Char(':') if !ctrl => {
                self.input = Some(InputState {
                    kind: InputKind::Command,
                    text: String::new(),
                });
                self.count = None;
            }
            KeyCode::Char(c @ ('/' | '?')) if !ctrl && searchable => {
                self.input = Some(InputState {
                    kind: InputKind::Search { forward: c == '/' },
                    text: String::new(),
                });
                self.count = None;
            }
            KeyCode::Char(c @ ('n' | 'N')) if !ctrl && searchable => {
                let count = self.count.take().unwrap_or(1);
                if let Some(p) = self.pane_mut(id) {
                    p.search_next(c == 'N', count, &mut out);
                }
            }
            KeyCode::Char('q') if !ctrl => {
                self.try_quit();
            }
            _ => {
                let count = self.count.take();
                if let Some(p) = self.pane_mut(id) {
                    p.on_key(key, count, &mut out);
                }
            }
        }
        self.addon_unhandled();
        self.apply_out(out)
    }

    fn input_key(&mut self, key: KeyEvent, mut out: Out) -> Vec<ShellEffect> {
        if key.code == KeyCode::Tab
            && let Some(inp) = &self.input
            && inp.kind == InputKind::Command
        {
            let text = inp.text.clone();
            if let (Some(done), Some(inp)) = (self.complete_command(&text), self.input.as_mut()) {
                inp.text = done;
            }
            return Vec::new();
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(inp) = self.input.as_mut() else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Esc => self.input = None,
            KeyCode::Char('c') if ctrl => self.input = None,
            KeyCode::Backspace => {
                if inp.text.pop().is_none() {
                    self.input = None;
                }
            }
            KeyCode::Char(c) if !ctrl => inp.text.push(c),
            KeyCode::Enter => {
                let inp = self.input.take().expect("checked above");
                return self.run_input(inp, out);
            }
            _ => {}
        }
        let _ = &mut out;
        Vec::new()
    }

    fn run_input(&mut self, inp: InputState, mut out: Out) -> Vec<ShellEffect> {
        let id = self.active_tab();
        match inp.kind {
            InputKind::Search { forward } => {
                if !inp.text.is_empty()
                    && let Some(p) = self.pane_mut(id)
                {
                    p.search(&inp.text, forward, &mut out);
                }
                self.apply_out(out)
            }
            InputKind::Command => {
                let cmd = inp.text.trim().to_string();
                if cmd.is_empty() {
                    return Vec::new();
                }
                if let Some(v) = self.global_command(&cmd) {
                    return v;
                }
                match cmd.as_str() {
                    "h" | "help" => {
                        self.help = true;
                        return Vec::new();
                    }
                    _ => {}
                }
                if let Ok(n) = cmd.parse::<usize>() {
                    if let Some(p) = self.pane_mut(id) {
                        p.goto_line(n);
                    }
                    return Vec::new();
                }
                let handled = self.pane_mut(id).is_some_and(|p| p.command(&cmd, &mut out));
                if !handled {
                    out.error(crate::i18n::tr_args(
                        "app.e492_not_an_editor",
                        &[("cmd", (cmd).to_string())],
                    ));
                }
                self.apply_out(out)
            }
        }
    }
}
