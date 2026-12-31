mod shellkit;

use mcsrv_tui::server::config::{self, MAX_VIEW_BYTES};
use mcsrv_tui::shell::Shell;
use mcsrv_tui::tabs::config::Focus;
use mcsrv_tui::tabs::{Pane, TabId};
use shellkit::*;

/// A Forge-style dir: config/ (toml + json + nested), world/serverconfig, defaultconfigs.
fn forge() -> tempfile::TempDir {
    let d = fake_server();
    let p = d.path();
    write(p, "config/zeta.toml", "[general]\nsize = 12 # n\n");
    write(
        p,
        "config/Alpha.json",
        "{\n  \"a\": 1,\n  \"needle\": true\n}\n",
    );
    write(p, "config/sub/deep/inner.cfg", "# c\nkey=value\n");
    write(p, "config/sub/b.toml", "x = 1\n");
    write(p, "world/serverconfig/fml-server.toml", "[x]\nrate = 5\n");
    write(p, "defaultconfigs/example-server.toml", "k = \"v\"\n");
    d
}

fn config_shell(d: &tempfile::TempDir) -> Shell {
    let mut sh = server_shell(d.path());
    sk(&mut sh, "7gt");
    assert_eq!(sh.active_tab(), TabId::Config);
    sh
}

fn names(sh: &Shell) -> Vec<String> {
    sh.config
        .row_names()
        .into_iter()
        .map(|s| s.trim().to_string())
        .collect()
}

#[test]
fn roots_are_shown_in_order_and_missing_ones_are_hidden() {
    let d = forge();
    let sh = config_shell(&d);
    let n = names(&sh);
    let roots: Vec<_> = n
        .iter()
        .filter(|s| ["config", "world/serverconfig", "defaultconfigs"].contains(&s.as_str()))
        .collect();
    assert_eq!(roots, ["config", "world/serverconfig", "defaultconfigs"]);

    // only config/ exists
    let d = fake_server();
    write(d.path(), "config/a.toml", "a = 1\n");
    let sh = config_shell(&d);
    assert_eq!(names(&sh), ["config", "a.toml"]);

    // level-name is honoured for serverconfig
    let d = fake_server();
    write(d.path(), "server.properties", "level-name=mylevel\n");
    write(d.path(), "mylevel/serverconfig/x.toml", "a = 1\n");
    write(d.path(), "world/serverconfig/y.toml", "a = 1\n");
    let sh = config_shell(&d);
    assert_eq!(names(&sh), ["mylevel/serverconfig", "x.toml"]);
}

#[test]
fn nothing_found_shows_the_notice() {
    let d = fake_server();
    let mut sh = config_shell(&d);
    assert!(render(&mut sh, 100, 20).contains(&mcsrv_tui::t!("config.config_folders_not_found")));
}

#[test]
fn tree_orders_dirs_first_then_case_insensitive_and_expands_nested() {
    let d = forge();
    let mut sh = config_shell(&d);
    let n = names(&sh);
    // under config: dirs first (sub/), then Alpha.json before zeta.toml
    let i = n.iter().position(|s| s == "config").unwrap();
    assert_eq!(&n[i + 1..i + 4], ["sub", "Alpha.json", "zeta.toml"]);
    // sub/ is collapsed: expand with l, then go in
    sk(&mut sh, "j"); // on sub/
    sk(&mut sh, "l");
    let n = names(&sh);
    let i = n.iter().position(|s| s == "sub").unwrap();
    assert_eq!(&n[i + 1..i + 3], ["deep", "b.toml"]);
    // l on an expanded dir enters it; l again expands deep/
    sk(&mut sh, "ll");
    assert!(names(&sh).contains(&"inner.cfg".to_string()));
    // h collapses the dir under the cursor, then goes to the parent
    sk(&mut sh, "h");
    assert!(!names(&sh).contains(&"inner.cfg".to_string()));
    sk(&mut sh, "h");
    assert!(sh.config.selected_path().unwrap().ends_with("sub"));
}

#[test]
fn name_search_expands_as_needed_and_n_cycles() {
    let d = forge();
    let mut sh = config_shell(&d);
    assert!(!names(&sh).contains(&"inner.cfg".to_string()));
    sk(&mut sh, "/INNER<CR>");
    assert!(names(&sh).contains(&"inner.cfg".to_string()));
    assert!(sh.config.selected_path().unwrap().ends_with("inner.cfg"));
    // ".toml" matches several files; n advances, N goes back, both wrap
    sk(&mut sh, "/.toml<CR>");
    let a = sh.config.selected_path().unwrap().to_path_buf();
    sk(&mut sh, "n");
    let b = sh.config.selected_path().unwrap().to_path_buf();
    assert_ne!(a, b);
    sk(&mut sh, "N");
    assert_eq!(sh.config.selected_path().unwrap(), a);
    sk(&mut sh, "/nomatch<CR>");
    assert!(msg(&sh).contains("E486"), "{}", msg(&sh));
}

#[test]
fn viewer_opens_files_focus_and_ctrl_w_keys() {
    let d = forge();
    let mut sh = config_shell(&d);
    sk(&mut sh, "/zeta<CR>");
    sk(&mut sh, "l");
    assert_eq!(sh.config.focus, Focus::Tree, "l opens but keeps the focus");
    assert_eq!(sh.config.viewer_lines()[0], "[general]");
    sk(&mut sh, "<CR>");
    assert_eq!(sh.config.focus, Focus::Viewer);
    // Tab stays global tab switching
    sk(&mut sh, "<Esc>");
    assert_eq!(sh.config.focus, Focus::Tree);
    sk(&mut sh, "<C-w>l");
    assert_eq!(sh.config.focus, Focus::Viewer);
    sk(&mut sh, "<C-w>h");
    assert_eq!(sh.config.focus, Focus::Tree);
    sk(&mut sh, "<C-w>w");
    assert_eq!(sh.config.focus, Focus::Viewer);
    sk(&mut sh, "<Tab>");
    assert_eq!(sh.active_tab(), TabId::Server);
    let s = {
        sk(&mut sh, "7gt");
        render(&mut sh, 120, 25)
    };
    assert!(s.contains("config/zeta.toml"), "title shows the path:\n{s}");
    assert!(s.contains("size = 12"), "{s}");
}

#[test]
fn viewer_search_and_scrolling() {
    let d = forge();
    let mut sh = config_shell(&d);
    sk(&mut sh, "/Alpha<CR>");
    sk(&mut sh, "<CR>");
    assert_eq!(sh.config.focus, Focus::Viewer);
    sk(&mut sh, "/NEEDLE<CR>");
    assert_eq!(sh.config.ruler(), "3/4");
    sk(&mut sh, "gg");
    assert_eq!(sh.config.ruler(), "1/4");
    sk(&mut sh, "G");
    assert_eq!(sh.config.ruler(), "4/4");
    sk(&mut sh, "?a<CR>");
    assert_eq!(sh.config.ruler(), "2/4", "backwards search");
    assert!(render(&mut sh, 100, 20).contains("needle"));
    sk(&mut sh, "zl");
    let s = render(&mut sh, 100, 20);
    assert!(s.contains("e\": true") && !s.contains("needle"), "{s}");
    sk(&mut sh, "zh");
    assert!(render(&mut sh, 100, 20).contains("needle"));
}

#[test]
fn binary_and_large_files_are_not_shown() {
    let d = forge();
    std::fs::write(d.path().join("config/blob.dat"), [1u8, 0, 2, 0, 255]).unwrap();
    std::fs::write(
        d.path().join("config/huge.txt"),
        vec![b'a'; MAX_VIEW_BYTES as usize + 1],
    )
    .unwrap();
    let mut sh = config_shell(&d);
    sk(&mut sh, "/blob<CR>l");
    assert!(sh.config.viewer_lines().is_empty());
    assert!(sh.config.viewer_info().unwrap().contains("バイナリ"));
    let s = render(&mut sh, 100, 20);
    assert!(s.contains("バイナリ") && s.contains("サイズ: 5 B"), "{s}");
    sk(&mut sh, "/huge<CR>l");
    assert!(sh.config.viewer_info().unwrap().contains("大きすぎる"));
    // a huge file never loads its content
    let v = config::load_file(&d.path().join("config/huge.txt")).unwrap();
    assert!(matches!(v.content, config::Content::Skipped(_)));
}

#[cfg(unix)]
fn script(d: &std::path::Path, name: &str, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let p = d.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p.to_string_lossy().into_owned()
}

#[cfg(unix)]
#[test]
fn e_runs_the_editor_and_reloads_the_file() {
    let d = forge();
    let tools = tempfile::tempdir().unwrap();
    set_editor(&script(tools.path(), "ed.sh", "echo 'added = 1' >> \"$1\""));
    let mut sh = config_shell(&d);
    sk(&mut sh, "/zeta<CR>l");
    assert_eq!(sh.config.viewer_lines().len(), 2);
    sk(&mut sh, "e");
    assert_eq!(sh.config.viewer_lines().len(), 3);
    assert_eq!(sh.config.viewer_lines()[2], "added = 1");
    assert!(!msg(&sh).contains("起動中"), "{}", msg(&sh));
    assert!(
        std::fs::read_to_string(d.path().join("config/zeta.toml"))
            .unwrap()
            .ends_with("added = 1\n")
    );

    // a failing editor reports an error and leaves the file alone
    set_editor("/nonexistent/editor-xyz");
    sk(&mut sh, "e");
    assert!(
        msg(&sh).contains("エディタを起動できません"),
        "{}",
        msg(&sh)
    );
    set_editor(&script(tools.path(), "bad.sh", "exit 3"));
    sk(&mut sh, "e");
    assert!(msg(&sh).contains("異常終了"), "{}", msg(&sh));

    // e on a directory is refused
    set_editor("true");
    sk(&mut sh, "gg");
    sk(&mut sh, "e");
    assert!(
        msg(&sh).contains("ファイルを選んでください"),
        "{}",
        msg(&sh)
    );
}

#[cfg(unix)]
#[test]
fn editing_while_running_warns_about_restart() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let d = forge();
    write(
        d.path(),
        "server.properties",
        &format!("server-port={}\n", l.local_addr().unwrap().port()),
    );
    set_editor("true");
    let mut sh = config_shell(&d);
    sk(&mut sh, "/zeta<CR>e");
    assert_eq!(msg(&sh), mcsrv_tui::t!("config.server_is_running_changes"));
}

#[test]
fn r_and_activation_rescan_the_tree() {
    let d = forge();
    let mut sh = config_shell(&d);
    write(d.path(), "config/new.toml", "a = 1\n");
    assert!(!names(&sh).contains(&"new.toml".to_string()));
    sk(&mut sh, "r");
    assert!(names(&sh).contains(&"new.toml".to_string()));
    write(d.path(), "config/newer.toml", "a = 1\n");
    sk(&mut sh, "gt");
    sk(&mut sh, "gt");
    sk(&mut sh, "7gt");
    assert!(names(&sh).contains(&"newer.toml".to_string()));
}

#[test]
fn renders_without_panicking_at_small_sizes() {
    let d = forge();
    let mut sh = config_shell(&d);
    sk(&mut sh, "/zeta<CR><CR>");
    for (w, h) in [
        (80, 24),
        (40, 10),
        (20, 5),
        (10, 3),
        (3, 2),
        (1, 1),
        (120, 40),
    ] {
        let s = render(&mut sh, w, h);
        assert!(!s.is_empty());
    }
    sk(&mut sh, ":h<CR>");
    render(&mut sh, 60, 20);
    // footer keeps the tab hint on this tab too
    sk(&mut sh, "<Esc>");
    assert!(render(&mut sh, 100, 20).contains("gt/Tab:次のタブ"));
}
