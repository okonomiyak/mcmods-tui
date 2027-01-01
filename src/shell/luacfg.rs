//! Lua 設定と Shell の接続: 読み込み・`:source`・関数の割り当ての実行。

use std::path::PathBuf;

use super::{Shell, ShellEffect};
use crate::lua::LuaHost;
use crate::tabs::TabId;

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
        TabId::Addon(_) => "addon",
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
        let base = self.lang.base();
        crate::i18n::install(crate::i18n::Lang::named(&base));
        let mut host = LuaHost::new(self.lua_path.clone(), self.lua_explicit);
        // アドオンのタブは作り直す。開いていたタブは名前で戻す
        let active = self.tab_name(self.active_tab());
        self.addons.tabs.clear();
        self.tabs.retain(|t| !matches!(t, TabId::Addon(_)));
        self.active = self.active.min(self.tabs.len() - 1);
        host.shared.borrow_mut().tabs = self.tabs.iter().map(|t| self.tab_name(*t)).collect();
        self.prepare_host(&mut host);
        {
            let mut sh = host.shared.borrow_mut();
            sh.lang.name = base;
            sh.lang_force = self.lang.force().cloned();
        }
        if let Some(p) = self.lua_path.as_deref().and_then(|p| p.parent()) {
            host.shared.borrow_mut().reg.config_dir = p.to_path_buf();
        }
        host.load_file();
        self.load_addons(&mut host);
        self.finish_lang(&mut host);
        self.engine.reset();
        self.adopt_lua(host);
        self.addons_loaded();
        if let Some(i) = self.tabs.iter().position(|t| self.tab_name(*t) == active) {
            self.active = i;
        }
    }

    /// 読み込みが終わった後の言語を確定する。自作言語はここで初めて揃う。
    fn finish_lang(&mut self, host: &mut LuaHost) {
        let mut sh = host.shared.borrow_mut();
        self.lang.lua = sh.lang_lua.take();
        // 読み込み後の mcsrv.lang() はそのまま効く
        let force = sh.lang_force.take();
        let wanted = force.clone().unwrap_or_else(|| sh.lang.name.clone());
        if wanted.is_empty() {
            return;
        }
        match sh.lang.resolve(&wanted) {
            Some(name) => sh.lang.name = name,
            None => {
                // 覚えていた言語が無くなったときは黙って ja にする
                sh.lang.name.clear();
                if force.is_some() {
                    sh.errors.push(crate::t!("lang.unknown", name = wanted));
                }
            }
        }
    }

    /// Lua 側の状態 (キーマップ・言語・エラー) を Shell へ反映する。
    fn adopt_lua(&mut self, host: LuaHost) {
        self.pull_lua(&host);
        self.lua = Some(host);
    }

    pub(super) fn pull_lua(&mut self, host: &LuaHost) {
        let (lang, errors) = {
            let mut sh = host.shared.borrow_mut();
            if self.km != sh.km {
                self.km = sh.km.clone();
                self.engine.reset();
            }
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
        let tab = self.tab_name(self.active_tab());
        let selection = self.selection_names(self.active_tab());
        self.with_lua(|host| host.call(id, count, &tab, &selection));
        Vec::new()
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
