//! Black-box tests for v3 delete (`dd`, `{n}dd`, visual `d`, `:d`) with mods_backup + undo/redo.
#[path = "common/bb.rs"]
mod bb;
mod common;

use bb::*;
use common::*;
use mcmods_tui::app::App;
use std::path::{Path, PathBuf};

struct Ws {
    root: tempfile::TempDir,
    mods: PathBuf,
}

impl Ws {
    fn new() -> Ws {
        let root = tempfile::tempdir().unwrap();
        let mods = root.path().join("mods");
        std::fs::create_dir(&mods).unwrap();
        Ws { root, mods }
    }
    fn app(&self) -> App {
        app_for(&self.mods)
    }
    fn backup_root(&self) -> PathBuf {
        self.root.path().join("mods_backup")
    }
    fn backup_dirs(&self) -> Vec<PathBuf> {
        match std::fs::read_dir(self.backup_root()) {
            Ok(rd) => {
                let mut v: Vec<PathBuf> = rd.map(|e| e.unwrap().path()).collect();
                v.sort();
                v
            }
            Err(_) => vec![],
        }
    }
    fn all_files(&self) -> Vec<(String, Vec<u8>)> {
        fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, Vec<u8>)>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, base, out);
                } else {
                    out.push((
                        p.strip_prefix(base).unwrap().to_string_lossy().into_owned(),
                        std::fs::read(&p).unwrap(),
                    ));
                }
            }
        }
        let mut v = vec![];
        walk(self.root.path(), self.root.path(), &mut v);
        v.sort();
        v
    }
    fn count_content(&self, b: &[u8]) -> usize {
        self.all_files().iter().filter(|(_, c)| c == b).count()
    }
    fn mods_files(&self) -> Vec<String> {
        names_on_disk(&self.mods)
    }
    /// Files in the backup tree (relative to mods_backup).
    fn backup_files(&self) -> Vec<String> {
        self.all_files()
            .into_iter()
            .filter_map(|(n, _)| n.strip_prefix("mods_backup/").map(String::from))
            .collect()
    }
}

/// Folder with fabric mods `ids` (file `<id>.jar`, name = id) with no dependencies.
fn plain(ids: &[&str]) -> (Ws, App) {
    let ws = Ws::new();
    for id in ids {
        fab(&ws.mods, &format!("{id}.jar"), id, &[]);
    }
    let app = ws.app();
    (ws, app)
}

fn goto(app: &mut App, name: &str) {
    let pos = app
        .visible_entries()
        .iter()
        .position(|e| e.name == name)
        .unwrap();
    keys(app, "gg");
    if pos > 0 {
        keys(app, &format!("{pos}j"));
    }
}

fn jar_bytes(ws: &Ws, file: &str) -> Vec<u8> {
    std::fs::read(ws.mods.join(file)).unwrap()
}

fn assert_consistent(app: &App, ws: &Ws, ctx: &str) {
    let mut on_disk = ws.mods_files();
    on_disk.sort();
    let mut known: Vec<String> = app
        .entries
        .iter()
        .map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    known.sort();
    assert_eq!(on_disk, known, "entries out of sync with disk: {ctx}");
    for &i in &app.view {
        assert!(i < app.entries.len(), "view index out of range: {ctx}");
    }
    if app.view.is_empty() {
        assert_eq!(app.cursor, 0, "{ctx}");
    } else {
        assert!(app.cursor < app.view.len(), "cursor out of range: {ctx}");
    }
}

#[test]
fn dd_prompts_with_mod_name_and_y_moves_file_to_backup() {
    let (ws, mut app) = plain(&["aaa", "bbb", "ccc"]);
    let bytes = jar_bytes(&ws, "bbb.jar");
    keys(&mut app, "j");
    keys(&mut app, "dd");
    assert_eq!(
        prompt(&app).as_deref(),
        Some("bbb を削除します。よろしいですか? (y/n)")
    );
    // nothing touched before confirming
    assert_eq!(ws.mods_files(), ["aaa.jar", "bbb.jar", "ccc.jar"]);
    assert!(ws.backup_dirs().is_empty());
    keys(&mut app, "y");
    assert!(app.confirm.is_none());
    assert_eq!(ws.mods_files(), ["aaa.jar", "ccc.jar"]);
    let dirs = ws.backup_dirs();
    assert_eq!(dirs.len(), 1);
    let stamp = dirs[0].file_name().unwrap().to_string_lossy().into_owned();
    // YYYYMMDD-HHMMSS
    assert_eq!(stamp.len(), 15, "{stamp}");
    assert_eq!(&stamp[8..9], "-");
    assert!(
        stamp
            .chars()
            .enumerate()
            .all(|(i, c)| i == 8 || c.is_ascii_digit()),
        "{stamp}"
    );
    assert_eq!(std::fs::read(dirs[0].join("bbb.jar")).unwrap(), bytes);
    assert_eq!(
        msg(&app),
        format!("1件を削除しました (mods_backup/{stamp}/ に移動、u で元に戻せます)")
    );
    assert!(!app.message.as_ref().unwrap().error);
    assert_eq!(visible_names(&app), ["aaa", "ccc"]);
    assert_consistent(&app, &ws, "after dd");
}

#[test]
fn y_uppercase_confirms_and_n_uppercase_cancels() {
    let (ws, mut app) = plain(&["aaa", "bbb"]);
    keys(&mut app, "ddN");
    assert!(app.confirm.is_none());
    assert_eq!(ws.mods_files(), ["aaa.jar", "bbb.jar"]);
    assert!(ws.backup_dirs().is_empty());
    keys(&mut app, "ddY");
    assert_eq!(ws.mods_files(), ["bbb.jar"]);
}

#[test]
fn cancelling_with_n_or_esc_touches_nothing_and_a_pending_d_cancels() {
    let (ws, mut app) = plain(&["aaa", "bbb", "ccc"]);
    let before = ws.all_files();
    keys(&mut app, "ddn");
    assert!(app.confirm.is_none());
    keys(&mut app, "dd<Esc>");
    assert!(app.confirm.is_none(), "Esc must cancel the prompt");
    // pending d: showcmd shows it
    keys(&mut app, "d");
    assert!(app.showcmd().contains('d'), "showcmd={:?}", app.showcmd());
    keys(&mut app, "x");
    assert!(app.confirm.is_none());
    assert!(!app.showcmd().contains('d'), "d must be consumed");
    keys(&mut app, "d<Esc>");
    assert!(app.confirm.is_none());
    assert!(!app.showcmd().contains('d'));
    keys(&mut app, "d");
    keys(&mut app, "j");
    assert!(app.confirm.is_none());
    keys(&mut app, "d");
    keys(&mut app, "<Space>");
    assert!(app.confirm.is_none());
    assert_eq!(before, ws.all_files(), "nothing may change on cancel");
    assert!(ws.backup_dirs().is_empty());
    // pending d followed by other key must not have toggled either (x/j/space): enabled all
    assert!(app.entries.iter().all(|e| e.enabled));
}

#[test]
fn counted_dd_deletes_n_rows_from_cursor_and_clamps() {
    let (ws, mut app) = plain(&["a1", "a2", "a3", "a4", "a5", "a6"]);
    keys(&mut app, "j2dd");
    assert_eq!(
        prompt(&app).as_deref(),
        Some("2件を削除します。よろしいですか? (y/n)")
    );
    keys(&mut app, "y");
    assert_eq!(visible_names(&app), ["a1", "a4", "a5", "a6"]);
    assert_eq!(msg(&app).split(" (").next().unwrap(), "2件を削除しました");
    assert_eq!(ws.mods_files(), ["a1.jar", "a4.jar", "a5.jar", "a6.jar"]);
    // clamp at the end
    keys(&mut app, "G");
    keys(&mut app, "k"); // a5
    keys(&mut app, "9dd");
    assert_eq!(
        prompt(&app).as_deref(),
        Some("2件を削除します。よろしいですか? (y/n)")
    );
    keys(&mut app, "y");
    assert_eq!(visible_names(&app), ["a1", "a4"]);
    assert_consistent(&app, &ws, "after clamp");
    // all in one backup dir per operation
    assert_eq!(ws.backup_dirs().len(), 2);
}

#[test]
fn counted_dd_with_cancel_between_count_and_d() {
    let (ws, mut app) = plain(&["a1", "a2", "a3"]);
    keys(&mut app, "3<Esc>dd");
    // the count must have been dropped: single delete
    assert_eq!(
        prompt(&app).as_deref(),
        Some("a1 を削除します。よろしいですか? (y/n)")
    );
    keys(&mut app, "n");
    keys(&mut app, "2dx");
    assert!(app.confirm.is_none());
    keys(&mut app, "dd");
    assert_eq!(
        prompt(&app).as_deref(),
        Some("a1 を削除します。よろしいですか? (y/n)"),
        "count must not leak after a cancelled d"
    );
    assert_eq!(ws.mods_files().len(), 3);
}

#[test]
fn visual_d_deletes_the_range_and_leaves_visual_mode() {
    let (ws, mut app) = plain(&["a1", "a2", "a3", "a4", "a5"]);
    keys(&mut app, "jvjjd");
    assert_eq!(
        prompt(&app).as_deref(),
        Some("3件を削除します。よろしいですか? (y/n)")
    );
    keys(&mut app, "y");
    assert_eq!(visible_names(&app), ["a1", "a5"]);
    assert!(app.visual_range().is_none());
    assert_consistent(&app, &ws, "visual");
    // reversed range (cursor above anchor)
    keys(&mut app, "GVkd");
    assert_eq!(
        prompt(&app).as_deref(),
        Some("2件を削除します。よろしいですか? (y/n)")
    );
    keys(&mut app, "y");
    assert!(app.entries.is_empty());
    assert_consistent(&app, &ws, "visual reversed");
}

#[test]
fn visual_d_cancel_keeps_everything() {
    let (ws, mut app) = plain(&["a1", "a2", "a3"]);
    keys(&mut app, "Vjdn");
    assert_eq!(ws.mods_files().len(), 3);
    assert!(ws.backup_dirs().is_empty());
}

#[test]
fn colon_d_and_colon_delete_delete_selected_mod() {
    let (ws, mut app) = plain(&["a1", "a2", "a3"]);
    keys(&mut app, "j:d<CR>");
    assert_eq!(
        prompt(&app).as_deref(),
        Some("a2 を削除します。よろしいですか? (y/n)")
    );
    keys(&mut app, "y");
    assert_eq!(ws.mods_files(), ["a1.jar", "a3.jar"]);
    // the cursor stays on the same row position (now a3)
    keys(&mut app, ":delete<CR>");
    assert_eq!(
        prompt(&app).as_deref(),
        Some("a3 を削除します。よろしいですか? (y/n)")
    );
    keys(&mut app, "y");
    assert_eq!(ws.mods_files(), ["a1.jar"]);
    assert_eq!(ws.backup_dirs().len(), 2);
}

#[test]
fn dependency_warning_for_enabled_dependents_only() {
    let ws = Ws::new();
    fab(&ws.mods, "lib.jar", "lib", &[]);
    fab(&ws.mods, "user.jar", "user", &["lib"]);
    fab(&ws.mods, "zzz.jar", "zzz", &[]);
    let mut app = ws.app();
    goto(&mut app, "lib");
    keys(&mut app, "dd");
    let p = prompt(&app).unwrap();
    assert!(p.contains("lib を削除します。よろしいですか? (y/n)"), "{p}");
    assert!(p.contains("user が lib に依存しています。"), "{p}");
    keys(&mut app, "n");
    assert_eq!(ws.mods_files().len(), 3);
    // deleting both: no warning
    goto(&mut app, "lib");
    keys(&mut app, "2dd");
    let p = prompt(&app).unwrap();
    assert!(p.starts_with("2件を削除します。"), "{p}");
    assert!(!p.contains("依存"), "dependent is deleted too: {p}");
    keys(&mut app, "n");
    // deleting the dependent itself: no warning
    goto(&mut app, "user");
    keys(&mut app, "dd");
    let p = prompt(&app).unwrap();
    assert!(p.starts_with("user を削除します"), "{p}");
    assert!(!p.contains("依存"), "{p}");
    keys(&mut app, "n");
    // disabled dependent: no warning
    goto(&mut app, "user");
    keys(&mut app, " ");
    goto(&mut app, "lib");
    keys(&mut app, "dd");
    let p = prompt(&app).unwrap();
    assert!(p.starts_with("lib を削除します"), "{p}");
    assert!(!p.contains("依存"), "disabled dependent must not warn: {p}");
}

#[test]
fn dependency_warning_lists_up_to_three_then_count() {
    let ws = Ws::new();
    fab(&ws.mods, "a_lib.jar", "a_lib", &[]);
    for i in 1..=5 {
        fab(&ws.mods, &format!("u{i}.jar"), &format!("u{i}"), &["a_lib"]);
    }
    let mut app = ws.app();
    keys(&mut app, "dd"); // a_lib is first
    let p = prompt(&app).unwrap();
    assert!(p.contains("a_lib を削除します"), "{p}");
    // the implementation groups dependents per dependency ("u1, u2, u3 他2件 が a_lib に...")
    for u in ["u1", "u2", "u3"] {
        assert!(p.contains(u), "{p}");
    }
    assert!(!p.contains("u4") && !p.contains("u5"), "{p}");
    assert!(p.contains("他2件"), "{p}");
    assert!(p.contains("a_lib に依存しています。"), "{p}");
    // exactly 3 dependents (boundary): no 他
    let ws = Ws::new();
    fab(&ws.mods, "a_lib.jar", "a_lib", &[]);
    for i in 1..=3 {
        fab(&ws.mods, &format!("u{i}.jar"), &format!("u{i}"), &["a_lib"]);
    }
    let mut app = ws.app();
    keys(&mut app, "dd");
    let p = prompt(&app).unwrap();
    for u in ["u1", "u2", "u3"] {
        assert!(p.contains(u), "{p}");
    }
    assert!(p.contains("a_lib に依存しています。"), "{p}");
    assert!(!p.contains("他"), "{p}");
}

#[test]
fn dependency_satisfied_by_provides_or_other_mod_does_not_warn() {
    let ws = Ws::new();
    fab(&ws.mods, "lib1.jar", "lib", &[]);
    // second jar providing the same id
    Fab {
        provides: &["lib"],
        ..Fab::new("lib2")
    }
    .write(&ws.mods, "lib2.jar");
    fab(&ws.mods, "user.jar", "user", &["lib"]);
    let mut app = ws.app();
    keys(&mut app, "dd"); // lib1 or lib2 first
    let p = prompt(&app).unwrap();
    assert!(
        !p.contains("依存"),
        "another enabled mod still provides it: {p}"
    );
}

#[test]
fn undo_is_one_step_per_operation_and_redo_deletes_again() {
    let (ws, mut app) = plain(&["a1", "a2", "a3", "a4"]);
    let contents: Vec<Vec<u8>> = ["a1", "a2", "a3", "a4"]
        .iter()
        .map(|i| jar_bytes(&ws, &format!("{i}.jar")))
        .collect();
    keys(&mut app, "2dd");
    keys(&mut app, "y");
    keys(&mut app, "dd");
    keys(&mut app, "y");
    assert_eq!(ws.mods_files(), ["a4.jar"]);
    keys(&mut app, "u");
    assert_eq!(ws.mods_files(), ["a3.jar", "a4.jar"], "{}", msg(&app));
    keys(&mut app, "u");
    assert_eq!(ws.mods_files(), ["a1.jar", "a2.jar", "a3.jar", "a4.jar"]);
    for c in &contents {
        assert_eq!(ws.count_content(c), 1);
    }
    assert_consistent(&app, &ws, "undo twice");
    keys(&mut app, "<C-r>");
    assert_eq!(ws.mods_files(), ["a3.jar", "a4.jar"]);
    keys(&mut app, "<C-r>");
    assert_eq!(ws.mods_files(), ["a4.jar"]);
    for c in &contents {
        assert_eq!(ws.count_content(c), 1);
    }
    assert_consistent(&app, &ws, "redo twice");
    // never a permanent removal: backups hold the 3 files
    assert_eq!(ws.backup_files().len(), 3);
}

#[test]
fn undo_conflict_skips_and_never_overwrites() {
    let (ws, mut app) = plain(&["a1", "a2", "a3"]);
    let orig = jar_bytes(&ws, "a1.jar");
    keys(&mut app, "2dd");
    keys(&mut app, "y");
    // a different file appears at the original path
    std::fs::write(ws.mods.join("a1.jar"), b"NEW OCCUPANT").unwrap();
    keys(&mut app, "u");
    assert_eq!(
        std::fs::read(ws.mods.join("a1.jar")).unwrap(),
        b"NEW OCCUPANT",
        "must not overwrite"
    );
    assert!(
        ws.mods.join("a2.jar").exists(),
        "the other item is restored"
    );
    assert_eq!(ws.count_content(&orig), 1, "the original stays in backup");
    assert!(
        app.message.is_some() && !msg(&app).is_empty(),
        "skip must be reported"
    );
    let m = msg(&app);
    assert!(m.contains("a1"), "report should name the skipped item: {m}");
    // no panic on further ops
    keys(&mut app, "<C-r>");
    keys(&mut app, "u");
    let _ = render(&mut app, 100, 30);
}

#[test]
fn undo_conflict_directory_at_original_path_does_not_destroy() {
    let (ws, mut app) = plain(&["a1", "a2"]);
    let orig = jar_bytes(&ws, "a1.jar");
    keys(&mut app, "dd");
    keys(&mut app, "y");
    std::fs::create_dir(ws.mods.join("a1.jar")).unwrap();
    keys(&mut app, "u");
    assert!(ws.mods.join("a1.jar").is_dir());
    assert_eq!(ws.count_content(&orig), 1);
}

#[test]
fn missing_deps_recomputed_on_delete_undo_redo() {
    let ws = Ws::new();
    fab(&ws.mods, "aaa_lib.jar", "lib", &[]);
    fab(&ws.mods, "bbb_user.jar", "user", &["lib"]);
    let mut app = ws.app();
    assert!(entry(&app, "user").missing_deps.is_empty());
    keys(&mut app, "dd");
    assert!(
        prompt(&app)
            .unwrap()
            .contains("user が lib に依存しています。")
    );
    keys(&mut app, "y");
    assert_eq!(entry(&app, "user").missing_deps, ["lib"]);
    keys(&mut app, "u");
    assert!(entry(&app, "user").missing_deps.is_empty());
    keys(&mut app, "<C-r>");
    assert_eq!(entry(&app, "user").missing_deps, ["lib"]);
    keys(&mut app, "u");
    assert!(entry(&app, "user").missing_deps.is_empty());
}

#[test]
fn cursor_is_clamped_after_deleting_the_tail() {
    let (ws, mut app) = plain(&["a1", "a2", "a3", "a4"]);
    keys(&mut app, "G2dd"); // clamped to one
    keys(&mut app, "y");
    assert_eq!(visible_names(&app), ["a1", "a2", "a3"]);
    assert_eq!(app.cursor, 2);
    keys(&mut app, "Gdd");
    keys(&mut app, "y");
    assert_eq!(app.cursor, 1);
    keys(&mut app, "u");
    assert_consistent(&app, &ws, "u");
    keys(&mut app, "uu");
    assert_consistent(&app, &ws, "uu");
    let _ = render(&mut app, 100, 30);
}

#[test]
fn delete_everything_then_empty_state_is_safe() {
    let (ws, mut app) = plain(&["a1", "a2"]);
    keys(&mut app, "5dd");
    keys(&mut app, "y");
    assert!(app.entries.is_empty());
    assert_eq!(ws.mods_files().len(), 0);
    assert_consistent(&app, &ws, "empty");
    let _ = render(&mut app, 100, 30);
    keys(&mut app, "dd");
    assert!(app.confirm.is_none(), "nothing to delete on an empty list");
    keys(&mut app, ":d<CR>Vd");
    assert!(app.confirm.is_none());
    keys(&mut app, "ddjkGgg");
    keys(&mut app, "u");
    assert_eq!(ws.mods_files(), ["a1.jar", "a2.jar"]);
    assert_consistent(&app, &ws, "undo from empty");
    assert_eq!(visible_names(&app), ["a1", "a2"]);
    assert!(app.cursor < 2);
}

#[test]
fn deleting_disabled_mod_keeps_name_and_undo_restores_it() {
    let (ws, mut app) = plain(&["a1", "a2", "a3"]);
    keys(&mut app, "j "); // disable a2
    assert!(ws.mods.join("a2.jar.disabled").exists());
    let bytes = std::fs::read(ws.mods.join("a2.jar.disabled")).unwrap();
    keys(&mut app, "dd");
    assert_eq!(
        prompt(&app).as_deref(),
        Some("a2 を削除します。よろしいですか? (y/n)")
    );
    keys(&mut app, "y");
    assert_eq!(ws.mods_files(), ["a1.jar", "a3.jar"]);
    assert_eq!(ws.count_content(&bytes), 1);
    assert!(
        ws.backup_files()
            .iter()
            .any(|f| f.ends_with("a2.jar.disabled"))
    );
    keys(&mut app, "u");
    assert_eq!(ws.mods_files(), ["a1.jar", "a2.jar.disabled", "a3.jar"]);
    assert!(!entry(&app, "a2").enabled);
}

#[test]
fn disabled_mod_dependents_do_not_warn_but_disabled_deps_dont_trigger() {
    // Deleting a disabled lib that an enabled mod needs: lib wasn't providing anything.
    let ws = Ws::new();
    fab(&ws.mods, "aaa_lib.jar.disabled", "lib", &[]);
    fab(&ws.mods, "bbb_user.jar", "user", &["lib"]);
    let mut app = ws.app();
    keys(&mut app, "dd");
    let p = prompt(&app).unwrap();
    assert!(
        !p.contains("依存しています"),
        "disabled lib provides nothing: {p}"
    );
}

#[test]
fn filter_restricts_counts_and_visual_to_visible_rows() {
    let (ws, mut app) = plain(&["a1", "a2", "a3", "a4", "a5", "a6"]);
    // disable a2, a4, a6
    for i in [1, 3, 5] {
        keys(&mut app, &format!("gg{i}j "));
    }
    assert_eq!(enabled_flags(&app), [true, false, true, false, true, false]);
    keys(&mut app, ":filter disabled<CR>");
    assert_eq!(visible_names(&app), ["a2", "a4", "a6"]);
    keys(&mut app, "gg5dd");
    assert_eq!(
        prompt(&app).as_deref(),
        Some("3件を削除します。よろしいですか? (y/n)"),
        "count clamps to visible rows"
    );
    keys(&mut app, "y");
    assert_eq!(ws.mods_files(), ["a1.jar", "a3.jar", "a5.jar"]);
    // visual range inside filter
    keys(&mut app, "u");
    assert_eq!(ws.mods_files().len(), 6);
    keys(&mut app, "ggVjd");
    assert_eq!(
        prompt(&app).as_deref(),
        Some("2件を削除します。よろしいですか? (y/n)")
    );
    keys(&mut app, "y");
    assert_eq!(
        ws.mods_files(),
        ["a1.jar", "a3.jar", "a5.jar", "a6.jar.disabled"]
    );
    assert_eq!(visible_names(&app), ["a6"]);
    assert_consistent(&app, &ws, "filtered visual delete");
    keys(&mut app, "u");
    assert_eq!(visible_names(&app), ["a2", "a4", "a6"]);
    assert_consistent(&app, &ws, "filtered undo");
}

#[test]
fn deleting_inside_filter_that_empties_the_view_is_safe() {
    let (ws, mut app) = plain(&["a1", "a2"]);
    keys(&mut app, " "); // disable a1
    keys(&mut app, ":filter disabled<CR>");
    keys(&mut app, "dd");
    keys(&mut app, "y");
    assert!(app.view.is_empty());
    assert_consistent(&app, &ws, "view empty");
    let _ = render(&mut app, 80, 20);
    keys(&mut app, "dd");
    assert!(app.confirm.is_none());
    keys(&mut app, "u");
    assert_eq!(visible_names(&app), ["a1"]);
}

#[test]
fn sorted_view_targets_display_order() {
    let (ws, mut app) = plain(&["a1", "a2", "a3", "a4"]);
    keys(&mut app, ":sort status<CR>");
    keys(&mut app, " "); // disable the first row
    let first_disabled = app
        .visible_entries()
        .iter()
        .map(|e| e.name.clone())
        .collect::<Vec<_>>();
    keys(&mut app, ":sort name<CR>gg");
    let want: Vec<String> = visible_names(&app).into_iter().take(2).collect();
    keys(&mut app, "2dd");
    keys(&mut app, "y");
    for w in &want {
        assert!(
            !ws.mods_files().iter().any(|f| f.starts_with(w.as_str())),
            "{w} {first_disabled:?}"
        );
    }
    assert_eq!(ws.mods_files().len(), 2);
}

#[test]
fn same_named_files_in_successive_operations_never_clobber_each_other() {
    let (ws, mut app) = plain(&["a1"]);
    let first = jar_bytes(&ws, "a1.jar");
    keys(&mut app, "dd");
    keys(&mut app, "y");
    // a new file with the same name but different content shows up, then is deleted too
    let second = mcmods_tui::mods::testutil::fabric_jar("a1", "a1", "9.9");
    std::fs::write(ws.mods.join("a1.jar"), &second).unwrap();
    keys(&mut app, ":e<CR>");
    app.set_entries(mcmods_tui::mods::scan_dir(&ws.mods).unwrap());
    keys(&mut app, "dd");
    keys(&mut app, "y");
    assert_eq!(ws.count_content(&first), 1, "first backup clobbered");
    assert_eq!(ws.count_content(&second), 1, "second backup clobbered");
    assert!(ws.mods_files().is_empty());
}

#[test]
fn same_basename_in_one_operation_goes_to_distinct_names() {
    // a.jar and a.jar.disabled have different file names, but with identical stem they must
    // both survive in the backup of one operation.
    let ws = Ws::new();
    fab(&ws.mods, "dup.jar", "one", &[]);
    fab(&ws.mods, "dup.jar.disabled", "two", &[]);
    let mut app = ws.app();
    let c1 = jar_bytes(&ws, "dup.jar");
    let c2 = std::fs::read(ws.mods.join("dup.jar.disabled")).unwrap();
    keys(&mut app, "2dd");
    keys(&mut app, "y");
    assert_eq!(ws.count_content(&c1), 1);
    assert_eq!(ws.count_content(&c2), 1);
    assert_eq!(ws.backup_dirs().len(), 1);
    keys(&mut app, "u");
    assert_eq!(ws.mods_files(), ["dup.jar", "dup.jar.disabled"]);
}

#[test]
fn delete_is_refused_while_an_update_is_running() {
    let (ws, mut app) = plain(&["a1", "a2"]);
    app.updating = true;
    keys(&mut app, "dd");
    assert!(app.confirm.is_none(), "no prompt while updating");
    keys(&mut app, "Vjd");
    assert!(app.confirm.is_none());
    keys(&mut app, "<Esc>:d<CR>");
    assert!(app.confirm.is_none());
    keys(&mut app, "y");
    assert_eq!(ws.mods_files(), ["a1.jar", "a2.jar"]);
    assert!(ws.backup_dirs().is_empty());
}

#[test]
fn delete_is_refused_during_a_real_update_start() {
    use mcmods_tui::api::{CheckMsg, DownloadFile, Source, UpdateInfo, UpdateStatus};
    use mcmods_tui::event::AppEvent;
    let ws = Ws::new();
    fab(&ws.mods, "foo.jar", "foo", &[]);
    fab(&ws.mods, "zzz.jar", "zzz", &[]);
    let mut app = online_app(&ws.mods);
    let sha = entry(&app, "foo").sha1.clone();
    let generation = app.generation;
    app.handle_event(AppEvent::Check {
        generation,
        msg: CheckMsg::Status(
            sha.clone(),
            UpdateStatus::Available {
                source: Source::Modrinth,
                latest: "2".into(),
            },
        ),
    });
    app.handle_event(AppEvent::Check {
        generation,
        msg: CheckMsg::Update(
            sha,
            UpdateInfo::Modrinth {
                version_id: "v".into(),
                file: Some(DownloadFile {
                    url: "http://127.0.0.1:1/x.jar".into(),
                    filename: "foo2.jar".into(),
                    sha1: None,
                }),
                dependencies: vec![],
            },
        ),
    });
    keys(&mut app, "U");
    keys(&mut app, "y");
    assert!(app.updating, "update should be running (not driven)");
    keys(&mut app, "jdd");
    assert!(app.confirm.is_none());
    keys(&mut app, "y");
    assert!(ws.mods.join("zzz.jar").exists());
    assert!(ws.mods.join("foo.jar").exists());
}

#[test]
fn delete_cancel_while_prompt_other_keys_do_not_leak_actions() {
    let (ws, mut app) = plain(&["a1", "a2"]);
    keys(&mut app, "dd");
    keys(&mut app, "x");
    // any key other than y/Y/n/N/Esc: prompt either stays or is cancelled; never deletes
    assert_eq!(ws.mods_files().len(), 2);
    keys(&mut app, "<Esc>");
    assert!(app.confirm.is_none());
    assert_eq!(ws.mods_files().len(), 2);
}

#[test]
fn toggle_after_delete_undo_and_redo_keep_files_exactly_once() {
    let (ws, mut app) = plain(&["a1", "a2", "a3"]);
    let all: Vec<Vec<u8>> = ["a1", "a2", "a3"]
        .iter()
        .map(|i| jar_bytes(&ws, &format!("{i}.jar")))
        .collect();
    keys(&mut app, "dd");
    keys(&mut app, "y");
    keys(&mut app, " "); // toggle a2 (now top)
    keys(&mut app, "u"); // undo toggle
    keys(&mut app, "u"); // undo delete
    assert_eq!(
        ws.mods_files(),
        ["a1.jar", "a2.jar", "a3.jar"],
        "{}",
        msg(&app)
    );
    keys(&mut app, "<C-r><C-r>");
    for c in &all {
        assert_eq!(ws.count_content(c), 1);
    }
    assert_consistent(&app, &ws, "mixed");
}

#[test]
fn exhaustive_interleavings_of_delete_undo_redo_toggle_keep_every_file_once() {
    let ops = ["dd", "Gdd", " ", "u", "<C-r>", "jVjd"];
    let mut seqs: Vec<Vec<&str>> = vec![vec![]];
    for _ in 0..4 {
        let mut next = vec![];
        for s in &seqs {
            for o in &ops {
                let mut n = s.clone();
                n.push(*o);
                next.push(n);
            }
        }
        seqs = next;
    }
    assert!(seqs.len() > 1000);
    for seq in seqs {
        let (ws, mut app) = plain(&["a1", "a2", "a3"]);
        let all: Vec<Vec<u8>> = ["a1", "a2", "a3"]
            .iter()
            .map(|i| jar_bytes(&ws, &format!("{i}.jar")))
            .collect();
        for (i, op) in seq.iter().enumerate() {
            keys(&mut app, op);
            if app.confirm.is_some() {
                keys(&mut app, "y");
            }
            let ctx = format!(
                "seq {seq:?} step {i} ({op}); files={:?} msg={}",
                ws.all_files()
                    .iter()
                    .map(|f| f.0.clone())
                    .collect::<Vec<_>>(),
                msg(&app)
            );
            for c in &all {
                assert_eq!(ws.count_content(c), 1, "lost/duplicated: {ctx}");
            }
            assert_consistent(&app, &ws, &ctx);
            assert!(
                !ws.all_files().iter().any(|(n, _)| n.ends_with(".part")),
                "{ctx}"
            );
        }
        let _ = render(&mut app, 100, 24);
    }
}

#[test]
fn delete_then_filter_changes_keep_cursor_valid() {
    let (ws, mut app) = plain(&["a1", "a2", "a3", "a4"]);
    keys(&mut app, "jj ");
    keys(&mut app, "F");
    keys(&mut app, "F");
    keys(&mut app, "F"); // some filter
    keys(&mut app, "dd");
    keys(&mut app, "y");
    assert_consistent(&app, &ws, "filter+dd");
    for _ in 0..8 {
        keys(&mut app, "F");
        keys(&mut app, "u");
        assert_consistent(&app, &ws, "F/u");
        keys(&mut app, "<C-r>");
        assert_consistent(&app, &ws, "F/redo");
    }
}
