//! アプリ全体で使うイベントと入力スレッド。

use ratatui::crossterm::event::{self, Event, KeyEvent, KeyEventKind};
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
    /// 定期的な tick (追従・起動状態の確認用)。
    Tick,
}

/// 端末入力を読み取って送るスレッドを起動する。
pub fn spawn_input_thread(tx: UnboundedSender<AppEvent>) {
    std::thread::spawn(move || {
        while let Ok(ev) = event::read() {
            let out = match ev {
                // Windows では Release も届くので Press のみ扱う
                Event::Key(k) if k.kind == KeyEventKind::Press => AppEvent::Key(k),
                Event::Resize(..) => AppEvent::Resize,
                _ => continue,
            };
            if tx.send(out).is_err() {
                break;
            }
        }
    });
}
