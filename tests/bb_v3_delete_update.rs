//! Black-box: delete interleaved with update, update-undo, toggle, redo. Every jar's bytes must
//! exist exactly once across mods/ and mods_backup/ at all times.
#[path = "common/bb.rs"]
mod bb;
mod common;

use bb::*;
use common::*;
use mcmods_tui::api::{CheckConfig, CheckMsg, DownloadFile, Source, UpdateInfo, UpdateStatus};
use mcmods_tui::app::{App, Effect};
use mcmods_tui::event::AppEvent;
use mcmods_tui::mods::testutil::fabric_jar;
use mcmods_tui::update::run_updates;
use sha1::{Digest, Sha1};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

fn all_files(root: &Path) -> Vec<(String, Vec<u8>)> {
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
    walk(root, root, &mut v);
    v.sort();
    v
}

struct T {
    root: tempfile::TempDir,
    mods: PathBuf,
    app: App,
    contents: Vec<Vec<u8>>,
}

fn setup(srv: &BMock, new: &[u8]) -> T {
    let root = tempfile::tempdir().unwrap();
    let mods = root.path().join("mods");
    std::fs::create_dir(&mods).unwrap();
    let old = fabric_jar("foo", "foo", "1.0");
    let new = new.to_vec();
    let bar = fabric_jar("bar", "bar", "1.0");
    std::fs::write(mods.join("foo-1.0.jar"), &old).unwrap();
    std::fs::write(mods.join("bar.jar"), &bar).unwrap();
    let mut app = online_app(&mods);
    let s = entry(&app, "foo").sha1.clone();
    let generation = app.generation;
    app.handle_event(AppEvent::Check {
        generation,
        msg: CheckMsg::Status(
            s.clone(),
            UpdateStatus::Available {
                source: Source::Modrinth,
                latest: "2.0".into(),
            },
        ),
    });
    app.handle_event(AppEvent::Check {
        generation,
        msg: CheckMsg::Update(
            s,
            UpdateInfo::Modrinth {
                version_id: "v2".into(),
                file: Some(DownloadFile {
                    url: format!("{}/dl/foo-2.0.jar", srv.base),
                    filename: "foo-2.0.jar".into(),
                    sha1: Some(hex::encode(Sha1::digest(&new))),
                }),
                dependencies: vec![],
            },
        ),
    });
    T {
        root,
        mods,
        app,
        contents: vec![old, new, bar],
    }
}

async fn drive(app: &mut App, effects: Vec<Effect>, base: &str) {
    let cfg = CheckConfig {
        mc_version: None,
        loader: None,
        curseforge_key: None,
        modrinth_base: base.to_string(),
        curseforge_base: base.to_string(),
    };
    for e in effects {
        if let Effect::StartUpdate {
            generation,
            dir,
            jobs,
            known_projects,
        } = e
        {
            let store = Mutex::new(Vec::new());
            tokio::time::timeout(
                std::time::Duration::from_secs(30),
                run_updates(&cfg, &dir, jobs, known_projects, &|m| {
                    store.lock().unwrap().push(m)
                }),
            )
            .await
            .expect("hung");
            for m in store.into_inner().unwrap() {
                app.handle_event(AppEvent::Update { generation, msg: m });
            }
        }
    }
}

fn check(t: &T, ctx: &str) {
    let files = all_files(t.root.path());
    for c in &t.contents {
        assert_eq!(
            files.iter().filter(|(_, b)| b == c).count(),
            1,
            "lost/duplicated: {ctx}; files={:?}",
            files.iter().map(|f| f.0.clone()).collect::<Vec<_>>()
        );
    }
    assert!(!files.iter().any(|(n, _)| n.ends_with(".part")), "{ctx}");
    let mut on_disk = names_on_disk(&t.mods);
    on_disk.sort();
    let mut known: Vec<String> = t
        .app
        .entries
        .iter()
        .map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    known.sort();
    assert_eq!(on_disk, known, "entries out of sync: {ctx}");
    if t.app.view.is_empty() {
        assert_eq!(t.app.cursor, 0, "{ctx}");
    } else {
        assert!(t.app.cursor < t.app.view.len(), "cursor: {ctx}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn delete_interleaved_with_update_undo_redo_toggle_never_loses_or_duplicates() {
    let new = fabric_jar("foo", "foo", "2.0");
    let new2 = new.clone();
    let srv = spawn_bytes(move |req| {
        if req.path.starts_with("/dl/foo-2.0.jar") {
            (200, new2.clone())
        } else {
            (404, b"{}".to_vec())
        }
    })
    .await;
    let ops = ["dd", "Gdd", " ", "u", "<C-r>"];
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
    for seq in seqs {
        let mut t = setup(&srv, &new);
        keys(&mut t.app, ":update all<CR>");
        let eff = keys(&mut t.app, "y");
        drive(&mut t.app, eff, &srv.base).await;
        check(&t, &format!("after update msg={} seq={seq:?}", msg(&t.app)));
        for (i, op) in seq.iter().enumerate() {
            keys(&mut t.app, op);
            if t.app.confirm.is_some() {
                keys(&mut t.app, "y");
            }
            check(
                &t,
                &format!("seq {seq:?} step {i} ({op}) msg={}", msg(&t.app)),
            );
        }
        let _ = render(&mut t.app, 100, 24);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn delete_then_update_undo_chain_in_order() {
    let new = fabric_jar("foo", "foo", "2.0");
    let new2 = new.clone();
    let srv = spawn_bytes(move |req| {
        if req.path.starts_with("/dl/") {
            (200, new2.clone())
        } else {
            (404, b"{}".to_vec())
        }
    })
    .await;
    let mut t = setup(&srv, &new);
    keys(&mut t.app, ":update all<CR>");
    let eff = keys(&mut t.app, "y");
    drive(&mut t.app, eff, &srv.base).await;
    keys(&mut t.app, "G");
    keys(&mut t.app, "dd");
    keys(&mut t.app, "y"); // delete foo-2.0
    assert_eq!(names_on_disk(&t.mods), ["bar.jar"]);
    keys(&mut t.app, "u"); // undo delete
    assert_eq!(names_on_disk(&t.mods), ["bar.jar", "foo-2.0.jar"]);
    keys(&mut t.app, "u"); // undo update
    assert_eq!(
        names_on_disk(&t.mods),
        ["bar.jar", "foo-1.0.jar"],
        "{}",
        msg(&t.app)
    );
    check(&t, "chain");
    keys(&mut t.app, "<C-r>"); // redo update
    assert_eq!(names_on_disk(&t.mods), ["bar.jar", "foo-2.0.jar"]);
    keys(&mut t.app, "<C-r>"); // redo delete
    assert_eq!(names_on_disk(&t.mods), ["bar.jar"]);
    check(&t, "chain redo");
}
