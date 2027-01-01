//! `:lang`: 表示の言語の一覧と切り替え。
//!
//! 優先順: `--lang` > init.lua の `mcsrv.lang()` > 前に `:lang` で選んだもの > ja。
//! `:lang` はその起動の間はいつでも効く。OS のロケールは見ない。

use std::path::PathBuf;

use super::keys::{Popup, PopupKind};
use super::{Shell, ShellEffect};
use crate::i18n::{self, BUILTIN_LANGS, Lang};

#[derive(Debug, Default)]
pub(super) struct LangState {
    /// `--lang`。
    pub cli: Option<String>,
    /// この起動の間に `:lang` で選んだもの。
    pub session: Option<String>,
    /// 前の起動で `:lang` で選んだもの。
    pub saved: Option<String>,
    /// init.lua (やアドオン) が指定したもの。
    pub lua: Option<String>,
    pub state_dir: Option<PathBuf>,
}

impl LangState {
    /// init.lua より優先するもの。
    pub fn force(&self) -> Option<&String> {
        self.session.as_ref().or(self.cli.as_ref())
    }

    /// 設定を読み込む前の言語。
    pub fn base(&self) -> String {
        let name = self.force().or(self.saved.as_ref());
        name.map(|n| i18n::builtin_alias(n).map_or_else(|| n.clone(), str::to_string))
            .unwrap_or_default()
    }
}

impl Shell {
    /// `--lang` と、選んだ言語を覚える場所 (`load_config` の前に呼ぶ)。
    pub fn set_lang_options(&mut self, cli: Option<String>, state_dir: Option<PathBuf>) {
        self.lang.saved = state_dir.as_deref().and_then(i18n::load_saved);
        self.lang.cli = cli;
        self.lang.state_dir = state_dir;
        i18n::install(Lang::named(&self.lang.base()));
    }

    /// 選べる言語 (内蔵の次に自作のものを名前順)。
    fn lang_names(&self) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = BUILTIN_LANGS
            .iter()
            .map(|(c, n)| (c.to_string(), n.to_string()))
            .collect();
        let mut custom: Vec<String> = i18n::current().custom.keys().cloned().collect();
        custom.sort();
        v.extend(custom.into_iter().map(|c| (c, String::new())));
        v
    }

    pub(super) fn lang_candidates(&self, part: &str) -> Vec<String> {
        self.lang_names()
            .into_iter()
            .map(|(c, _)| c)
            .filter(|c| c.starts_with(part))
            .collect()
    }

    pub(super) fn lang_command(&mut self, cmd: &str) -> Option<Vec<ShellEffect>> {
        let rest = cmd.strip_prefix("lang")?;
        if !rest.is_empty() && !rest.starts_with(' ') {
            return None;
        }
        match rest.trim() {
            "" => self.show_langs(),
            name => self.choose_lang(name),
        }
        Some(Vec::new())
    }

    fn show_langs(&mut self) {
        let current = i18n::current().name;
        let current = if current.is_empty() { "ja" } else { &current };
        let lines = self
            .lang_names()
            .into_iter()
            .map(|(c, n)| {
                let mark = if c == current { "*" } else { " " };
                format!("{mark} {c:<8} {n}").trim_end().to_string()
            })
            .collect();
        self.popup = Some(Popup {
            title: crate::t!("lang.title"),
            lines,
            scroll: 0,
            kind: PopupKind::Text,
            cursor: 0,
            pending_d: false,
        });
    }

    fn choose_lang(&mut self, name: &str) {
        let Some(code) = i18n::current().resolve(name) else {
            self.set_message(crate::t!("lang.unknown", name = name), true);
            return;
        };
        // 出たままになる状態表示は、切り替え後に訳し直す
        const LASTING: &[&str] = &[
            "app.offline_not_checking",
            "app.check_complete",
            "app.update_finished",
            "status.checked",
        ];
        let shown = |app: &crate::app::App| {
            LASTING
                .iter()
                .find(|id| i18n::tr(id) == app.progress)
                .copied()
        };
        let progress = [shown(&self.mods), shown(&self.plugins)];
        self.lang.session = Some(code.clone());
        let mut lang = match &self.lua {
            Some(host) => host.shared.borrow().lang.clone(),
            None => i18n::current(),
        };
        lang.name = code.clone();
        if let Some(host) = &self.lua {
            host.shared.borrow_mut().lang = lang.clone();
        }
        i18n::install(lang.clone());
        if self.lang_global {
            i18n::install_global(lang);
        }
        for (app, id) in [&mut self.mods, &mut self.plugins]
            .into_iter()
            .zip(progress)
        {
            if let Some(id) = id {
                app.progress = i18n::tr(id);
            }
        }
        let label = BUILTIN_LANGS
            .iter()
            .find(|(c, _)| *c == code)
            .map_or(code.clone(), |(_, n)| n.to_string());
        let mut msg = crate::t!("lang.changed", name = label);
        if self.lang.lua.is_some() {
            msg = crate::t!("lang.init_lua_wins", msg = msg);
        }
        self.lang.saved = Some(code.clone());
        let saved = self.lang.state_dir.as_deref().map(|d| i18n::save(d, &code));
        if let Some(Err(e)) = saved {
            msg = crate::t!("lang.save_failed", msg = msg, e = e);
        }
        self.set_message(msg, false);
    }
}
