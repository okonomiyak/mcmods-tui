use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::Parser;
use mcmods_tui::api::{CheckConfig, run_check};
use mcmods_tui::app::{App, Effect, Options};
use mcmods_tui::event::{AppEvent, spawn_input_thread};
use mcmods_tui::export::{ExportFormat, run_cli};
use mcmods_tui::icon::{ImageProtocol, cache_dir, detect_picker, load_icon};
use mcmods_tui::mods::{Loader, scan_dir};
use mcmods_tui::ui;
use mcmods_tui::update::{UpdateMsg, run_updates};
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinHandle;

/// Minecraft サーバーの mods フォルダを管理する TUI
#[derive(Parser, Debug)]
#[command(version, about)]
struct Cli {
    /// mods フォルダ
    #[arg(default_value = "mods")]
    dir: PathBuf,
    /// 更新チェック対象の Minecraft バージョン (省略時は自動推定)
    #[arg(long)]
    mc_version: Option<String>,
    /// 更新チェック対象のローダー (省略時は自動推定)
    #[arg(long, value_enum)]
    loader: Option<Loader>,
    /// ネットワークを使った更新チェックをしない
    #[arg(long)]
    offline: bool,
    /// アイコンの画像プロトコル (auto: 端末に問い合わせて自動判定)
    #[arg(long, value_enum, default_value = "auto")]
    image_protocol: ImageProtocol,
    /// TUI を開かず、一覧を書き出して終了する (md / csv / json)
    #[arg(long, value_enum)]
    export: Option<ExportFormat>,
    /// --export の出力先 (省略時は標準出力)
    #[arg(long, requires = "export")]
    output: Option<PathBuf>,
}

fn spawn_scan(dir: PathBuf, generation: u64, tx: UnboundedSender<AppEvent>) {
    tokio::spawn(async move {
        let result = tokio::task::spawn_blocking(move || scan_dir(&dir))
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r.map_err(|e| format!("{e:#}")));
        let _ = tx.send(AppEvent::Scanned { generation, result });
    });
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    if !cli.dir.is_dir() {
        bail!(
            "{} はフォルダではありません (mods フォルダを指定してください)",
            cli.dir.display()
        );
    }
    let cfg = CheckConfig::new(cli.mc_version.clone(), cli.loader);
    if let Some(fmt) = cli.export {
        return run_cli(&cli.dir, &cfg, cli.offline, fmt, cli.output.as_deref()).await;
    }
    let mut app = App::new(
        cli.dir.clone(),
        cli.mc_version,
        cli.loader,
        Options {
            offline: cli.offline,
        },
    );

    let mut terminal = ratatui::init();
    let result = run(&mut terminal, &mut app, cfg, cli.image_protocol).await;
    ratatui::restore();
    result
}

async fn run(
    terminal: &mut ratatui::DefaultTerminal,
    app: &mut App,
    cfg: CheckConfig,
    image_protocol: ImageProtocol,
) -> Result<()> {
    // 端末への問い合わせは、入力スレッドが stdin を読み始める前に済ませる
    app.picker = detect_picker(image_protocol);
    app.cache_dir = cache_dir();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<AppEvent>();
    spawn_input_thread(tx.clone());
    spawn_scan(app.dir.clone(), app.generation, tx.clone());
    let mut check_task: Option<JoinHandle<()>> = None;
    let mut update_task: Option<JoinHandle<()>> = None;
    let mut icon_task: Option<JoinHandle<()>> = None;

    loop {
        terminal.draw(|f| ui::draw(f, app))?;
        let Some(first) = rx.recv().await else {
            break;
        };
        let mut batch = vec![first];
        while let Ok(ev) = rx.try_recv() {
            batch.push(ev);
        }
        for ev in batch {
            match app.handle_event(ev) {
                None => {}
                Some(Effect::Reload) => {
                    if let Some(t) = check_task.take() {
                        t.abort();
                    }
                    spawn_scan(app.dir.clone(), app.generation, tx.clone());
                }
                Some(Effect::LoadIcon(req)) => {
                    start_icon(&mut icon_task, req, tx.clone());
                }
                Some(Effect::StartUpdate {
                    generation,
                    dir,
                    jobs,
                    known_projects,
                }) => {
                    let cfg = cfg.clone();
                    let tx = tx.clone();
                    update_task = Some(tokio::spawn(async move {
                        run_updates(&cfg, &dir, jobs, known_projects, &|msg: UpdateMsg| {
                            let _ = tx.send(AppEvent::Update { generation, msg });
                        })
                        .await;
                    }));
                }
                Some(Effect::StartCheck { generation, items }) => {
                    let cfg = cfg.clone();
                    let tx = tx.clone();
                    check_task = Some(tokio::spawn(async move {
                        run_check(&cfg, items, &|msg| {
                            let _ = tx.send(AppEvent::Check { generation, msg });
                        })
                        .await;
                    }));
                }
            }
        }
        if let Some(Effect::LoadIcon(req)) = app.icon_request() {
            start_icon(&mut icon_task, req, tx.clone());
        }
        if app.should_quit {
            break;
        }
    }
    if let Some(t) = icon_task.take() {
        t.abort();
    }
    // 更新の適用中に終了する場合は、ファイルが中途半端にならないよう完了を待つ
    if app.updating
        && let Some(t) = update_task.take()
    {
        app.progress = "更新の完了を待っています…".into();
        terminal.draw(|f| ui::draw(f, app))?;
        let _ = t.await;
    }
    Ok(())
}

/// 古いアイコン取得は中止して、新しい取得を始める。
fn start_icon(
    task: &mut Option<JoinHandle<()>>,
    req: mcmods_tui::icon::IconRequest,
    tx: UnboundedSender<AppEvent>,
) {
    if let Some(t) = task.take() {
        t.abort();
    }
    *task = Some(tokio::spawn(async move {
        let out = load_icon(req).await;
        let _ = tx.send(AppEvent::Icon(out));
    }));
}
