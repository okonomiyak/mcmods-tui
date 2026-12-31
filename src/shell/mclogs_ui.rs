//! mclo.gs へのアップロード (確認・結果・履歴ポップアップ)。

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::keys::{Popup, PopupKind};
use super::{Shell, ShellEffect};
use crate::mclogs::{self, HistoryEntry, MclogsMsg, Meta};
use crate::server::fmt_size;

fn when(secs: i64) -> String {
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs.max(0) as u64);
    crate::server::fmt_time(t)
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl Shell {
    /// 確認待ちの文 (アップロード / 削除)。
    pub fn mclogs_confirm_text(&self) -> Option<String> {
        if let Some((name, _)) = &self.upload_confirm {
            return self.upload_prompt.clone().or_else(|| Some(name.clone()));
        }
        self.delete_confirm
            .as_ref()
            .map(|_| crate::t!("mclogs.delete_confirm"))
    }
    fn history(&self) -> Vec<HistoryEntry> {
        let mut v = self
            .history_path
            .as_deref()
            .map(mclogs::load_history)
            .unwrap_or_default();
        v.sort_by_key(|e| std::cmp::Reverse(e.created));
        v
    }

    fn save_history(&mut self, v: &[HistoryEntry]) {
        if let Some(p) = &self.history_path
            && let Err(e) = mclogs::save_history(p, v)
        {
            self.set_message(crate::t!("mclogs.history_failed", e = e), true);
        }
    }

    /// 表示中のログ (またはコンソール) をアップロードする前の確認を出す。
    pub fn request_upload(&mut self) {
        let id = self.active_tab();
        let src = self.pane_ref(id).and_then(|p| p.upload_source());
        let Some((name, lines)) = src else {
            self.set_message(crate::t!("mclogs.not_here"), true);
            return;
        };
        if lines.is_empty() {
            self.set_message(crate::t!("mclogs.empty"), true);
            return;
        }
        let p = mclogs::prepare(&lines);
        let meta = Meta {
            server_type: (self.server.kind != crate::server::ServerKind::Unknown)
                .then(|| self.server.kind.label()),
            mc_version: self.server.mc_version.clone(),
            loader_version: self.server.loader_version.clone(),
        };
        let body = mclogs::build_body(&p.content, &meta).to_string();
        let note = if p.truncated {
            crate::t!(
                "mclogs.note_truncated",
                kept = p.kept_lines,
                total = p.total_lines
            )
        } else {
            String::new()
        };
        let prompt = crate::t!(
            "mclogs.confirm",
            name = name,
            lines = p.total_lines,
            size = fmt_size(p.content.len() as u64),
            note = note
        );
        self.upload_prompt = Some(prompt.clone());
        self.upload_confirm = Some((name, body));
        self.set_message(prompt, false);
    }

    pub(super) fn mclogs_confirm_key(&mut self, key: KeyEvent) -> Vec<ShellEffect> {
        if self.box_scroll.key(key.code) {
            return Vec::new();
        }
        self.box_scroll = Default::default();
        let yes = matches!(key.code, KeyCode::Char('y' | 'Y'))
            && !key.modifiers.contains(KeyModifiers::CONTROL);
        if let Some((file, body)) = self.upload_confirm.take() {
            if yes {
                self.set_message(crate::t!("mclogs.uploading"), false);
                return vec![ShellEffect::Upload {
                    base: self.mclogs_api.clone(),
                    body,
                    file,
                }];
            }
            self.set_message(crate::t!("mclogs.cancelled"), false);
            return Vec::new();
        }
        if let Some(id) = self.delete_confirm.take() {
            if yes {
                let token = self
                    .history()
                    .into_iter()
                    .find(|e| e.id == id)
                    .map(|e| e.token)
                    .unwrap_or_default();
                self.set_message(crate::t!("mclogs.deleting"), false);
                return vec![ShellEffect::DeleteUpload {
                    base: self.mclogs_api.clone(),
                    id,
                    token,
                }];
            }
            self.set_message(crate::t!("mclogs.cancelled"), false);
        }
        Vec::new()
    }

    pub(super) fn on_mclogs(&mut self, msg: MclogsMsg) -> Vec<ShellEffect> {
        match msg {
            MclogsMsg::Uploaded { file, result } => match result {
                Ok(c) => {
                    let mut h = self.history();
                    h.push(HistoryEntry {
                        id: c.id.clone(),
                        url: c.url.clone(),
                        raw: c.raw.clone(),
                        token: c.token.clone(),
                        file,
                        server_dir: self.dir.display().to_string(),
                        created: if c.created > 0 { c.created } else { now_secs() },
                        expires: c.expires,
                    });
                    self.save_history(&h);
                    let text = crate::t!("mclogs.done", url = c.url);
                    self.log_message(text.clone(), false);
                    self.set_message(text, false);
                    vec![ShellEffect::Clipboard(c.url)]
                }
                Err(e) => {
                    let text = crate::t!("mclogs.failed", e = e);
                    self.log_message(text.clone(), true);
                    self.set_message(text, true);
                    Vec::new()
                }
            },
            MclogsMsg::Deleted { id, result } => {
                match result {
                    Ok(()) => {
                        let mut h = self.history();
                        h.retain(|e| e.id != id);
                        self.save_history(&h);
                        self.set_message(crate::t!("mclogs.deleted"), false);
                        let cur = self.popup.as_ref().map_or(0, |p| p.cursor);
                        if self.popup.is_some() {
                            self.show_uploads(cur);
                        }
                    }
                    Err(e) => self.set_message(crate::t!("mclogs.delete_failed", e = e), true),
                }
                Vec::new()
            }
        }
    }

    fn upload_lines(&self, cursor: usize) -> Vec<String> {
        let now = now_secs();
        let h = self.history();
        if h.is_empty() {
            return vec![crate::t!("mclogs.no_history")];
        }
        h.iter()
            .enumerate()
            .map(|(i, e)| {
                let expired = e.expires > 0 && e.expires < now;
                let mark = if i == cursor { "> " } else { "  " };
                let note = if expired {
                    crate::t!("mclogs.expired")
                } else {
                    String::new()
                };
                format!(
                    "{}{mark}{}  {}  {}  {}{note}",
                    if expired { "\u{1}" } else { "" },
                    when(e.created),
                    e.file,
                    e.url,
                    crate::t!("mclogs.expires", at = when(e.expires)),
                )
            })
            .collect()
    }

    pub fn show_uploads(&mut self, cursor: usize) {
        let n = self.history().len();
        let cursor = cursor.min(n.saturating_sub(1));
        self.popup = Some(Popup {
            title: crate::t!("mclogs.popup_title"),
            lines: self.upload_lines(cursor),
            scroll: cursor.saturating_sub(8),
            kind: PopupKind::Uploads,
            cursor,
            pending_d: false,
        });
    }

    pub(super) fn uploads_popup_key(&mut self, key: KeyEvent) -> Vec<ShellEffect> {
        let hist = self.history();
        let Some(p) = self.popup.as_mut() else {
            return Vec::new();
        };
        let was_d = std::mem::take(&mut p.pending_d);
        let mut cur = p.cursor;
        let last = hist.len().saturating_sub(1);
        let mut fx = Vec::new();
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => cur = (cur + 1).min(last),
            KeyCode::Char('k') | KeyCode::Up => cur = cur.saturating_sub(1),
            KeyCode::Char('g') | KeyCode::Home => cur = 0,
            KeyCode::Char('G') | KeyCode::End => cur = last,
            KeyCode::Char('y') => {
                if let Some(e) = hist.get(cur) {
                    fx.push(ShellEffect::Clipboard(e.url.clone()));
                    self.set_message(crate::t!("mclogs.copied"), false);
                }
            }
            KeyCode::Char('o') => {
                if let Some(e) = hist.get(cur) {
                    fx.push(ShellEffect::OpenUrl(e.url.clone()));
                }
            }
            KeyCode::Char('d') => {
                if was_d {
                    if let Some(e) = hist.get(cur) {
                        self.delete_confirm = Some(e.id.clone());
                        self.set_message(crate::t!("mclogs.delete_confirm"), false);
                    }
                } else if let Some(p) = self.popup.as_mut() {
                    p.pending_d = true;
                }
            }
            KeyCode::Esc | KeyCode::Char('q') => {
                self.popup = None;
                return fx;
            }
            _ => {}
        }
        if self.popup.is_some() {
            let lines = self.upload_lines(cur);
            if let Some(p) = self.popup.as_mut() {
                p.cursor = cur;
                p.lines = lines;
                p.scroll = cur.saturating_sub(8);
            }
        }
        fx
    }
}
