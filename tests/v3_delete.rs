//! Delete (`dd`, `:d`, visual `d`): moves files into mods_backup, one undo step per operation.
#[path = "common/bb.rs"]
mod bb;
mod common;

use bb::*;
use common::*;
use mcmods_tui::api::{DownloadFile, Source, UpdateInfo, UpdateStatus};
use mcmods_tui::app::{App, Effect};
use mcmods_tui::event::AppEvent;
use mcmods_tui::update::run_updates;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

struct Env {
    root: tempfile::TempDir,
    mods: PathBuf,
}

fn env(names: &[&str]) -> Env {
    let root = tempfile::tempdir().unwrap();
    let mods = root.path().join("mods");
    std::fs::create_dir(&mods).unwrap();
    for n in names {
        let file = if n.ends_with(".disabled") {
            n.to_string()
        } else {
            format!("{n}.jar")
        };
        let id = n.trim_end_matches(".jar.disabled");
        Fab {
            name: id,
            ..Fab::new(id)
        }
        .write(&mods, &file);
    }
    Env { root, mods }
}

fn files(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => vec![],
    };
    v.sort();
    v
}

fn backup_dirs(e: &Env) -> Vec<PathBuf> {
    let root = e.root.path().join("mods_backup");
    let mut v: Vec<PathBuf> = match std::fs::read_dir(root) {
        Ok(rd) => rd.map(|x| x.unwrap().path()).collect(),
        Err(_) => vec![],
    };
    v.sort();
    v
}

#[test]
fn dd_asks_with_name_and_moves_to_backup_on_yes() {
    let e = env(&["alpha", "beta", "gamma"]);
    let mut app = app_for(&e.mods);
    keys(&mut app, "jdd");
    assert_eq!(
        prompt(&app).unwrap(),
        "beta を削除します。よろしいですか? (y/n)"
    );
    assert_eq!(files(&e.mods).len(), 3, "nothing touched before answering");
    keys(&mut app, "y");
    assert_eq!(files(&e.mods), ["alpha.jar", "gamma.jar"]);
    let dirs = backup_dirs(&e);
    assert_eq!(dirs.len(), 1);
    assert_eq!(files(&dirs[0]), ["beta.jar"]);
    let stamp = dirs[0].file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(
        msg_text(&app),
        format!("1件を削除しました (mods_backup/{stamp}/ に移動、u で元に戻せます)")
    );
    assert_eq!(names(&app), ["alpha", "gamma"]);
    // cursor stays on the next row
    assert_eq!(app.current_entry().unwrap().name, "gamma");
}

#[test]
fn count_dd_deletes_n_rows_clamped() {
    let e = env(&["a", "b", "c", "d", "e"]);
    let mut app = app_for(&e.mods);
    keys(&mut app, "j2dd");
    assert_eq!(
        prompt(&app).unwrap(),
        "2件を削除します。よろしいですか? (y/n)"
    );
    keys(&mut app, "Y");
    assert_eq!(names(&app), ["a", "d", "e"]);
    keys(&mut app, "G50dd");
    assert_eq!(
        prompt(&app).unwrap(),
        "e を削除します。よろしいですか? (y/n)"
    );
    keys(&mut app, "n");
    keys(&mut app, "gg9dd");
    assert_eq!(
        prompt(&app).unwrap(),
        "3件を削除します。よろしいですか? (y/n)"
    );
    keys(&mut app, "y");
    assert!(app.entries.is_empty());
    assert_eq!(app.ruler(), "0/0");
    // deleting from an empty list is a no-op
    keys(&mut app, "dd");
    assert!(app.confirm.is_none());
}

#[test]
fn visual_d_and_colon_d() {
    let e = env(&["a", "b", "c", "d"]);
    let mut app = app_for(&e.mods);
    keys(&mut app, "jvjd");
    assert_eq!(
        prompt(&app).unwrap(),
        "2件を削除します。よろしいですか? (y/n)"
    );
    keys(&mut app, "y");
    assert_eq!(names(&app), ["a", "d"]);
    assert_eq!(app.mode, mcmods_tui::app::Mode::Normal);
    keys(&mut app, ":d<CR>");
    assert_eq!(
        prompt(&app).unwrap(),
        "d を削除します。よろしいですか? (y/n)"
    );
    keys(&mut app, "y");
    keys(&mut app, ":delete<CR>");
    assert_eq!(
        prompt(&app).unwrap(),
        "a を削除します。よろしいですか? (y/n)"
    );
    keys(&mut app, "y");
    assert!(app.entries.is_empty());
}

#[test]
fn cancel_paths_touch_nothing() {
    let e = env(&["a", "b"]);
    let mut app = app_for(&e.mods);
    for cancel in ["n", "N", "<Esc>"] {
        keys(&mut app, "dd");
        assert!(app.confirm.is_some());
        keys(&mut app, cancel);
        assert!(app.confirm.is_none(), "{cancel}");
        assert!(msg_text(&app).contains("キャンセル"));
    }
    assert_eq!(files(&e.mods), ["a.jar", "b.jar"]);
    assert!(backup_dirs(&e).is_empty());
}

#[test]
fn d_prefix_is_shown_and_cancelled_by_other_keys() {
    let e = env(&["a", "b"]);
    let mut app = app_for(&e.mods);
    keys(&mut app, "d");
    assert_eq!(app.showcmd(), "d");
    keys(&mut app, "x");
    assert_eq!(app.showcmd(), "");
    assert!(app.confirm.is_none());
    keys(&mut app, "3d");
    assert_eq!(app.showcmd(), "3d");
    keys(&mut app, "<Esc>");
    assert_eq!(app.showcmd(), "");
    keys(&mut app, "dj");
    assert!(app.confirm.is_none());
    assert_eq!(app.cursor, 0, "the cancelling key is consumed");
}

#[test]
fn dependency_warning_is_appended() {
    let root = tempfile::tempdir().unwrap();
    let mods = root.path().join("mods");
    std::fs::create_dir(&mods).unwrap();
    for (f, id, deps) in [
        ("sodium.jar", "Sodium", vec![]),
        ("extra.jar", "Sodium Extra", vec!["sodium"]),
    ] {
        Fab {
            id: if id == "Sodium" { "sodium" } else { "extra" },
            name: id,
            depends: &deps,
            ..Fab::new("x")
        }
        .write(&mods, f);
    }
    let mut app = app_for(&mods);
    keys(&mut app, "dd");
    assert_eq!(app.current_entry().unwrap().name, "Sodium");
    assert_eq!(
        prompt(&app).unwrap(),
        "Sodium を削除します。よろしいですか? (y/n) Sodium Extra が Sodium に依存しています。"
    );
    keys(&mut app, "y");
    assert_eq!(app.entries[0].missing_deps, ["sodium"]);
    keys(&mut app, "u");
    assert!(app.entries[0].missing_deps.is_empty());
    // deleting both together: no warning
    keys(&mut app, "2dd");
    assert_eq!(
        prompt(&app).unwrap(),
        "2件を削除します。よろしいですか? (y/n)"
    );
}

#[test]
fn dependency_warning_lists_three_then_count() {
    let root = tempfile::tempdir().unwrap();
    let mods = root.path().join("mods");
    std::fs::create_dir(&mods).unwrap();
    Fab::new("lib").write(&mods, "lib.jar");
    for i in 1..=5 {
        Fab {
            depends: &["lib"],
            ..Fab::new(&format!("m{i}"))
        }
        .write(&mods, &format!("m{i}.jar"));
    }
    let mut app = app_for(&mods);
    keys(&mut app, "dd");
    assert!(
        prompt(&app)
            .unwrap()
            .ends_with("m1, m2, m3 他2件 が lib に依存しています。"),
        "{:?}",
        prompt(&app)
    );
}

#[test]
fn undo_redo_roundtrip_and_deps_recomputed() {
    let e = env(&["a", "b", "c"]);
    let mut app = app_for(&e.mods);
    keys(&mut app, "vjd");
    keys(&mut app, "y");
    assert_eq!(names(&app), ["c"]);
    keys(&mut app, "u");
    assert_eq!(names(&app), ["a", "b", "c"]);
    assert_eq!(files(&e.mods), ["a.jar", "b.jar", "c.jar"]);
    assert!(msg_text(&app).contains("2件の削除を元に戻しました"));
    keys(&mut app, "<C-r>");
    assert_eq!(names(&app), ["c"]);
    assert_eq!(files(&e.mods), ["c.jar"]);
    let dirs = backup_dirs(&e);
    assert_eq!(dirs.len(), 1, "redo reuses the same backup dir");
    assert_eq!(files(&dirs[0]), ["a.jar", "b.jar"]);
    keys(&mut app, "u");
    assert_eq!(names(&app), ["a", "b", "c"]);
    // nothing left to redo after a fresh operation
    keys(&mut app, "ddy");
    keys(&mut app, "<C-r>");
    assert!(msg_text(&app).contains("やり直せません"));
}

#[test]
fn undo_refuses_per_item_when_original_path_is_taken() {
    let e = env(&["a", "b"]);
    let mut app = app_for(&e.mods);
    keys(&mut app, "2dd");
    keys(&mut app, "y");
    std::fs::write(e.mods.join("a.jar"), b"squatter").unwrap();
    keys(&mut app, "u");
    let m = app.message.clone().unwrap();
    assert!(m.error);
    assert!(
        m.text.starts_with("1件の削除を元に戻しました"),
        "{}",
        m.text
    );
    assert!(m.text.contains("a: ") && m.text.contains("既に存在"));
    assert_eq!(std::fs::read(e.mods.join("a.jar")).unwrap(), b"squatter");
    assert!(e.mods.join("b.jar").exists());
    // the skipped file stays in the backup
    assert!(files(&backup_dirs(&e)[0]).contains(&"a.jar".to_string()));
}

#[test]
fn delete_with_filter_active_and_disabled_mods() {
    let e = env(&["a", "b.jar.disabled", "c", "d.jar.disabled"]);
    let mut app = app_for(&e.mods);
    keys(&mut app, ":filter disabled<CR>");
    assert_eq!(visible_names(&app), ["b", "d"]);
    keys(&mut app, "dd");
    assert_eq!(
        prompt(&app).unwrap(),
        "b を削除します。よろしいですか? (y/n)"
    );
    keys(&mut app, "y");
    assert_eq!(visible_names(&app), ["d"]);
    assert_eq!(names(&app), ["a", "c", "d"]);
    assert_eq!(files(&backup_dirs(&e)[0]), ["b.jar.disabled"]);
    // count is clamped to visible rows, not all rows
    keys(&mut app, "5dd");
    assert_eq!(
        prompt(&app).unwrap(),
        "d を削除します。よろしいですか? (y/n)"
    );
    keys(&mut app, "y");
    assert!(app.view.is_empty());
    assert_eq!(names(&app), ["a", "c"]);
    // undo restores both in the disabled state, even though they are hidden/visible again
    keys(&mut app, "u");
    assert_eq!(visible_names(&app), ["d"]);
    keys(&mut app, "u");
    assert_eq!(visible_names(&app), ["b", "d"]);
    assert!(files(&e.mods).contains(&"b.jar.disabled".to_string()));
    assert!(!app.entries.iter().find(|x| x.name == "b").unwrap().enabled);
}

#[test]
fn interleaves_with_toggle_history() {
    let e = env(&["a", "b", "c"]);
    let mut app = app_for(&e.mods);
    keys(&mut app, "<Space>"); // disable a
    keys(&mut app, "jdd");
    keys(&mut app, "y"); // delete b
    keys(&mut app, "G<Space>"); // disable c
    assert_eq!(files(&e.mods), ["a.jar.disabled", "c.jar.disabled"]);
    keys(&mut app, "u"); // enable c
    keys(&mut app, "u"); // restore b
    assert_eq!(files(&e.mods), ["a.jar.disabled", "b.jar", "c.jar"]);
    keys(&mut app, "u"); // enable a
    assert_eq!(files(&e.mods), ["a.jar", "b.jar", "c.jar"]);
    keys(&mut app, "<C-r><C-r>");
    assert_eq!(files(&e.mods), ["a.jar.disabled", "c.jar"]);
}

#[test]
fn delete_then_undo_after_toggling_other_mods() {
    let e = env(&["a", "b"]);
    let mut app = app_for(&e.mods);
    keys(&mut app, "dd");
    keys(&mut app, "y");
    keys(&mut app, "<Space>"); // disable b (the only row)
    keys(&mut app, "u");
    keys(&mut app, "u");
    assert_eq!(files(&e.mods), ["a.jar", "b.jar"]);
}

#[tokio::test]
async fn interleaves_with_update_history_and_is_refused_while_updating() {
    let root = tempfile::tempdir().unwrap();
    let mods = root.path().join("mods");
    std::fs::create_dir(&mods).unwrap();
    Fab::new("a").write(&mods, "a-1.jar");
    Fab::new("b").write(&mods, "b-1.jar");
    let newa = Fab {
        version: "2.0",
        ..Fab::new("a")
    }
    .jar(&[]);
    let nac = newa.clone();
    let srv = spawn_bytes(move |r| {
        if r.path == "/dl/a" {
            (200, nac.clone())
        } else {
            (404, vec![])
        }
    })
    .await;
    let mut app = online_app(&mods);
    {
        let a = app.entries.iter_mut().find(|x| x.name == "a").unwrap();
        a.update = UpdateStatus::Available {
            source: Source::Modrinth,
            latest: "2.0".into(),
        };
        a.update_info = Some(UpdateInfo::Modrinth {
            version_id: "v".into(),
            file: Some(DownloadFile {
                url: format!("{}/dl/a", srv.base),
                filename: "a-2.jar".into(),
                sha1: Some(mcmods_tui::mods::hash::sha1_hex(&newa)),
            }),
            dependencies: vec![],
        });
        app.rebuild_view();
    }
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    assert!(app.updating);
    // delete is refused while updating
    keys(&mut app, "j");
    keys(&mut app, "dd");
    assert!(app.confirm.is_none());
    assert!(app.message.as_ref().unwrap().error);
    keys(&mut app, ":d<CR>");
    assert!(app.confirm.is_none());
    for eff in eff {
        if let Effect::StartUpdate {
            generation,
            dir,
            jobs,
            known_projects,
        } = eff
        {
            let cfg = mcmods_tui::api::CheckConfig {
                mc_version: None,
                loader: None,
                curseforge_key: None,
                modrinth_base: srv.base.clone(),
                curseforge_base: srv.base.clone(),
            };
            let msgs = Mutex::new(Vec::new());
            run_updates(&cfg, &dir, jobs, known_projects, &|m| {
                msgs.lock().unwrap().push(m)
            })
            .await;
            for m in msgs.into_inner().unwrap() {
                app.handle_event(AppEvent::Update { generation, msg: m });
            }
        }
    }
    assert!(!app.updating);
    assert_eq!(files(&mods), ["a-2.jar", "b-1.jar"]);
    // delete b, then undo twice: delete first, then the update
    keys(&mut app, "Gdd");
    keys(&mut app, "y");
    assert_eq!(files(&mods), ["a-2.jar"]);
    keys(&mut app, "u");
    assert_eq!(files(&mods), ["a-2.jar", "b-1.jar"]);
    keys(&mut app, "u");
    assert_eq!(files(&mods), ["a-1.jar", "b-1.jar"]);
    keys(&mut app, "<C-r>");
    assert_eq!(files(&mods), ["a-2.jar", "b-1.jar"]);
}

#[test]
fn delete_rendering_shows_prompt() {
    let e = env(&["a"]);
    let mut app = app_for(&e.mods);
    keys(&mut app, "dd");
    let out = render_text(&mut app, 100, 8);
    assert!(
        out.contains("a を削除します。よろしいですか? (y/n)"),
        "{out}"
    );
    let _: &App = &app;
}

fn render_text(app: &mut App, w: u16, h: u16) -> String {
    use ratatui::{Terminal, backend::TestBackend};
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| mcmods_tui::ui::draw(f, app)).unwrap();
    let buf = term.backend().buffer().clone();
    let mut s = String::new();
    for y in 0..h {
        let mut skip = 0;
        for x in 0..w {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            let sym = buf[(x, y)].symbol();
            skip = ratatui::text::Line::from(sym).width().saturating_sub(1);
            s.push_str(sym);
        }
        s.push('\n');
    }
    s
}
