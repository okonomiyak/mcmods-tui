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
        let kv = |k: &str, v: String| {
            let pad = 14usize.saturating_sub(Span::raw(k.to_string()).width());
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
            v.push(Line::from("読み込み中…"));
            return v;
        };
        v.push(head("サーバー"));
        let s = &q.server;
        v.push(kv("種別", s.kind.label().to_string()));
        v.push(kv(
            "Minecraft",
            s.mc_version.clone().unwrap_or_else(|| "不明".into()),
        ));
        v.push(kv(
            "ローダー版",
            s.loader_version.clone().unwrap_or_else(|| "不明".into()),
        ));
        if let Some(e) = &s.evidence {
            v.push(kv("判定の根拠", e.clone()));
        }
        v.push(kv("ポート", q.port.to_string()));
        let status = match self.data.status {
            None => "確認中…".to_string(),
            Some(st) => {
                let base = if st.running() {
                    "起動中"
                } else {
                    "停止中"
                };
                let lock = match st.locked {
                    Some(true) => "ロックあり",
                    Some(false) => "ロックなし",
                    None => "ロック不明",
                };
                format!(
                    "{base} (推定: ポート{} / session.lock {lock})",
                    if st.port_open {
                        "応答あり"
                    } else {
                        "応答なし"
                    }
                )
            }
        };
        let mut st_line = kv("起動状態", status);
        if let Some((pid, secs)) = ctx.server_ours {
            st_line = kv(
                "起動状態",
                format!(
                    "起動中 (このTUIから起動, PID {pid}, 稼働 {})",
                    crate::tabs::server::fmt_hms(secs)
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
                format!("警告: {w}"),
                Style::new().fg(Color::Red),
            )));
        }

        v.push(Line::from(""));
        v.push(head("EULA"));
        let (eula, style) = match q.eula {
            Eula::Accepted => ("同意済み", Style::new().fg(Color::Green)),
            Eula::NotAccepted => ("未同意 (:eula で同意)", Style::new().fg(Color::Red)),
            Eula::Missing => (
                "eula.txt がありません (:eula で作成して同意)",
                Style::new().fg(Color::Red),
            ),
        };
        v.push(Line::from(vec![
            Span::styled(format!("状態{}", " ".repeat(10)), dim),
            Span::styled(eula, style),
        ]));

        v.push(Line::from(""));
        v.push(head("ワールド"));
        v.push(kv("level-name", q.level_name.clone()));
        if q.world_exists {
            let size = match &self.data.sizes {
                None => "計算中…".to_string(),
                Some(s) => s.world.map(fmt_size).unwrap_or_else(|| "-".into()),
            };
            v.push(kv("サイズ", size));
            v.push(kv(
                "最終更新",
                q.world_mtime.map(fmt_time).unwrap_or_else(|| "-".into()),
            ));
        } else {
            v.push(kv("状態", "ワールドフォルダがありません".into()));
        }

        v.push(Line::from(""));
        v.push(head("MOD"));
        if ctx.mods_missing {
            v.push(kv("状態", "mods フォルダがありません".into()));
        } else if !ctx.mods_loaded {
            v.push(kv("状態", "読み込み中…".into()));
        } else {
            let (t, e, d, u) = ctx.mod_counts;
            v.push(kv("件数", format!("{t}件 (有効 {e} / 無効 {d})")));
            v.push(kv("更新あり", format!("{u}件")));
        }

        if let Some(pc) = ctx.plugin_counts {
            v.push(Line::from(""));
            v.push(head("プラグイン"));
            match pc {
                None => v.push(kv("状態", "plugins フォルダがありません".into())),
                Some((t, e, d, u)) => {
                    v.push(kv("件数", format!("{t}件 (有効 {e} / 無効 {d})")));
                    v.push(kv("更新あり", format!("{u}件")));
                }
            }
        }

        v.push(Line::from(""));
        v.push(head("クラッシュレポート"));
        match &q.crash {
            Some(c) => v.push(kv(
                "最新",
                format!(
                    "{} ({})",
                    c.name,
                    c.time.map(fmt_time).unwrap_or_else(|| "-".into())
                ),
            )),
            None => v.push(kv("最新", "なし".into())),
        }

        v.push(Line::from(""));
        v.push(head("フォルダのサイズ"));
        match &self.data.sizes {
            None => v.push(Line::from("計算中…")),
            Some(s) if s.dirs.is_empty() => v.push(Line::from("(なし)")),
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
                            out.info("eula.txt に eula=true を書き込みました");
                            if let Some(q) = &mut self.data.quick {
                                q.eula = Eula::Accepted;
                            }
                        }
                        Err(e) => out.error(format!("eula.txt を書き込めません: {e}")),
                    }
                }
                _ => {
                    self.pending_eula = false;
                    out.info("キャンセルしました");
                }
            }
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('r') if !ctrl => {
                self.refresh(out);
                out.info("再読み込みします");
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
                    out.info("EULA には既に同意済みです");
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
            "EULA (https://aka.ms/MinecraftEULA) に同意しますか? (y/n)".into()
        } else {
            "r:再読込 :eula:EULAに同意 :h ヘルプ :q 終了".into()
        }
    }

    fn help_lines(&self) -> &'static [&'static str] {
        &[
            "概要タブ",
            "  r                    再読み込み (サイズ・起動状態も再計算)",
            "  j / k                画面が狭いときのスクロール",
            "  :eula                EULA に同意 (eula.txt に eula=true を書く。確認あり)",
            "  起動状態は推定です (ポートへの接続と session.lock のロックで判定)",
        ]
    }

    fn draw(&mut self, f: &mut Frame, area: Rect, ctx: &DrawCtx) {
        let block = Block::bordered().title(" 概要 ");
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.rows = inner.height as usize;
        let lines = self.lines(ctx);
        let max_scroll = lines.len().saturating_sub(inner.height as usize);
        self.scroll = self.scroll.min(max_scroll);
        f.render_widget(Paragraph::new(lines).scroll((self.scroll as u16, 0)), inner);
    }
}
