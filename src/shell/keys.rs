//! Shell のキー処理 (キーマップ・エンジン側)。
//!
//! 流れ: 生のキー → `KeyEngine` (カウント・キー列) → キーマップでアクションに解決 →
//! アクションの既定キー列 (canon) を従来のハンドラ (`legacy_key`) へ渡す。
//! 入力中 (コマンドライン・検索・値の編集・y/n の確認など) のキーは割り当てを通さず、
//! そのまま従来のハンドラへ渡す。

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{Shell, ShellEffect};
use crate::app::Mode;
use crate::keymap::Keymap;
use crate::keymap::{
    ACTIONS, Key, Step, Target, action_def, canon_keys, display_seq, notation_seq,
};
use crate::tabs::TabId;
use crate::tabs::config::Focus;

/// 画面中央に出す読み取り専用のポップアップ (`:keymaps` `:messages`)。
#[derive(Debug, Clone)]
pub struct Popup {
    pub title: String,
    pub lines: Vec<String>,
    pub scroll: usize,
    pub kind: PopupKind,
    /// アップロード履歴の選択位置。
    pub cursor: usize,
    pub pending_d: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupKind {
    Text,
    Uploads,
    Addons,
}

const MODS_NOTES: usize = 12;

const GLOBAL_COMMANDS: &[&str] = &[
    "help.cmd_tab",
    "help.cmd_keymaps",
    "help.cmd_wget",
    "help.cmd_quit",
];

impl Shell {
    // ---------- 文脈 ----------

    pub(super) fn chain_for(&mut self, id: TabId) -> Vec<&'static str> {
        let mut v: Vec<&'static str> = Vec::new();
        if self.is_list_tab(id) && matches!(self.list_app(id).mode, Mode::Visual { .. }) {
            v.push("visual");
        }
        match id {
            TabId::Overview => v.push("overview"),
            TabId::Mods => v.push("mods"),
            TabId::Plugins => {
                v.push("plugins");
                v.push("mods");
            }
            TabId::Settings => v.push("settings"),
            TabId::Logs => v.push("logs"),
            TabId::Worlds => v.push("worlds"),
            TabId::Players => v.push("players"),
            TabId::Config => {
                if self.config.focus == Focus::Viewer {
                    v.push("config.viewer");
                }
                v.push("config");
            }
            TabId::Server => v.push("server"),
            TabId::Modrinth => {
                if self.modrinth.detail.is_some() {
                    v.push("modrinth.detail");
                }
                v.push("modrinth");
            }
            TabId::Addon(_) => {}
        }
        v.push("normal");
        v.push("global");
        v
    }

    pub fn chain(&mut self) -> Vec<&'static str> {
        let id = self.active_tab();
        self.chain_for(id)
    }

    /// 入力中・確認中など、割り当てを通さずに従来のハンドラへ渡す状態か。
    pub(super) fn raw_state(&mut self) -> bool {
        let id = self.active_tab();
        if self.is_list_tab(id) {
            let m = self.list_app(id);
            m.confirm.is_some()
                || m.show_help
                || !matches!(m.mode, Mode::Normal | Mode::Visual { .. })
        } else {
            self.help
                || self.input.is_some()
                || self.pane_ref(id).is_some_and(|p| p.captures_input())
        }
    }

    // ---------- キー ----------

    pub fn handle_key(&mut self, key: KeyEvent) -> Vec<ShellEffect> {
        let mut fx = self.dispatch_key(key);
        self.addon_finish(&mut fx);
        fx
    }

    pub(super) fn dispatch_key(&mut self, key: KeyEvent) -> Vec<ShellEffect> {
        // 画面に何も出ていないときは、確認に「はい」と答えさせない
        if self.too_small && matches!(key.code, KeyCode::Char('y' | 'Y')) {
            return Vec::new();
        }
        if self.quit_confirm {
            return self.quit_confirm_key(key);
        }
        if self.upload_confirm.is_some() || self.delete_confirm.is_some() {
            return self.mclogs_confirm_key(key);
        }
        if self.addon_prompt_active().is_some() {
            self.addon_prompt_key(key);
            return Vec::new();
        }
        if self.popup.is_some() {
            if self
                .popup
                .as_ref()
                .is_some_and(|p| p.kind == PopupKind::Addons)
            {
                self.addons_popup_key(key);
                return Vec::new();
            }
            if self
                .popup
                .as_ref()
                .is_some_and(|p| p.kind == PopupKind::Uploads)
            {
                return self.uploads_popup_key(key);
            }
            self.popup_key(key);
            return Vec::new();
        }
        if self.raw_state() {
            self.engine.reset();
            let fx = self.legacy_key(key);
            self.note_message();
            return fx;
        }
        let id = self.active_tab();
        // どのキーでも前のメッセージは消える (従来と同じ)
        if self.is_list_tab(id) {
            self.list_app(id).message = None;
        } else {
            self.message = None;
        }
        let chain = self.chain_for(id);
        let count = self.engine.count;
        let steps = self.engine.feed(&self.km, &chain, Key::from_event(key));
        let mut fx = Vec::new();
        for st in steps {
            match st {
                Step::Run(t, count) => fx.extend(self.run_target(t, count)),
                Step::Unmapped => self.addon_key(key, count),
                Step::Wait => {}
            }
        }
        self.note_message();
        fx
    }

    fn run_target(&mut self, t: Target, count: Option<usize>) -> Vec<ShellEffect> {
        match t {
            Target::Action(name) => self.run_action(&name, count),
            Target::Lua(id) => self.run_lua_binding(id, count),
        }
    }

    /// アクションを実行する (カウントがあれば数字を先に渡す)。
    pub fn run_action(&mut self, name: &str, count: Option<usize>) -> Vec<ShellEffect> {
        let mut fx = Vec::new();
        if action_def(name).is_none() {
            return fx;
        }
        if name == "logs.upload" {
            self.request_upload();
            return fx;
        }
        if name == "overview.ping" {
            return self.start_ping(None);
        }
        if name == "mods.modrinth" {
            return self.jump_to_modrinth();
        }
        if let Some(n) = count {
            for ch in n.to_string().chars() {
                fx.extend(self.legacy_key(Key::plain(ch).to_event()));
            }
        }
        for k in canon_keys(name) {
            fx.extend(self.legacy_key(k.to_event()));
        }
        fx
    }

    fn popup_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(p) = self.popup.as_mut() else {
            return;
        };
        // 上限は描くときに折り返した行数で直す
        let last = usize::MAX;
        match key.code {
            KeyCode::Char('j') | KeyCode::Down if !ctrl => {
                p.scroll = p.scroll.saturating_add(1).min(last)
            }
            KeyCode::Char('k') | KeyCode::Up if !ctrl => p.scroll = p.scroll.saturating_sub(1),
            KeyCode::Char('d') if ctrl => p.scroll = p.scroll.saturating_add(10).min(last),
            KeyCode::Char('u') if ctrl => p.scroll = p.scroll.saturating_sub(10),
            KeyCode::Char('f') | KeyCode::PageDown => {
                p.scroll = p.scroll.saturating_add(20).min(last)
            }
            KeyCode::Char('b') | KeyCode::PageUp => p.scroll = p.scroll.saturating_sub(20),
            KeyCode::Char('G') | KeyCode::End => p.scroll = last,
            KeyCode::Char('g') | KeyCode::Home => p.scroll = 0,
            _ => self.popup = None,
        }
    }

    /// 表示中のメッセージが新しければ履歴 (`:messages`) に残す。
    pub fn note_message(&mut self) {
        let id = self.active_tab();
        let cur = if self.is_list_tab(id) {
            self.list_app(id)
                .message
                .as_ref()
                .map(|m| (m.text.clone(), m.error))
        } else {
            self.message.as_ref().map(|m| (m.text.clone(), m.error))
        };
        if let Some((t, e)) = cur
            && self.messages.last().is_none_or(|(lt, _)| *lt != t)
        {
            self.log_message(t, e);
        }
    }

    pub fn log_message(&mut self, text: String, error: bool) {
        self.messages.push((text, error));
        if self.messages.len() > 200 {
            self.messages.remove(0);
        }
    }

    // ---------- 表示 (ヒント・ヘルプ・showcmd) ----------

    pub fn showcmd(&self) -> String {
        self.engine.showcmd()
    }

    /// `{k:action}` (先頭 2 つ) / `{k1:action}` (先頭 1 つ) を有効な割り当てに置き換える。
    /// 割り当てが無いときは、続く `:ラベル` ごと取り除く。
    pub fn expand_hint(&self, tpl: &str) -> String {
        let id = self.active_tab();
        let chain = self.chain_static(id);
        expand_template(tpl, |name, n| self.km.hint_keys(&chain, name, n))
    }

    pub fn tab_hint_text(&self) -> String {
        expand_template(&crate::t!("hint.tab_next"), |name, n| {
            self.km.hint_keys(&["global"], name, n)
        })
    }

    /// `&mut self` を要らない版 (Visual は無視)。
    fn chain_static(&self, id: TabId) -> Vec<&'static str> {
        let mut v: Vec<&'static str> = Vec::new();
        match id {
            TabId::Overview => v.push("overview"),
            TabId::Mods => v.push("mods"),
            TabId::Plugins => {
                v.push("plugins");
                v.push("mods");
            }
            TabId::Settings => v.push("settings"),
            TabId::Logs => v.push("logs"),
            TabId::Worlds => v.push("worlds"),
            TabId::Players => v.push("players"),
            TabId::Config => {
                if self.config.focus == Focus::Viewer {
                    v.push("config.viewer");
                }
                v.push("config");
            }
            TabId::Server => v.push("server"),
            TabId::Modrinth => {
                if self.modrinth.detail.is_some() {
                    v.push("modrinth.detail");
                }
                v.push("modrinth");
            }
            TabId::Addon(_) => {}
        }
        v.push("normal");
        v.push("global");
        v
    }

    /// 一覧タブ (`App`) に、キーマップを反映した表示用の文字列を渡す。
    pub fn sync_overrides(&mut self) {
        // 確認・入力の表示中はタブのヒントを出さない
        let tab_hint = if self.addon_prompt_active().is_some() {
            String::new()
        } else {
            self.tab_hint_text()
        };
        let showcmd = self.engine.showcmd();
        for id in [TabId::Mods, TabId::Plugins] {
            let hint = self.expand_hint(&crate::t!("hint.mods"));
            let help = if self.is_list_tab(id) && self.list_app(id).show_help {
                Some(self.help_lines_for(id))
            } else {
                None
            };
            let active = id == self.active_tab();
            let app = self.list_app(id);
            app.hint_override = Some(hint);
            app.tab_hint_text = tab_hint.clone();
            app.help_text = help;
            app.showcmd_override = active.then(|| showcmd.clone());
        }
    }

    pub fn help_lines(&mut self) -> Vec<String> {
        let id = self.active_tab();
        self.help_lines_for(id)
    }

    fn help_lines_for(&mut self, id: TabId) -> Vec<String> {
        let chain = self.chain_for(id);
        let addon_help = self.addon_help();
        let km = &self.km;
        let keys = |name: &str, n: usize| km.hint_keys(&chain, name, n);
        let mut out: Vec<String> = Vec::new();
        out.push(crate::t!("help.tabs_title"));
        out.push(format!(
            "  {:<27} {}",
            format!(
                "{} / {}",
                or_dash(keys("tab.next", 1)),
                or_dash(keys("tab.prev", 1))
            ),
            crate::t!("help.tab_next_prev")
        ));
        out.push(format!(
            "  {:<27} {}",
            crate::t!("help.help_keys", key = or_dash(keys("help", 1))),
            crate::t!("help.help")
        ));
        out.extend(GLOBAL_COMMANDS.iter().map(|id| crate::i18n::tr(id)));
        out.push(crate::t!("help.cmd_lang"));
        out.push(crate::t!("help.cmd_addons"));
        out.extend(addon_help);
        out.push(String::new());
        // 有効なキー割り当て
        out.extend(key_lines(km, &chain));
        // タブごとの補足 (コマンドなど)
        match id {
            TabId::Mods | TabId::Plugins => {
                out.push(if id == TabId::Mods {
                    "MOD".into()
                } else {
                    crate::t!("help.plugins_heading")
                });
                out.extend((0..MODS_NOTES).map(|n| crate::i18n::tr(&format!("help.mods.{n}"))));
            }
            _ => {
                if let Some(p) = self.pane_ref(id) {
                    out.extend(p.help_lines());
                }
            }
        }
        out.push(String::new());
        out.push(crate::t!("help.close"));
        out
    }

    // ---------- :keymaps / :messages ----------

    pub fn show_keymaps(&mut self) {
        let id = self.active_tab();
        let chain = self.chain_for(id);
        let mut lines = Vec::new();
        for ctx in &chain {
            lines.push(format!("[{ctx}]"));
            for (seq, t) in self.km.list(ctx) {
                let rhs = match &t {
                    Target::Action(n) => match action_def(n) {
                        Some(d) => format!("{n}  {}", crate::i18n::action_desc(d)),
                        None => n.clone(),
                    },
                    Target::Lua(i) => self.target_label(*i),
                };
                lines.push(format!("  {:<18} {rhs}", notation_seq(&seq)));
            }
            lines.push(String::new());
        }
        lines.push(format!("<leader> = {}", self.km.leader.notation()));
        self.popup = Some(Popup {
            title: crate::t!("popup.keymaps", tab = self.tab_label(id)),
            lines,
            scroll: 0,
            kind: PopupKind::Text,
            cursor: 0,
            pending_d: false,
        });
    }

    pub fn show_messages(&mut self) {
        let mut lines: Vec<String> = self
            .messages
            .iter()
            .map(|(t, e)| {
                format!(
                    "{}{t}",
                    if *e {
                        crate::t!("popup.error_prefix")
                    } else {
                        String::new()
                    }
                )
            })
            .collect();
        // 一覧タブで下の行に出る、選択中の項目のエラーや不足している依存
        let id = self.active_tab();
        if self.is_list_tab(id)
            && let Some(e) = self.list_app(id).current_entry()
        {
            if let crate::api::UpdateStatus::Error(m) = &e.update {
                lines.push(format!("{}: {m}", e.name));
            }
            if !e.missing_deps.is_empty() {
                let deps = e.missing_deps.join(", ");
                lines.push(format!(
                    "{}: {}",
                    e.name,
                    crate::i18n::tr_args("ui.missing_deps_2", &[("0", deps)])
                ));
            }
        }
        if lines.is_empty() {
            lines.push(crate::t!("popup.no_messages"));
        }
        // 末尾を見せる (描くときに上限まで戻す)
        let scroll = usize::MAX;
        self.popup = Some(Popup {
            title: crate::t!("popup.messages"),
            lines,
            scroll,
            kind: PopupKind::Text,
            cursor: 0,
            pending_d: false,
        });
    }
}

fn or_dash(s: String) -> String {
    if s.is_empty() { "-".into() } else { s }
}

/// 文脈の並びで有効なキー割り当ての一覧。
fn key_lines(km: &Keymap, chain: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    let mut last_ctx = "";
    for d in ACTIONS {
        if !chain.contains(&d.ctx) || seen.contains(&d.name) || d.name.starts_with("tab.") {
            continue;
        }
        let b = km.bindings(chain, d.name);
        if b.is_empty() {
            continue;
        }
        seen.push(d.name);
        if d.ctx != last_ctx {
            last_ctx = d.ctx;
            out.push(crate::i18n::tr(&format!("ctx.{}", d.ctx)));
        }
        let ks = b
            .iter()
            .map(|s| display_seq(s))
            .collect::<Vec<_>>()
            .join(" / ");
        out.push(format!("  {ks:<27} {}", crate::i18n::action_desc(d)));
    }
    out
}

/// 一覧を単体で描くとき (`ui::draw`) の既定のヘルプ。
pub(crate) fn default_mods_help() -> Vec<String> {
    let mut out = key_lines(&Keymap::defaults(), MODS_CHAIN);
    out.push(String::new());
    out.push(crate::t!("help.close"));
    out
}

/// 同じく既定のヒント。
pub(crate) fn default_mods_hint() -> String {
    let km = Keymap::defaults();
    expand_template(&crate::t!("hint.mods"), |name, n| {
        km.hint_keys(MODS_CHAIN, name, n)
    })
}

const MODS_CHAIN: &[&str] = &["mods", "normal", "global"];

/// `{k:name}` / `{k1:name}` を展開する。キーが無いときは続く `:ラベル` も取り除く。
pub fn expand_template(tpl: &str, keys: impl Fn(&str, usize) -> String) -> String {
    let mut out = String::new();
    let mut rest = tpl;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let Some(j) = rest[i..].find('}') else {
            out.push_str(&rest[i..]);
            return out;
        };
        let tok = &rest[i + 1..i + j];
        rest = &rest[i + j + 1..];
        let (n, name) = match tok.split_once(':') {
            Some(("k", n)) => (2, n),
            Some(("k1", n)) => (1, n),
            _ => {
                out.push('{');
                out.push_str(tok);
                out.push('}');
                continue;
            }
        };
        let k = keys(name, n);
        if k.is_empty() {
            // ":ラベル" を次の空白まで捨てる
            if let Some(r) = rest.strip_prefix(':') {
                let end = r.find(' ').map_or(r.len(), |p| p + 1);
                rest = &r[end..];
            }
        } else {
            out.push_str(&k);
        }
    }
    out.push_str(rest);
    out.trim_end().to_string()
}
