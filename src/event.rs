//! アプリ全体で使うイベントと入力スレッド。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use tokio::sync::mpsc::UnboundedSender;

use crate::api::CheckMsg;
use crate::icon::IconOutcome;
use crate::mods::ModEntry;
use crate::tabs::logview::LogMsg;
use crate::tabs::overview::OverviewMsg;
use crate::update::UpdateMsg;

/// イベントループに流れるイベント。
#[derive(Debug)]
pub enum AppEvent {
    Key(KeyEvent),
    /// プラグイン一覧宛てのイベント (中身は MOD 一覧と同じ種類)。
    Plugins(Box<AppEvent>),
    Resize,
    /// フォルダ走査の完了 (世代番号付き)。
    Scanned {
        generation: u64,
        result: Result<Vec<ModEntry>, String>,
    },
    /// 更新チェックの途中経過 (世代番号付き)。
    Check {
        generation: u64,
        msg: CheckMsg,
    },
    /// アイコンの取得結果。
    Icon(IconOutcome),
    /// 更新適用の途中経過 (世代番号付き)。
    Update {
        generation: u64,
        msg: UpdateMsg,
    },
    /// 概要タブのデータ (世代番号付き)。
    Overview {
        generation: u64,
        msg: OverviewMsg,
    },
    /// ワールドタブのデータ (一覧は再読込の世代、バックアップ・復元は操作番号)。
    Worlds {
        generation: u64,
        msg: crate::tabs::worlds::WorldsMsg,
    },
    /// プレイヤータブの Mojang API の結果 (世代 = 問い合わせの番号)。
    Players {
        generation: u64,
        msg: crate::tabs::players::PlayersMsg,
    },
    /// ログタブのデータ (世代番号付き)。
    Log {
        generation: u64,
        msg: LogMsg,
    },
    /// サーバータブ (子プロセス・RCON・Java 確認・ログ追従)。
    Server(crate::tabs::server::ServerMsg),
    /// mclo.gs へのアップロード・削除の結果。
    Mclogs(crate::mclogs::MclogsMsg),
    /// コンフィグタブ (エディタの終了)。
    Config(crate::tabs::config::ConfigMsg),
    Modrinth {
        generation: u64,
        msg: crate::tabs::modrinth::ModrinthMsg,
    },
    /// 定期的な tick (追従・起動状態の確認用)。
    Tick,
}

/// 入力スレッドの一時停止用 (外部エディタに端末を渡している間は stdin を読まない)。
#[derive(Debug, Default)]
pub struct InputGate {
    pause: AtomicBool,
    parked: AtomicBool,
}

impl InputGate {
    /// 入力スレッドが読み取りをやめるまで待つ (最大 1 秒)。
    pub fn pause(&self) {
        self.pause.store(true, Ordering::SeqCst);
        for _ in 0..200 {
            if self.parked.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn resume(&self) {
        self.pause.store(false, Ordering::SeqCst);
    }
}

/// 貼り付けた文字列をキー入力にする。タブは空白にして、補完のキーにならないようにする。
pub fn paste_keys(s: &str) -> Vec<KeyEvent> {
    s.replace("\r\n", "\n")
        .chars()
        .filter_map(|c| match c {
            '\n' | '\r' => Some(KeyCode::Enter),
            '\t' => Some(KeyCode::Char(' ')),
            c if c.is_control() => None,
            c => Some(KeyCode::Char(c)),
        })
        .map(KeyEvent::from)
        .collect()
}

/// 端末入力を読み取って送るスレッドを起動する。
pub fn spawn_input_thread(tx: UnboundedSender<AppEvent>, gate: Arc<InputGate>) {
    std::thread::spawn(move || {
        loop {
            if gate.pause.load(Ordering::SeqCst) {
                gate.parked.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            gate.parked.store(false, Ordering::SeqCst);
            // 一時停止を受け付けられるよう、短い間隔で待つ
            match event::poll(Duration::from_millis(50)) {
                Ok(false) => continue,
                Ok(true) => {}
                Err(_) => break,
            }
            let Ok(ev) = event::read() else {
                break;
            };
            let out = match ev {
                // Windows では Release も届くので Press のみ扱う
                Event::Key(k) if k.kind == KeyEventKind::Press => vec![AppEvent::Key(k)],
                Event::Resize(..) => vec![AppEvent::Resize],
                Event::Paste(s) => paste_keys(&s).into_iter().map(AppEvent::Key).collect(),
                _ => continue,
            };
            if out.into_iter().any(|e| tx.send(e).is_err()) {
                break;
            }
        }
    });
}
