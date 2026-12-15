//! 概要タブ。

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};

use super::{DrawCtx, Out, Pane, ShellEffect};
use crate::server::overview::{Eula, OverviewData, QuickInfo, RunStatus, Sizes};
use crate::server::{fmt_size, fmt_time};

/// バックグラウンドからの結果。
#[derive(Debug, Clone)]
pub enum OverviewMsg {
    Quick(Box<QuickInfo>),
    Sizes(Sizes),
    Status(RunStatus),
}

#[derive(Debug, Default)]
pub struct OverviewTab {
    pub data: OverviewData,
    pub generation: u64,
    pub status_inflight: bool,
    pub scroll: usize,
    pub pending_eula: bool,
    rows: usize,
}

impl OverviewTab {
    pub fn new() -> Self {
        Self {
            generation: 1,
            ..Default::default()
        }
    }

    /// 全体を読み直す。
    pub fn refresh(&mut self, out: &mut Out) {
        self.generation += 1;
        self.data.sizes = None;
        self.status_inflight = false;
        out.effects.push(ShellEffect::LoadOverview {
            generation: self.generation,
            dir: out.dir.clone(),
        });
    }

    /// 起動状態だけ確認する (まだ確認中でなければ)。
    pub fn probe(&mut self, out: &mut Out) {
        if self.status_inflight {
            return;
        }
        let Some(q) = &self.data.quick else { return };
        self.status_inflight = true;
        out.effects.push(ShellEffect::ProbeStatus {
            generation: self.generation,
            dir: out.dir.clone(),
            level: q.level_name.clone(),
            port: q.port,
        });
    }

    pub fn apply(&mut self, generation: u64, msg: OverviewMsg) {
        if generation != self.generation {
            return;
        }
        match msg {
            OverviewMsg::Quick(q) => self.data.quick = Some(*q),
            OverviewMsg::Sizes(s) => self.data.sizes = Some(s),
            OverviewMsg::Status(s) => {
                self.status_inflight = false;
                self.data.status = Some(s);
            }
        }
    }

    /// 起動状態の推定を捨てる (次の確認まで「確認中」)。
    pub fn reset_status(&mut self) {
        self.data.status = None;
        self.status_inflight = false;
    }

    pub fn running(&self) -> bool {
        self.data.status.is_some_and(|s| s.running())
    }

    fn lines(&self, ctx: &DrawCtx) -> Vec<Line<'static>> {
        let dim = Style::new().fg(Color::DarkGray);
        // ラベル列の幅は、表示中の言語で一番長いラベルに合わせる (表示幅で数える)
        let label_w = [
            "overview.type",
            "overview.loader_version",
            "overview.detected_from",
            "overview.port",
            "overview.status",
            "overview.size",
            "overview.last_modified",
            "overview.count",
            "overview.latest",
            "view.has_update",
            "view.status",
        ]
        .iter()
        .map(|id| Span::raw(crate::i18n::tr(id)).width() + 2)
        .max()
        .unwrap_or(14)
        .max(14);
        let kv = |k: &str, v: String| {
            let pad = label_w.saturating_sub(Span::raw(k.to_string()).width());
            Line::from(vec![
                Span::styled(format!("{k}{}", " ".repeat(pad)), dim),
                Span::raw(v),
            ])
        };
        let head = |s: &str| {
            Line::from(Span::styled(
                s.to_string(),
                Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            ))
        };
        let mut v = Vec::new();
        let Some(q) = &self.data.quick else {
            v.push(Line::from(crate::t!("app.loading")));
            return v;
        };
        v.push(head(&crate::t!("tab.server")));
        let s = &q.server;
        v.push(kv(&crate::t!("overview.type"), s.kind.label().to_string()));
        v.push(kv(
            "Minecraft",
            s.mc_version
                .clone()
                .unwrap_or_else(|| crate::t!("overview.unknown")),
        ));
        v.push(kv(
            &crate::t!("overview.loader_version"),
            s.loader_version
                .clone()
                .unwrap_or_else(|| crate::t!("overview.unknown")),
        ));
        if let Some(e) = &s.evidence {
            v.push(kv(&crate::t!("overview.detected_from"), e.clone()));
        }
        v.push(kv(&crate::t!("overview.port"), q.port.to_string()));
        let status = match self.data.status {
            None => crate::t!("overview.checking").to_string(),
            Some(st) => {
                let base = if st.running() {
                    crate::t!("overview.running")
                } else {
                    crate::t!("overview.stopped")
                };
                let lock = match st.locked {
                    Some(true) => crate::t!("overview.locked"),
                    Some(false) => crate::t!("overview.unlocked"),
                    None => crate::t!("overview.lock_unknown"),
                };
                crate::i18n::tr_args(
                    "overview.estimated_port_session_lock",
                    &[
                        ("base", (base).to_string()),
                        (
                            "0",
                            (if st.port_open {
                                crate::t!("overview.responding")
                            } else {
                                crate::t!("overview.no_response")
                            })
                            .to_string(),
                        ),
                        ("lock", (lock).to_string()),
                    ],
                )
            }
        };
        let mut st_line = kv(&crate::t!("overview.status"), status);
        if let Some((pid, secs)) = ctx.server_ours {
            st_line = kv(
                &crate::t!("overview.status"),
                crate::i18n::tr_args(
                    "overview.running_started_from_this",
                    &[
                        ("pid", (pid).to_string()),
                        ("0", (crate::tabs::server::fmt_hms(secs)).to_string()),
                    ],
                ),
            );
            st_line.spans[1] = Span::styled(
                st_line.spans[1].content.to_string(),
                Style::new().fg(Color::Green),
            );
        } else if self.data.status.is_some_and(|s| s.running()) {
            st_line.spans[1] = Span::styled(
                st_line.spans[1].content.to_string(),
                Style::new().fg(Color::Green),
            );
        }
        v.push(st_line);
        if let Some(j) = &ctx.java_text {
            v.push(kv("Java", j.clone()));
        }
        if let Some(w) = &ctx.java_warning {
            v.push(Line::from(Span::styled(
                crate::i18n::tr_args("overview.warning", &[("w", (w).to_string())]),
                Style::new().fg(Color::Red),
            )));
        }

        v.push(Line::from(""));
        v.push(head("EULA"));
        let (eula, style) = match q.eula {
            Eula::Accepted => (
                crate::t!("overview.accepted"),
                Style::new().fg(Color::Green),
            ),
            Eula::NotAccepted => (
                crate::t!("overview.not_accepted_eula_to"),
                Style::new().fg(Color::Red),
            ),
            Eula::Missing => (
                crate::t!("overview.eula_txt_is_missing"),
                Style::new().fg(Color::Red),
            ),
        };
        v.push(Line::from(vec![
            Span::styled(
                crate::i18n::tr_args("overview.status_2", &[("0", (" ".repeat(10)).to_string())]),
                dim,
            ),
            Span::styled(eula, style),
        ]));

        v.push(Line::from(""));
        v.push(head(&crate::t!("tab.worlds")));
        v.push(kv("level-name", q.level_name.clone()));
        if q.world_exists {
            let size = match &self.data.sizes {
                None => crate::t!("overview.calculating").to_string(),
                Some(s) => s.world.map(fmt_size).unwrap_or_else(|| "-".into()),
            };
            v.push(kv(&crate::t!("overview.size"), size));
            v.push(kv(
                &crate::t!("overview.last_modified"),
                q.world_mtime.map(fmt_time).unwrap_or_else(|| "-".into()),
            ));
        } else {
            v.push(kv(
                &crate::t!("view.status"),
                crate::t!("overview.no_world_folder"),
            ));
        }

        v.push(Line::from(""));
        v.push(head("MOD"));
        if ctx.mods_missing {
            v.push(kv(
                &crate::t!("view.status"),
                crate::t!("overview.no_mods_folder"),
            ));
        } else if !ctx.mods_loaded {
            v.push(kv(&crate::t!("view.status"), crate::t!("app.loading")));
        } else {
            let (t, e, d, u) = ctx.mod_counts;
            v.push(kv(
                &crate::t!("overview.count"),
                crate::i18n::tr_args(
                    "overview.enabled_disabled",
                    &[
                        ("t", (t).to_string()),
                        ("e", (e).to_string()),
                        ("d", (d).to_string()),
                    ],
                ),
            ));
            v.push(kv(
                &crate::t!("view.has_update"),
                crate::i18n::tr_args("overview.text", &[("u", (u).to_string())]),
            ));
        }

        if let Some(pc) = ctx.plugin_counts {
            v.push(Line::from(""));
            v.push(head(&crate::t!("tab.plugins")));
            match pc {
                None => v.push(kv(
                    &crate::t!("view.status"),
                    crate::t!("overview.no_plugins_folder"),
                )),
                Some((t, e, d, u)) => {
                    v.push(kv(
                        &crate::t!("overview.count"),
                        crate::i18n::tr_args(
                            "overview.enabled_disabled",
                            &[
                                ("t", (t).to_string()),
                                ("e", (e).to_string()),
                                ("d", (d).to_string()),
                            ],
                        ),
                    ));
                    v.push(kv(
                        &crate::t!("view.has_update"),
                        crate::i18n::tr_args("overview.text", &[("u", (u).to_string())]),
                    ));
                }
            }
        }

        v.push(Line::from(""));
        v.push(head(&crate::t!("overview.crash_reports")));
        match &q.crash {
            Some(c) => v.push(kv(
                &crate::t!("overview.latest"),
                format!(
                    "{} ({})",
                    c.name,
                    c.time.map(fmt_time).unwrap_or_else(|| "-".into())
                ),
            )),
            None => v.push(kv(
                &crate::t!("overview.latest"),
                crate::t!("overview.none"),
            )),
        }

        v.push(Line::from(""));
        v.push(head(&crate::t!("overview.folder_sizes")));
        match &self.data.sizes {
            None => v.push(Line::from(crate::t!("overview.calculating"))),
            Some(s) if s.dirs.is_empty() => v.push(Line::from(crate::t!("overview.none_2"))),
            Some(s) => {
                for (n, sz) in &s.dirs {
                    v.push(kv(n, fmt_size(*sz)));
                }
            }
        }
        v
    }
}

impl Pane for OverviewTab {
    fn captures_input(&self) -> bool {
        self.pending_eula
    }

    fn on_key(&mut self, key: KeyEvent, count: Option<usize>, out: &mut Out) {
        if self.pending_eula {
            match key.code {
                KeyCode::Char('y' | 'Y') => {
                    self.pending_eula = false;
                    match crate::server::overview::accept_eula(&out.dir) {
                        Ok(()) => {
                            out.info(crate::t!("overview.wrote_eula_true_to"));
                            if let Some(q) = &mut self.data.quick {
                                q.eula = Eula::Accepted;
                            }
                        }
                        Err(e) => out.error(crate::i18n::tr_args(
                            "overview.cannot_write_eula_txt",
                            &[("e", (e).to_string())],
                        )),
                    }
                }
                _ => {
                    self.pending_eula = false;
                    out.info(crate::t!("app.cancelled"));
                }
            }
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('r') if !ctrl => {
                self.refresh(out);
                out.info(crate::t!("overview.reloading"));
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.scroll = self.scroll.saturating_add(count.unwrap_or(1));
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.scroll = self.scroll.saturating_sub(count.unwrap_or(1));
            }
            KeyCode::Char('G') | KeyCode::End => self.scroll = usize::MAX / 2,
            KeyCode::Home => self.scroll = 0,
            KeyCode::Char('d') if ctrl => self.scroll += (self.rows / 2).max(1),
            KeyCode::Char('u') if ctrl => {
                self.scroll = self.scroll.saturating_sub((self.rows / 2).max(1))
            }
            _ => {}
        }
    }

    fn goto_line(&mut self, n: usize) {
        self.scroll = n.saturating_sub(1);
    }

    fn command(&mut self, cmd: &str, out: &mut Out) -> bool {
        match cmd {
            "eula" => {
                if matches!(
                    self.data.quick.as_ref().map(|q| &q.eula),
                    Some(Eula::Accepted)
                ) {
                    out.info(crate::t!("overview.the_eula_is_already"));
                } else {
                    self.pending_eula = true;
                }
                true
            }
            "e" | "reload" | "refresh" => {
                self.refresh(out);
                true
            }
            _ => false,
        }
    }

    fn on_activate(&mut self, out: &mut Out) {
        self.probe(out);
    }

    fn hint(&self) -> String {
        if self.pending_eula {
            crate::t!("overview.accept_the_eula_https")
        } else {
            crate::t!("overview.reload_eula_accept_eula")
        }
    }

    fn help_lines(&self) -> Vec<String> {
        vec![
            crate::t!("overview.overview_tab"),
            crate::t!("overview.eula_accept_the_eula"),
            crate::t!("overview.the_running_state_is"),
        ]
    }

    fn draw(&mut self, f: &mut Frame, area: Rect, ctx: &DrawCtx) {
        let block = Block::bordered().title(crate::t!("overview.overview"));
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.rows = inner.height as usize;
        let lines = self.lines(ctx);
        let max_scroll = lines.len().saturating_sub(inner.height as usize);
        self.scroll = self.scroll.min(max_scroll);
        f.render_widget(Paragraph::new(lines).scroll((self.scroll as u16, 0)), inner);
    }
}
