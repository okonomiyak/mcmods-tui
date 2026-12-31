//! サーバータブ: 起動・停止・コンソール。
//!
//! このTUIが起動した子プロセス (標準入力で操作) を主に扱う。別プロセスで動いているサーバーは
//! `logs/latest.log` の追従 (読み取り専用) と、設定があれば RCON での操作になる。

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};

use super::logview::{lstyle, within_delta};
use super::{DrawCtx, Out, Pane, SdOut, Sender, ShellEffect, nav};
use crate::completion::{Completer, HELP_OP};
use crate::server::ServerInfo;
use crate::server::launch::{Launch, java_warning, resolve};
use crate::server::logs::{Classifier, FollowState, Loaded, Poll};
use crate::server::overview::{Eula, accept_eula, latest_crash, probe_status, read_eula};
use crate::server::systemd::Verb;
use crate::wrap::{self, Scroll};

pub const CONSOLE_CAP: usize = 20_000;
pub const EULA_PROMPT: &str = "EULA (https://aka.ms/MinecraftEULA) に同意して起動しますか? (y/n)";
pub const STOP_PROMPT: &str = "サーバーを停止しますか? (y/n)";
pub const KILL_PROMPT: &str =
    "強制終了します。ワールドが破損する可能性があります。よろしいですか? (y/n)";
pub const QUIT_PROMPT: &str = "サーバーが起動中です。停止してから終了しますか? (y/n)";
pub const NO_SENDER: &str = "コマンドの送信先がありません (このTUIから起動するか、server.properties で enable-rcon=true と rcon.password を設定してください)";

/// バックグラウンドからの結果。
#[derive(Debug)]
pub enum ServerMsg {
    Started {
        run: u64,
        pid: u32,
    },
    SpawnFailed {
        run: u64,
        err: String,
    },
    Line {
        run: u64,
        text: String,
    },
    Exited {
        run: u64,
        code: Option<i32>,
    },
    /// 送信の失敗など。
    Notice {
        text: String,
    },
    /// RCON の結果: (送ったコマンド, 応答) の列。
    Rcon {
        op: u64,
        result: Result<Vec<(String, String)>, String>,
    },
    /// 予測変換の ID (jar から)。
    Ids(Box<crate::completion::Ids>),
    /// `java -version` の結果: (メジャー, 1 行目)。
    Java(Result<(u32, String), String>),
    TailLoaded {
        generation: u64,
        result: Result<Loaded, String>,
    },
    TailPolled {
        generation: u64,
        poll: Poll,
    },
    /// `systemctl show` の結果。
    SdStatus {
        op: u64,
        result: Result<crate::server::systemd::UnitStatus, String>,
    },
    /// `systemctl start/stop/restart/kill` の結果。
    SdDone {
        op: u64,
        verb: crate::server::systemd::Verb,
        result: Result<(), String>,
    },
    /// ユニットの自動検出の結果。
    SdDetected(Option<(String, crate::server::systemd::Scope)>),
    /// `journalctl -f` の 1 行。
    Journal {
        generation: u64,
        text: String,
    },
    /// `journalctl -f` が終わった (失敗なら理由)。
    JournalEnded {
        generation: u64,
        result: Result<(), String>,
    },
    /// 疎通確認の結果。
    Ping(Box<crate::server::status::PingResult>),
    AddonHttp {
        epoch: u64,
        id: u64,
        res: crate::addon::api::HttpRes,
    },
    /// `mcsrv.ui.edit` のエディタが終わった。
    AddonEdit {
        epoch: u64,
        id: u64,
        res: Result<(), String>,
    },
    AddonInstall(Box<crate::addon::install::Done>),
    Wget {
        id: u64,
        msg: Box<crate::wget::Msg>,
    },
    AddonExec {
        epoch: u64,
        id: u64,
        res: crate::addon::api::ExecRes,
    },
    AddonTail {
        epoch: u64,
        tail: crate::addon::Tail,
        lines: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirm {
    Eula,
    Stop,
    Kill,
}

impl Confirm {
    fn prompt(&self) -> String {
        match self {
            Confirm::Eula => crate::t!("server.accept_the_eula_https"),
            Confirm::Stop => crate::t!("server.stop_the_server_y"),
            Confirm::Kill => crate::t!("server.force_kill_the_world"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConsoleLine {
    pub text: String,
    segs: Vec<(String, Style)>,
}

#[derive(Debug)]
struct StopInfo {
    since: Instant,
    timeout: u64,
    timed_out: bool,
}

#[derive(Debug)]
struct ChildInfo {
    pid: u32,
    started: Instant,
    stop: Option<StopInfo>,
}

#[derive(Debug)]
pub struct ServerTab {
    dir: PathBuf,
    info: ServerInfo,
    launch: Option<Result<Launch, String>>,
    /// 起動ごとの番号 (古いイベントを捨てるため)。
    pub run: u64,
    starting: bool,
    child: Option<ChildInfo>,
    /// 実行中の Launch (停止のタイムアウトなど)。
    cur: Option<Launch>,
    restart: bool,
    crash_baseline: Option<String>,
    java: Option<Result<(u32, String), String>>,
    pub confirm: Option<Confirm>,
    // コンソール
    lines: VecDeque<ConsoleLine>,
    classifier: Classifier,
    pub cursor: usize,
    scroll: Scroll,
    view_rows: usize,
    view_width: usize,
    /// 折り返さない (`:set nowrap`)。
    pub nowrap: bool,
    /// 上限を超えて古い行を捨てたか。
    dropped: bool,
    /// 追従中のログの、改行前の行の位置。
    partial_at: Option<usize>,
    pub follow: bool,
    xoff: usize,
    search: Option<String>,
    // 入力
    pub input: Option<String>,
    /// 入力の予測変換。
    pub completion: Completer,
    history: Vec<String>,
    hist_pos: Option<usize>,
    sender: Sender,
    // 別プロセスのサーバーのログ追従
    tail_active: bool,
    tail_gen: u64,
    tail_state: Option<FollowState>,
    tail_inflight: bool,
    /// ログの代わりに `journalctl -f` で追っている。
    journal: bool,
    /// journalctl が失敗したので、この間はログを追う。
    journal_failed: bool,
    /// 実行中の systemctl 操作 (動詞, 表示用のコマンド)。
    sd_busy: Option<(crate::server::systemd::Verb, String)>,
}

impl Default for ServerTab {
    fn default() -> Self {
        Self::new()
    }
}

// ---------- ANSI ----------

fn basic_color(n: u32, bright: bool) -> Color {
    match (n, bright) {
        (0, false) => Color::Black,
        (1, false) => Color::Red,
        (2, false) => Color::Green,
        (3, false) => Color::Yellow,
        (4, false) => Color::Blue,
        (5, false) => Color::Magenta,
        (6, false) => Color::Cyan,
        (7, false) => Color::Gray,
        (0, true) => Color::DarkGray,
        (1, true) => Color::LightRed,
        (2, true) => Color::LightGreen,
        (3, true) => Color::LightYellow,
        (4, true) => Color::LightBlue,
        (5, true) => Color::LightMagenta,
        (6, true) => Color::LightCyan,
        _ => Color::White,
    }
}

fn apply_sgr(style: &mut Style, params: &str) {
    let nums: Vec<u32> = if params.is_empty() {
        vec![0]
    } else {
        params
            .split([';', ':'])
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    };
    let mut i = 0;
    while i < nums.len() {
        match nums[i] {
            0 => *style = Style::new(),
            1 => *style = style.add_modifier(Modifier::BOLD),
            2 => *style = style.add_modifier(Modifier::DIM),
            3 => *style = style.add_modifier(Modifier::ITALIC),
            4 => *style = style.add_modifier(Modifier::UNDERLINED),
            22 => *style = style.remove_modifier(Modifier::BOLD | Modifier::DIM),
            23 => *style = style.remove_modifier(Modifier::ITALIC),
            24 => *style = style.remove_modifier(Modifier::UNDERLINED),
            n @ 30..=37 => *style = style.fg(basic_color(n - 30, false)),
            n @ 90..=97 => *style = style.fg(basic_color(n - 90, true)),
            n @ 40..=47 => *style = style.bg(basic_color(n - 40, false)),
            n @ 100..=107 => *style = style.bg(basic_color(n - 100, true)),
            39 => style.fg = None,
            49 => style.bg = None,
            n @ (38 | 48) => {
                let color = match nums.get(i + 1) {
                    Some(5) => {
                        let c = nums.get(i + 2).map(|&v| Color::Indexed(v.min(255) as u8));
                        i += 2;
                        c
                    }
                    Some(2) => {
                        let g = |k: usize| nums.get(i + k).map_or(0, |&v| v.min(255) as u8);
                        let c = Color::Rgb(g(2), g(3), g(4));
                        i += 4;
                        Some(c)
                    }
                    _ => None,
                };
                if let Some(c) = color {
                    *style = if n == 38 { style.fg(c) } else { style.bg(c) };
                }
            }
            _ => {}
        }
        i += 1;
    }
}

/// ANSI の SGR (色・太字など) を解釈し、それ以外の制御列は取り除く。
pub fn parse_ansi(s: &str) -> Vec<(String, Style)> {
    let mut out: Vec<(String, Style)> = Vec::new();
    let mut cur = String::new();
    let mut style = Style::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\x1b' => match it.peek() {
                Some('[') => {
                    it.next();
                    let mut params = String::new();
                    let mut fin = None;
                    for d in it.by_ref() {
                        if d.is_ascii_digit() || matches!(d, ';' | ':' | '?') {
                            if params.len() < 64 {
                                params.push(d);
                            }
                        } else {
                            fin = Some(d);
                            break;
                        }
                    }
                    if fin == Some('m') {
                        if !cur.is_empty() {
                            out.push((std::mem::take(&mut cur), style));
                        }
                        apply_sgr(&mut style, &params);
                    }
                }
                Some(']') => {
                    // OSC: BEL または ESC \ まで読み捨てる
                    it.next();
                    while let Some(d) = it.next() {
                        if d == '\x07' || (d == '\x1b' && it.peek() == Some(&'\\')) {
                            if d == '\x1b' {
                                it.next();
                            }
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\t' => cur.push_str("    "),
            c if c.is_control() => {}
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push((cur, style));
    }
    out
}

pub fn fmt_hms(secs: u64) -> String {
    format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

impl ServerTab {
    pub fn new() -> Self {
        Self {
            dir: PathBuf::new(),
            info: ServerInfo::unknown(),
            launch: None,
            run: 0,
            starting: false,
            child: None,
            cur: None,
            restart: false,
            crash_baseline: None,
            java: None,
            confirm: None,
            lines: VecDeque::new(),
            classifier: Classifier::default(),
            cursor: 0,
            scroll: Scroll::default(),
            view_width: 80,
            nowrap: false,
            dropped: false,
            partial_at: None,
            view_rows: 10,
            follow: true,
            xoff: 0,
            search: None,
            input: None,
            completion: Completer::default(),
            history: Vec::new(),
            hist_pos: None,
            sender: Sender::None,
            tail_active: false,
            tail_gen: 0,
            tail_state: None,
            tail_inflight: false,
            journal: false,
            journal_failed: false,
            sd_busy: None,
        }
    }

    // ---------- 状態 ----------

    /// このTUIが起動した子プロセスがある (起動処理中を含む)。
    pub fn alive(&self) -> bool {
        self.starting || self.child.is_some()
    }

    /// 起動済みの子: (PID, 稼働秒)。
    pub fn ours(&self) -> Option<(u32, u64)> {
        self.child
            .as_ref()
            .map(|c| (c.pid, c.started.elapsed().as_secs()))
    }

    pub fn stopping(&self) -> bool {
        self.child.as_ref().is_some_and(|c| c.stop.is_some())
    }

    pub fn restart_pending(&self) -> bool {
        self.restart
    }

    pub fn cancel_restart(&mut self) {
        self.restart = false;
    }

    pub fn launch(&self) -> Option<&Result<Launch, String>> {
        self.launch.as_ref()
    }

    pub fn java_text(&self) -> Option<String> {
        match self.java.as_ref()? {
            Ok((m, _)) => Some(format!("Java {m}")),
            Err(e) => Some(crate::i18n::tr_args(
                "server.cannot_determine",
                &[("e", (e).to_string())],
            )),
        }
    }

    pub fn java_warning(&self) -> Option<String> {
        match self.java.as_ref()? {
            Ok((m, _)) => java_warning(*m, self.info.mc_version.as_deref()),
            Err(_) => None,
        }
    }

    pub fn console_texts(&self) -> Vec<String> {
        self.lines.iter().map(|l| l.text.clone()).collect()
    }

    pub fn is_tailing(&self) -> bool {
        self.tail_active
    }

    // ---------- 起動準備 ----------

    /// 起動時に 1 度: 起動コマンドの解決と Java の確認。
    pub fn startup(&mut self, dir: &std::path::Path, info: &ServerInfo, out: &mut Out) {
        self.dir = dir.to_path_buf();
        self.info = info.clone();
        self.resolve_launch();
        if let Some(Ok(l)) = &self.launch
            && let Some(j) = &l.java
        {
            out.effects.push(ShellEffect::JavaCheck { java: j.clone() });
        }
    }

    fn resolve_launch(&mut self) {
        self.launch = Some(resolve(&self.dir, &self.info, &|k| std::env::var(k).ok()));
    }

    // ---------- コンソール ----------

    fn trim_cap(&mut self) {
        while self.lines.len() > CONSOLE_CAP {
            self.lines.pop_front();
            self.cursor = self.cursor.saturating_sub(1);
            self.scroll.top = self.scroll.top.saturating_sub(1);
            self.partial_at = self.partial_at.and_then(|i| i.checked_sub(1));
            self.dropped = true;
        }
    }

    fn after_push(&mut self) {
        self.trim_cap();
        if self.follow {
            self.cursor = self.lines.len().saturating_sub(1);
        }
    }

    /// プロセスの出力 1 行を追加する (ANSI の色を解釈)。
    pub fn push_output(&mut self, raw: &str) {
        let mut segs = parse_ansi(raw);
        let text: String = segs.iter().map(|s| s.0.as_str()).collect();
        let level = self.classifier.classify(text.clone()).level;
        if segs.iter().all(|s| s.1 == Style::new()) {
            let base = lstyle(level);
            for s in &mut segs {
                s.1 = base;
            }
        }
        self.completion.observe(&text);
        self.lines.push_back(ConsoleLine { text, segs });
        self.after_push();
    }

    fn push_plain(&mut self, text: &str, style: Style) {
        self.lines.push_back(ConsoleLine {
            text: text.to_string(),
            segs: vec![(text.to_string(), style)],
        });
        self.after_push();
    }

    fn push_sys(&mut self, text: &str) {
        self.push_plain(text, Style::new().fg(Color::Cyan));
    }

    /// ログの行を足す。`replace` なら先頭は前の途中の行の続き、`partial` なら最後は途中の行。
    fn push_log_lines(
        &mut self,
        lines: Vec<crate::server::logs::LogLine>,
        replace: bool,
        partial: bool,
    ) {
        let mut old = self.partial_at.take().filter(|_| replace);
        let mut last = None;
        for l in lines {
            let text: String = crate::server::config::sanitize(&l.text);
            let st = lstyle(l.level);
            self.completion.observe(&text);
            let line = ConsoleLine {
                text: text.clone(),
                segs: vec![(text, st)],
            };
            let at = old.take().filter(|&i| i < self.lines.len());
            match at {
                Some(i) => self.lines[i] = line,
                None => self.lines.push_back(line),
            }
            last = Some(at.unwrap_or(self.lines.len() - 1));
        }
        self.partial_at = last.filter(|_| partial);
        self.after_push();
    }

    // ---------- 起動・停止 ----------

    fn request_start(&mut self, out: &mut Out) {
        if self.alive() {
            out.error(crate::t!("server.already_running"));
            return;
        }
        if let Some(sd) = out.sd.clone() {
            self.sd_start(&sd, out);
            return;
        }
        self.resolve_launch();
        let l = match self.launch.clone() {
            Some(Ok(l)) => l,
            Some(Err(e)) => {
                out.error(e);
                return;
            }
            None => return,
        };
        if read_eula(&self.dir) != Eula::Accepted {
            self.confirm = Some(Confirm::Eula);
            return;
        }
        // 古い推定ではなく、いま確認する (自分の子が終わった直後の再起動を誤って拒否しない)
        let (level, port) = crate::server::overview::read_props_basics(&self.dir);
        let st = probe_status(&self.dir, &level, port);
        if st.running() {
            out.error(crate::t!("server.the_server_seems_to"));
            return;
        }
        self.do_start(l, out);
    }

    /// systemd のユニットを `systemctl start` で起動する。
    fn sd_start(&mut self, sd: &SdOut, out: &mut Out) {
        if read_eula(&self.dir) != Eula::Accepted {
            self.confirm = Some(Confirm::Eula);
            return;
        }
        if out.running {
            out.error(crate::t!("server.the_server_seems_to"));
            return;
        }
        self.sd_action(sd, Verb::Start, out);
    }

    /// `systemctl <verb> <unit>` をバックグラウンドで実行する。
    fn sd_action(&mut self, sd: &SdOut, verb: Verb, out: &mut Out) {
        if let Some((_, disp)) = &self.sd_busy {
            out.error(crate::t!("sd.busy", cmd = disp.as_str()));
            return;
        }
        let disp = sd.spec.display(verb);
        self.sd_busy = Some((verb, disp.clone()));
        let mut msg = crate::t!(&format!("sd.progress.{}", verb.word()), cmd = disp.as_str());
        if matches!(verb, Verb::Stop | Verb::Restart)
            && matches!(
                sd.restart.as_str(),
                "always" | "on-failure" | "on-success" | "on-abnormal" | "on-abort"
            )
        {
            msg.push(' ');
            msg.push_str(&crate::t!("sd.restart_policy", r = sd.restart.as_str()));
        }
        self.push_sys(&msg);
        out.info(msg);
        out.effects.push(ShellEffect::Systemctl {
            op: 0,
            spec: sd.spec.clone(),
            verb,
        });
    }

    fn do_start(&mut self, l: Launch, out: &mut Out) {
        self.run += 1;
        self.starting = true;
        self.tail_active = false;
        self.tail_gen += 1;
        self.tail_state = None;
        self.crash_baseline = latest_crash(&self.dir).map(|c| c.name);
        self.classifier = Classifier::default();
        self.follow = true;
        self.completion.clear_online();
        self.push_sys(&crate::i18n::tr_args(
            "server.started",
            &[("0", (l.display).to_string())],
        ));
        self.cur = Some(l.clone());
        out.effects.push(ShellEffect::ServerStart {
            run: self.run,
            launch: Box::new(l),
        });
        out.info(crate::t!("server.starting"));
    }

    /// 停止を要求する (stop コマンドを標準入力へ)。
    pub fn begin_stop(&mut self, out: &mut Out) -> bool {
        let Some(c) = self.child.as_mut() else {
            if self.starting {
                out.error(crate::t!("server.starting_up_please_wait"));
            } else {
                out.error(crate::t!("server.no_server_was_started"));
            }
            return false;
        };
        if c.stop.is_some() {
            out.info(crate::t!("server.a_stop_was_already"));
            return true;
        }
        let (cmd, timeout) = self
            .cur
            .as_ref()
            .map(|l| (l.stop_command.clone(), l.stop_timeout_secs))
            .unwrap_or_else(|| ("stop".into(), 60));
        c.stop = Some(StopInfo {
            since: Instant::now(),
            timeout,
            timed_out: false,
        });
        out.effects.push(ShellEffect::ServerWrite {
            lines: vec![cmd.clone()],
        });
        self.push_plain(&format!("> {cmd}"), Style::new().fg(Color::LightCyan));
        out.info(crate::i18n::tr_args(
            "server.stopping_waits_up_to",
            &[("timeout", (timeout).to_string())],
        ));
        true
    }

    fn request_kill(&mut self, out: &mut Out) {
        if self.child.is_none() && out.sd.is_some() {
            self.confirm = Some(Confirm::Kill);
        } else if self.child.is_none() {
            out.error(crate::t!("server.no_server_was_started"));
        } else {
            self.confirm = Some(Confirm::Kill);
        }
    }

    fn crash_note(&self) -> String {
        match latest_crash(&self.dir) {
            Some(c) if self.crash_baseline.as_deref() != Some(c.name.as_str()) => {
                crate::i18n::tr_args("server.new_crash_report", &[("0", (c.name).to_string())])
            }
            _ => String::new(),
        }
    }

    // ---------- 受信 ----------

    pub fn apply(&mut self, msg: ServerMsg, out: &mut Out) {
        match msg {
            ServerMsg::Started { run, pid } => {
                if run != self.run {
                    return;
                }
                self.starting = false;
                self.child = Some(ChildInfo {
                    pid,
                    started: Instant::now(),
                    stop: None,
                });
                out.info(crate::i18n::tr_args(
                    "server.started_pid",
                    &[("pid", (pid).to_string())],
                ));
            }
            ServerMsg::SpawnFailed { run, err } => {
                if run != self.run {
                    return;
                }
                self.starting = false;
                self.restart = false;
                self.push_plain(&format!("--- {err} ---"), Style::new().fg(Color::Red));
                out.error(err);
            }
            ServerMsg::Line { run, text } => {
                if run == self.run {
                    self.push_output(&text);
                }
            }
            ServerMsg::Exited { run, code } => {
                if run != self.run {
                    return;
                }
                self.starting = false;
                self.child = None;
                self.completion.clear_online();
                let label = code.map_or(crate::t!("server.killed_by_signal").to_string(), |c| {
                    crate::i18n::tr_args("server.exit_code", &[("c", (c).to_string())])
                });
                let style = if code == Some(0) {
                    Style::new().fg(Color::Cyan)
                } else {
                    Style::new().fg(Color::Red)
                };
                self.push_plain(
                    &crate::i18n::tr_args(
                        "server.the_server_exited",
                        &[("label", (label).to_string())],
                    ),
                    style,
                );
                if code == Some(0) {
                    out.info(crate::i18n::tr_args(
                        "server.the_server_exited_2",
                        &[("label", (label).to_string())],
                    ));
                    if std::mem::take(&mut self.restart) {
                        self.request_start(out);
                    }
                } else {
                    let note = self.crash_note();
                    out.error(crate::i18n::tr_args(
                        "server.the_server_exited_abnormally",
                        &[("label", (label).to_string()), ("note", (note).to_string())],
                    ));
                    if std::mem::take(&mut self.restart) {
                        self.push_sys(&crate::t!("server.restart_cancelled_because_of"));
                    }
                }
            }
            ServerMsg::Notice { text } => out.error(text),
            ServerMsg::Ids(ids) => self.completion.set_ids(*ids),
            // 黙って送った `help` は覚えるだけ
            ServerMsg::Rcon {
                op: HELP_OP,
                result,
            } => {
                for (_, reply) in result.unwrap_or_default() {
                    self.completion
                        .add_commands(crate::completion::help_reply(&reply));
                }
            }
            ServerMsg::Rcon { result, .. } => match result {
                Ok(list) => {
                    for (cmd, reply) in list {
                        if cmd.trim_start_matches('/').starts_with("help") {
                            self.completion
                                .add_commands(crate::completion::help_reply(&reply));
                        }
                        self.push_plain(
                            &format!("[RCON] > {cmd}"),
                            Style::new().fg(Color::LightCyan),
                        );
                        for l in reply.lines() {
                            let t = format!("[RCON] {l}");
                            self.push_output(&t);
                        }
                    }
                }
                Err(e) => {
                    self.push_plain(&format!("[RCON] {e}"), Style::new().fg(Color::Red));
                    out.error(e);
                }
            },
            ServerMsg::Java(r) => self.java = Some(r),
            ServerMsg::SdStatus { .. } | ServerMsg::SdDetected(_) | ServerMsg::Ping(_) => {}
            // Shell が処理する
            ServerMsg::AddonHttp { .. }
            | ServerMsg::AddonExec { .. }
            | ServerMsg::AddonInstall(_)
            | ServerMsg::Wget { .. }
            | ServerMsg::AddonEdit { .. }
            | ServerMsg::AddonTail { .. } => {}
            ServerMsg::SdDone { result, .. } => {
                let disp = self
                    .sd_busy
                    .take()
                    .map(|(_, d)| d)
                    .unwrap_or_else(|| "systemctl".into());
                match result {
                    Ok(()) => {
                        let m = crate::t!("sd.done", cmd = disp.as_str());
                        self.push_sys(&m);
                        out.info(m);
                    }
                    Err(e) => {
                        let m = crate::t!("sd.failed", cmd = disp.as_str(), e = e.as_str());
                        self.push_plain(&format!("--- {m} ---"), Style::new().fg(Color::Red));
                        out.error(m);
                    }
                }
            }
            ServerMsg::Journal { generation, text } => {
                if generation == self.tail_gen && self.tail_active && self.journal {
                    self.push_output(&text);
                }
            }
            ServerMsg::JournalEnded { generation, result } => {
                if generation != self.tail_gen || !self.tail_active || !self.journal {
                    return;
                }
                self.journal = false;
                match result {
                    Ok(()) => self.push_sys(&crate::t!("sd.journal_ended")),
                    Err(e) => {
                        self.journal_failed = true;
                        let m = crate::t!("sd.journal_fallback", e = e.as_str());
                        self.push_plain(&m, Style::new().fg(Color::Red));
                        out.error(m);
                        self.tail_gen += 1;
                        self.tail_state = None;
                        out.effects.push(ShellEffect::TailLoad {
                            generation: self.tail_gen,
                            path: self.dir.join("logs").join("latest.log"),
                        });
                    }
                }
            }
            ServerMsg::TailLoaded { generation, result } => {
                if generation != self.tail_gen || !self.tail_active {
                    return;
                }
                match result {
                    Ok(l) => {
                        let partial = l.follow.as_ref().is_some_and(|f| !f.partial.is_empty());
                        self.tail_state = l.follow;
                        self.dropped |= l.truncated;
                        self.push_log_lines(l.lines, false, partial);
                    }
                    Err(e) => {
                        self.push_plain(
                            &crate::i18n::tr_args(
                                "server.cannot_read_latest_log",
                                &[("e", (e).to_string())],
                            ),
                            Style::new().fg(Color::Red),
                        );
                    }
                }
            }
            ServerMsg::TailPolled { generation, poll } => {
                if generation != self.tail_gen || !self.tail_active {
                    return;
                }
                self.tail_inflight = false;
                match poll {
                    Poll::Unchanged | Poll::Gone => {}
                    Poll::Appended {
                        state,
                        lines,
                        replace,
                    } => {
                        let partial = !state.partial.is_empty();
                        self.tail_state = Some(state);
                        self.push_log_lines(lines, replace, partial);
                    }
                    Poll::Reset => {
                        self.tail_state = None;
                        self.push_sys(&crate::t!("server.latest_log_was_replaced"));
                        self.tail_gen += 1;
                        out.effects.push(ShellEffect::TailLoad {
                            generation: self.tail_gen,
                            path: self.dir.join("logs").join("latest.log"),
                        });
                    }
                }
            }
        }
    }

    /// 定期処理: 停止のタイムアウト、別プロセスのサーバーのログ追従。
    pub fn tick(&mut self, out: &mut Out, active: bool) {
        self.sender = out.sender;
        if let Some(c) = &mut self.child
            && let Some(s) = &mut c.stop
            && !s.timed_out
            && s.since.elapsed() >= Duration::from_secs(s.timeout)
        {
            s.timed_out = true;
            let t = s.timeout;
            out.error(crate::i18n::tr_args(
                "server.the_stop_did_not",
                &[("t", (t).to_string())],
            ));
        }
        self.sync_tail(out, active);
    }

    fn sync_tail(&mut self, out: &mut Out, active: bool) {
        let external = out.running && !self.alive();
        if external && !self.tail_active && active {
            self.tail_active = true;
            self.tail_gen += 1;
            self.tail_inflight = false;
            self.tail_state = None;
            self.push_sys(&crate::t!("server.running_in_another_process"));
            match out
                .sd
                .as_ref()
                .filter(|s| s.journal && !self.journal_failed)
            {
                Some(sd) => {
                    self.journal = true;
                    self.push_sys(&crate::t!(
                        "sd.following_journal",
                        unit = sd.spec.unit.as_str()
                    ));
                    out.effects.push(ShellEffect::JournalStart {
                        generation: self.tail_gen,
                        spec: sd.spec.clone(),
                    });
                }
                None => out.effects.push(ShellEffect::TailLoad {
                    generation: self.tail_gen,
                    path: self.dir.join("logs").join("latest.log"),
                }),
            }
        } else if !external && self.tail_active {
            if std::mem::take(&mut self.journal) {
                out.effects.push(ShellEffect::JournalStop);
            }
            self.journal_failed = false;
            self.tail_active = false;
            self.tail_gen += 1;
            self.tail_state = None;
            self.tail_inflight = false;
            self.push_sys(&crate::t!("server.stopped_following_the_log"));
        } else if self.tail_active
            && active
            && !self.journal
            && !self.tail_inflight
            && let Some(st) = self.tail_state.clone()
        {
            self.tail_inflight = true;
            out.effects.push(ShellEffect::TailPoll {
                generation: self.tail_gen,
                state: st,
            });
        }
    }

    // ---------- 入力 ----------

    fn send_line(&mut self, line: &str, out: &mut Out) {
        let line: String = line.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        let line = line.trim_end().to_string();
        if line.is_empty() {
            return;
        }
        self.completion.sent(&line);
        if self.history.last() != Some(&line) {
            self.history.push(line.clone());
        }
        match out.sender {
            Sender::None => out.error(crate::t!("server.no_way_to_send")),
            Sender::Child | Sender::Fifo => {
                self.push_plain(&format!("> {line}"), Style::new().fg(Color::LightCyan));
                out.effects.push(ShellEffect::Send { lines: vec![line] });
            }
            // RCON の結果は応答と一緒にコンソールへ出る
            Sender::Rcon => out.effects.push(ShellEffect::Send { lines: vec![line] }),
        }
    }

    fn input_key(&mut self, key: KeyEvent, out: &mut Out) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let step = match key.code {
            KeyCode::Tab => Some(true),
            KeyCode::BackTab => Some(false),
            KeyCode::Char('n') if ctrl => Some(true),
            KeyCode::Char('p') if ctrl => Some(false),
            _ => None,
        };
        if let Some(forward) = step {
            if let Some(b) = &mut self.input {
                self.completion.cycle(b, forward);
            }
            return;
        }
        // ほかのキーは、選んでいる候補を確定する
        self.completion.reset();
        match key.code {
            KeyCode::Esc => {
                self.input = None;
                self.hist_pos = None;
            }
            KeyCode::Enter => {
                let line = self.input.take().unwrap_or_default();
                self.hist_pos = None;
                self.send_line(&line, out);
                // 続けて入力できるよう、入力モードは保つ
                self.input = Some(String::new());
            }
            KeyCode::Backspace => {
                if let Some(b) = &mut self.input {
                    b.pop();
                }
            }
            KeyCode::Char('u') if ctrl => {
                if let Some(b) = &mut self.input {
                    b.clear();
                }
            }
            KeyCode::Up | KeyCode::Down => {
                if self.history.is_empty() {
                    return;
                }
                let n = self.history.len();
                let pos = match (key.code, self.hist_pos) {
                    (KeyCode::Up, None) => n - 1,
                    (KeyCode::Up, Some(p)) => p.saturating_sub(1),
                    (_, None) => return,
                    (_, Some(p)) if p + 1 >= n => {
                        self.hist_pos = None;
                        self.input = Some(String::new());
                        self.completion.hide();
                        return;
                    }
                    (_, Some(p)) => p + 1,
                };
                self.completion.hide();
                self.hist_pos = Some(pos);
                self.input = Some(self.history[pos].clone());
            }
            KeyCode::Char(c) if !ctrl => {
                if let Some(b) = &mut self.input {
                    b.push(c);
                }
            }
            _ => {}
        }
    }

    /// 入力モードに入るとき: 候補の材料をそろえる。
    fn start_completion(&mut self, out: &mut Out) {
        if !self.completion.enabled {
            return;
        }
        let mc = self.info.mc_version.clone();
        self.completion.open(&self.dir, mc.as_deref());
        if !std::mem::replace(&mut self.completion.ids_requested, true) {
            out.effects.push(ShellEffect::LoadIds {
                dir: self.dir.clone(),
                mc,
            });
        }
        // 標準入力や FIFO には自動で送らない (コンソールに出てしまう)
        if out.sender == Sender::Rcon
            && !self.completion.help_requested
            && let Some((port, password)) = crate::server::rcon::settings(&self.dir)
        {
            self.completion.help_requested = true;
            out.effects.push(ShellEffect::RconSend {
                op: HELP_OP,
                port,
                password,
                lines: vec!["help".into()],
            });
        }
    }

    fn confirm_key(&mut self, key: KeyEvent, out: &mut Out) {
        let Some(c) = self.confirm.take() else { return };
        if !matches!(key.code, KeyCode::Char('y' | 'Y')) {
            out.info(crate::t!("app.cancelled"));
            return;
        }
        match c {
            Confirm::Eula => match accept_eula(&self.dir) {
                Ok(()) => {
                    out.info(crate::t!("overview.wrote_eula_true_to"));
                    self.request_start(out);
                }
                Err(e) => out.error(crate::i18n::tr_args(
                    "overview.cannot_write_eula_txt",
                    &[("e", (e).to_string())],
                )),
            },
            Confirm::Stop => match out.sd.clone() {
                Some(sd) if self.child.is_none() => self.sd_action(&sd, Verb::Stop, out),
                _ => {
                    self.begin_stop(out);
                }
            },
            Confirm::Kill => {
                if let Some(sd) = out.sd.clone().filter(|_| self.child.is_none()) {
                    self.sd_action(&sd, Verb::Kill, out);
                } else if self.child.is_some() {
                    out.effects.push(ShellEffect::ServerKill);
                    self.push_sys(&crate::t!("server.killed"));
                    out.info(crate::t!("server.killing"));
                }
            }
        }
    }

    // ---------- 検索 ----------

    fn find(&self, from: usize, forward: bool, pat: &str) -> Option<usize> {
        let n = self.lines.len();
        if n == 0 {
            return None;
        }
        let pat = pat.to_ascii_lowercase();
        (1..=n)
            .map(|s| {
                if forward {
                    (from + s) % n
                } else {
                    (from + n - (s % n)) % n
                }
            })
            .find(|&i| self.lines[i].text.to_ascii_lowercase().contains(&pat))
    }

    fn state_title(&self) -> String {
        if self.starting {
            return crate::t!("server.starting_2");
        }
        if let Some(c) = &self.child {
            if let Some(s) = &c.stop {
                let left = s.timeout.saturating_sub(s.since.elapsed().as_secs());
                return if s.timed_out {
                    crate::i18n::tr_args(
                        "server.stop_timed_out_kill",
                        &[("0", (c.pid).to_string())],
                    )
                } else {
                    crate::i18n::tr_args(
                        "server.stopping_s_left_pid",
                        &[("left", (left).to_string()), ("0", (c.pid).to_string())],
                    )
                };
            }
            return crate::i18n::tr_args(
                "server.running_pid_up",
                &[
                    ("0", (c.pid).to_string()),
                    ("1", (fmt_hms(c.started.elapsed().as_secs())).to_string()),
                ],
            );
        }
        if self.tail_active {
            return crate::t!("server.running_other_process_followin");
        }
        crate::t!("overview.stopped")
    }
}

impl Pane for ServerTab {
    fn prompting(&self) -> bool {
        self.confirm.is_some()
    }

    fn captures_input(&self) -> bool {
        self.input.is_some() || self.confirm.is_some()
    }

    fn upload_source(&self) -> Option<(String, Vec<String>)> {
        Some((
            crate::t!("mclogs.console_name"),
            self.console_texts()
                .iter()
                .map(|l| crate::mclogs::strip_ansi(l))
                .collect(),
        ))
    }

    fn on_key(&mut self, key: KeyEvent, count: Option<usize>, out: &mut Out) {
        self.sender = out.sender;
        if self.confirm.is_some() {
            self.confirm_key(key, out);
            return;
        }
        if self.input.is_some() {
            self.input_key(key, out);
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let before = self.cursor;
        if self.scroll_within(&key, count) {
            return;
        }
        // 長くない行では Ctrl-e / Ctrl-y は j / k と同じ
        let key = match key.code {
            KeyCode::Char('e') if ctrl => KeyEvent::from(KeyCode::Down),
            KeyCode::Char('y') if ctrl => KeyEvent::from(KeyCode::Up),
            _ => key,
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if let Some(c) = nav(self.cursor, self.lines.len(), self.view_rows, &key, count) {
            self.cursor = c;
            let last = self.lines.len().saturating_sub(1);
            let g = matches!(key.code, KeyCode::Char('G') | KeyCode::End) && count.is_none();
            if g || (self.cursor == last && c >= before) {
                self.follow = true;
            } else if self.cursor < before {
                self.follow = false;
            }
            return;
        }
        match key.code {
            KeyCode::Char('S') if !ctrl => self.request_start(out),
            KeyCode::Char('X') if !ctrl => {
                if self.child.is_some() || out.sd.is_some() {
                    self.confirm = Some(Confirm::Stop);
                } else {
                    out.error(crate::t!("server.no_server_was_started"));
                }
            }
            KeyCode::Char('i') if !ctrl => {
                if out.sender.available() {
                    self.input = Some(String::new());
                    self.hist_pos = None;
                    self.start_completion(out);
                } else {
                    out.error(crate::t!("server.no_way_to_send"));
                }
            }
            KeyCode::Char('w') if !ctrl => {
                let on = self.nowrap;
                self.set_wrap(on, out);
            }
            KeyCode::Char('0') | KeyCode::Right | KeyCode::Left if !self.nowrap => {
                out.info(crate::t!("wrap.no_hscroll"));
            }
            KeyCode::Char('0') => self.xoff = 0,
            KeyCode::Right => self.xoff += 8 * count.unwrap_or(1),
            KeyCode::Left => self.xoff = self.xoff.saturating_sub(8 * count.unwrap_or(1)),
            _ => {}
        }
    }

    fn goto_line(&mut self, n: usize) {
        if !self.lines.is_empty() {
            self.cursor = n.saturating_sub(1).min(self.lines.len() - 1);
            self.follow = false;
        }
    }

    fn command(&mut self, cmd: &str, out: &mut Out) -> bool {
        self.sender = out.sender;
        match cmd {
            "start" => self.request_start(out),
            "stop" => match out.sd.clone() {
                Some(sd) if self.child.is_none() => self.sd_action(&sd, Verb::Stop, out),
                _ => {
                    self.begin_stop(out);
                }
            },
            "kill" => self.request_kill(out),
            "restart" => {
                if let Some(sd) = out.sd.clone().filter(|_| self.child.is_none()) {
                    self.sd_action(&sd, Verb::Restart, out);
                } else if self.child.is_some() {
                    if self.begin_stop(out) {
                        self.restart = true;
                    }
                } else {
                    self.request_start(out);
                }
            }
            "startcmd" => {
                self.resolve_launch();
                match &self.launch {
                    Some(Ok(l)) => out.info(format!("{} [{}]", l.display, l.source)),
                    Some(Err(e)) => out.error(e.clone()),
                    None => {}
                }
            }
            "clear" => {
                self.lines.clear();
                self.cursor = 0;
                self.scroll = Scroll::default();
                self.dropped = false;
                self.partial_at = None;
            }
            "set wrap" | "set nowrap" => self.set_wrap(cmd == "set wrap", out),
            _ => return false,
        }
        true
    }

    fn searchable(&self) -> bool {
        true
    }

    fn search(&mut self, pat: &str, forward: bool, out: &mut Out) {
        self.search = Some(pat.to_string());
        match self.find(self.cursor, forward, pat) {
            Some(i) => {
                self.cursor = i;
                self.follow = false;
            }
            None => out.error(crate::i18n::tr_args(
                "app.e486_pattern_not_found",
                &[("pat", (pat).to_string())],
            )),
        }
    }

    fn search_next(&mut self, reverse: bool, count: usize, out: &mut Out) {
        let Some(p) = self.search.clone() else {
            out.error(crate::t!("config.e35_no_previous_search"));
            return;
        };
        for _ in 0..count.max(1) {
            if let Some(i) = self.find(self.cursor, !reverse, &p) {
                self.cursor = i;
                self.follow = false;
            }
        }
    }

    fn on_prefixed(&mut self, prefix: char, key: KeyEvent, count: Option<usize>) {
        if prefix != 'z' || !self.nowrap {
            return;
        }
        let n = 8 * count.unwrap_or(1).max(1);
        match key.code {
            KeyCode::Char('h') => self.xoff = self.xoff.saturating_sub(n),
            KeyCode::Char('l') => self.xoff += n,
            _ => {}
        }
    }

    fn on_activate(&mut self, out: &mut Out) {
        self.sender = out.sender;
        self.resolve_launch();
        self.sync_tail(out, true);
    }

    fn hint(&self) -> String {
        if let Some(c) = &self.confirm {
            return c.prompt();
        }
        if self.input.is_some() {
            return crate::t!("server.typing_enter_send_esc");
        }
        crate::t!("server.start_stop_input_search")
    }

    fn ruler(&self) -> String {
        if self.lines.is_empty() {
            "0/0".into()
        } else {
            format!("{}/{}", self.cursor + 1, self.lines.len())
        }
    }

    fn help_lines(&self) -> Vec<String> {
        vec![
            crate::t!("server.server_tab_start_stop"),
            crate::t!("server.start_starts_asks_if"),
            crate::t!("server.kill_force_kill_asks"),
            crate::t!("server.restart_stop_then_start"),
            crate::t!("server.startcmd_show_the_start"),
            crate::t!("server.while_typing_enter_send"),
            crate::t!("server.completion_help"),
            crate::t!("server.start_command_mcsrv_tui"),
            crate::t!("server.otherwise_auto_detected_run"),
            crate::t!("server.sender_started_by_us"),
            crate::t!("sd.help_server"),
            crate::t!("server.on_quit_if_running"),
        ]
    }

    fn draw(&mut self, f: &mut Frame, area: Rect, ctx: &DrawCtx) {
        let state = match &ctx.sd {
            Some(v) if !self.alive() => v.state_text(),
            _ => self.state_title(),
        };
        let title = crate::i18n::tr_args("server.server", &[("0", state)]);
        let room = usize::from(area.width.saturating_sub(2));
        let mut block = Block::bordered().title(wrap::truncate(&title, room));
        if self.dropped {
            let note = crate::t!("server.older_lines_omitted", n = CONSOLE_CAP);
            block = block.title_bottom(wrap::truncate(&note, room));
        }
        let inner = block.inner(area);
        f.render_widget(block, area);
        let input_h = u16::from(self.input.is_some() && inner.height > 3);
        let dim = Style::new().fg(Color::DarkGray);
        let cmd_line = match (&ctx.sd, &self.launch) {
            (Some(v), _) => v.unit_line(),
            (None, Some(Ok(l))) => {
                crate::i18n::tr_args("server.start_command", &[("0", (l.display).to_string())])
            }
            (None, Some(Err(e))) => e.clone(),
            (None, None) => String::new(),
        };
        let sender = match self.sender {
            Sender::Child => crate::t!("server.stdin"),
            Sender::Rcon => "RCON".to_string(),
            Sender::Fifo => "FIFO".to_string(),
            Sender::None => crate::t!("overview.none"),
        };
        let mut l2 = vec![Span::styled(
            crate::i18n::tr_args("server.sender", &[("sender", (sender).to_string())]),
            dim,
        )];
        match (&self.java_text(), self.java_warning()) {
            (_, Some(w)) => l2.push(Span::styled(format!("  {w}"), Style::new().fg(Color::Red))),
            (Some(j), None) => l2.push(Span::styled(format!("  {j}"), dim)),
            _ => {}
        }
        if self.sender == Sender::None && self.tail_active {
            l2.push(Span::styled(crate::t!("server.enable_rcon_to_send"), dim));
        }
        let head = wrap::wrap_lines(
            &[Line::from(Span::styled(cmd_line, dim)), Line::from(l2)],
            inner.width.into(),
            true,
        );
        // 見出しは折り返すが、コンソールの場所は残す
        let cap = if self.lines.is_empty() {
            inner.height.saturating_sub(2)
        } else {
            (inner.height / 3).max(2)
        };
        let info_h = (head.len() as u16)
            .min(cap)
            .min(inner.height.saturating_sub(1));
        let [info, body, inp] = Layout::vertical([
            Constraint::Length(info_h),
            Constraint::Min(0),
            Constraint::Length(input_h),
        ])
        .areas(inner);
        f.render_widget(Paragraph::new(head), info);

        self.view_rows = (body.height as usize).max(1);
        self.view_width = (body.width as usize).max(1);
        self.cursor = self.cursor.min(self.lines.len().saturating_sub(1));
        let rows = self.screen();
        if rows.is_empty() {
            f.render_widget(
                Paragraph::new(crate::t!("server.s_to_start_startcmd"))
                    .style(dim)
                    .wrap(ratatui::widgets::Wrap { trim: false }),
                body,
            );
        } else {
            f.render_widget(Paragraph::new(rows), body);
        }
        if let Some(buf) = &self.input
            && inp.height > 0
        {
            // 長いときは末尾 (カーソルの位置) が見えるようにする
            let room = (inp.width as usize).saturating_sub(3);
            let mut shown = buf.as_str();
            while Span::raw(shown).width() > room {
                let mut it = shown.chars();
                it.next();
                shown = it.as_str();
            }
            let t = format!("> {shown}");
            let x = inp.x + Line::from(t.clone()).width().min(inp.width as usize) as u16;
            f.render_widget(Paragraph::new(t).style(Style::new().fg(Color::Yellow)), inp);
            if x < inp.x + inp.width {
                f.set_cursor_position((x, inp.y));
            }
            // 候補は入力欄より上だけに出す
            self.completion.draw(f, body, buf, x);
        }
    }
}

impl ServerTab {
    fn breaks(&self, text: &str) -> Vec<usize> {
        let indent = wrap::indent_for(self.view_width);
        wrap::breaks(text, self.view_width, indent, false)
    }

    fn rows_of(&self, i: usize) -> usize {
        if self.nowrap {
            1
        } else {
            self.breaks(&self.lines[i].text).len()
        }
    }

    fn screen(&mut self) -> Vec<Line<'static>> {
        let mut scroll = self.scroll;
        let (n, h) = (self.lines.len(), self.view_rows);
        scroll.place(self.cursor, n, h, self.follow, |i| self.rows_of(i));
        self.scroll = scroll;
        let indent = wrap::indent_for(self.view_width);
        let search = self.search.as_deref().filter(|p| !p.is_empty());
        let mut out = Vec::new();
        let mut skip = scroll.sub;
        for i in scroll.top..n {
            let (xoff, limit) = if self.nowrap {
                (self.xoff, Some(self.view_width))
            } else {
                (0, None)
            };
            let (text, segs) = render_console_line(&self.lines[i], xoff, limit, search);
            let starts = if self.nowrap {
                vec![0]
            } else {
                self.breaks(&text)
            };
            for r in skip..starts.len() {
                if out.len() >= h {
                    return out;
                }
                let end = starts.get(r + 1).copied().unwrap_or(text.len());
                let mut spans = Vec::new();
                if r > 0 && indent > 0 {
                    spans.push(Span::raw(" ".repeat(indent)));
                }
                spans.extend(wrap::slice(&text, &segs, starts[r]..end));
                let mut line = Line::from(spans);
                if i == self.cursor && !self.follow {
                    line = line.style(Style::new().add_modifier(Modifier::REVERSED));
                }
                out.push(line);
            }
            skip = 0;
            if out.len() >= h {
                break;
            }
        }
        out
    }

    /// 画面より長いカーソル行の中を移動する。
    fn scroll_within(&mut self, key: &KeyEvent, count: Option<usize>) -> bool {
        if self.nowrap || self.lines.is_empty() {
            return false;
        }
        let Some(delta) = within_delta(key, count, self.view_rows) else {
            return false;
        };
        let cursor = self.cursor.min(self.lines.len() - 1);
        let rows = self.rows_of(cursor);
        let moved = self.scroll.within(cursor, self.view_rows, delta, rows);
        if moved {
            self.follow =
                cursor + 1 == self.lines.len() && self.scroll.sub + self.view_rows >= rows;
        }
        moved
    }

    fn set_wrap(&mut self, on: bool, out: &mut Out) {
        self.nowrap = !on;
        self.xoff = 0;
        out.info(if on {
            crate::t!("wrap.on")
        } else {
            crate::t!("wrap.off")
        });
    }
}

/// コンソールの 1 行を (文字列, スタイルの区間) にする (横スクロール・検索ハイライト込み)。
/// `limit` は折り返さないときの上限 (画面の幅)。
fn render_console_line(
    l: &ConsoleLine,
    xoff: usize,
    limit: Option<usize>,
    search: Option<&str>,
) -> (String, Vec<(usize, Style)>) {
    let mut marks: Vec<(usize, usize)> = Vec::new();
    if let Some(p) = search {
        let lower = l.text.to_ascii_lowercase();
        let pl = p.to_ascii_lowercase();
        let mut pos = 0;
        while let Some(off) = lower[pos..].find(&pl) {
            marks.push((pos + off, pos + off + pl.len()));
            pos += off + pl.len();
        }
    }
    let mut out = String::new();
    let mut segs: Vec<(usize, Style)> = Vec::new();
    let mut byte = 0usize;
    let mut idx = 0usize;
    let mut mark = 0usize;
    'all: for (text, style) in &l.segs {
        for ch in text.chars() {
            let bi = byte;
            byte += ch.len_utf8();
            idx += 1;
            if idx <= xoff || ch.is_control() {
                continue;
            }
            if limit.is_some_and(|w| idx > xoff + w) {
                break 'all;
            }
            while marks.get(mark).is_some_and(|m| m.1 <= bi) {
                mark += 1;
            }
            let mut st = *style;
            if marks.get(mark).is_some_and(|m| m.0 <= bi) {
                st = st.add_modifier(Modifier::REVERSED).fg(Color::Yellow);
            }
            out.push(ch);
            match segs.last_mut() {
                Some(last) if last.1 == st => last.0 = out.len(),
                _ => segs.push((out.len(), st)),
            }
        }
    }
    (out, segs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ansi_colors_are_parsed_and_other_sequences_stripped() {
        let v = parse_ansi("\x1b[31mred\x1b[0m plain \x1b[1;32mgreen\x1b[m\x1b[2K\r");
        let texts: Vec<_> = v.iter().map(|s| s.0.as_str()).collect();
        assert_eq!(texts, ["red", " plain ", "green"]);
        assert_eq!(v[0].1.fg, Some(Color::Red));
        assert_eq!(v[1].1, Style::new());
        assert_eq!(v[2].1.fg, Some(Color::Green));
        let rgb = parse_ansi("\x1b[38;2;1;2;3mx\x1b[38;5;200my");
        assert_eq!(rgb[0].1.fg, Some(Color::Rgb(1, 2, 3)));
        assert_eq!(rgb[1].1.fg, Some(Color::Indexed(200)));
        // 壊れた列でも落ちない
        let _ = parse_ansi("\x1b[");
        let _ = parse_ansi("\x1b]0;title");
        assert_eq!(parse_ansi("a\tb")[0].0, "a    b");
    }
}
