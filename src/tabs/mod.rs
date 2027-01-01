//! タブの枠組み。新しいタブは `Pane` を実装し、`TabId` と `Shell` に登録する。

pub mod config;
pub mod logview;
pub mod modrinth;
pub mod overview;
pub mod players;
pub mod server;
pub mod settings;
pub mod worlds;

use std::path::PathBuf;

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;

use crate::server::logs::{FollowState, LogSource};

/// タブの種類。表示順は `shell::tabs_for` が決める。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabId {
    Overview,
    Mods,
    Plugins,
    Settings,
    Logs,
    Worlds,
    Players,
    Config,
    Server,
    Modrinth,
    /// アドオンのタブ (`Shell::addon_tabs` の番号)。
    Addon(u8),
}

impl TabId {
    pub fn label(self) -> String {
        match self {
            TabId::Overview => crate::t!("tab.overview"),
            TabId::Mods => "MOD".to_string(),
            TabId::Plugins => crate::t!("tab.plugins"),
            TabId::Settings => crate::t!("tab.settings"),
            TabId::Logs => crate::t!("tab.logs"),
            TabId::Worlds => crate::t!("tab.worlds"),
            TabId::Players => crate::t!("tab.players"),
            TabId::Config => crate::t!("tab.config"),
            TabId::Server => crate::t!("tab.server"),
            TabId::Modrinth => crate::t!("tab.modrinth"),
            // 表示名は Shell::tab_label が持つ
            TabId::Addon(_) => "addon".to_string(),
        }
    }
}

/// Shell が実行する副作用 (main が実行する)。
#[derive(Debug)]
pub enum ShellEffect {
    /// MOD タブの副作用。
    Mods(crate::app::Effect),
    /// プラグインタブの副作用 (種類は MOD と同じ)。
    Plugins(crate::app::Effect),
    /// 概要の収集 (すぐ分かる情報 → サイズ)。
    LoadOverview { generation: u64, dir: PathBuf },
    /// 起動状態の確認。
    ProbeStatus {
        generation: u64,
        dir: PathBuf,
        level: String,
        port: u16,
    },
    /// ログ一覧の取得。
    ListLogs { generation: u64, dir: PathBuf },
    /// ワールド・バックアップ・データパックの一覧。
    LoadWorlds { generation: u64, dir: PathBuf },
    /// ワールドのバックアップ (zip) を作る。
    StartBackup {
        op: u64,
        dir: PathBuf,
        level: String,
        stamp: String,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    },
    /// バックアップからの復元。
    StartRestore {
        op: u64,
        dir: PathBuf,
        level: String,
        backup: PathBuf,
        stamp: String,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    },
    /// Mojang API でプレイヤー名から UUID を引く。
    LookupPlayer { op: u64, name: String, base: String },
    /// サーバーを起動する (子プロセス。`run` は起動ごとの番号)。
    ServerStart {
        run: u64,
        launch: Box<crate::server::launch::Launch>,
    },
    /// 子プロセスの標準入力へ 1 行ずつ送る。
    ServerWrite { lines: Vec<String> },
    /// 子プロセスを (プロセスグループごと) 強制終了する。
    ServerKill,
    /// RCON でコマンドを順に実行する。
    RconSend {
        op: u64,
        port: u16,
        password: crate::server::rcon::Secret,
        lines: Vec<String>,
    },
    /// `systemctl` を実行する (結果は `ServerMsg::SdStatus` / `SdDone`)。
    Systemctl {
        op: u64,
        spec: crate::server::systemd::SdSpec,
        verb: crate::server::systemd::Verb,
    },
    /// 動いているサーバーの systemd ユニットを探す。
    SdDetect { dir: PathBuf, port: u16 },
    /// FIFO へ 1 行ずつ書く (ブロックしない)。
    FifoWrite { path: PathBuf, lines: Vec<String> },
    /// `journalctl -f` でコンソールを追う。
    JournalStart {
        generation: u64,
        spec: crate::server::systemd::SdSpec,
    },
    /// `journalctl -f` を止める。
    JournalStop,
    /// 外部からの疎通確認 (公開 API に問い合わせる)。
    Ping {
        op: u64,
        req: Box<crate::server::status::PingReq>,
    },
    /// アドオンの `mcsrv.http`。
    AddonHttp {
        epoch: u64,
        id: u64,
        req: crate::addon::api::HttpReq,
    },
    /// アドオンの `mcsrv.exec` (作業フォルダはアドオンのフォルダ)。
    /// アドオンの `mcsrv.ui.edit` (画面を一時的に戻してエディタを開く)。
    AddonEdit {
        epoch: u64,
        id: u64,
        path: PathBuf,
        line: Option<usize>,
    },
    /// アドオンの取得・書き込み (別スレッドで行う)。
    AddonInstall(Box<crate::addon::install::Job>),
    /// `:wget` の通信 (別スレッドで行う)。
    Wget(Box<crate::wget::Start>),
    AddonExec {
        epoch: u64,
        id: u64,
        argv: Vec<String>,
        cwd: PathBuf,
    },
    /// アドオンのログイベント用の latest.log の追従。
    AddonTail {
        epoch: u64,
        path: PathBuf,
        tail: crate::addon::Tail,
    },
    /// コマンドの送信 (送信先は Shell が決めて ServerWrite / RconSend に置き換える)。
    Send { lines: Vec<String> },
    /// 予測変換の ID を jar から読む。
    LoadIds { dir: PathBuf, mc: Option<String> },
    /// `<java> -version` を実行する。
    JavaCheck { java: String },
    /// 起動中サーバーの latest.log の読み込み (コンソールの表示用)。
    TailLoad { generation: u64, path: PathBuf },
    /// 同じく追記の確認。
    TailPoll { generation: u64, state: FollowState },
    /// 外部エディタでファイルを開く (端末の退避・復帰は main が行う)。
    RunEditor { path: PathBuf },
    /// mclo.gs へログをアップロードする (`body` は JSON)。
    Upload {
        base: String,
        body: String,
        file: String,
    },
    /// mclo.gs のログを削除する。
    DeleteUpload {
        base: String,
        id: String,
        token: String,
    },
    /// OSC 52 でクリップボードへ (端末への書き込みは main が行う)。
    Clipboard(String),
    /// ブラウザで URL を開く (できる範囲で)。
    OpenUrl(String),
    /// Modrinth の閲覧 (検索・詳細・バージョン)。
    Modrinth {
        generation: u64,
        base: String,
        req: crate::api::browse::BrowseReq,
    },
    /// Modrinth ビューアからの導入 (ダウンロード → 検証 → 差し替え)。
    ModrinthInstall {
        generation: u64,
        items: Vec<crate::update::InstallItem>,
    },
    /// Modrinth のアイコン取得。
    ModrinthIcon {
        generation: u64,
        req: crate::icon::IconRequest,
    },
    /// ログの読み込み。
    LoadLog { generation: u64, source: LogSource },
    /// ログの追記確認。
    PollLog { generation: u64, state: FollowState },
}

/// タブ側の処理から Shell へ返すもの。
#[derive(Debug)]
pub struct Out {
    pub dir: PathBuf,
    /// サーバーが (推定で) 起動中か。
    pub running: bool,
    pub effects: Vec<ShellEffect>,
    pub message: Option<(String, bool)>,
    /// コマンドの送信先。
    pub sender: Sender,
    /// systemd で管理するユニットが分かっているとき。
    pub sd: Option<SdOut>,
}

/// タブ側へ渡す systemd の情報。
#[derive(Debug, Clone)]
pub struct SdOut {
    pub spec: crate::server::systemd::SdSpec,
    /// コンソールを journal から追うか。
    pub journal: bool,
    /// ユニットの `Restart=` (分かっていれば)。
    pub restart: String,
}

/// サーバーへコマンドを送る手段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sender {
    #[default]
    None,
    /// このTUIが起動した子プロセスの標準入力。
    Child,
    /// RCON。
    Rcon,
    /// FIFO (`stdin_fifo`)。
    Fifo,
}

impl Sender {
    pub fn available(self) -> bool {
        self != Sender::None
    }
}

impl Out {
    pub fn new(dir: PathBuf, running: bool) -> Self {
        Self {
            dir,
            running,
            effects: Vec::new(),
            message: None,
            sender: Sender::None,
            sd: None,
        }
    }
    pub fn info(&mut self, s: impl Into<String>) {
        self.message = Some((s.into(), false));
    }
    pub fn error(&mut self, s: impl Into<String>) {
        self.message = Some((s.into(), true));
    }
}

/// 描画時に各タブへ渡す共通情報。
#[derive(Debug, Clone)]
pub struct DrawCtx {
    /// このTUIが起動したサーバー: (PID, 稼働秒)。
    pub server_ours: Option<(u32, u64)>,
    /// Java の確認結果の表示 (確認前は None)。
    pub java_text: Option<String>,
    pub java_warning: Option<String>,
    /// (総数, 有効, 無効, 更新あり)
    pub mod_counts: (usize, usize, usize, usize),
    pub mods_missing: bool,
    pub mods_loaded: bool,
    /// プラグインタブがあるとき: None なら plugins フォルダが無い。
    pub plugin_counts: Option<Option<(usize, usize, usize, usize)>>,
    /// systemd のユニットが分かっているとき。
    pub sd: Option<SdView>,
    /// 外部からの疎通確認の状態。
    pub ping: crate::server::status::PingState,
}

/// 描画用の systemd の状態。
#[derive(Debug, Clone)]
pub struct SdView {
    pub unit: String,
    pub scope: crate::server::systemd::Scope,
    /// 設定ではなく自動検出で分かったユニットか。
    pub detected: bool,
    /// None は取得前。
    pub status: Option<Result<crate::server::systemd::UnitStatus, String>>,
}

impl SdView {
    /// 状態の 1 行 (例: `起動中 (systemd: minecraft.service, PID 123, 稼働 00:01:02)`)。
    pub fn state_text(&self) -> String {
        let unit = self.unit.as_str();
        match &self.status {
            None => crate::t!("sd.state.checking", unit = unit),
            Some(Err(_)) => crate::t!("sd.state.error", unit = unit),
            Some(Ok(st)) => match st.active.as_str() {
                "active" => {
                    let up = st
                        .uptime_secs
                        .map(crate::server::systemd::fmt_uptime)
                        .unwrap_or_else(|| "-".into());
                    crate::t!("sd.state.active", unit = unit, pid = st.main_pid, up = up)
                }
                "activating" => crate::t!("sd.state.activating", unit = unit),
                "deactivating" => crate::t!("sd.state.deactivating", unit = unit),
                "failed" => crate::t!("sd.state.failed", unit = unit, result = st.result.as_str()),
                "inactive" => crate::t!("sd.state.inactive", unit = unit),
                other => crate::t!("sd.state.other", unit = unit, state = other),
            },
        }
    }

    /// 状態の色。
    pub fn state_color(&self) -> ratatui::style::Color {
        use ratatui::style::Color;
        match &self.status {
            Some(Ok(st)) => match st.active.as_str() {
                "active" => Color::Green,
                "failed" => Color::Red,
                "activating" | "deactivating" => Color::Yellow,
                _ => Color::Reset,
            },
            Some(Err(_)) => Color::Red,
            None => Color::DarkGray,
        }
    }

    /// サーバータブ上部の 1 行: ユニット名・scope・検出元。
    pub fn unit_line(&self) -> String {
        crate::t!(
            if self.detected {
                "sd.unit_line_detected"
            } else {
                "sd.unit_line"
            },
            unit = self.unit.as_str(),
            scope = self.scope.label()
        )
    }
}

pub trait Pane {
    /// 通常のキー処理を奪うか (値の編集・ピッカーなど)。
    fn captures_input(&self) -> bool {
        false
    }
    /// 下の行が、読めないと困る問いかけや打ちかけの入力か (入らなければ枠で出す)。
    fn prompting(&self) -> bool {
        false
    }
    fn on_key(&mut self, key: KeyEvent, count: Option<usize>, out: &mut Out);
    /// `gg` / `:{n}`
    fn goto_line(&mut self, _n: usize) {}
    /// `:` コマンド。扱ったら true。
    fn command(&mut self, _cmd: &str, _out: &mut Out) -> bool {
        false
    }
    fn search(&mut self, _pat: &str, _forward: bool, _out: &mut Out) {}
    fn search_next(&mut self, _reverse: bool, _count: usize, _out: &mut Out) {}
    /// `/` `?` で検索できるタブか。
    fn searchable(&self) -> bool {
        false
    }
    /// `z` など Shell が扱わないプレフィックスの 2 文字目。
    fn on_prefixed(&mut self, _prefix: char, _key: KeyEvent, _count: Option<usize>) {}
    fn on_activate(&mut self, _out: &mut Out) {}
    /// アップロードできる内容 (表示名, 行)。無ければ None。
    fn upload_source(&self) -> Option<(String, Vec<String>)> {
        None
    }
    /// 未保存の変更があるか。
    fn dirty(&self) -> bool {
        false
    }
    /// 下部のヒント。
    fn hint(&self) -> String;
    /// 右下のルーラー。
    fn ruler(&self) -> String {
        String::new()
    }
    fn help_lines(&self) -> Vec<String>;
    fn draw(&mut self, f: &mut Frame, area: Rect, ctx: &DrawCtx);
}

/// カーソル移動 (j/k/G/Ctrl-d など)。移動先を返す。対象外のキーは None。
pub fn nav(
    cursor: usize,
    len: usize,
    rows: usize,
    key: &KeyEvent,
    count: Option<usize>,
) -> Option<usize> {
    if len == 0 {
        return match key.code {
            KeyCode::Char('j' | 'k' | 'G') | KeyCode::Down | KeyCode::Up => Some(0),
            _ => None,
        };
    }
    let last = len - 1;
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let half = (rows / 2).max(1);
    let page = rows.saturating_sub(2).max(1);
    let n = count.unwrap_or(1).max(1);
    let down = |by: usize| cursor.saturating_add(by).min(last);
    let up = |by: usize| cursor.saturating_sub(by);
    Some(match key.code {
        KeyCode::Char('d') if ctrl => down(half),
        KeyCode::Char('u') if ctrl => up(half),
        KeyCode::Char('f') if ctrl => down(page),
        KeyCode::Char('b') if ctrl => up(page),
        KeyCode::PageDown => down(page),
        KeyCode::PageUp => up(page),
        KeyCode::Char('j') | KeyCode::Down if !ctrl => down(n),
        KeyCode::Char('k') | KeyCode::Up if !ctrl => up(n),
        KeyCode::Char('G') => count.map_or(last, |c| c.saturating_sub(1).min(last)),
        KeyCode::Home => 0,
        KeyCode::End => last,
        _ => return None,
    })
}

/// ビューポートの先頭行を、カーソルが見えるように調整する。
pub fn scroll_into_view(top: usize, cursor: usize, rows: usize, len: usize) -> usize {
    let rows = rows.max(1);
    let mut top = top;
    if cursor < top {
        top = cursor;
    } else if cursor >= top + rows {
        top = cursor + 1 - rows;
    }
    top.min(len.saturating_sub(rows.min(len)))
}
