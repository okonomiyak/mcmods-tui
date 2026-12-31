//! 狭い画面でのレイアウト。

mod shellkit;

use shellkit::*;

fn server() -> tempfile::TempDir {
    let d = fake_server();
    let long = format!(
        "[10:00:00] [main/ERROR]: {}END\n",
        "ログの長い行 ".repeat(30)
    );
    write(d.path(), "logs/latest.log", &long.repeat(3));
    write(d.path(), "config/a.toml", "key = 1\n");
    d
}

#[test]
fn every_tab_renders_at_any_size_with_the_active_tab_visible() {
    every_tab("ja");
}

#[test]
fn every_tab_renders_at_any_size_in_english() {
    every_tab("en");
}

fn every_tab(lang: &str) {
    mcsrv_tui::i18n::install(mcsrv_tui::i18n::Lang::named(lang));
    let d = server();
    let mut sh = server_shell(d.path());
    let sizes = [
        (1, 1),
        (20, 5),
        (30, 8),
        (30, 30),
        (40, 14),
        (60, 18),
        (80, 24),
        (120, 40),
    ];
    let tabs = sh.tabs.clone();
    for (i, t) in tabs.iter().enumerate() {
        sk(&mut sh, &format!("{}gt", i + 1));
        let label = sh.tab_label(*t);
        // 通常、ヘルプ、ポップアップ、コマンド入力
        for extra in [
            "",
            "<F1>",
            ":messages<CR>",
            ":keymaps<CR>",
            ":a-very-long-command-TAIL",
        ] {
            sk(&mut sh, extra);
            for (w, h) in sizes {
                let s = render(&mut sh, w, h);
                if w >= 30 && h >= 8 {
                    let bar = s.lines().next().unwrap().replace(' ', "");
                    assert!(
                        !extra.is_empty() || bar.contains(&label.replace(' ', "")),
                        "{w}x{h} {label}: {bar}"
                    );
                    assert!(
                        !extra.starts_with(":a") || s.contains("TAIL"),
                        "{w}x{h}\n{s}"
                    );
                }
            }
            sk(&mut sh, "<Esc>");
        }
    }
    // 小さすぎる画面でもキーは効く
    sk(&mut sh, "1gt");
    let small = mcsrv_tui::t!("ui.too_small");
    let head: String = small.chars().take(5).collect();
    assert!(
        render(&mut sh, 29, 7)
            .replace(' ', "")
            .contains(&head.replace(' ', ""))
    );
    sk(&mut sh, ":q<CR>");
    assert!(sh.should_quit);
}

#[test]
fn prompts_and_columns_fit_narrow_windows() {
    prompts_and_columns("ja", ["ファイル", "元", "バージョン", "名前"]);
}

#[test]
fn prompts_and_columns_fit_narrow_windows_in_english() {
    prompts_and_columns("en", ["File", "Src", "Version", "Name"]);
}

fn prompts_and_columns(lang: &str, [file, source, version, name]: [&str; 4]) {
    mcsrv_tui::i18n::install(mcsrv_tui::i18n::Lang::named(lang));
    let d = server();
    let jar = mcsrv_tui::mods::scan_dir(&d.path().join("mods")).unwrap();
    assert!(jar.is_empty());
    std::fs::write(d.path().join("mods/a-rather-long-mod-file-name.jar"), b"PK").unwrap();
    let mut sh = server_shell(d.path());
    sk(&mut sh, "2gt");
    let wide = render(&mut sh, 120, 20);
    assert!(
        wide.contains(file) && wide.contains(source) && wide.contains(version),
        "{wide}"
    );
    let narrow = render(&mut sh, 40, 14);
    assert!(narrow.contains(name) && !narrow.contains(file), "{narrow}");
    // 長いメッセージは … で切り、全文は :messages で読める
    assert!(narrow.contains('…'), "{narrow}");
    sk(&mut sh, ":messages<CR>");
    let s = render(&mut sh, 40, 14);
    assert!(s.contains("Zip"), "{s}");
    sk(&mut sh, "q");
    // 削除の確認は枠で全部読める
    sk(&mut sh, "dd");
    let s = render(&mut sh, 30, 14);
    assert!(s.contains("y/") && s.contains('┌'), "{s}");
    sk(&mut sh, "n");
    // コンフィグは片方ずつ
    sk(&mut sh, "7gt");
    render(&mut sh, 50, 14);
    sk(&mut sh, "l");
    let s = render(&mut sh, 50, 14);
    assert!(s.contains("a.toml"), "{s}");
}

#[test]
fn a_one_megabyte_line_stays_usable() {
    let d = fake_server();
    let long = format!("[10:00:00] [main/INFO]: {}END\n", "長い行".repeat(120_000));
    write(d.path(), "logs/latest.log", &long);
    let mut sh = server_shell(d.path());
    sk(&mut sh, "4gt");
    let t = std::time::Instant::now();
    for _ in 0..5 {
        // END が折り返しの境目にかかってもよいようにつなげて調べる
        let joined: String = render(&mut sh, 80, 24)
            .chars()
            .filter(char::is_ascii_alphabetic)
            .collect();
        assert!(joined.contains("END"), "{joined}");
        sk(&mut sh, "kj");
    }
    assert!(t.elapsed().as_secs() < 10, "{:?}", t.elapsed());
    eprintln!("5 frames: {:?}", t.elapsed());
}

#[test]
fn console_following_an_external_server_completes_the_partial_line() {
    let (d, _l) = external(None);
    let log = d.path().join("logs/latest.log");
    let add = |s: &str| {
        use std::io::Write as _;
        let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        f.write_all(s.as_bytes()).unwrap();
    };
    add("[12:00:02] [Server thread/INFO]: half");
    let mut sh = server_shell(d.path());
    sk(&mut sh, "8gt");
    assert!(pump(&mut sh, 5000, |s| s
        .srv
        .console_texts()
        .iter()
        .any(|l| l.ends_with("half"))));
    add(" done\n");
    assert!(pump(&mut sh, 5000, |s| s
        .srv
        .console_texts()
        .iter()
        .any(|l| l.ends_with("half done"))));
    let halves = sh
        .srv
        .console_texts()
        .iter()
        .filter(|l| l.contains("half"))
        .count();
    assert_eq!(halves, 1);
}

#[cfg(unix)]
#[test]
fn quit_question_is_readable_in_a_narrow_window() {
    let (d, _tools) = fake("#!/bin/sh\nread x\n", "");
    let mut sh = server_shell(d.path());
    sk(&mut sh, "8gtS");
    assert!(pump(&mut sh, 5000, |s| s.srv.alive()));
    sk(&mut sh, ":q<CR>");
    let s = render(&mut sh, 30, 14);
    assert!(s.contains("y/n") && s.contains('┌'), "{s}");
    sk(&mut sh, "n");
    kill_child();
}
