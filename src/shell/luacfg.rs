//! Lua 設定と Shell の接続: 読み込み・`:source`・関数の割り当ての実行。

use std::path::PathBuf;

use super::{Shell, ShellEffect};
use crate::lua::{Cmd, LuaHost};
use crate::tabs::{Sender, TabId};

pub fn tab_key(t: TabId) -> &'static str {
    match t {
        TabId::Overview => "overview",
        TabId::Mods => "mods",
        TabId::Plugins => "plugins",
        TabId::Settings => "settings",
        TabId::Logs => "logs",
        TabId::Worlds => "worlds",
        TabId::Players => "players",
        TabId::Config => "config",
        TabId::Server => "server",
        TabId::Modrinth => "modrinth",
    }
}

impl Shell {
    /// 設定ファイルを読み込む (起動時)。ファイルが無ければ既定のまま。
    pub fn load_config(&mut self, path: Option<PathBuf>, explicit: bool) {
        self.lua_path = path.clone();
        self.lua_explicit = explicit;
        self.reload_lua();
    }

    /// `:source`: キー割り当てと文字列を既定に戻してから設定を読み直す。
    pub fn source(&mut self) {
        self.reload_lua();
        if self.lua_path.is_none() {
            self.set_message(crate::t!("lua.no_config"), false);
        }
    }

    fn reload_lua(&mut self) {
        crate::i18n::install(crate::i18n::Lang::default());
        let mut host = LuaHost::new(self.lua_path.clone(), self.lua_explicit);
        host.shared.borrow_mut().tabs = self.tabs.iter().map(|t| tab_key(*t)).collect();
        host.load_file();
        self.adopt_lua(host);
    }

    /// Lua 側の状態 (キーマップ・言語・エラー) を Shell へ反映する。
    fn adopt_lua(&mut self, host: LuaHost) {
        self.pull_lua(&host);
        self.lua = Some(host);
    }

    fn pull_lua(&mut self, host: &LuaHost) {
        let (lang, errors) = {
            let mut sh = host.shared.borrow_mut();
            self.km = sh.km.clone();
            self.modrinth.base = sh
                .options
                .get("modrinth_api")
                .cloned()
                .unwrap_or_else(|| crate::api::modrinth::DEFAULT_BASE.to_string());
            self.mclogs_api = sh
                .options
                .get("mclogs_api")
                .cloned()
                .unwrap_or_else(|| crate::mclogs::DEFAULT_API.to_string());
            self.sd.lua_mcstatus = sh.options.get("mcstatus_api").cloned();
            self.sd.lua_mcsrvstat = sh.options.get("mcsrvstat_api").cloned();
            self.sd.lua_ip = sh.options.get("ip_api").cloned();
            self.srv.completion.enabled =
                sh.options.get("completion").map(String::as_str) != Some("false");
            (sh.lang.clone(), std::mem::take(&mut sh.errors))
        };
        crate::i18n::install(lang.clone());
        if self.lang_global {
            crate::i18n::install_global(lang);
        }
        self.engine.reset();
        self.report_lua_errors(errors);
    }

    fn report_lua_errors(&mut self, errors: Vec<String>) {
        if errors.is_empty() {
            return;
        }
        for e in &errors {
            self.log_message(format!("Lua: {e}"), true);
        }
        let first = errors[0].clone();
        let text = if errors.len() > 1 {
            crate::t!("lua.error_more", msg = first, more = errors.len() - 1)
        } else {
            crate::t!("lua.error", msg = first)
        };
        self.set_message(text, true);
    }

    /// キーに割り当てた Lua 関数を呼ぶ。
    pub(super) fn run_lua_binding(&mut self, id: usize, count: Option<usize>) -> Vec<ShellEffect> {
        let Some(mut host) = self.lua.take() else {
            return Vec::new();
        };
        let tab = self.active_tab();
        let selection = self.selection_names(tab);
        {
            let mut sh = host.shared.borrow_mut();
            sh.km = self.km.clone();
            sh.sender_ok = self.sender() != Sender::None;
            sh.tabs = self.tabs.iter().map(|t| tab_key(*t)).collect();
        }
        host.call(id, count, tab_key(tab), &selection);
        let queue = std::mem::take(&mut host.shared.borrow_mut().queue);
        self.pull_lua(&host);
        self.lua = Some(host);
        let mut fx = Vec::new();
        for cmd in queue {
            match cmd {
                Cmd::Send(line) => {
                    fx.extend(self.route(vec![ShellEffect::Send { lines: vec![line] }]));
                }
                Cmd::Notify(msg, err) => {
                    self.log_message(msg.clone(), err);
                    self.set_message(msg, err);
                }
                Cmd::Action(name, c) => fx.extend(self.run_action(&name, c)),
                Cmd::Tab(i) => fx.extend(self.goto_tab(i)),
            }
        }
        fx
    }

    fn selection_names(&mut self, tab: TabId) -> Vec<String> {
        if !self.is_list_tab(tab) {
            return Vec::new();
        }
        let app = self.list_app(tab);
        if app.view.is_empty() {
            return Vec::new();
        }
        let (lo, hi) = app.visual_range().unwrap_or((app.cursor, app.cursor));
        (lo..=hi)
            .filter_map(|p| app.view.get(p))
            .filter_map(|i| app.entries.get(*i))
            .map(|e| e.name.clone())
            .collect()
    }
}
