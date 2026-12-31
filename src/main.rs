use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::{CommandFactory, FromArgMatches, Parser};
use mcsrv_tui::addon;
use mcsrv_tui::api::{CheckConfig, run_check};
use mcsrv_tui::app::{Effect, Options};
use mcsrv_tui::event::{AppEvent, InputGate, spawn_input_thread};
use mcsrv_tui::export::{ExportFormat, run_cli};
use mcsrv_tui::icon::{ImageProtocol, cache_dir, detect_picker, load_icon};
use mcsrv_tui::mods::{Loader, scan_dir};
use mcsrv_tui::server::logs::{list_sources, load, poll};
use mcsrv_tui::server::overview::{compute_sizes, gather_quick, probe_status};
use mcsrv_tui::server::players::mojang_lookup;
use mcsrv_tui::server::worlds::{create_backup, restore_backup};
use mcsrv_tui::server::{DirMode, classify, detect};
use mcsrv_tui::shell::Shell;
use mcsrv_tui::tabs::ShellEffect;
use mcsrv_tui::tabs::logview::LogMsg;
use mcsrv_tui::tabs::overview::OverviewMsg;
use mcsrv_tui::tabs::players::PlayersMsg;
use mcsrv_tui::tabs::worlds::{WorldsMsg, load_quick, load_sizes};
use mcsrv_tui::ui;
use mcsrv_tui::update::{UpdateMsg, run_updates};
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinHandle;

#[derive(Parser, Debug)]
#[command(version)]
struct Cli {
    #[arg(default_value = ".")]
    dir: PathBuf,
    #[arg(long)]
    mc_version: Option<String>,
    #[arg(long, value_enum)]
    loader: Option<Loader>,
    #[arg(long)]
    offline: bool,
    #[arg(long, value_enum, default_value = "auto")]
    image_protocol: ImageProtocol,
    #[arg(long, value_enum)]
    export: Option<ExportFormat>,
    #[arg(long, requires = "export")]
    output: Option<PathBuf>,
    #[arg(long)]
    config: Option<PathBuf>,
    #[arg(long, value_name = "PATH")]
    addons_dir: Option<PathBuf>,
    #[arg(long)]
    no_addons: bool,
    #[arg(long, value_name = "NAME")]
    new_addon: Option<String>,
    #[arg(long)]
    list_addons: bool,
    #[arg(long, value_name = "PATH")]
    check_addon: Option<PathBuf>,
    #[arg(long, value_name = "SOURCE")]
    install_addon: Vec<String>,
    #[arg(long, value_name = "NAME", num_args = 0..=1)]
    update_addons: Option<Option<String>>,
    #[arg(long)]
    yes: bool,
    #[arg(long)]
    list_actions: bool,
    #[arg(long, value_name = "CODE")]
    lang: Option<String>,
}

/// `--lang` は、ヘルプの言語を決めるために解析の前に読む。
fn lang_arg(args: impl Iterator<Item = String>) -> Option<String> {
    let mut args = args.skip(1).take_while(|a| a != "--");
    while let Some(a) = args.next() {
        if a == "--lang" {
            return args.next();
        }
        if let Some(v) = a.strip_prefix("--lang=") {
            return Some(v.to_string());
        }
    }
    None
}

/// ヘルプの文言を現在の言語にして解析する。
fn parse_cli() -> Cli {
    use mcsrv_tui::i18n::tr;
    let mut cmd = Cli::command().about(tr("cli.about"));
    let ids: Vec<String> = cmd
        .get_arguments()
        .map(|a| a.get_id().to_string())
        .collect();
    for id in ids {
        cmd = cmd.mut_arg(&id, |a| a.help(tr(&format!("cli.help.{id}"))));
    }
    let matches = cmd.get_matches();
    Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit())
}

fn install_addons(cli: &Cli, dir: PathBuf) -> Result<()> {
    use std::io::{BufRead, IsTerminal, Write};
    if !cli.yes && !std::io::stdin().is_terminal() {
        bail!("{}", mcsrv_tui::t!("install.err.no_tty"));
    }
    let installer = addon::install::Installer::new(dir, cli.offline);
    let mut confirm = || {
        if cli.yes {
            return true;
        }
        print!("{} [y/N] ", mcsrv_tui::t!("install.question"));
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        matches!(line.trim(), "y" | "Y" | "yes")
    };
    let ok = addon::install::cli(
        &installer,
        &cli.install_addon,
        cli.update_addons.as_ref().map(Option::as_deref),
        &mut confirm,
        &mut |l| println!("{l}"),
    );
    if !ok {
        bail!("{}", mcsrv_tui::t!("install.err.failed"));
    }
    Ok(())
}

/// プラグイン一覧宛てのイベントは包んで送る。
fn tagged(plugin: bool, ev: AppEvent) -> AppEvent {
    if plugin {
        AppEvent::Plugins(Box::new(ev))
    } else {
        ev
    }
}

fn spawn_scan(dir: PathBuf, generation: u64, plugin: bool, tx: UnboundedSender<AppEvent>) {
    tokio::spawn(async move {
        let result = tokio::task::spawn_blocking(move || scan_dir(&dir))
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r.map_err(|e| format!("{e:#}")));
        let _ = tx.send(tagged(plugin, AppEvent::Scanned { generation, result }));
    });
}

#[tokio::main]
async fn main() -> Result<()> {
    let env = |k: &str| std::env::var(k).ok();
    let state_dir = addon::default_state_dir(&env, cfg!(windows));
    // TUI を開かない処理の言語: --lang > 前に :lang で選んだもの > ja
    let lang = lang_arg(std::env::args())
        .or_else(|| state_dir.as_deref().and_then(mcsrv_tui::i18n::load_saved));
    if let Some(name) = &lang {
        let name = mcsrv_tui::i18n::builtin_alias(name).unwrap_or(name);
        mcsrv_tui::i18n::install_global(mcsrv_tui::i18n::Lang::named(name));
    }
    let cli = parse_cli();
    if cli.list_actions {
        print!("{}", mcsrv_tui::keymap::list_actions_text());
        return Ok(());
    }
    let addons_dir = cli
        .addons_dir
        .clone()
        .or_else(|| addon::default_addons_dir(&env, cfg!(windows)));
    if let Some(path) = &cli.check_addon {
        match addon::cli::check(path) {
            Ok(report) => print!("{report}"),
            Err(e) => bail!("{e}"),
        }
        return Ok(());
    }
    if cli.new_addon.is_some() || cli.list_addons {
        let Some(dir) = addons_dir else {
            bail!("{}", mcsrv_tui::t!("addon.no_dir"));
        };
        if let Some(name) = &cli.new_addon {
            match addon::create_template(&dir, name) {
                Ok(p) => println!("{}", p.display()),
                Err(e) => bail!("{e}"),
            }
        } else {
            print!("{}", addon::cli::list(&dir, state_dir.as_deref()));
        }
        return Ok(());
    }
    if !cli.install_addon.is_empty() || cli.update_addons.is_some() {
        let Some(dir) = addons_dir else {
            bail!("{}", mcsrv_tui::t!("addon.no_dir"));
        };
        install_addons(&cli, dir)?;
        return Ok(());
    }
    if !cli.dir.is_dir() {
        bail!(
            "{}",
            mcsrv_tui::i18n::tr_args(
                "main.is_not_a_folder",
                &[("0", (cli.dir.display()).to_string())]
            )
        );
    }
    let mode = classify(&cli.dir);
    let (mods_dir, server) = match mode {
        DirMode::Server => (cli.dir.join("mods"), detect(&cli.dir)),
        DirMode::ModsOnly => (cli.dir.clone(), mcsrv_tui::server::ServerInfo::unknown()),
    };
    // 更新チェックの対象: CLI > サーバーから検出 > MOD からの推定
    let cfg = CheckConfig::new(
        cli.mc_version.clone().or(server.mc_version.clone()),
        cli.loader.or(server.kind.loader()),
    );
    // plugins/ の更新確認はサーバー種別 (Paper など) をローダーとして使う
    let plugin_cfg = CheckConfig::new(
        cli.mc_version.clone().or(server.mc_version.clone()),
        server.kind.plugin_loader(),
    );
    if let Some(fmt) = cli.export {
        return run_cli(&mods_dir, &cfg, cli.offline, fmt, cli.output.as_deref()).await;
    }
    let mut shell = Shell::new(
        cli.dir.clone(),
        mode,
        cli.mc_version,
        cli.loader,
        Options {
            offline: cli.offline,
        },
    );

    shell.lang_global = true;
    shell.history_path = mcsrv_tui::mclogs::system_state_path();
    shell.set_lang_options(cli.lang.clone(), state_dir.clone());
    if !cli.no_addons {
        shell.set_addons(addons_dir, state_dir);
    }
    match &cli.config {
        Some(p) => shell.load_config(Some(p.clone()), true),
        None => shell.load_config(mcsrv_tui::lua::system_config_path(), false),
    }

    let mut terminal = ratatui::init();
    bracketed_paste(true);
    let result = run(
        &mut terminal,
        &mut shell,
        Cfgs {
            mods: cfg,
            plugins: plugin_cfg,
        },
        cli.image_protocol,
    )
    .await;
    bracketed_paste(false);
    ratatui::restore();
    result
}

/// 貼り付けをキー入力と区別して受け取る (対応していない端末では何も起きない)。
fn bracketed_paste(on: bool) {
    use ratatui::crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
    use ratatui::crossterm::execute;
    let mut out = std::io::stdout();
    let _ = if on {
        execute!(out, EnableBracketedPaste)
    } else {
        execute!(out, DisableBracketedPaste)
    };
}

struct Cfgs {
    mods: CheckConfig,
    plugins: CheckConfig,
}

async fn run(
    terminal: &mut ratatui::DefaultTerminal,
    shell: &mut Shell,
    cfg: Cfgs,
    image_protocol: ImageProtocol,
) -> Result<()> {
    // 先に 1 フレーム描いて画面を見せる (picker は halfblocks の仮のまま)。
    // 端末への問い合わせ (最大 1 秒) はそのあと、入力スレッドが stdin を読み始める前に済ませる。
    terminal.draw(|f| ui::draw_shell(f, shell))?;
    shell.mods.picker = detect_picker(image_protocol);
    shell.mods.cache_dir = cache_dir();
    shell.plugins.picker = shell.mods.picker.clone();
    shell.modrinth.picker = shell.mods.picker.clone();
    shell.modrinth.cache_dir = cache_dir();
    shell.plugins.cache_dir = shell.mods.cache_dir.clone();
    terminal.clear()?;
    terminal.draw(|f| ui::draw_shell(f, shell))?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<AppEvent>();
    let gate = std::sync::Arc::new(InputGate::default());
    spawn_input_thread(tx.clone(), gate.clone());
    {
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut iv = tokio::time::interval(std::time::Duration::from_millis(500));
            loop {
                iv.tick().await;
                if tx.send(AppEvent::Tick).is_err() {
                    break;
                }
            }
        });
    }
    let emit: mcsrv_tui::server::proc::Emit = {
        let tx = tx.clone();
        std::sync::Arc::new(move |m| {
            let _ = tx.send(AppEvent::Server(m));
        })
    };
    let mut tasks = Tasks::new(emit);
    for e in shell.start() {
        tasks.run(e, shell, &cfg, &tx);
    }

    loop {
        terminal.draw(|f| ui::draw_shell(f, shell))?;
        let Some(first) = rx.recv().await else {
            break;
        };
        let mut batch = vec![first];
        while let Ok(ev) = rx.try_recv() {
            batch.push(ev);
        }
        for ev in batch {
            for e in shell.handle_event(ev) {
                if let ShellEffect::RunEditor { path } = e {
                    let res = run_editor_suspended(terminal, &gate, &path, None, &tx);
                    let _ = tx.send(AppEvent::Config(
                        mcsrv_tui::tabs::config::ConfigMsg::EditorDone(res),
                    ));
                } else if let ShellEffect::AddonEdit {
                    epoch,
                    id,
                    path,
                    line,
                } = e
                {
                    let res = run_editor_suspended(terminal, &gate, &path, line, &tx);
                    let _ = tx.send(AppEvent::Server(
                        mcsrv_tui::tabs::server::ServerMsg::AddonEdit { epoch, id, res },
                    ));
                } else if let ShellEffect::Clipboard(text) = e {
                    // OSC 52 (対応していない端末では無視される)
                    use std::io::Write;
                    let b = terminal.backend_mut();
                    let _ = b.write_all(mcsrv_tui::mclogs::osc52(&text).as_bytes());
                    let _ = b.flush();
                } else {
                    tasks.run(e, shell, &cfg, &tx);
                }
            }
        }
        for e in shell.after_batch() {
            tasks.run(e, shell, &cfg, &tx);
        }
        if shell.should_quit {
            break;
        }
    }
    shell.worlds.cancel_running();
    // バックアップのために自動保存を止めたままなら、必ず戻す
    if shell.worlds.saves_paused() {
        if tasks.procs.alive() {
            let _ = tasks.procs.write(&["save-on".to_string()]);
        } else if let Some((port, pw)) = mcsrv_tui::server::rcon::settings(&shell.dir) {
            let _ = mcsrv_tui::server::rcon::run_commands(
                port,
                &pw.0,
                &["save-on".to_string()],
                std::time::Duration::from_secs(5),
            );
        }
    }
    tasks.procs.kill_exec();
    // このTUIが起動したサーバーが残っていたら、止めてから終わる (孤児プロセスを残さない)
    tasks.procs.shutdown(&mut |left| {
        shell.set_message(
            mcsrv_tui::i18n::tr_args(
                "main.waiting_for_the_server",
                &[("left", (left).to_string())],
            ),
            false,
        );
        let _ = terminal.draw(|f| ui::draw_shell(f, shell));
    });
    for t in [&mut tasks.mods, &mut tasks.plugins] {
        if let Some(t) = t.icon.take() {
            t.abort();
        }
    }
    // 更新の適用中に終了する場合は、ファイルが中途半端にならないよう完了を待つ
    if shell.mods.updating
        && let Some(t) = tasks.mods.update.take()
    {
        shell.mods.progress = mcsrv_tui::t!("main.waiting_for_the_update");
        terminal.draw(|f| ui::draw_shell(f, shell))?;
        let _ = t.await;
    }
    if shell.plugins.updating
        && let Some(t) = tasks.plugins.update.take()
    {
        shell.plugins.progress = mcsrv_tui::t!("main.waiting_for_the_update");
        terminal.draw(|f| ui::draw_shell(f, shell))?;
        let _ = t.await;
    }
    // 導入の途中で終了する場合も、ファイルが中途半端にならないよう完了を待つ
    if shell.modrinth.installing {
        shell.set_message(mcsrv_tui::t!("main.waiting_for_the_update"), false);
        terminal.draw(|f| ui::draw_shell(f, shell))?;
        for t in tasks.installs.drain(..) {
            let _ = t.await;
        }
    }
    Ok(())
}

/// ブラウザで URL を開く (できる範囲で。失敗は無視する)。
fn open_url(url: &str) {
    let (prog, args): (&str, Vec<&str>) = if cfg!(target_os = "macos") {
        ("open", vec![url])
    } else if cfg!(windows) {
        ("cmd", vec!["/C", "start", "", url])
    } else {
        ("xdg-open", vec![url])
    };
    let _ = std::process::Command::new(prog)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// 端末を元に戻して外部エディタを実行し、終わったら画面を作り直す。
fn run_editor_suspended(
    terminal: &mut ratatui::DefaultTerminal,
    gate: &InputGate,
    path: &std::path::Path,
    line: Option<usize>,
    tx: &UnboundedSender<AppEvent>,
) -> Result<(), String> {
    let command = mcsrv_tui::server::config::editor_command(&|k| std::env::var(k).ok());
    // 入力スレッドを止めてから端末を戻す (エディタのキー入力を横取りしない)
    gate.pause();
    bracketed_paste(false);
    let res = match ratatui::try_restore() {
        Ok(()) => mcsrv_tui::server::config::run_editor_at(&command, path, line),
        Err(e) => Err(mcsrv_tui::i18n::tr_args(
            "main.cannot_restore_the_terminal",
            &[("e", (e).to_string())],
        )),
    };
    match ratatui::try_init() {
        Ok(t) => *terminal = t,
        Err(_) => {
            // 画面を戻せないときは続行できない
            let _ = tx.send(AppEvent::Key(ratatui::crossterm::event::KeyEvent::new(
                ratatui::crossterm::event::KeyCode::Char('c'),
                ratatui::crossterm::event::KeyModifiers::CONTROL,
            )));
        }
    }
    bracketed_paste(true);
    let _ = terminal.clear();
    gate.resume();
    res
}

#[derive(Default)]
struct ListTasks {
    check: Option<JoinHandle<()>>,
    update: Option<JoinHandle<()>>,
    icon: Option<JoinHandle<()>>,
}

struct Tasks {
    mods: ListTasks,
    plugins: ListTasks,
    procs: mcsrv_tui::server::proc::ProcManager,
    /// Modrinth ビューアからの導入 (終了時は完了を待つ)。
    installs: Vec<JoinHandle<()>>,
    emit: mcsrv_tui::server::proc::Emit,
}

impl ListTasks {
    fn run(
        &mut self,
        plugin: bool,
        effect: Effect,
        app: &mcsrv_tui::app::App,
        cfg: &CheckConfig,
        tx: &UnboundedSender<AppEvent>,
    ) {
        match effect {
            Effect::Reload => {
                if let Some(t) = self.check.take() {
                    t.abort();
                }
                spawn_scan(app.dir.clone(), app.generation, plugin, tx.clone());
            }
            Effect::LoadIcon(req) => {
                start_icon(&mut self.icon, req, plugin, tx.clone());
            }
            Effect::StartUpdate {
                generation,
                dir,
                jobs,
                known_projects,
            } => {
                let cfg = cfg.clone();
                let tx = tx.clone();
                self.update = Some(tokio::spawn(async move {
                    run_updates(&cfg, &dir, jobs, known_projects, &|msg: UpdateMsg| {
                        let _ = tx.send(tagged(plugin, AppEvent::Update { generation, msg }));
                    })
                    .await;
                }));
            }
            Effect::StartCheck { generation, items } => {
                let cfg = cfg.clone();
                let tx = tx.clone();
                self.check = Some(tokio::spawn(async move {
                    run_check(&cfg, items, &|msg| {
                        let _ = tx.send(tagged(plugin, AppEvent::Check { generation, msg }));
                    })
                    .await;
                }));
            }
        }
    }
}

impl Tasks {
    fn new(emit: mcsrv_tui::server::proc::Emit) -> Self {
        Self {
            mods: ListTasks::default(),
            plugins: ListTasks::default(),
            procs: Default::default(),
            installs: Vec::new(),
            emit,
        }
    }

    fn run(
        &mut self,
        effect: ShellEffect,
        shell: &Shell,
        cfg: &Cfgs,
        tx: &UnboundedSender<AppEvent>,
    ) {
        let Some(effect) = self.procs.run_effect(effect, &self.emit) else {
            return;
        };
        match effect {
            ShellEffect::Mods(e) => self.mods.run(false, e, &shell.mods, &cfg.mods, tx),
            ShellEffect::Plugins(e) => self.plugins.run(true, e, &shell.plugins, &cfg.plugins, tx),
            ShellEffect::LoadOverview { generation, dir } => {
                let tx = tx.clone();
                tokio::task::spawn_blocking(move || {
                    let send = |msg| {
                        let _ = tx.send(AppEvent::Overview { generation, msg });
                    };
                    let quick = gather_quick(&dir);
                    let level = quick.level_name.clone();
                    send(OverviewMsg::Quick(Box::new(quick)));
                    send(OverviewMsg::Sizes(compute_sizes(&dir, &level)));
                });
            }
            ShellEffect::ProbeStatus {
                generation,
                dir,
                level,
                port,
            } => {
                let tx = tx.clone();
                tokio::task::spawn_blocking(move || {
                    let st = probe_status(&dir, &level, port);
                    let _ = tx.send(AppEvent::Overview {
                        generation,
                        msg: OverviewMsg::Status(st),
                    });
                });
            }
            ShellEffect::LoadWorlds { generation, dir } => {
                let tx = tx.clone();
                tokio::task::spawn_blocking(move || {
                    let send = |msg| {
                        let _ = tx.send(AppEvent::Worlds { generation, msg });
                    };
                    let quick = load_quick(&dir);
                    let sizes = load_sizes(&dir, &quick);
                    send(quick);
                    send(sizes);
                });
            }
            ShellEffect::StartBackup {
                op,
                dir,
                level,
                stamp,
                cancel,
            } => {
                let tx = tx.clone();
                tokio::task::spawn_blocking(move || {
                    let last = std::cell::Cell::new(std::time::Instant::now());
                    let res = create_backup(&dir, &level, &stamp, &cancel, &|p| {
                        if last.get().elapsed() >= std::time::Duration::from_millis(100) {
                            last.set(std::time::Instant::now());
                            let _ = tx.send(AppEvent::Worlds {
                                generation: op,
                                msg: WorldsMsg::BackupProgress(p),
                            });
                        }
                    });
                    let _ = tx.send(AppEvent::Worlds {
                        generation: op,
                        msg: WorldsMsg::BackupDone(res),
                    });
                });
            }
            ShellEffect::StartRestore {
                op,
                dir,
                level,
                backup,
                stamp,
                cancel,
            } => {
                let tx = tx.clone();
                tokio::task::spawn_blocking(move || {
                    let last = std::cell::Cell::new(std::time::Instant::now());
                    let res = restore_backup(&dir, &level, &backup, &stamp, &cancel, &|p| {
                        if last.get().elapsed() >= std::time::Duration::from_millis(100) {
                            last.set(std::time::Instant::now());
                            let _ = tx.send(AppEvent::Worlds {
                                generation: op,
                                msg: WorldsMsg::RestoreProgress(p),
                            });
                        }
                    });
                    let _ = tx.send(AppEvent::Worlds {
                        generation: op,
                        msg: WorldsMsg::RestoreDone(res),
                    });
                });
            }
            ShellEffect::LookupPlayer { op, name, base } => {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let res = mojang_lookup(&base, &name).await;
                    let _ = tx.send(AppEvent::Players {
                        generation: op,
                        msg: PlayersMsg::Lookup(res),
                    });
                });
            }
            ShellEffect::Upload { base, body, file } => {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let result = mcsrv_tui::mclogs::upload(&base, body).await;
                    let _ = tx.send(AppEvent::Mclogs(mcsrv_tui::mclogs::MclogsMsg::Uploaded {
                        file,
                        result,
                    }));
                });
            }
            ShellEffect::DeleteUpload { base, id, token } => {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let result = mcsrv_tui::mclogs::delete(&base, &id, &token).await;
                    let _ = tx.send(AppEvent::Mclogs(mcsrv_tui::mclogs::MclogsMsg::Deleted {
                        id,
                        result,
                    }));
                });
            }
            ShellEffect::Modrinth {
                generation,
                base,
                req,
            } => {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let res = mcsrv_tui::api::browse::run(&base, req).await;
                    let _ = tx.send(AppEvent::Modrinth {
                        generation,
                        msg: mcsrv_tui::tabs::modrinth::ModrinthMsg::Browse(res),
                    });
                });
            }
            ShellEffect::ModrinthInstall { generation, items } => {
                let tx = tx.clone();
                self.installs.retain(|t| !t.is_finished());
                self.installs.push(tokio::spawn(async move {
                    mcsrv_tui::update::run_installs(items, &|msg| {
                        let _ = tx.send(AppEvent::Modrinth {
                            generation,
                            msg: mcsrv_tui::tabs::modrinth::ModrinthMsg::Install(msg),
                        });
                    })
                    .await;
                }));
            }
            ShellEffect::ModrinthIcon { generation, req } => {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let out = load_icon(req).await;
                    let _ = tx.send(AppEvent::Modrinth {
                        generation,
                        msg: mcsrv_tui::tabs::modrinth::ModrinthMsg::Icon(out),
                    });
                });
            }
            ShellEffect::OpenUrl(url) => open_url(&url),
            // 端末への書き込みが必要なので run() 側で処理する
            ShellEffect::Clipboard(_) => {}
            // 端末の退避が必要なので run() 側で処理する
            ShellEffect::RunEditor { .. } | ShellEffect::AddonEdit { .. } => {}
            // サーバー関連は ProcManager が処理済み
            ShellEffect::ServerStart { .. }
            | ShellEffect::ServerWrite { .. }
            | ShellEffect::ServerKill
            | ShellEffect::RconSend { .. }
            | ShellEffect::Send { .. }
            | ShellEffect::LoadIds { .. }
            | ShellEffect::JavaCheck { .. }
            | ShellEffect::TailLoad { .. }
            | ShellEffect::TailPoll { .. }
            | ShellEffect::Systemctl { .. }
            | ShellEffect::SdDetect { .. }
            | ShellEffect::FifoWrite { .. }
            | ShellEffect::JournalStart { .. }
            | ShellEffect::JournalStop
            | ShellEffect::Ping { .. }
            | ShellEffect::AddonHttp { .. }
            | ShellEffect::AddonExec { .. }
            | ShellEffect::AddonTail { .. }
            | ShellEffect::AddonInstall(_)
            | ShellEffect::Wget(_) => {}
            ShellEffect::ListLogs { generation, dir } => {
                let tx = tx.clone();
                tokio::task::spawn_blocking(move || {
                    let _ = tx.send(AppEvent::Log {
                        generation,
                        msg: LogMsg::Sources(list_sources(&dir)),
                    });
                });
            }
            ShellEffect::LoadLog { generation, source } => {
                let tx = tx.clone();
                tokio::task::spawn_blocking(move || {
                    let res = load(&source.path).map_err(|e| e.to_string());
                    let _ = tx.send(AppEvent::Log {
                        generation,
                        msg: LogMsg::Loaded(res),
                    });
                });
            }
            ShellEffect::PollLog { generation, state } => {
                let tx = tx.clone();
                tokio::task::spawn_blocking(move || {
                    let _ = tx.send(AppEvent::Log {
                        generation,
                        msg: LogMsg::Polled(poll(&state)),
                    });
                });
            }
        }
    }
}

/// 古いアイコン取得は中止して、新しい取得を始める。
fn start_icon(
    task: &mut Option<JoinHandle<()>>,
    req: mcsrv_tui::icon::IconRequest,
    plugin: bool,
    tx: UnboundedSender<AppEvent>,
) {
    if let Some(t) = task.take() {
        t.abort();
    }
    *task = Some(tokio::spawn(async move {
        let out = load_icon(req).await;
        let _ = tx.send(tagged(plugin, AppEvent::Icon(out)));
    }));
}
