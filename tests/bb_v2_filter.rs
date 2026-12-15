//! Black-box tests: filters, sorts and their interaction with cursor/visual/undo.
#[path = "common/bb.rs"]
mod bb;
mod common;

use bb::*;
use common::*;
use mcmods_tui::api::{CheckMsg, Source, UpdateStatus};
use mcmods_tui::app::App;
use mcmods_tui::event::AppEvent;
use mcmods_tui::view::{Filter, SortKey};

fn status(app: &mut App, name: &str, st: UpdateStatus) {
    let sha = entry(app, name).sha1.clone();
    let generation = app.generation;
    app.handle_event(AppEvent::Check {
        generation,
        msg: CheckMsg::Status(sha, st),
    });
}

fn avail(src: Source, latest: &str) -> UpdateStatus {
    UpdateStatus::Available {
        source: src,
        latest: latest.into(),
    }
}

/// alpha: update (MR), bravo: disabled, charlie: notfound, delta: missing dep,
/// echo: client-only (CF, up to date), foxtrot: plain up to date (MR).
fn mixed() -> (tempfile::TempDir, App) {
    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "alpha.jar", "alpha", &[]);
    fab(d.path(), "bravo.jar.disabled", "bravo", &[]);
    fab(d.path(), "charlie.jar", "charlie", &[]);
    fab(d.path(), "delta.jar", "delta", &["ghost"]);
    Fab {
        env: Some("client"),
        ..Fab::new("echo")
    }
    .write(d.path(), "echo.jar");
    fab(d.path(), "foxtrot.jar", "foxtrot", &[]);
    let mut app = online_app(d.path());
    status(&mut app, "alpha", avail(Source::Modrinth, "2.0"));
    status(&mut app, "charlie", UpdateStatus::NotFound);
    status(&mut app, "delta", UpdateStatus::UpToDate(Source::Modrinth));
    status(&mut app, "echo", UpdateStatus::UpToDate(Source::CurseForge));
    status(
        &mut app,
        "foxtrot",
        UpdateStatus::UpToDate(Source::Modrinth),
    );
    status(&mut app, "bravo", UpdateStatus::UpToDate(Source::Modrinth));
    (d, app)
}

fn compact(s: &str) -> String {
    s.split_whitespace().collect()
}

#[test]
fn each_filter_selects_expected_rows() {
    let (_d, mut app) = mixed();
    assert_eq!(visible_names(&app).len(), 6);
    for (f, want) in [
        ("update", vec!["alpha"]),
        ("disabled", vec!["bravo"]),
        ("notfound", vec!["charlie"]),
        ("deps", vec!["delta"]),
        ("client", vec!["echo"]),
        (
            "all",
            vec!["alpha", "bravo", "charlie", "delta", "echo", "foxtrot"],
        ),
    ] {
        keys(&mut app, &format!(":filter {f}<CR>"));
        assert_eq!(visible_names(&app), want, "filter {f}; msg={}", msg(&app));
    }
}

#[test]
fn f_cycles_in_documented_order_and_title_shows_it() {
    let (_d, mut app) = mixed();
    let order = [
        "all", "update", "disabled", "notfound", "deps", "client", "all",
    ];
    assert_eq!(app.filter, Filter::parse("all").unwrap());
    for (i, name) in order.iter().enumerate().skip(1) {
        keys(&mut app, "F");
        assert_eq!(app.filter, Filter::parse(name).unwrap(), "step {i}");
        let out = compact(&render(&mut app, 120, 15));
        assert!(
            out.contains(&compact(app.filter.label())),
            "title must show filter label {:?}:\n{out}",
            app.filter.label()
        );
    }
}

#[test]
fn sort_title_and_s_cycle() {
    let (_d, mut app) = mixed();
    let start = app.sort;
    assert_eq!(start, SortKey::parse("name").unwrap());
    let mut seen = vec![app.sort];
    for _ in 0..4 {
        keys(&mut app, "s");
        seen.push(app.sort);
        let out = compact(&render(&mut app, 120, 15));
        assert!(out.contains(&compact(app.sort.label())), "{out}");
    }
    assert_eq!(seen[4], seen[0].next().next().next().next());
    assert_eq!(seen[4], start, "4 sorts cycle back");
    let mut uniq = seen[..4].to_vec();
    uniq.dedup();
    assert_eq!(uniq.len(), 4);
}

#[test]
fn sort_orders() {
    let (_d, mut app) = mixed();
    keys(&mut app, ":sort name<CR>");
    assert_eq!(
        visible_names(&app),
        ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot"]
    );
    keys(&mut app, ":sort status<CR>");
    let v = visible_names(&app);
    assert_eq!(v.last().unwrap(), "bravo", "disabled last: {v:?}");
    assert_eq!(
        v[..5],
        ["alpha", "charlie", "delta", "echo", "foxtrot"],
        "name secondary: {v:?}"
    );
    keys(&mut app, ":sort update<CR>");
    let v = visible_names(&app);
    assert_eq!(v[0], "alpha", "available first: {v:?}");
    assert_eq!(
        v[1..],
        ["bravo", "charlie", "delta", "echo", "foxtrot"],
        "{v:?}"
    );
    keys(&mut app, ":sort source<CR>");
    let v = visible_names(&app);
    // rows with the same source are contiguous and name-ordered
    let src = |n: &str| entry(&app, n).update.source_label().to_string();
    let labels: Vec<String> = v.iter().map(|n| src(n)).collect();
    let mut groups = labels.clone();
    groups.dedup();
    let mut uniq = groups.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(
        groups.len(),
        uniq.len(),
        "sources contiguous: {labels:?} {v:?}"
    );
    for g in &uniq {
        let in_group: Vec<&String> = v.iter().filter(|n| &src(n) == g).collect();
        let mut sorted = in_group.clone();
        sorted.sort();
        assert_eq!(in_group, sorted, "name secondary within {g}");
    }
}

#[test]
fn invalid_filter_and_sort_do_not_change_state() {
    let (_d, mut app) = mixed();
    keys(&mut app, ":filter update<CR>");
    keys(&mut app, ":filter bogus<CR>");
    assert_eq!(visible_names(&app), ["alpha"]);
    assert!(
        app.message.as_ref().is_some_and(|m| m.error),
        "{}",
        msg(&app)
    );
    keys(&mut app, ":sort bogus<CR>");
    assert_eq!(app.sort, SortKey::parse("name").unwrap());
    keys(&mut app, ":filter<CR>:sort<CR>");
}

#[test]
fn ruler_and_motions_use_visible_rows() {
    let (_d, mut app) = mixed();
    keys(&mut app, ":filter update<CR>");
    assert!(app.ruler().contains("1/1"), "{}", app.ruler());
    keys(&mut app, "G");
    assert!(app.ruler().contains("1/1"), "{}", app.ruler());
    keys(&mut app, "5j");
    assert!(app.ruler().contains("1/1"), "{}", app.ruler());
    assert_eq!(current_name(&app), "alpha");

    // 4 rows visible: enabled mods only (status label "all but disabled" via :filter all + sort)
    keys(&mut app, ":filter all<CR>gg");
    assert!(app.ruler().contains("1/6"), "{}", app.ruler());
    keys(&mut app, "G");
    assert!(app.ruler().contains("6/6"), "{}", app.ruler());
    assert_eq!(current_name(&app), "foxtrot");
    // switch filter while the cursor is far down: must clamp, not panic
    keys(&mut app, ":filter client<CR>");
    assert_eq!(current_name(&app), "echo");
    assert!(app.ruler().contains("1/1"), "{}", app.ruler());
}

fn current_name(app: &App) -> String {
    app.current_entry()
        .map(|e| e.name.clone())
        .unwrap_or_default()
}

#[test]
fn hml_and_search_operate_on_visible_rows() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..12 {
        fab(d.path(), &format!("m{i:02}.jar"), &format!("m{i:02}"), &[]);
    }
    let mut app = online_app(d.path());
    for i in 0..12 {
        let st = if i % 2 == 0 {
            avail(Source::Modrinth, "2")
        } else {
            UpdateStatus::UpToDate(Source::Modrinth)
        };
        status(&mut app, &format!("m{i:02}"), st);
    }
    keys(&mut app, ":filter update<CR>");
    assert_eq!(visible_names(&app).len(), 6);
    app.view_rows = 4;
    keys(&mut app, "L");
    assert_eq!(current_name(&app), "m06", "L is the 4th visible row");
    keys(&mut app, "H");
    assert_eq!(current_name(&app), "m00");
    keys(&mut app, "M");
    assert!(
        ["m02", "m04"].contains(&current_name(&app).as_str()),
        "{}",
        current_name(&app)
    );
    // search hits a hidden row only -> no move, no panic
    keys(&mut app, "gg");
    keys(&mut app, "/m03<CR>");
    assert_eq!(
        current_name(&app),
        "m00",
        "hidden match must not move cursor"
    );
    keys(&mut app, "n");
    keys(&mut app, "N");
    // search among visible rows with n/N
    keys(&mut app, "/m0<CR>");
    let first = current_name(&app);
    keys(&mut app, "n");
    let second = current_name(&app);
    assert_ne!(first, second);
    assert!(visible_names(&app).contains(&second));
    keys(&mut app, "N");
    assert_eq!(current_name(&app), first);
    keys(&mut app, "?m10<CR>");
    assert_eq!(current_name(&app), "m10");
}

#[test]
fn toggle_leaving_filter_clamps_cursor_and_keeps_working() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..4 {
        fab(
            d.path(),
            &format!("m{i}.jar.disabled"),
            &format!("m{i}"),
            &[],
        );
    }
    fab(d.path(), "z.jar", "z", &[]);
    let mut app = online_app(d.path());
    keys(&mut app, ":filter disabled<CR>");
    assert_eq!(visible_names(&app), ["m0", "m1", "m2", "m3"]);
    keys(&mut app, "G");
    keys(&mut app, " "); // m3 enabled -> leaves view
    assert_eq!(visible_names(&app), ["m0", "m1", "m2"]);
    assert_eq!(
        current_name(&app),
        "m2",
        "cursor clamps to nearest remaining row"
    );
    keys(&mut app, " ");
    keys(&mut app, " ");
    keys(&mut app, " ");
    assert!(visible_names(&app).is_empty());
    assert_eq!(app.current_entry().map(|e| e.name.clone()), None);
    // everything is harmless on an empty view
    keys(
        &mut app,
        "jkGggHML<C-d><C-u><C-f><C-b> vV<Esc>nN/x<CR>?x<CR>:42<CR>:$<CR>",
    );
    let out = render(&mut app, 100, 12);
    assert!(!out.is_empty());
    // undo restores all four, by path, though the rows were hidden
    keys(&mut app, "uuuu");
    assert_eq!(visible_names(&app), ["m0", "m1", "m2", "m3"]);
    assert_eq!(
        names_on_disk(d.path()),
        [
            "m0.jar.disabled",
            "m1.jar.disabled",
            "m2.jar.disabled",
            "m3.jar.disabled",
            "z.jar"
        ]
    );
    keys(&mut app, "<C-r><C-r>");
    assert_eq!(visible_names(&app), ["m0", "m1"]);
}

#[test]
fn visual_range_in_filter_only_touches_visible_rows() {
    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "a.jar", "a", &[]);
    fab(d.path(), "b.jar.disabled", "b", &[]);
    fab(d.path(), "c.jar", "c", &[]);
    fab(d.path(), "d.jar.disabled", "d", &[]);
    fab(d.path(), "e.jar", "e", &[]);
    let mut app = online_app(d.path());
    keys(&mut app, ":filter disabled<CR>");
    keys(&mut app, "VG ");
    assert_eq!(
        names_on_disk(d.path()),
        ["a.jar", "b.jar", "c.jar", "d.jar", "e.jar"],
        "only b and d are visible; c (between them) must not be flipped"
    );
    assert!(visible_names(&app).is_empty());
    // one undo reverts the whole range even though the rows are hidden
    keys(&mut app, "u");
    assert_eq!(
        names_on_disk(d.path()),
        [
            "a.jar",
            "b.jar.disabled",
            "c.jar",
            "d.jar.disabled",
            "e.jar"
        ]
    );
    assert_eq!(visible_names(&app), ["b", "d"]);
}

#[test]
fn undo_redo_work_when_row_is_filtered_out_and_selection_stays_valid() {
    let (d, mut app) = mixed();
    keys(&mut app, ":filter disabled<CR>");
    keys(&mut app, " "); // enable bravo; leaves view
    assert!(names_on_disk(d.path()).contains(&"bravo.jar".to_string()));
    keys(&mut app, ":filter update<CR>");
    keys(&mut app, "u");
    assert!(
        names_on_disk(d.path()).contains(&"bravo.jar.disabled".to_string()),
        "{}",
        msg(&app)
    );
    keys(&mut app, "<C-r>");
    assert!(names_on_disk(d.path()).contains(&"bravo.jar".to_string()));
    assert_eq!(visible_names(&app), ["alpha"]);
    assert!(app.current_entry().is_some());
}

#[test]
fn deps_filter_updates_after_toggle() {
    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "a.jar", "a", &["lib"]);
    fab(d.path(), "lib.jar", "lib", &[]);
    let mut app = online_app(d.path());
    keys(&mut app, ":filter deps<CR>");
    assert!(visible_names(&app).is_empty());
    keys(&mut app, ":filter all<CR>j ");
    keys(&mut app, "y");
    keys(&mut app, ":filter deps<CR>");
    assert_eq!(visible_names(&app), ["a"]);
    // fix it from within the filter view by undo
    keys(&mut app, "u");
    assert!(visible_names(&app).is_empty());
}

#[test]
fn status_events_refresh_the_view_under_active_filter() {
    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "alpha.jar", "alpha", &[]);
    fab(d.path(), "foxtrot.jar", "foxtrot", &[]);
    let mut app = online_app(d.path());
    keys(&mut app, ":filter update<CR>");
    assert!(visible_names(&app).is_empty());
    status(&mut app, "foxtrot", avail(Source::Modrinth, "9"));
    assert_eq!(visible_names(&app), ["foxtrot"]);
    status(&mut app, "alpha", avail(Source::Modrinth, "9"));
    assert_eq!(visible_names(&app), ["alpha", "foxtrot"]);
    keys(&mut app, "G");
    assert_eq!(current_name(&app), "foxtrot");
}

#[test]
fn visual_toggle_under_reordering_sort_flips_every_row_once() {
    let d = tempfile::tempdir().unwrap();
    for (i, on) in [true, false, true, false, true, false].iter().enumerate() {
        let f = if *on {
            format!("m{i}.jar")
        } else {
            format!("m{i}.jar.disabled")
        };
        fab(d.path(), &f, &format!("m{i}"), &[]);
    }
    let mut app = online_app(d.path());
    keys(&mut app, ":sort status<CR>");
    keys(&mut app, "VG ");
    assert_eq!(
        names_on_disk(d.path()),
        [
            "m0.jar.disabled",
            "m1.jar",
            "m2.jar.disabled",
            "m3.jar",
            "m4.jar.disabled",
            "m5.jar"
        ]
    );
    keys(&mut app, "u");
    assert_eq!(
        names_on_disk(d.path()),
        [
            "m0.jar",
            "m1.jar.disabled",
            "m2.jar",
            "m3.jar.disabled",
            "m4.jar",
            "m5.jar.disabled"
        ]
    );
}

#[test]
fn visual_update_selection_uses_visible_rows_only() {
    let d = tempfile::tempdir().unwrap();
    for n in ["a", "b", "c"] {
        fab(d.path(), &format!("{n}.jar"), n, &[]);
    }
    let mut app = online_app(d.path());
    status(&mut app, "a", avail(Source::Modrinth, "2"));
    status(&mut app, "b", UpdateStatus::UpToDate(Source::Modrinth));
    status(&mut app, "c", avail(Source::Modrinth, "2"));
    keys(&mut app, ":filter update<CR>");
    // statuses came without update info, so no job may be built from them; the prompt (if any)
    // must still count only visible available rows and nothing may panic.
    keys(&mut app, "VG");
    keys(&mut app, "U");
    if let Some(p) = prompt(&app) {
        assert!(p.starts_with("2件"), "{p}");
    }
}
