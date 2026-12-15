mod shellkit;

use std::net::TcpListener;
use std::path::Path;

use mcsrv_tui::mods::testutil::build_jar;
use mcsrv_tui::server::overview::{
    Eula, accept_eula, compute_sizes, dir_size, gather_quick, latest_crash, lock_held,
    probe_status, read_eula, read_props_basics,
};
use mcsrv_tui::server::{DirMode, ServerKind, classify, detect, neoforge_mc_version};
use shellkit::*;

fn d() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

// ---------- classify ----------

#[test]
fn classify_server_markers() {
    for marker in ["server.properties", "eula.txt"] {
        let t = d();
        write(t.path(), marker, "x");
        assert_eq!(classify(t.path()), DirMode::Server, "{marker}");
    }
    for dir in ["mods", "plugins"] {
        let t = d();
        mkdir(t.path(), dir);
        assert_eq!(classify(t.path()), DirMode::Server, "{dir}");
    }
    for jar in [
        "server.jar",
        "paper-1.20.4-496.jar",
        "fabric-server-launch.jar",
        "forge-1.12.2-14.23.5.2860.jar",
    ] {
        let t = d();
        write(t.path(), jar, "x");
        assert_eq!(classify(t.path()), DirMode::Server, "{jar}");
    }
}

#[test]
fn classify_legacy_mods_folder() {
    let t = d();
    write(t.path(), "a.jar", "x");
    write(t.path(), "b.jar.disabled", "x");
    assert_eq!(classify(t.path()), DirMode::ModsOnly);
    // an empty directory behaves like before (mods list)
    assert_eq!(classify(d().path()), DirMode::ModsOnly);
    // a mods folder with a server marker next to the jars is a server dir
    write(t.path(), "server.properties", "");
    assert_eq!(classify(t.path()), DirMode::Server);
}

#[test]
fn legacy_mode_has_a_single_mods_tab_and_no_tab_keys() {
    let t = d();
    write(
        t.path(),
        "a.jar",
        &String::from_utf8_lossy(&build_jar(&[("x", "y")])),
    );
    let mut sh = shell_with_mode(t.path(), DirMode::ModsOnly);
    assert!(!sh.multi_tab());
    assert_eq!(sh.tabs.len(), 1);
    sk(&mut sh, "gt<Tab>gT:tab 2<CR>");
    assert_eq!(sh.active, 0);
    let screen = render(&mut sh, 100, 20);
    assert!(!screen.contains("概要"), "no tab bar in legacy mode");
    assert!(screen.contains("mods:"));
}

// ---------- server type detection ----------

#[test]
fn detect_fabric() {
    let t = d();
    write(t.path(), "fabric-server-launch.jar", "x");
    mkdir(t.path(), ".fabric/remappedJars/minecraft-1.20.1-0.15.11");
    let i = detect(t.path());
    assert_eq!(i.kind, ServerKind::Fabric);
    assert_eq!(i.mc_version.as_deref(), Some("1.20.1"));
    assert_eq!(i.loader_version.as_deref(), Some("0.15.11"));
}

#[test]
fn detect_fabric_from_server_dir_and_properties() {
    let t = d();
    write(
        t.path(),
        "fabric-server-launcher.properties",
        "serverJar=server.jar\n",
    );
    mkdir(t.path(), ".fabric/server/1.19.4-loader.0.14.21-1.19.4");
    let i = detect(t.path());
    assert_eq!(i.kind, ServerKind::Fabric);
    assert_eq!(i.mc_version.as_deref(), Some("1.19.4"));
    assert_eq!(i.loader_version.as_deref(), Some("0.14.21"));
}

#[test]
fn detect_fabric_mc_version_from_server_jar() {
    let t = d();
    write(t.path(), "fabric-server-launch.jar", "x");
    std::fs::write(
        t.path().join("server.jar"),
        build_jar(&[("version.json", r#"{"id":"1.21.1","name":"1.21.1"}"#)]),
    )
    .unwrap();
    let i = detect(t.path());
    assert_eq!(i.kind, ServerKind::Fabric);
    assert_eq!(i.mc_version.as_deref(), Some("1.21.1"));
    assert_eq!(i.loader_version, None);
}

#[test]
fn detect_quilt() {
    let t = d();
    write(t.path(), "quilt-server-launch.jar", "x");
    mkdir(t.path(), ".quilt/remappedJars/minecraft-1.20.4-0.24.0");
    let i = detect(t.path());
    assert_eq!(i.kind, ServerKind::Quilt);
    assert_eq!(i.mc_version.as_deref(), Some("1.20.4"));
    let t = d();
    mkdir(t.path(), ".quilt");
    assert_eq!(detect(t.path()).kind, ServerKind::Quilt);
}

#[test]
fn detect_forge() {
    let t = d();
    mkdir(t.path(), "libraries/net/minecraftforge/forge/1.20.1-47.2.0");
    let i = detect(t.path());
    assert_eq!(i.kind, ServerKind::Forge);
    assert_eq!(i.mc_version.as_deref(), Some("1.20.1"));
    assert_eq!(i.loader_version.as_deref(), Some("47.2.0"));
    // the newest version wins numerically
    mkdir(
        t.path(),
        "libraries/net/minecraftforge/forge/1.20.1-47.10.0",
    );
    assert_eq!(detect(t.path()).loader_version.as_deref(), Some("47.10.0"));
}

#[test]
fn detect_old_forge_jar() {
    let t = d();
    write(t.path(), "forge-1.12.2-14.23.5.2860.jar", "x");
    let i = detect(t.path());
    assert_eq!(i.kind, ServerKind::Forge);
    assert_eq!(i.mc_version.as_deref(), Some("1.12.2"));
    assert_eq!(i.loader_version.as_deref(), Some("14.23.5.2860"));
}

#[test]
fn detect_neoforge_and_mc_mapping() {
    let t = d();
    mkdir(t.path(), "libraries/net/neoforged/neoforge/20.4.237");
    let i = detect(t.path());
    assert_eq!(i.kind, ServerKind::NeoForge);
    assert_eq!(i.mc_version.as_deref(), Some("1.20.4"));
    assert_eq!(i.loader_version.as_deref(), Some("20.4.237"));
    assert_eq!(neoforge_mc_version("21.1.5").as_deref(), Some("1.21.1"));
    assert_eq!(neoforge_mc_version("21.0.1").as_deref(), Some("1.21"));
    assert_eq!(
        neoforge_mc_version("21.4.100-beta").as_deref(),
        Some("1.21.4")
    );
    assert_eq!(neoforge_mc_version("19.2.0"), None);
    assert_eq!(neoforge_mc_version("abc"), None);
}

#[test]
fn detect_paper() {
    let t = d();
    write(t.path(), "paper-1.20.4-496.jar", "x");
    let i = detect(t.path());
    assert_eq!(i.kind, ServerKind::Paper);
    assert_eq!(i.mc_version.as_deref(), Some("1.20.4"));

    let t = d();
    write(t.path(), "config/paper-global.yml", "x");
    write(t.path(), "cache/mojang_1.21.4.jar", "x");
    let i = detect(t.path());
    assert_eq!(i.kind, ServerKind::Paper);
    assert_eq!(i.mc_version.as_deref(), Some("1.21.4"));

    let t = d();
    write(t.path(), "cache/mojang_1.19.2.jar", "x");
    assert_eq!(detect(t.path()).kind, ServerKind::Paper);
}

#[test]
fn detect_vanilla_with_version_json() {
    let t = d();
    std::fs::write(
        t.path().join("server.jar"),
        build_jar(&[("version.json", r#"{"id":"1.20.6"}"#)]),
    )
    .unwrap();
    let i = detect(t.path());
    assert_eq!(i.kind, ServerKind::Vanilla);
    assert_eq!(i.mc_version.as_deref(), Some("1.20.6"));
}

#[test]
fn detect_unknown_is_best_effort() {
    let t = d();
    write(t.path(), "server.properties", "");
    let i = detect(t.path());
    assert_eq!(i.kind, ServerKind::Unknown);
    assert_eq!(i.mc_version, None);
    // a broken server.jar must not break detection
    write(t.path(), "server.jar", "not a zip");
    let i = detect(t.path());
    assert_eq!(i.kind, ServerKind::Vanilla);
    assert_eq!(i.mc_version, None);
}

#[test]
fn server_kind_feeds_loader() {
    use mcsrv_tui::mods::Loader;
    assert_eq!(ServerKind::Fabric.loader(), Some(Loader::Fabric));
    assert_eq!(ServerKind::NeoForge.loader(), Some(Loader::NeoForge));
    assert_eq!(ServerKind::Paper.loader(), None);
}

#[test]
fn detected_version_feeds_mod_tab_but_cli_wins() {
    use mcsrv_tui::app::Options;
    use mcsrv_tui::mods::Loader;
    let t = d();
    mkdir(t.path(), "mods");
    mkdir(t.path(), "libraries/net/neoforged/neoforge/21.1.5");
    let sh = mcsrv_tui::shell::Shell::new(
        t.path().to_path_buf(),
        DirMode::Server,
        None,
        None,
        Options { offline: true },
    );
    assert_eq!(sh.mods.mc_display(), Some("1.21.1"));
    assert_eq!(sh.mods.loader_display(), Some(Loader::NeoForge));
    let sh = mcsrv_tui::shell::Shell::new(
        t.path().to_path_buf(),
        DirMode::Server,
        Some("1.20.1".into()),
        Some(Loader::Forge),
        Options { offline: true },
    );
    assert_eq!(sh.mods.mc_display(), Some("1.20.1"));
    assert_eq!(sh.mods.loader_display(), Some(Loader::Forge));
}

// ---------- overview data ----------

#[test]
fn level_name_and_port_from_properties() {
    let t = d();
    assert_eq!(read_props_basics(t.path()), ("world".to_string(), 25565));
    write(
        t.path(),
        "server.properties",
        "level-name=myworld\nserver-port=30000\n",
    );
    assert_eq!(read_props_basics(t.path()), ("myworld".to_string(), 30000));
    write(
        t.path(),
        "server.properties",
        "level-name=\nserver-port=abc\n",
    );
    assert_eq!(read_props_basics(t.path()), ("world".to_string(), 25565));
}

#[test]
fn sizes_of_world_and_top_level_dirs() {
    let t = d();
    write(t.path(), "server.properties", "level-name=w\n");
    write(t.path(), "w/region/r.0.0.mca", &"a".repeat(1000));
    write(t.path(), "w/level.dat", &"a".repeat(24));
    write(t.path(), "w_nether/DIM-1/x", &"a".repeat(10));
    write(t.path(), "w_the_end/DIM1/x", &"a".repeat(20));
    write(t.path(), "mods/a.jar", &"a".repeat(100));
    write(t.path(), "logs/latest.log", &"a".repeat(5));
    write(t.path(), "mods_backup/20240101/a.jar", &"a".repeat(7));
    let s = compute_sizes(t.path(), "w");
    assert_eq!(s.world, Some(1024));
    let get = |n: &str| s.dirs.iter().find(|(k, _)| k == n).map(|(_, v)| *v);
    assert_eq!(get("w_nether"), Some(10));
    assert_eq!(get("w_the_end"), Some(20));
    assert_eq!(get("mods"), Some(100));
    assert_eq!(get("logs"), Some(5));
    assert_eq!(get("mods_backup"), Some(7));
    assert_eq!(get("config"), None, "absent dirs are skipped");
    assert_eq!(dir_size(&t.path().join("w")), 1024);
    assert_eq!(dir_size(&t.path().join("nope")), 0);
}

#[test]
fn eula_states() {
    let t = d();
    assert_eq!(read_eula(t.path()), Eula::Missing);
    write(t.path(), "eula.txt", "#c\neula=false\n");
    assert_eq!(read_eula(t.path()), Eula::NotAccepted);
    write(t.path(), "eula.txt", "# eula=true\n");
    assert_eq!(read_eula(t.path()), Eula::NotAccepted);
    write(t.path(), "eula.txt", "#c\neula=true\n");
    assert_eq!(read_eula(t.path()), Eula::Accepted);
    write(t.path(), "eula.txt", "eula = TRUE\n");
    assert_eq!(read_eula(t.path()), Eula::Accepted);
}

#[test]
fn accept_eula_preserves_other_lines() {
    let t = d();
    let original = "#By changing the setting below to TRUE you are indicating your agreement\r\n#Mon Jan 01 00:00:00 UTC 2024\r\neula=false\r\nother=1\r\n";
    write(t.path(), "eula.txt", original);
    accept_eula(t.path()).unwrap();
    let after = std::fs::read_to_string(t.path().join("eula.txt")).unwrap();
    assert_eq!(after, original.replace("eula=false", "eula=true"));
    assert!(!t.path().join("eula.txt.tmp").exists());
}

#[test]
fn accept_eula_creates_or_appends() {
    let t = d();
    accept_eula(t.path()).unwrap();
    assert_eq!(
        std::fs::read_to_string(t.path().join("eula.txt")).unwrap(),
        "eula=true\n"
    );
    write(t.path(), "eula.txt", "#only comment");
    accept_eula(t.path()).unwrap();
    assert_eq!(
        std::fs::read_to_string(t.path().join("eula.txt")).unwrap(),
        "#only comment\neula=true\n"
    );
    // comments mentioning eula= are not touched
    write(t.path(), "eula.txt", "#eula=false\neula=false\n");
    accept_eula(t.path()).unwrap();
    assert_eq!(
        std::fs::read_to_string(t.path().join("eula.txt")).unwrap(),
        "#eula=false\neula=true\n"
    );
}

#[test]
fn latest_crash_report_is_the_newest() {
    let t = d();
    assert!(latest_crash(t.path()).is_none());
    mkdir(t.path(), "crash-reports");
    assert!(latest_crash(t.path()).is_none());
    let set = |name: &str, secs: u64| {
        write(t.path(), &format!("crash-reports/{name}"), "x");
        let f = std::fs::File::options()
            .write(true)
            .open(t.path().join("crash-reports").join(name))
            .unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
            .unwrap();
    };
    set("crash-old.txt", 1_000_000);
    set("crash-new.txt", 2_000_000);
    set("crash-mid.txt", 1_500_000);
    let c = latest_crash(t.path()).unwrap();
    assert_eq!(c.name, "crash-new.txt");
    assert!(c.time.is_some());
}

#[test]
fn overview_tab_shows_data_after_effects_run() {
    let t = fake_server();
    write(t.path(), "world/level.dat", &"a".repeat(2048));
    write(
        t.path(),
        "crash-reports/crash-2024-01-01_00.00.00-server.txt",
        "x",
    );
    let mut sh = server_shell(t.path());
    let screen = render(&mut sh, 100, 40);
    assert!(screen.contains("未同意"), "{screen}");
    assert!(screen.contains("2.0 KB"), "{screen}");
    assert!(
        screen.contains("crash-2024-01-01_00.00.00-server.txt"),
        "{screen}"
    );
    assert!(screen.contains("mods"), "{screen}");
    assert!(screen.contains("推定"), "{screen}");
    assert!(screen.contains("不明"), "unknown server type: {screen}");
}

#[test]
fn overview_shows_calculating_before_sizes_arrive() {
    use mcsrv_tui::app::Options;
    let t = fake_server();
    write(t.path(), "world/level.dat", "x");
    let mut sh = mcsrv_tui::shell::Shell::new(
        t.path().to_path_buf(),
        DirMode::Server,
        None,
        None,
        Options { offline: true },
    );
    let eff = sh.start();
    // run only the quick part by hand
    for e in eff {
        if let mcsrv_tui::tabs::ShellEffect::LoadOverview { generation, dir } = e {
            let eff = sh.handle_event(mcsrv_tui::event::AppEvent::Overview {
                generation,
                msg: mcsrv_tui::tabs::overview::OverviewMsg::Quick(Box::new(gather_quick(&dir))),
            });
            drop(eff);
        }
    }
    assert!(render(&mut sh, 100, 40).contains("計算中…"));
}

#[test]
fn stale_overview_results_are_ignored() {
    let t = fake_server();
    let mut sh = server_shell(t.path());
    let g = sh.overview.generation;
    sk(&mut sh, "r"); // refresh bumps the generation
    assert!(sh.overview.generation > g);
    let before = sh.overview.data.quick.is_some();
    sh.handle_event(mcsrv_tui::event::AppEvent::Overview {
        generation: g,
        msg: mcsrv_tui::tabs::overview::OverviewMsg::Sizes(mcsrv_tui::server::overview::Sizes {
            world: Some(999_999),
            dirs: vec![],
        }),
    });
    assert!(before);
    assert_ne!(
        sh.overview.data.sizes.as_ref().and_then(|s| s.world),
        Some(999_999),
        "stale sizes must be dropped"
    );
}

#[test]
fn eula_command_asks_and_writes() {
    let t = fake_server();
    let mut sh = server_shell(t.path());
    sk(&mut sh, ":eula<CR>");
    let screen = render(&mut sh, 120, 30);
    assert!(screen.contains("https://aka.ms/MinecraftEULA"), "{screen}");
    assert!(screen.contains("(y/n)"));
    sk(&mut sh, "n");
    assert_eq!(read_eula(t.path()), Eula::NotAccepted);
    sk(&mut sh, ":eula<CR>y");
    assert_eq!(read_eula(t.path()), Eula::Accepted);
    assert_eq!(
        std::fs::read_to_string(t.path().join("eula.txt")).unwrap(),
        "#EULA\neula=true\n"
    );
    assert!(render(&mut sh, 100, 40).contains("同意済み"));
    sk(&mut sh, ":eula<CR>");
    assert!(msg(&sh).contains("既に"));
}

#[test]
fn eula_command_creates_missing_file() {
    let t = d();
    mkdir(t.path(), "mods");
    let mut sh = server_shell(t.path());
    sk(&mut sh, ":eula<CR>y");
    assert_eq!(
        std::fs::read_to_string(t.path().join("eula.txt")).unwrap(),
        "eula=true\n"
    );
}

// ---------- running status ----------

#[test]
fn port_probe_sees_a_listener() {
    let t = d();
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let st = probe_status(t.path(), "world", port);
    assert!(st.port_open);
    assert!(st.running());
    assert_eq!(st.locked, None, "no session.lock");
    drop(l);
    let st = probe_status(t.path(), "world", port);
    assert!(!st.port_open);
    assert!(!st.running());
}

#[test]
fn unlocked_session_lock_is_not_running_and_is_not_held() {
    let t = d();
    write(t.path(), "world/session.lock", "\u{2603}");
    let st = probe_status(t.path(), "world", 1);
    assert_eq!(st.locked, Some(false));
    assert!(!st.running());
    // probing must not leave the file locked
    assert_eq!(lock_held(&t.path().join("world/session.lock")), Some(false));
}

#[cfg(unix)]
#[test]
fn locked_session_lock_means_running() {
    let t = d();
    write(t.path(), "world/session.lock", "x");
    let path = t.path().join("world/session.lock");
    // Another process takes the lock (like the JVM's FileChannel.tryLock does).
    let Ok(mut child) = std::process::Command::new("python3")
        .arg("-c")
        .arg(
            "import fcntl,sys,time\n\
             f=open(sys.argv[1],'r+')\n\
             fcntl.lockf(f, fcntl.LOCK_EX|fcntl.LOCK_NB)\n\
             print('ready',flush=True)\n\
             time.sleep(30)\n",
        )
        .arg(&path)
        .stdout(std::process::Stdio::piped())
        .spawn()
    else {
        eprintln!("python3 not available; skipping");
        return;
    };
    let mut line = String::new();
    {
        use std::io::BufRead;
        let out = child.stdout.take().unwrap();
        std::io::BufReader::new(out).read_line(&mut line).unwrap();
    }
    assert_eq!(line.trim(), "ready");
    let st = probe_status(t.path(), "world", 1);
    assert_eq!(st.locked, Some(true));
    assert!(st.running());
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(
        lock_held(&path),
        Some(false),
        "free again after the holder exits"
    );
}

#[test]
fn overview_marks_running_when_port_is_open() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let t = d();
    write(
        t.path(),
        "server.properties",
        &format!("server-port={port}\n"),
    );
    let mut sh = server_shell(t.path());
    assert!(sh.running());
    assert!(render(&mut sh, 120, 40).contains("起動中"));
    drop(l);
    sk(&mut sh, "r");
    // probing runs after refresh; tick triggers it
    for _ in 0..6 {
        tick(&mut sh);
    }
    assert!(!sh.running());
}

#[test]
fn quick_info_collects_everything() {
    let t = d();
    write(t.path(), "server.properties", "level-name=lvl\n");
    mkdir(t.path(), "lvl");
    let q = gather_quick(Path::new(t.path()));
    assert_eq!(q.level_name, "lvl");
    assert!(q.world_exists);
    assert!(q.world_mtime.is_some());
    assert_eq!(q.eula, Eula::Missing);
    assert!(q.crash.is_none());
}
