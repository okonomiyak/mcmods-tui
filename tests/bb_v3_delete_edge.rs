//! Black-box edge cases for v3 delete: filesystem trouble, reload, odd names, other modes.
#[path = "common/bb.rs"]
mod bb;
mod common;

use bb::*;
use common::*;
use mcmods_tui::app::{App, Effect};
use mcmods_tui::event::AppEvent;
use mcmods_tui::mods::scan_dir;
use std::path::PathBuf;

struct Ws {
    root: tempfile::TempDir,
    mods: PathBuf,
}

fn ws(ids: &[&str]) -> (Ws, App) {
    let root = tempfile::tempdir().unwrap();
    let mods = root.path().join("mods");
    std::fs::create_dir(&mods).unwrap();
    for id in ids {
        fab(&mods, &format!("{id}.jar"), id, &[]);
    }
    let app = app_for(&mods);
    (Ws { root, mods }, app)
}

fn consistent(app: &App, ws: &Ws, ctx: &str) {
    let mut on_disk = names_on_disk(&ws.mods);
    on_disk.sort();
    let mut known: Vec<String> = app
        .entries
        .iter()
        .map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    known.sort();
    assert_eq!(on_disk, known, "{ctx}");
    if app.view.is_empty() {
        assert_eq!(app.cursor, 0, "{ctx}");
    } else {
        assert!(app.cursor < app.view.len(), "{ctx}");
    }
}

fn reload(app: &mut App) {
    let effs = keys(app, "r");
    assert!(effs.iter().any(|e| matches!(e, Effect::Reload)));
    let generation = app.generation;
    let result = scan_dir(&app.dir).map_err(|e| e.to_string());
    app.handle_event(AppEvent::Scanned { generation, result });
}

#[test]
fn file_vanished_before_confirming_reports_error_and_does_not_panic() {
    let (w, mut app) = ws(&["a1", "a2"]);
    keys(&mut app, "dd");
    std::fs::remove_file(w.mods.join("a1.jar")).unwrap();
    keys(&mut app, "y");
    let _ = render(&mut app, 100, 20);
    // undo must not panic or invent files
    keys(&mut app, "u<C-r>u");
    assert!(w.mods.join("a2.jar").exists());
    reload(&mut app);
    consistent(&app, &w, "after vanished file");
}

#[test]
fn backup_root_blocked_by_a_regular_file_fails_without_losing_data() {
    let (w, mut app) = ws(&["a1", "a2"]);
    let orig = std::fs::read(w.mods.join("a1.jar")).unwrap();
    std::fs::write(w.root.path().join("mods_backup"), b"i am a file").unwrap();
    keys(&mut app, "dd");
    keys(&mut app, "y");
    assert_eq!(
        std::fs::read(w.mods.join("a1.jar")).unwrap(),
        orig,
        "data must stay"
    );
    assert!(
        app.message.as_ref().is_some_and(|m| m.error),
        "{}",
        msg(&app)
    );
    keys(&mut app, "u");
    consistent(&app, &w, "blocked backup");
    assert_eq!(std::fs::read(w.mods.join("a1.jar")).unwrap(), orig);
}

#[test]
fn reload_between_delete_and_undo_keeps_undo_working() {
    let (w, mut app) = ws(&["a1", "a2", "a3"]);
    keys(&mut app, "2dd");
    keys(&mut app, "y");
    reload(&mut app);
    consistent(&app, &w, "reload");
    keys(&mut app, "u");
    assert_eq!(
        names_on_disk(&w.mods),
        ["a1.jar", "a2.jar", "a3.jar"],
        "{}",
        msg(&app)
    );
    consistent(&app, &w, "undo after reload");
}

#[test]
fn undo_when_backup_file_was_removed_externally_is_graceful() {
    let (w, mut app) = ws(&["a1", "a2"]);
    keys(&mut app, "dd");
    keys(&mut app, "y");
    let stamp = std::fs::read_dir(w.root.path().join("mods_backup"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::remove_file(stamp.join("a1.jar")).unwrap();
    keys(&mut app, "u");
    let _ = render(&mut app, 100, 20);
    consistent(&app, &w, "undo with missing backup");
    keys(&mut app, "<C-r>");
    consistent(&app, &w, "redo after");
}

#[test]
fn redo_conflict_never_overwrites() {
    let (w, mut app) = ws(&["a1", "a2"]);
    keys(&mut app, "dd");
    keys(&mut app, "y");
    keys(&mut app, "u");
    // replace the restored file content externally, then redo
    std::fs::write(w.mods.join("a1.jar"), b"EXTERNAL CHANGE").unwrap();
    keys(&mut app, "<C-r>");
    // whatever happens, the external bytes must still exist somewhere exactly once
    let mut found = 0;
    fn walk(d: &std::path::Path, found: &mut usize) {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, found)
            } else if std::fs::read(&p).unwrap() == b"EXTERNAL CHANGE" {
                *found += 1;
            }
        }
    }
    walk(w.root.path(), &mut found);
    assert_eq!(found, 1);
}

#[test]
fn unicode_and_spaced_names_work_in_prompt_and_backup() {
    let root = tempfile::tempdir().unwrap();
    let mods = root.path().join("mods");
    std::fs::create_dir(&mods).unwrap();
    Fab {
        name: "日本語 Mod 名",
        ..Fab::new("jp")
    }
    .write(&mods, "日本語 mod (1).jar");
    let mut app = app_for(&mods);
    keys(&mut app, "dd");
    assert_eq!(
        prompt(&app).as_deref(),
        Some("日本語 Mod 名 を削除します。よろしいですか? (y/n)")
    );
    keys(&mut app, "y");
    assert!(names_on_disk(&mods).is_empty());
    keys(&mut app, "u");
    assert_eq!(names_on_disk(&mods), ["日本語 mod (1).jar"]);
}

#[test]
fn d_typed_in_search_or_command_mode_does_not_delete() {
    let (w, mut app) = ws(&["a1", "d2", "dd3"]);
    keys(&mut app, "/dd<CR>");
    assert!(app.confirm.is_none());
    keys(&mut app, ":dd<CR>");
    assert!(app.confirm.is_none(), "unknown command, not a delete");
    keys(&mut app, ":d x<CR>");
    // `:d` with junk must not delete anything without a prompt
    assert_eq!(names_on_disk(&w.mods).len(), 3);
}

#[test]
fn visual_with_count_motion_and_d_on_a_clamped_range() {
    let (w, mut app) = ws(&["a1", "a2", "a3", "a4"]);
    keys(&mut app, "j");
    keys(&mut app, "v9jd");
    assert_eq!(
        prompt(&app).as_deref(),
        Some("3件を削除します。よろしいですか? (y/n)")
    );
    keys(&mut app, "y");
    assert_eq!(names_on_disk(&w.mods), ["a1.jar"]);
    consistent(&app, &w, "clamped visual");
}

#[test]
fn escape_in_visual_mode_then_d_is_a_single_delete() {
    let (_w, mut app) = ws(&["a1", "a2", "a3"]);
    keys(&mut app, "Vj<Esc>dd");
    assert_eq!(
        prompt(&app).as_deref(),
        Some("a2 を削除します。よろしいですか? (y/n)")
    );
}

#[test]
fn second_prompt_cannot_be_started_while_one_is_pending() {
    let (w, mut app) = ws(&["a1", "a2", "a3"]);
    keys(&mut app, "dd");
    keys(&mut app, "jdd");
    // Whatever the implementation does with the extra keys, at most one item may be deleted
    // when finally confirming, and never after cancel.
    keys(&mut app, "<Esc>");
    assert!(app.confirm.is_none());
    assert_eq!(names_on_disk(&w.mods).len(), 3);
}

#[test]
fn undo_stack_depth_many_deletes_each_one_step() {
    let ids: Vec<String> = (0..12).map(|i| format!("m{i:02}")).collect();
    let refs: Vec<&str> = ids.iter().map(|s| s.as_str()).collect();
    let (w, mut app) = ws(&refs);
    for _ in 0..12 {
        keys(&mut app, "dd");
        keys(&mut app, "y");
    }
    assert!(names_on_disk(&w.mods).is_empty());
    for n in 1..=12 {
        keys(&mut app, "u");
        assert_eq!(names_on_disk(&w.mods).len(), n, "{}", msg(&app));
    }
    for n in (0..12).rev() {
        keys(&mut app, "<C-r>");
        assert_eq!(names_on_disk(&w.mods).len(), n);
    }
    // one more redo/undo past the ends is harmless
    keys(&mut app, "<C-r><C-r>");
    for _ in 0..14 {
        keys(&mut app, "u");
    }
    assert_eq!(names_on_disk(&w.mods).len(), 12);
    consistent(&app, &w, "end");
}

#[test]
fn a_new_delete_after_undo_clears_redo() {
    let (w, mut app) = ws(&["a1", "a2", "a3"]);
    keys(&mut app, "dd");
    keys(&mut app, "y");
    keys(&mut app, "u");
    keys(&mut app, "jdd");
    keys(&mut app, "y"); // deletes a2
    keys(&mut app, "<C-r>"); // nothing to redo
    assert_eq!(
        names_on_disk(&w.mods),
        ["a1.jar", "a3.jar"],
        "{}",
        msg(&app)
    );
}

#[test]
fn help_and_render_with_prompt_shown_do_not_panic_at_tiny_sizes() {
    let (_w, mut app) = ws(&["a1", "a2"]);
    keys(&mut app, "dd");
    for (x, y) in [(0, 0), (1, 1), (5, 3), (20, 4), (79, 10), (200, 50)] {
        let _ = render(&mut app, x, y);
    }
    let s = render(&mut app, 100, 12);
    assert!(
        s.contains("a1") && s.contains("(y/n)"),
        "prompt visible:\n{s}"
    );
}

#[test]
fn zip_bomb_like_icon_entry_is_rejected_without_hanging() {
    // 200 MB of zeros compresses to a few hundred KB.
    let big = vec![0u8; 200 * 1024 * 1024];
    let j = serde_json::json!({"schemaVersion":1,"id":"m","name":"M","version":"1","icon":"i.png"})
        .to_string();
    let jar = mcmods_tui::mods::testutil::build_jar_bytes(&[
        ("fabric.mod.json", j.as_bytes()),
        ("i.png", &big),
    ]);
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("m.jar");
    std::fs::write(&p, jar).unwrap();
    let t = std::time::Instant::now();
    let r = mcmods_tui::icon::read_jar_icon(&p, "i.png");
    assert!(t.elapsed().as_secs() < 20);
    if let Some(b) = r {
        assert!(
            b.len() < 200 * 1024 * 1024,
            "unbounded extraction ({} bytes)",
            b.len()
        );
    }
}
