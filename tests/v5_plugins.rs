mod shellkit;

use mcsrv_tui::mods::Loader;
use mcsrv_tui::mods::metadata::{parse_jar, parse_plugin_yml};
use mcsrv_tui::mods::testutil::build_jar;
use mcsrv_tui::server::{ServerKind, detect};
use mcsrv_tui::tabs::TabId;
use shellkit::*;

fn plugin_jar(file: &str, yml: &str) -> (String, Vec<u8>) {
    (file.to_string(), build_jar(&[("plugin.yml", yml)]))
}

#[test]
fn plugin_yml_name_version_and_required_deps() {
    let m = parse_plugin_yml(
        "name: WorldEdit\nversion: 7.3.0\nmain: x.Y\ndepend: [Vault, Essentials]\nsoftdepend: [PlaceholderAPI]\n",
        false,
    )
    .unwrap();
    assert_eq!(m.name.as_deref(), Some("WorldEdit"));
    assert_eq!(m.version.as_deref(), Some("7.3.0"));
    assert_eq!(m.depends, ["Vault", "Essentials"], "softdepend is optional");
    assert_eq!(m.mod_ids, ["WorldEdit"]);
    assert_eq!(m.loader, Some(Loader::Bukkit));
    assert!(!m.client_only);
}

#[test]
fn plugin_yml_scalars_and_edge_forms() {
    // numeric version, single-string depend, provides
    let m = parse_plugin_yml(
        "name: A\nversion: 1.0\ndepend: Vault\nprovides: [B, C]\n",
        false,
    )
    .unwrap();
    assert_eq!(m.version.as_deref(), Some("1.0"));
    assert_eq!(m.depends, ["Vault"]);
    assert_eq!(m.provides, ["A", "B", "C"]);
    // case is preserved for ids
    let m = parse_plugin_yml("name: vault\nversion: '2'\n", false).unwrap();
    assert_eq!(m.provides, ["vault"]);
    // broken yaml / no name
    assert!(parse_plugin_yml("name: [unclosed", false).is_none());
    assert!(parse_plugin_yml("version: 1\n", false).is_none());
    assert!(parse_plugin_yml("", false).is_none());
}

#[test]
fn paper_plugin_yml_dependencies() {
    let y = "name: Fancy\nversion: 3\ndependencies:\n  bootstrap:\n    Boot:\n      load: BEFORE\n  server:\n    Vault:\n      load: BEFORE\n      required: true\n    Opt:\n      required: false\n    Implicit:\n      load: AFTER\n";
    let m = parse_plugin_yml(y, true).unwrap();
    assert_eq!(
        m.depends,
        ["Vault", "Implicit"],
        "required defaults to true; bootstrap ignored"
    );
    assert_eq!(m.loader, Some(Loader::Paper));
    assert_eq!(m.version.as_deref(), Some("3"));
}

#[test]
fn jar_with_paper_plugin_yml_wins_over_plugin_yml() {
    let jar = build_jar(&[
        ("plugin.yml", "name: Old\nversion: 1\n"),
        ("paper-plugin.yml", "name: New\nversion: 2\n"),
    ]);
    let m = parse_jar(&jar).unwrap();
    assert_eq!(m.name.as_deref(), Some("New"));
    let jar = build_jar(&[("plugin.yml", "name: P\nversion: 1\ndepend: [X]\n")]);
    let m = parse_jar(&jar).unwrap();
    assert_eq!(
        (m.name.as_deref(), m.depends.as_slice()),
        (Some("P"), &["X".to_string()][..])
    );
}

#[test]
fn loader_compat_lists_for_plugin_servers() {
    let n = |l: Loader| -> Vec<&'static str> {
        l.compatible("1.21.4")
            .into_iter()
            .map(Loader::modrinth_name)
            .collect()
    };
    assert_eq!(n(Loader::Paper), ["paper", "spigot", "bukkit"]);
    assert_eq!(n(Loader::Purpur), ["purpur", "paper", "spigot", "bukkit"]);
    assert_eq!(n(Loader::Folia), ["folia"]);
    assert_eq!(n(Loader::Spigot), ["spigot", "bukkit"]);
    assert_eq!(n(Loader::Bukkit), ["bukkit"]);
    assert_eq!(ServerKind::Purpur.plugin_loader(), Some(Loader::Purpur));
    assert_eq!(ServerKind::Fabric.plugin_loader(), None);
}

#[test]
fn plugin_server_kinds_are_detected() {
    let d = |f: &str| {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), f, "x");
        detect(t.path()).kind
    };
    assert_eq!(d("purpur-1.21.1-2300.jar"), ServerKind::Purpur);
    assert_eq!(d("folia-1.21.4-10.jar"), ServerKind::Folia);
    assert_eq!(d("spigot-1.20.4.jar"), ServerKind::Spigot);
    assert_eq!(d("craftbukkit-1.8.8.jar"), ServerKind::Bukkit);
    assert_eq!(d("paper-1.21.4-100.jar"), ServerKind::Paper);
    assert_eq!(d("purpur.yml"), ServerKind::Purpur);
    assert_eq!(d("spigot.yml"), ServerKind::Spigot);
}

fn tabs(sh: &mcsrv_tui::shell::Shell) -> Vec<TabId> {
    sh.tabs.clone()
}

#[test]
fn tab_registry_per_server_type() {
    use TabId::*;
    // plain / modded server: no plugins tab
    let d = fake_server();
    assert_eq!(
        tabs(&server_shell(d.path())),
        [
            Overview, Mods, Settings, Logs, Worlds, Players, Config, Server, Modrinth
        ]
    );
    // Paper without a mods dir: plugins instead of mods
    let t = tempfile::tempdir().unwrap();
    write(t.path(), "paper-1.21.4-100.jar", "x");
    assert_eq!(
        tabs(&server_shell(t.path())),
        [
            Overview, Plugins, Settings, Logs, Worlds, Players, Config, Server, Modrinth
        ]
    );
    // Paper with a plugins dir and a mods dir (hybrid)
    mkdir(t.path(), "mods");
    mkdir(t.path(), "plugins");
    assert_eq!(
        tabs(&server_shell(t.path())),
        [
            Overview, Mods, Plugins, Settings, Logs, Worlds, Players, Config, Server, Modrinth
        ]
    );
    // a modded server that also has a plugins dir (e.g. Mohist/Arclight style)
    let t = fake_server();
    mkdir(t.path(), "plugins");
    assert_eq!(
        tabs(&server_shell(t.path())),
        [
            Overview, Mods, Plugins, Settings, Logs, Worlds, Players, Config, Server, Modrinth
        ]
    );
}

fn paper_server() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    write(t.path(), "paper-1.21.4-100.jar", "x");
    write(t.path(), "server.properties", "");
    mkdir(t.path(), "plugins/Vault");
    write(t.path(), "plugins/Vault/config.yml", "keep: me\n");
    for (f, y) in [
        plugin_jar("Vault.jar", "name: Vault\nversion: 1.7.3\n"),
        plugin_jar("Shop.jar", "name: Shop\nversion: 2.0\ndepend: [Vault]\n"),
        plugin_jar("Needy.jar", "name: Needy\nversion: 1\ndepend: [Missing]\n"),
    ]
    .into_iter()
    {
        std::fs::write(t.path().join("plugins").join(f), y).unwrap();
    }
    t
}

#[test]
fn plugins_tab_lists_plugins_with_deps_and_server_loader() {
    let t = paper_server();
    let mut sh = server_shell(t.path());
    assert_eq!(sh.plugins.entries.len(), 3);
    assert_eq!(sh.plugins.loader_display(), Some(Loader::Paper));
    assert_eq!(sh.plugins.mc_display(), Some("1.21.4"));
    let needy = sh
        .plugins
        .entries
        .iter()
        .find(|e| e.name == "Needy")
        .unwrap();
    assert_eq!(needy.missing_deps, ["Missing"]);
    let shop = sh
        .plugins
        .entries
        .iter()
        .find(|e| e.name == "Shop")
        .unwrap();
    assert!(shop.missing_deps.is_empty());
    sk(&mut sh, "2gt");
    assert_eq!(sh.active_tab(), TabId::Plugins);
    let s = render(&mut sh, 110, 20);
    assert!(
        s.contains("plugins:") && s.contains("Vault") && s.contains("1.7.3"),
        "{s}"
    );
    // the overview shows plugin counts
    sk(&mut sh, "1gt");
    assert!(render(&mut sh, 100, 50).contains("プラグイン"));
}

#[test]
fn plugin_toggle_and_delete_never_touch_the_data_folder() {
    let t = paper_server();
    let mut sh = server_shell(t.path());
    sk(&mut sh, "2gt");
    // entries are sorted by name: Needy, Shop, Vault
    sk(&mut sh, "G<Space>y"); // Shop depends on Vault: asks first
    assert!(t.path().join("plugins/Vault.jar.disabled").exists());
    sk(&mut sh, "<Space>");
    assert!(t.path().join("plugins/Vault.jar").exists());
    // delete with confirmation that mentions the data folder
    sk(&mut sh, "dd");
    let s = render(&mut sh, 140, 12);
    assert!(s.contains("データフォルダ"), "{s}");
    sk(&mut sh, "y");
    assert!(!t.path().join("plugins/Vault.jar").exists());
    assert!(
        t.path().join("plugins/Vault/config.yml").exists(),
        "data folder untouched"
    );
    // moved to plugins_backup (not mods_backup), and undo restores it
    let bk: Vec<_> = std::fs::read_dir(t.path().join("plugins_backup"))
        .unwrap()
        .collect();
    assert_eq!(bk.len(), 1);
    assert!(!t.path().join("mods_backup").exists());
    sk(&mut sh, "u");
    assert!(t.path().join("plugins/Vault.jar").exists());
}

#[test]
fn plugin_tab_renders_small_and_missing_plugins_dir() {
    let t = paper_server();
    let mut sh = server_shell(t.path());
    sk(&mut sh, "2gt");
    for (w, h) in [(0, 0), (1, 1), (10, 3), (40, 8), (200, 60)] {
        render(&mut sh, w, h);
    }
    let t = tempfile::tempdir().unwrap();
    write(t.path(), "paper-1.21.4-100.jar", "x");
    let mut sh = server_shell(t.path());
    sk(&mut sh, "2gt");
    assert!(render(&mut sh, 100, 12).contains("plugins フォルダがありません"));
}
