mod shellkit;

use std::io::Write;

use mcsrv_tui::server::logs::{
    Classifier, Level, LogFilter, MAX_LINES, Poll, list_sources, load, parse_level, poll,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Color;
use shellkit::*;

// ---------- level parsing ----------

#[test]
fn vanilla_and_fabric_format() {
    assert_eq!(
        parse_level("[12:34:56] [Server thread/INFO]: Done"),
        Some(Level::Info)
    );
    assert_eq!(
        parse_level("[12:34:56] [Server thread/WARN]: x"),
        Some(Level::Warn)
    );
    assert_eq!(
        parse_level("[12:34:56] [Server thread/ERROR]: x"),
        Some(Level::Error)
    );
    assert_eq!(
        parse_level("[12:34:56] [main/FATAL]: x"),
        Some(Level::Fatal)
    );
    assert_eq!(
        parse_level("[12:34:56] [main/DEBUG]: x"),
        Some(Level::Debug)
    );
    assert_eq!(
        parse_level("[12:34:56] [main/TRACE]: x"),
        Some(Level::Trace)
    );
    assert_eq!(
        parse_level("[12:34:56] [Server thread/INFO] [net.minecraft.server.MinecraftServer/]: x"),
        Some(Level::Info)
    );
}

#[test]
fn forge_and_neoforge_format() {
    assert_eq!(
        parse_level(
            "[15Mar2024 12:34:56.789] [main/INFO] [cpw.mods.modlauncher.Launcher/MODLAUNCHER]: x"
        ),
        Some(Level::Info)
    );
    assert_eq!(
        parse_level("[15Mar2024 12:34:56.789] [Worker-Main-1/WARN] [Foo/]: x"),
        Some(Level::Warn)
    );
    assert_eq!(
        parse_level(
            "[01Jan2025 00:00:00.001] [Server thread/ERROR] [minecraft/MinecraftServer]: boom"
        ),
        Some(Level::Error)
    );
}

#[test]
fn paper_format() {
    assert_eq!(
        parse_level("[12:34:56 INFO]: Starting minecraft server"),
        Some(Level::Info)
    );
    assert_eq!(
        parse_level("[12:34:56 WARN]: Can't keep up!"),
        Some(Level::Warn)
    );
    assert_eq!(parse_level("[12:34:56 ERROR]: x"), Some(Level::Error));
    assert_eq!(
        parse_level("[12:34:56 ERROR]: [Plugin] text"),
        Some(Level::Error)
    );
}

#[test]
fn non_log_lines_have_no_level() {
    for l in [
        "",
        "\tat net.minecraft.Foo.bar(Foo.java:1)",
        "java.lang.NullPointerException: x",
        "Caused by: java.io.IOException",
        "[not a level] text",
        "plain INFO text",
        "[12:00:00] [Server thread/INFO",
    ] {
        assert_eq!(parse_level(l), None, "{l:?}");
    }
    // a message that merely contains a level word is not a level
    assert_eq!(
        parse_level("[12:00:00] [Server thread/INFO]: [ERROR] oh no"),
        Some(Level::Info)
    );
}

#[test]
fn continuation_lines_inherit_the_previous_level() {
    let mut c = Classifier::default();
    let mut l = |s: &str| c.classify(s.to_string()).level;
    assert_eq!(l("stack before any header"), Level::Info);
    assert_eq!(
        l("[12:00:00] [Server thread/ERROR]: Exception"),
        Level::Error
    );
    assert_eq!(l("java.lang.RuntimeException: boom"), Level::Error);
    assert_eq!(l("\tat a.b.C.d(C.java:1)"), Level::Error);
    assert_eq!(l("Caused by: x"), Level::Error);
    assert_eq!(l("[12:00:01] [Server thread/INFO]: ok"), Level::Info);
    assert_eq!(l("\tcontinued"), Level::Info);
    assert_eq!(l("[12:00:02] [Server thread/WARN]: w"), Level::Warn);
    assert_eq!(l(""), Level::Warn);
}

#[test]
fn filters() {
    assert!(LogFilter::All.accepts(Level::Trace));
    assert!(LogFilter::Warn.accepts(Level::Warn));
    assert!(LogFilter::Warn.accepts(Level::Fatal));
    assert!(!LogFilter::Warn.accepts(Level::Info));
    assert!(LogFilter::Error.accepts(Level::Error));
    assert!(LogFilter::Error.accepts(Level::Fatal));
    assert!(!LogFilter::Error.accepts(Level::Warn));
    assert_eq!(LogFilter::All.next(), LogFilter::Warn);
    assert_eq!(LogFilter::Warn.next(), LogFilter::Error);
    assert_eq!(LogFilter::Error.next(), LogFilter::All);
}

// ---------- reading ----------

#[test]
fn load_reads_lines_and_handles_crlf_and_invalid_utf8() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("a.log");
    std::fs::write(
        &p,
        b"[10:00:00] [main/INFO]: one\r\n[10:00:01] [main/WARN]: caf\xe9\r\nlast without newline",
    )
    .unwrap();
    let l = load(&p).unwrap();
    // a trailing line without a newline is shown too
    let t: Vec<_> = l.lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(t.len(), 3);
    assert_eq!(t[2], "last without newline");
    assert_eq!(t[0], "[10:00:00] [main/INFO]: one");
    assert!(t[1].starts_with("[10:00:01] [main/WARN]: caf"));
    assert_eq!(l.lines[1].level, Level::Warn);
    assert!(!l.truncated);
    assert!(l.follow.is_some());
}

#[test]
fn gz_files_are_decompressed() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("2024-01-01-1.log.gz");
    let mut enc = flate2::write::GzEncoder::new(
        std::fs::File::create(&p).unwrap(),
        flate2::Compression::default(),
    );
    enc.write_all(b"[10:00:00] [main/INFO]: zipped\n[10:00:01] [main/ERROR]: bad\n\tat x\n")
        .unwrap();
    enc.finish().unwrap();
    let l = load(&p).unwrap();
    assert_eq!(l.lines.len(), 3);
    assert_eq!(l.lines[0].text, "[10:00:00] [main/INFO]: zipped");
    assert_eq!(l.lines[2].level, Level::Error);
    assert!(l.follow.is_none(), "archives are not followed");
    // corrupt gz is an error, not a panic
    std::fs::write(&p, b"not gzip").unwrap();
    let r = load(&p);
    assert!(r.is_err() || r.unwrap().lines.is_empty());
}

#[test]
fn gz_files_with_multiple_members() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("m.log.gz");
    let mut f = std::fs::File::create(&p).unwrap();
    for t in ["first\n", "second\n"] {
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(t.as_bytes()).unwrap();
        f.write_all(&enc.finish().unwrap()).unwrap();
    }
    drop(f);
    assert_eq!(load(&p).unwrap().lines.len(), 2);
}

#[test]
fn only_the_last_100k_lines_are_kept() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("big.log");
    let mut f = std::io::BufWriter::new(std::fs::File::create(&p).unwrap());
    let total = MAX_LINES + 50;
    for i in 0..total {
        writeln!(f, "[10:00:00] [main/INFO]: line {i}").unwrap();
    }
    drop(f);
    let l = load(&p).unwrap();
    assert!(l.truncated);
    assert_eq!(l.lines.len(), MAX_LINES);
    assert_eq!(l.lines[0].text, "[10:00:00] [main/INFO]: line 50");
    assert_eq!(
        l.lines.last().unwrap().text,
        format!("[10:00:00] [main/INFO]: line {}", total - 1)
    );
    // exactly at the limit is not truncated
    let p2 = d.path().join("exact.log");
    let mut f = std::io::BufWriter::new(std::fs::File::create(&p2).unwrap());
    for i in 0..MAX_LINES {
        writeln!(f, "l{i}").unwrap();
    }
    drop(f);
    let l = load(&p2).unwrap();
    assert!(!l.truncated);
    assert_eq!(l.lines.len(), MAX_LINES);
}

#[test]
fn the_cap_applies_to_appended_lines_and_shows_a_notice() {
    let d = tempfile::tempdir().unwrap();
    let mut s = String::new();
    for i in 0..MAX_LINES {
        s.push_str(&format!("[10:00:00] [main/INFO]: l{i}\n"));
    }
    write(d.path(), "logs/latest.log", &s);
    mkdir(d.path(), "mods");
    let mut sh = server_shell(d.path());
    sk(&mut sh, "4gt");
    assert_eq!(sh.logs.lines.len(), MAX_LINES);
    assert!(!sh.logs.truncated);
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(d.path().join("logs/latest.log"))
        .unwrap();
    f.write_all(b"[10:00:01] [main/INFO]: extra\n").unwrap();
    tick(&mut sh);
    assert_eq!(sh.logs.lines.len(), MAX_LINES);
    assert!(sh.logs.truncated);
    assert_eq!(
        sh.logs.lines.last().unwrap().text,
        "[10:00:01] [main/INFO]: extra"
    );
    assert_eq!(sh.logs.lines[0].text, "[10:00:00] [main/INFO]: l1");
    assert!(render(&mut sh, 120, 20).contains("古い行を省略"));
}

#[test]
fn list_sources_orders_latest_first_then_newest() {
    let d = tempfile::tempdir().unwrap();
    let set = |rel: &str, secs: u64| {
        write(d.path(), rel, "x");
        std::fs::File::options()
            .write(true)
            .open(d.path().join(rel))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
            .unwrap();
    };
    set("logs/2024-01-01-1.log.gz", 1_000);
    set("logs/latest.log", 500);
    set("logs/2024-01-02-1.log.gz", 2_000);
    set("logs/debug.log", 1_500);
    set("logs/readme.md", 9_999);
    set("crash-reports/crash-1.txt", 1_800);
    set("crash-reports/other.log", 9_999);
    let names: Vec<_> = list_sources(d.path()).into_iter().map(|s| s.name).collect();
    assert_eq!(
        names,
        [
            "logs/latest.log",
            "logs/2024-01-02-1.log.gz",
            "crash-reports/crash-1.txt",
            "logs/debug.log",
            "logs/2024-01-01-1.log.gz",
        ]
    );
    assert!(list_sources(tempfile::tempdir().unwrap().path()).is_empty());
}

// ---------- follow ----------

#[test]
fn poll_detects_append_partial_lines_truncation_and_rotation() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("latest.log");
    std::fs::write(&p, "[10:00:00] [main/INFO]: a\n").unwrap();
    let st = load(&p).unwrap().follow.unwrap();
    assert_eq!(poll(&st), Poll::Unchanged);

    // append a full line plus half of the next
    let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
    f.write_all(b"[10:00:01] [main/WARN]: b\n[10:00:02] [main/ERR")
        .unwrap();
    let Poll::Appended {
        state,
        lines,
        replace,
    } = poll(&st)
    else {
        panic!("append")
    };
    assert!(!replace);
    assert_eq!(lines.len(), 2);
    assert_eq!(
        lines[1].text, "[10:00:02] [main/ERR",
        "unfinished line is shown"
    );
    assert_eq!(lines[0].level, Level::Warn);
    // finish the partial line
    f.write_all(b"OR]: c\n\tat x\n").unwrap();
    let Poll::Appended {
        state,
        lines,
        replace,
    } = poll(&state)
    else {
        panic!("append 2")
    };
    assert!(replace, "it replaces the unfinished line");
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].text, "[10:00:02] [main/ERROR]: c");
    assert_eq!(lines[0].level, Level::Error);
    assert_eq!(lines[1].level, Level::Error, "continuation across polls");
    assert_eq!(poll(&state), Poll::Unchanged);

    // truncation (size shrinks)
    std::fs::write(&p, "[10:01:00] [main/INFO]: new\n").unwrap();
    assert_eq!(poll(&state), Poll::Reset);

    // rotation: new file at the same path
    let st = load(&p).unwrap().follow.unwrap();
    std::fs::rename(&p, d.path().join("old.log")).unwrap();
    std::fs::write(
        &p,
        "[10:02:00] [main/INFO]: a much longer line than before, so size grows\n",
    )
    .unwrap();
    assert_eq!(poll(&st), Poll::Reset, "different file at the same path");

    std::fs::remove_file(&p).unwrap();
    assert_eq!(poll(&st), Poll::Gone);
}

fn log_shell(initial: &str) -> (tempfile::TempDir, mcsrv_tui::shell::Shell) {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "logs/latest.log", initial);
    mkdir(d.path(), "mods");
    let mut sh = server_shell(d.path());
    sk(&mut sh, "4gt");
    (d, sh)
}

fn append(d: &tempfile::TempDir, s: &str) {
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(d.path().join("logs/latest.log"))
        .unwrap();
    f.write_all(s.as_bytes()).unwrap();
}

#[test]
fn latest_log_opens_by_default_following() {
    let (_d, mut sh) = log_shell("[10:00:00] [main/INFO]: a\n[10:00:01] [main/INFO]: b\n");
    assert_eq!(sh.logs.lines.len(), 2);
    assert!(sh.logs.following);
    assert_eq!(sh.logs.cursor, 1, "starts at the end");
    let s = render(&mut sh, 100, 12);
    assert!(s.contains("logs/latest.log"), "{s}");
    assert!(s.contains("追従中"), "{s}");
}

#[test]
fn follow_appends_and_scrolls_to_the_end() {
    let (d, mut sh) = log_shell("[10:00:00] [main/INFO]: a\n");
    append(&d, "[10:00:01] [main/INFO]: b\n");
    tick(&mut sh);
    assert_eq!(sh.logs.lines.len(), 2);
    assert_eq!(sh.logs.cursor, 1);
    append(&d, "[10:00:02] [main/INFO]: c\n[10:00:03] [main/INFO]: d\n");
    tick(&mut sh);
    assert_eq!(sh.logs.lines.len(), 4);
    assert_eq!(sh.logs.cursor, 3);
    tick(&mut sh);
    assert_eq!(sh.logs.lines.len(), 4, "no change, no duplicate");
}

#[test]
fn moving_up_pauses_follow_and_capital_g_resumes() {
    let (d, mut sh) = log_shell(
        "[10:00:00] [main/INFO]: a\n[10:00:01] [main/INFO]: b\n[10:00:02] [main/INFO]: c\n",
    );
    sk(&mut sh, "k");
    assert!(!sh.logs.following);
    assert!(render(&mut sh, 100, 12).contains("停止中"));
    append(&d, "[10:00:03] [main/INFO]: d\n");
    tick(&mut sh);
    assert_eq!(sh.logs.lines.len(), 4, "still reading while paused");
    assert_eq!(sh.logs.cursor, 1, "but the cursor does not move");
    sk(&mut sh, "j");
    assert!(!sh.logs.following, "moving down does not resume");
    sk(&mut sh, "G");
    assert!(sh.logs.following);
    assert_eq!(sh.logs.cursor, 3);
    assert!(render(&mut sh, 100, 12).contains("追従中"));
    sk(&mut sh, "gg");
    assert!(!sh.logs.following);
    assert_eq!(sh.logs.cursor, 0);
}

#[test]
fn truncation_reloads_the_file() {
    let (d, mut sh) = log_shell(
        "[10:00:00] [main/INFO]: first line of the old run\n[10:00:01] [main/INFO]: second\n",
    );
    std::fs::write(
        d.path().join("logs/latest.log"),
        "[11:00:00] [main/INFO]: new\n",
    )
    .unwrap();
    tick(&mut sh);
    assert_eq!(sh.logs.lines.len(), 1);
    assert_eq!(sh.logs.lines[0].text, "[11:00:00] [main/INFO]: new");
    assert!(sh.logs.following, "follow state survives a reload");
    append(&d, "[11:00:01] [main/INFO]: more\n");
    tick(&mut sh);
    assert_eq!(sh.logs.lines.len(), 2);
}

#[test]
fn rotation_reloads_the_new_file() {
    let (d, mut sh) = log_shell("[10:00:00] [main/INFO]: a\n");
    let p = d.path().join("logs/latest.log");
    std::fs::rename(&p, d.path().join("logs/2024-01-01-1.log")).unwrap();
    std::fs::write(
        &p,
        "[12:00:00] [main/INFO]: fresh start of a new run\n[12:00:01] [main/INFO]: x\n",
    )
    .unwrap();
    tick(&mut sh);
    assert_eq!(sh.logs.lines.len(), 2);
    assert_eq!(
        sh.logs.lines[0].text,
        "[12:00:00] [main/INFO]: fresh start of a new run"
    );
}

#[test]
fn missing_log_shows_a_notice_and_recovers() {
    let d = tempfile::tempdir().unwrap();
    mkdir(d.path(), "mods");
    let mut sh = server_shell(d.path());
    sk(&mut sh, "4gt");
    assert!(render(&mut sh, 100, 12).contains("ログファイルがありません"));
    write(d.path(), "logs/latest.log", "[10:00:00] [main/INFO]: hi\n");
    sk(&mut sh, "1gt4gt"); // leave and come back: the tab looks again
    assert_eq!(sh.logs.lines.len(), 1);
    assert!(sh.logs.following);
}

// ---------- viewing ----------

#[test]
fn filter_cycles_all_warn_error() {
    let (_d, mut sh) = log_shell(
        "[10:00:00] [main/INFO]: i\n[10:00:01] [main/WARN]: w\n\tat warn-trace\n[10:00:02] [main/ERROR]: e\n[10:00:03] [main/INFO]: i2\n[10:00:04] [main/DEBUG]: d\n",
    );
    assert_eq!(sh.logs.visible_len(), 6);
    sk(&mut sh, "f");
    assert_eq!(sh.logs.filter, LogFilter::Warn);
    let v: Vec<_> = sh
        .logs
        .visible_lines()
        .iter()
        .map(|l| l.text.clone())
        .collect();
    assert_eq!(
        v,
        [
            "[10:00:01] [main/WARN]: w",
            "\tat warn-trace",
            "[10:00:02] [main/ERROR]: e"
        ]
    );
    assert!(render(&mut sh, 100, 12).contains("WARN以上"));
    sk(&mut sh, "f");
    assert_eq!(sh.logs.visible_len(), 1);
    assert!(render(&mut sh, 100, 12).contains("ERROR"));
    sk(&mut sh, "f");
    assert_eq!(sh.logs.filter, LogFilter::All);
    assert_eq!(sh.logs.visible_len(), 6);
}

#[test]
fn filter_applies_to_appended_lines() {
    let (d, mut sh) = log_shell("[10:00:00] [main/INFO]: i\n");
    sk(&mut sh, "ff");
    assert_eq!(sh.logs.filter, LogFilter::Error);
    append(
        &d,
        "[10:00:01] [main/INFO]: i2\n[10:00:02] [main/ERROR]: boom\n\tat x\n",
    );
    tick(&mut sh);
    let v: Vec<_> = sh
        .logs
        .visible_lines()
        .iter()
        .map(|l| l.text.clone())
        .collect();
    assert_eq!(v, ["[10:00:02] [main/ERROR]: boom", "\tat x"]);
}

#[test]
fn search_finds_highlights_and_wraps() {
    let (_d, mut sh) = log_shell(
        "[10:00:00] [main/INFO]: alpha\n[10:00:01] [main/INFO]: Beta one\n[10:00:02] [main/INFO]: gamma\n[10:00:03] [main/INFO]: beta two\n",
    );
    sk(&mut sh, "gg/beta<CR>");
    assert_eq!(sh.logs.cursor, 1, "case-insensitive");
    sk(&mut sh, "n");
    assert_eq!(sh.logs.cursor, 3);
    sk(&mut sh, "n");
    assert_eq!(sh.logs.cursor, 1, "wraps around");
    sk(&mut sh, "N");
    assert_eq!(sh.logs.cursor, 3);
    sk(&mut sh, "?alpha<CR>");
    assert_eq!(sh.logs.cursor, 0);
    sk(&mut sh, "/nothing-here<CR>");
    assert!(msg(&sh).contains("E486"));
    assert!(!sh.logs.following, "searching upward pauses follow");
}

#[test]
fn search_highlight_is_rendered() {
    let (_d, mut sh) =
        log_shell("[10:00:00] [main/INFO]: find the needle here\n[10:00:01] [main/INFO]: other\n");
    sk(&mut sh, "gg/needle<CR>");
    let mut term = Terminal::new(TestBackend::new(80, 8)).unwrap();
    term.draw(|f| mcsrv_tui::ui::draw_shell(f, &mut sh))
        .unwrap();
    let buf = term.backend().buffer().clone();
    let mut found = false;
    for y in 0..buf.area.height {
        let row: String = (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol().to_string())
            .collect();
        if let Some(i) = row.find("needle") {
            let x = row[..i].chars().count() as u16;
            let c = &buf[(x, y)];
            found = c.fg == Color::Yellow;
        }
    }
    assert!(found, "match is highlighted in yellow");
}

#[test]
fn level_colors() {
    let (_d, mut sh) = log_shell(
        "[10:00:00] [main/INFO]: plain\n[10:00:01] [main/WARN]: warned\n[10:00:02] [main/ERROR]: failed\n[10:00:03] [main/DEBUG]: dimmed\n",
    );
    sk(&mut sh, "gg");
    // move the cursor to the first line and look at the other rows
    let mut term = Terminal::new(TestBackend::new(80, 10)).unwrap();
    term.draw(|f| mcsrv_tui::ui::draw_shell(f, &mut sh))
        .unwrap();
    let buf = term.backend().buffer().clone();
    let fg_of = |needle: &str| {
        for y in 0..buf.area.height {
            let row: String = (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect();
            if let Some(i) = row.find(needle) {
                return buf[(row[..i].chars().count() as u16, y)].fg;
            }
        }
        panic!("{needle} not on screen");
    };
    assert_eq!(fg_of("warned"), Color::Yellow);
    assert_eq!(fg_of("failed"), Color::Red);
    assert_eq!(fg_of("dimmed"), Color::DarkGray);
    assert_eq!(fg_of("plain"), Color::Reset);
}

#[test]
fn movement_keys() {
    let mut s = String::new();
    for i in 0..100 {
        s.push_str(&format!("[10:00:00] [main/INFO]: line {i}\n"));
    }
    let (_d, mut sh) = log_shell(&s);
    render(&mut sh, 100, 22);
    sk(&mut sh, "gg");
    assert_eq!(sh.logs.cursor, 0);
    sk(&mut sh, "5j");
    assert_eq!(sh.logs.cursor, 5);
    sk(&mut sh, "<C-d>");
    assert!(sh.logs.cursor > 5);
    let c = sh.logs.cursor;
    sk(&mut sh, "<C-u>");
    assert!(sh.logs.cursor < c);
    sk(&mut sh, "50G");
    assert_eq!(sh.logs.cursor, 49);
    assert!(!sh.logs.following, "numbered G is a jump, not 'follow'");
    sk(&mut sh, ":10<CR>");
    assert_eq!(sh.logs.cursor, 9);
    sk(&mut sh, "G");
    assert_eq!(sh.logs.cursor, 99);
}

#[test]
fn long_lines_scroll_horizontally() {
    let long = format!("[10:00:00] [main/INFO]: {}END", "x".repeat(200));
    let (_d, mut sh) = log_shell(&format!("{long}\n"));
    sk(&mut sh, ":set nowrap<CR>");
    let s = render(&mut sh, 60, 8);
    assert!(!s.contains("END"), "cut off at the window edge");
    sk(&mut sh, "zl");
    assert_eq!(sh.logs.xoff, 8);
    sk(&mut sh, "25zl");
    assert_eq!(sh.logs.xoff, 8 + 25 * 8);
    let s = render(&mut sh, 60, 8);
    assert!(s.contains("END"), "{s}");
    sk(&mut sh, "zh");
    assert_eq!(sh.logs.xoff, 25 * 8);
    sk(&mut sh, "0");
    assert_eq!(sh.logs.xoff, 0);
    sk(&mut sh, ":set wrap<CR>");
    assert!(msg(&sh).contains("折り返し"));
}

#[test]
fn file_picker_lists_and_opens_sources() {
    let d = tempfile::tempdir().unwrap();
    mkdir(d.path(), "mods");
    write(
        d.path(),
        "logs/latest.log",
        "[10:00:00] [main/INFO]: current\n",
    );
    let mut enc = flate2::write::GzEncoder::new(
        std::fs::File::create(d.path().join("logs/2024-01-01-1.log.gz")).unwrap(),
        flate2::Compression::fast(),
    );
    enc.write_all(b"[09:00:00] [main/INFO]: archived\n")
        .unwrap();
    enc.finish().unwrap();
    write(
        d.path(),
        "crash-reports/crash-x.txt",
        "---- Minecraft Crash Report ----\nDescription: boom\n",
    );
    let mut sh = server_shell(d.path());
    sk(&mut sh, "4gt");
    sk(&mut sh, "o");
    assert!(sh.logs.picker_open());
    let names = sh.logs.picker_names();
    assert_eq!(names[0], "logs/latest.log");
    assert_eq!(names.len(), 3);
    let s = render(&mut sh, 100, 20);
    assert!(
        s.contains("2024-01-01-1.log.gz") && s.contains("crash-x.txt"),
        "{s}"
    );
    // open the gz (find its index)
    let i = names.iter().position(|n| n.ends_with(".gz")).unwrap();
    sk(&mut sh, &"j".repeat(i));
    sk(&mut sh, "<CR>");
    assert!(!sh.logs.picker_open());
    assert_eq!(sh.logs.lines[0].text, "[09:00:00] [main/INFO]: archived");
    assert!(!sh.logs.following);
    assert!(render(&mut sh, 100, 12).contains("2024-01-01-1.log.gz"));
    // archives are not polled
    tick(&mut sh);
    // crash report
    sk(&mut sh, "o");
    let j = sh
        .logs
        .picker_names()
        .iter()
        .position(|n| n.contains("crash-x"))
        .unwrap();
    sk(&mut sh, &"j".repeat(j));
    sk(&mut sh, "<CR>");
    assert_eq!(sh.logs.lines.len(), 2);
    assert_eq!(sh.logs.lines[1].text, "Description: boom");
    // Esc closes the picker without changing anything
    sk(&mut sh, "o<Esc>");
    assert!(!sh.logs.picker_open());
    // back to latest.log resumes following
    sk(&mut sh, "o<CR>");
    assert_eq!(sh.logs.lines[0].text, "[10:00:00] [main/INFO]: current");
    assert!(sh.logs.following);
}

#[test]
fn opening_the_picker_does_not_break_following() {
    let (d, mut sh) = log_shell("[10:00:00] [main/INFO]: a\n");
    sk(&mut sh, "o<Esc>");
    append(&d, "[10:00:01] [main/INFO]: b\n");
    tick(&mut sh);
    assert_eq!(sh.logs.lines.len(), 2);
    assert!(sh.logs.following);
}

#[test]
fn stale_log_results_are_dropped() {
    use mcsrv_tui::event::AppEvent;
    use mcsrv_tui::tabs::logview::LogMsg;
    let (_d, mut sh) = log_shell("[10:00:00] [main/INFO]: a\n");
    let g = sh.logs.generation;
    sh.handle_event(AppEvent::Log {
        generation: g - 1,
        msg: LogMsg::Loaded(Ok(mcsrv_tui::server::logs::Loaded::default())),
    });
    assert_eq!(sh.logs.lines.len(), 1);
}

#[test]
fn control_characters_in_logs_do_not_break_rendering() {
    let (_d, mut sh) = log_shell("[10:00:00] [main/INFO]: \u{1b}[31mred\u{1b}[0m\ttab\u{7}bell\n");
    let s = render(&mut sh, 80, 8);
    assert!(!s.contains('\u{1b}'));
    assert!(s.contains("red"));
}

#[test]
fn unterminated_last_line_is_shown_and_completed_once() {
    let (d, mut sh) = log_shell("[10:00:00] [main/INFO]: a\n[10:00:01] [main/WARN]: half");
    assert_eq!(sh.logs.visible_len(), 2);
    assert!(render(&mut sh, 80, 20).contains("half"));
    sk(&mut sh, "f");
    assert_eq!(sh.logs.visible_len(), 1, "filtered once");
    for (add, total) in [
        (" way", 2),
        (" done\n", 2),
        ("[10:00:02] [main/WARN]: next", 3),
    ] {
        append(&d, add);
        tick(&mut sh);
        assert_eq!(sh.logs.lines.len(), total, "after {add:?}");
        assert_eq!(sh.logs.visible_len(), total - 1);
    }
    assert_eq!(
        sh.logs.lines[1].text,
        "[10:00:01] [main/WARN]: half way done"
    );
    sk(&mut sh, "/half<CR>");
    assert_eq!(sh.logs.cursor, 0);
}

#[test]
fn long_lines_wrap_and_can_be_read_to_the_end() {
    let long = format!(
        "[10:00:00] [main/INFO]: {}END",
        "長い日本語の行。".repeat(60)
    );
    let (_d, mut sh) = log_shell(&format!("{long}\n[10:00:01] [main/INFO]: short\n"));
    let screen = render(&mut sh, 40, 14);
    // 追従中は最後の行と、その上の長い行の末尾が見える
    assert!(
        screen.contains("short") && screen.contains("END"),
        "{screen}"
    );
    // k で長い行の末尾、さらに k で先頭へ
    sk(&mut sh, "k");
    assert!(render(&mut sh, 40, 14).contains("END"));
    assert!(!sh.logs.following);
    for _ in 0..80 {
        sk(&mut sh, "k");
        render(&mut sh, 40, 14);
    }
    let screen = render(&mut sh, 40, 14);
    assert!(screen.contains("[10:00:00]"), "{screen}");
    assert_eq!(sh.logs.cursor, 0);
    // j で中を進んでから次の行へ
    for _ in 0..80 {
        sk(&mut sh, "j");
        render(&mut sh, 40, 14);
        if sh.logs.cursor == 1 {
            break;
        }
    }
    assert_eq!(sh.logs.cursor, 1);
    // 折り返さない表示では切れて、横へ送れる
    sk(&mut sh, "wk");
    assert!(sh.logs.nowrap);
    assert!(!render(&mut sh, 40, 14).contains("END"));
    sk(&mut sh, "zl");
    assert!(sh.logs.xoff > 0);
    sk(&mut sh, ":set wrap<CR>");
    assert!(!sh.logs.nowrap && sh.logs.xoff == 0);
    sk(&mut sh, "G");
    assert!(sh.logs.following);
}
