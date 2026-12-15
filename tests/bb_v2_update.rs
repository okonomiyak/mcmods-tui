//! Black-box tests: applying updates (download, verify, backup, undo/redo, safety).
#[path = "common/bb.rs"]
mod bb;
mod common;

use bb::*;
use common::*;
use mcmods_tui::api::{CheckConfig, CheckMsg, DownloadFile, Source, UpdateInfo, UpdateStatus};
use mcmods_tui::app::{App, Effect};
use mcmods_tui::event::AppEvent;
use mcmods_tui::mods::testutil::fabric_jar;
use mcmods_tui::update::{UpdateMsg, run_updates};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

fn sha(b: &[u8]) -> String {
    hex::encode(Sha1::digest(b))
}

type Routes = Arc<Mutex<HashMap<String, (u16, Vec<u8>)>>>;

struct Env {
    root: tempfile::TempDir,
    mods: PathBuf,
    srv: BMock,
    routes: Routes,
}

impl Env {
    async fn new() -> Env {
        let root = tempfile::tempdir().unwrap();
        let mods = root.path().join("mods");
        std::fs::create_dir(&mods).unwrap();
        let routes: Routes = Arc::new(Mutex::new(HashMap::new()));
        let r = routes.clone();
        let srv = spawn_bytes(move |req| {
            let p = req.path.split('?').next().unwrap().to_string();
            r.lock()
                .unwrap()
                .get(&p)
                .cloned()
                .unwrap_or((404, b"{}".to_vec()))
        })
        .await;
        Env {
            root,
            mods,
            srv,
            routes,
        }
    }
    fn serve(&self, path: &str, bytes: &[u8]) {
        self.routes
            .lock()
            .unwrap()
            .insert(path.to_string(), (200, bytes.to_vec()));
    }
    fn url(&self, path: &str) -> String {
        format!("{}{}", self.srv.base, path)
    }
    fn cfg(&self) -> CheckConfig {
        CheckConfig {
            mc_version: None,
            loader: None,
            curseforge_key: Some("SECRETKEY".into()),
            modrinth_base: self.srv.base.clone(),
            curseforge_base: self.srv.base.clone(),
        }
    }
    fn app(&self) -> App {
        online_app(&self.mods)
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
    /// Every file under the root (relative path, bytes).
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
    fn no_part(&self) {
        let parts: Vec<_> = self
            .all_files()
            .into_iter()
            .filter(|(n, _)| n.ends_with(".part"))
            .collect();
        assert!(
            parts.is_empty(),
            "leftover .part files: {:?}",
            parts.iter().map(|p| &p.0).collect::<Vec<_>>()
        );
    }
}

fn status_msg(app: &mut App, name: &str, st: UpdateStatus, info: Option<UpdateInfo>) {
    let s = entry(app, name).sha1.clone();
    let generation = app.generation;
    app.handle_event(AppEvent::Check {
        generation,
        msg: CheckMsg::Status(s.clone(), st),
    });
    if let Some(i) = info {
        app.handle_event(AppEvent::Check {
            generation,
            msg: CheckMsg::Update(s, i),
        });
    }
}

fn mr_available(app: &mut App, name: &str, url: &str, filename: &str, sha1: Option<String>) {
    status_msg(
        app,
        name,
        UpdateStatus::Available {
            source: Source::Modrinth,
            latest: "2.0".into(),
        },
        Some(UpdateInfo::Modrinth {
            version_id: "v2".into(),
            file: Some(DownloadFile {
                url: url.into(),
                filename: filename.into(),
                sha1,
            }),
            dependencies: vec![],
        }),
    );
}

/// Runs every StartUpdate effect to completion and feeds the results back; returns raw messages.
async fn drive(app: &mut App, effects: Vec<Effect>, cfg: &CheckConfig) -> Vec<UpdateMsg> {
    let mut all = vec![];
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
                run_updates(cfg, &dir, jobs, known_projects, &|m| {
                    store.lock().unwrap().push(m)
                }),
            )
            .await
            .expect("run_updates hung");
            for m in store.into_inner().unwrap() {
                all.push(m.clone());
                app.handle_event(AppEvent::Update { generation, msg: m });
            }
        }
    }
    all
}

fn has_start_update(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|e| matches!(e, Effect::StartUpdate { .. }))
}

fn old_jar(id: &str) -> Vec<u8> {
    fabric_jar(id, id, "1.0")
}
fn new_jar(id: &str) -> Vec<u8> {
    fabric_jar(id, id, "2.0")
}

/// One mod `foo` (foo-1.0.jar) with an available update foo-2.0.jar.
async fn one_mod() -> (Env, App, Vec<u8>, Vec<u8>) {
    let env = Env::new().await;
    let old = old_jar("foo");
    let new = new_jar("foo");
    std::fs::write(env.mods.join("foo-1.0.jar"), &old).unwrap();
    env.serve("/dl/foo-2.0.jar", &new);
    let mut app = env.app();
    mr_available(
        &mut app,
        "foo",
        &env.url("/dl/foo-2.0.jar"),
        "foo-2.0.jar",
        Some(sha(&new)),
    );
    (env, app, old, new)
}

#[tokio::test(flavor = "multi_thread")]
async fn confirm_prompt_cancel_and_success() {
    let (env, mut app, old, new) = one_mod().await;
    let eff = keys(&mut app, "U");
    assert!(eff.is_empty());
    assert_eq!(
        prompt(&app).as_deref(),
        Some("1件を更新します。よろしいですか? (y/n)")
    );
    for c in ["n", "N", "<Esc>"] {
        let eff = keys(&mut app, c);
        assert!(!has_start_update(&eff));
        assert!(prompt(&app).is_none());
        assert_eq!(env.mods_files(), ["foo-1.0.jar"]);
        assert!(env.backup_dirs().is_empty());
        keys(&mut app, "U");
    }
    let eff = keys(&mut app, "y");
    assert!(has_start_update(&eff), "{eff:?}");
    assert!(app.updating);
    drive(&mut app, eff, &env.cfg()).await;
    assert!(!app.updating);
    assert_eq!(env.mods_files(), ["foo-2.0.jar"]);
    assert_eq!(std::fs::read(env.mods.join("foo-2.0.jar")).unwrap(), new);
    let dirs = env.backup_dirs();
    assert_eq!(dirs.len(), 1);
    let stamp = dirs[0].file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(stamp.len(), 15, "{stamp}");
    assert!(
        stamp
            .chars()
            .enumerate()
            .all(|(i, c)| if i == 8 { c == '-' } else { c.is_ascii_digit() }),
        "{stamp}"
    );
    assert_eq!(std::fs::read(dirs[0].join("foo-1.0.jar")).unwrap(), old);
    env.no_part();
    let e = entry(&app, "foo");
    assert_eq!(e.file_name, "foo-2.0.jar");
    assert_eq!(e.version, "2.0");
    assert_eq!(e.update, UpdateStatus::UpToDate(Source::Modrinth));
    // a second U finds nothing available
    let eff = keys(&mut app, "U");
    assert!(eff.is_empty());
    assert!(prompt(&app).is_none());
    assert!(!msg(&app).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_available_gives_message_and_no_prompt() {
    let env = Env::new().await;
    std::fs::write(env.mods.join("foo-1.0.jar"), old_jar("foo")).unwrap();
    let mut app = env.app();
    status_msg(
        &mut app,
        "foo",
        UpdateStatus::UpToDate(Source::Modrinth),
        None,
    );
    for k in ["U", ":update<CR>", ":update all<CR>", "VU"] {
        let eff = keys(&mut app, k);
        assert!(eff.is_empty(), "{k}");
        assert!(prompt(&app).is_none(), "{k}");
        assert!(!msg(&app).is_empty(), "{k}");
        keys(&mut app, "<Esc>");
    }
}

async fn failing_update(mutate: impl FnOnce(&Env, &mut App, &[u8])) -> (Env, App, Vec<u8>, String) {
    let (env, mut app, old, new) = one_mod().await;
    mutate(&env, &mut app, &new);
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    let msgs = drive(&mut app, eff, &env.cfg()).await;
    let errs: Vec<String> = msgs
        .iter()
        .filter_map(|m| match m {
            UpdateMsg::Item { result: Err(e), .. } => Some(e.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(errs.len(), 1, "{msgs:?}");
    (env, app, old, errs[0].clone())
}

fn assert_untouched(env: &Env, old: &[u8], app: &App) {
    assert_eq!(env.mods_files(), ["foo-1.0.jar"]);
    assert_eq!(std::fs::read(env.mods.join("foo-1.0.jar")).unwrap(), old);
    env.no_part();
    assert!(!app.updating);
    assert_eq!(entry(app, "foo").file_name, "foo-1.0.jar");
    assert!(
        entry(app, "foo").update.is_available(),
        "still available after failure"
    );
    assert!(!msg(app).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn sha1_mismatch_fails_cleanly() {
    let (env, app, old, _e) = failing_update(|env, app, new| {
        env.serve("/dl/foo-2.0.jar", &[new, b"tampered"].concat());
        let _ = app;
    })
    .await;
    assert_untouched(&env, &old, &app);
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_sha1_fails_cleanly() {
    let (env, app, old, _e) = failing_update(|env, app, new| {
        mr_available(app, "foo", &env.url("/dl/foo-2.0.jar"), "foo-2.0.jar", None);
        let _ = new;
    })
    .await;
    assert_untouched(&env, &old, &app);
}

#[tokio::test(flavor = "multi_thread")]
async fn http_errors_fail_cleanly() {
    for code in [404u16, 500] {
        let (env, app, old, _e) = failing_update(|env, _app, _new| {
            env.routes
                .lock()
                .unwrap()
                .insert("/dl/foo-2.0.jar".into(), (code, b"nope".to_vec()));
        })
        .await;
        assert_untouched(&env, &old, &app);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn existing_final_name_fails_before_touching_anything() {
    let (env, app, old, e) = failing_update(|env, _app, _new| {
        std::fs::write(env.mods.join("foo-2.0.jar"), b"unrelated precious").unwrap();
    })
    .await;
    assert!(!e.is_empty());
    assert_eq!(
        std::fs::read(env.mods.join("foo-2.0.jar")).unwrap(),
        b"unrelated precious"
    );
    assert_eq!(std::fs::read(env.mods.join("foo-1.0.jar")).unwrap(), old);
    env.no_part();
    assert!(
        env.backup_dirs()
            .iter()
            .all(|d| std::fs::read_dir(d).unwrap().count() == 0)
    );
    let _ = app;
}

#[tokio::test(flavor = "multi_thread")]
async fn path_traversal_filenames_are_rejected() {
    for bad in ["../evil.jar", "sub/x.jar", "/abs/x.jar", ".."] {
        let (env, mut app, old, new) = one_mod().await;
        mr_available(
            &mut app,
            "foo",
            &env.url("/dl/foo-2.0.jar"),
            bad,
            Some(sha(&new)),
        );
        keys(&mut app, "U");
        let eff = keys(&mut app, "y");
        drive(&mut app, eff, &env.cfg()).await;
        assert_eq!(env.mods_files(), ["foo-1.0.jar"], "{bad}");
        assert_eq!(std::fs::read(env.mods.join("foo-1.0.jar")).unwrap(), old);
        let outside: Vec<_> = std::fs::read_dir(env.root.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n != "mods" && n != "mods_backup")
            .collect();
        assert!(outside.is_empty(), "{bad}: {outside:?}");
        env.no_part();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn disabled_mod_stays_disabled() {
    let env = Env::new().await;
    let new = new_jar("foo");
    std::fs::write(env.mods.join("foo-1.0.jar.disabled"), old_jar("foo")).unwrap();
    env.serve("/dl/foo-2.0.jar", &new);
    let mut app = env.app();
    mr_available(
        &mut app,
        "foo",
        &env.url("/dl/foo-2.0.jar"),
        "foo-2.0.jar",
        Some(sha(&new)),
    );
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    drive(&mut app, eff, &env.cfg()).await;
    assert_eq!(env.mods_files(), ["foo-2.0.jar.disabled"]);
    assert!(!entry(&app, "foo").enabled);
}

#[tokio::test(flavor = "multi_thread")]
async fn same_filename_update_keeps_old_in_backup() {
    let env = Env::new().await;
    let (old, new) = (old_jar("foo"), new_jar("foo"));
    std::fs::write(env.mods.join("foo.jar"), &old).unwrap();
    env.serve("/dl/foo.jar", &new);
    let mut app = env.app();
    mr_available(
        &mut app,
        "foo",
        &env.url("/dl/foo.jar"),
        "foo.jar",
        Some(sha(&new)),
    );
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    drive(&mut app, eff, &env.cfg()).await;
    assert_eq!(std::fs::read(env.mods.join("foo.jar")).unwrap(), new);
    assert_eq!(env.count_content(&old), 1, "old content kept in backup");
    env.no_part();
}

#[tokio::test(flavor = "multi_thread")]
async fn repeated_same_filename_updates_in_the_same_second_lose_nothing() {
    let env = Env::new().await;
    let v: Vec<Vec<u8>> = (1..=4)
        .map(|i| fabric_jar("foo", "foo", &format!("{i}.0")))
        .collect();
    std::fs::write(env.mods.join("foo.jar"), &v[0]).unwrap();
    let mut app = env.app();
    #[allow(clippy::needless_range_loop)]
    for i in 1..4 {
        env.serve("/dl/foo.jar", &v[i]);
        app.set_entries(mcmods_tui::mods::scan_dir(&env.mods).unwrap());
        mr_available(
            &mut app,
            "foo",
            &env.url("/dl/foo.jar"),
            "foo.jar",
            Some(sha(&v[i])),
        );
        keys(&mut app, "U");
        let eff = keys(&mut app, "y");
        drive(&mut app, eff, &env.cfg()).await;
        assert_eq!(
            std::fs::read(env.mods.join("foo.jar")).unwrap(),
            v[i],
            "round {i}"
        );
    }
    for (i, c) in v.iter().enumerate() {
        assert_eq!(
            env.count_content(c),
            1,
            "version {} must exist exactly once: {:?}",
            i + 1,
            env.all_files().iter().map(|f| &f.0).collect::<Vec<_>>()
        );
    }
}

struct Two {
    env: Env,
    app: App,
    old: [Vec<u8>; 2],
    new: [Vec<u8>; 2],
}

async fn two_mods() -> Two {
    two_mods_with(false).await
}

async fn two_mods_with(foo_disabled: bool) -> Two {
    let env = Env::new().await;
    let old = [old_jar("bar"), old_jar("foo")];
    let new = [new_jar("bar"), new_jar("foo")];
    std::fs::write(env.mods.join("bar-1.0.jar"), &old[0]).unwrap();
    let foo_name = if foo_disabled {
        "foo-1.0.jar.disabled"
    } else {
        "foo-1.0.jar"
    };
    std::fs::write(env.mods.join(foo_name), &old[1]).unwrap();
    env.serve("/dl/bar-2.0.jar", &new[0]);
    env.serve("/dl/foo-2.0.jar", &new[1]);
    let mut app = env.app();
    mr_available(
        &mut app,
        "bar",
        &env.url("/dl/bar-2.0.jar"),
        "bar-2.0.jar",
        Some(sha(&new[0])),
    );
    mr_available(
        &mut app,
        "foo",
        &env.url("/dl/foo-2.0.jar"),
        "foo-2.0.jar",
        Some(sha(&new[1])),
    );
    Two { env, app, old, new }
}

#[tokio::test(flavor = "multi_thread")]
async fn visual_range_update_shares_one_backup_dir_and_one_undo() {
    let mut t = two_mods().await;
    keys(&mut t.app, "Vj");
    keys(&mut t.app, "U");
    assert_eq!(
        prompt(&t.app).as_deref(),
        Some("2件を更新します。よろしいですか? (y/n)")
    );
    let eff = keys(&mut t.app, "y");
    drive(&mut t.app, eff, &t.env.cfg()).await;
    assert_eq!(t.env.mods_files(), ["bar-2.0.jar", "foo-2.0.jar"]);
    let dirs = t.env.backup_dirs();
    assert_eq!(dirs.len(), 1, "one dir per operation");
    assert_eq!(names_on_disk(&dirs[0]), ["bar-1.0.jar", "foo-1.0.jar"]);
    keys(&mut t.app, "u");
    assert_eq!(
        t.env.mods_files(),
        ["bar-1.0.jar", "foo-1.0.jar"],
        "{}",
        msg(&t.app)
    );
    assert_eq!(
        names_on_disk(&dirs[0].join("undone")),
        ["bar-2.0.jar", "foo-2.0.jar"]
    );
    keys(&mut t.app, "<C-r>");
    assert_eq!(t.env.mods_files(), ["bar-2.0.jar", "foo-2.0.jar"]);
    assert_eq!(
        names_on_disk(&dirs[0])
            .iter()
            .filter(|n| n.ends_with(".jar"))
            .count(),
        2
    );
    let _ = (&t.old, &t.new);
}

#[tokio::test(flavor = "multi_thread")]
async fn update_selected_row_only_and_update_all_ignores_filter() {
    let mut t = two_mods().await;
    keys(&mut t.app, "j"); // foo
    keys(&mut t.app, ":update<CR>");
    assert_eq!(
        prompt(&t.app).as_deref(),
        Some("1件を更新します。よろしいですか? (y/n)")
    );
    keys(&mut t.app, "n");
    // hide everything with a filter that excludes both rows
    keys(&mut t.app, ":filter client<CR>");
    assert!(visible_names(&t.app).is_empty());
    keys(&mut t.app, ":update all<CR>");
    assert_eq!(
        prompt(&t.app).as_deref(),
        Some("2件を更新します。よろしいですか? (y/n)")
    );
    let eff = keys(&mut t.app, "y");
    drive(&mut t.app, eff, &t.env.cfg()).await;
    assert_eq!(t.env.mods_files(), ["bar-2.0.jar", "foo-2.0.jar"]);
    // :update on empty view / U on empty view: no panic
    keys(&mut t.app, ":update<CR>U");
    assert!(prompt(&t.app).is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn partial_failure_keeps_failed_mod_and_shares_backup() {
    let mut t = two_mods().await;
    t.env.serve("/dl/bar-2.0.jar", b"corrupt");
    keys(&mut t.app, ":update all<CR>");
    let eff = keys(&mut t.app, "y");
    drive(&mut t.app, eff, &t.env.cfg()).await;
    assert_eq!(t.env.mods_files(), ["bar-1.0.jar", "foo-2.0.jar"]);
    assert_eq!(
        std::fs::read(t.env.mods.join("bar-1.0.jar")).unwrap(),
        t.old[0]
    );
    t.env.no_part();
    assert!(
        msg(&t.app).contains("bar") || t.app.message.as_ref().is_some_and(|m| m.error),
        "{}",
        msg(&t.app)
    );
    keys(&mut t.app, "u");
    assert_eq!(t.env.mods_files(), ["bar-1.0.jar", "foo-1.0.jar"]);
    assert_eq!(t.env.count_content(&t.new[1]), 1);
    assert_eq!(t.env.count_content(&t.old[1]), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_redo_do_not_download_and_move_files_as_specified() {
    let (env, mut app, old, new) = one_mod().await;
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    drive(&mut app, eff, &env.cfg()).await;
    let downloads = env.srv.find("/dl/foo-2.0.jar").len();
    assert_eq!(downloads, 1);
    let dir = env.backup_dirs().remove(0);
    keys(&mut app, "u");
    assert_eq!(env.mods_files(), ["foo-1.0.jar"]);
    assert_eq!(std::fs::read(env.mods.join("foo-1.0.jar")).unwrap(), old);
    assert_eq!(std::fs::read(dir.join("undone/foo-2.0.jar")).unwrap(), new);
    assert_eq!(entry(&app, "foo").version, "1.0");
    keys(&mut app, "<C-r>");
    assert_eq!(env.mods_files(), ["foo-2.0.jar"]);
    assert_eq!(std::fs::read(env.mods.join("foo-2.0.jar")).unwrap(), new);
    assert_eq!(std::fs::read(dir.join("foo-1.0.jar")).unwrap(), old);
    assert_eq!(
        env.srv.find("/dl/foo-2.0.jar").len(),
        downloads,
        "no re-download"
    );
    assert_eq!(entry(&app, "foo").version, "2.0");
    env.no_part();
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_with_missing_files_reports_and_keeps_data() {
    // new file removed by the user
    let (env, mut app, old, new) = one_mod().await;
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    drive(&mut app, eff, &env.cfg()).await;
    std::fs::remove_file(env.mods.join("foo-2.0.jar")).unwrap();
    keys(&mut app, "u");
    assert!(app.message.as_ref().is_some_and(|m| !m.text.is_empty()));
    assert_eq!(env.count_content(&old), 1, "old content never lost");
    let _ = &new;
    // must remain usable
    keys(&mut app, "<C-r>u<C-r>r");
    let _ = render(&mut app, 100, 10);

    // backup file removed by the user
    let (env, mut app, _old, new) = one_mod().await;
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    drive(&mut app, eff, &env.cfg()).await;
    let dir = env.backup_dirs().remove(0);
    std::fs::remove_file(dir.join("foo-1.0.jar")).unwrap();
    keys(&mut app, "u");
    assert!(app.message.as_ref().is_some_and(|m| !m.text.is_empty()));
    assert_eq!(
        env.count_content(&new),
        1,
        "new content never lost: {:?}",
        env.all_files().iter().map(|f| &f.0).collect::<Vec<_>>()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn mutating_operations_are_refused_while_updating() {
    let mut t = two_mods().await;
    keys(&mut t.app, ":update all<CR>");
    let eff = keys(&mut t.app, "y");
    assert!(app_updating(&t.app));
    let before = t.env.all_files();
    for k in [
        " ",
        "<CR>",
        "Vj ",
        "<Esc>",
        "u",
        "<C-r>",
        "r",
        ":e<CR>",
        "U",
        ":update all<CR>",
        ":update<CR>",
    ] {
        let e = keys(&mut t.app, k);
        assert!(e.is_empty(), "{k}: {e:?}");
        keys(&mut t.app, "<Esc>");
        assert!(t.app.confirm.is_none(), "{k}");
    }
    assert_eq!(t.env.all_files(), before);
    drive(&mut t.app, eff, &t.env.cfg()).await;
    assert!(!t.app.updating);
    assert_eq!(t.env.mods_files(), ["bar-2.0.jar", "foo-2.0.jar"]);
    // and operations work again
    keys(&mut t.app, " ");
    assert!(t.env.mods_files().iter().any(|n| n.ends_with(".disabled")));
}

fn app_updating(app: &App) -> bool {
    app.updating
}

#[tokio::test(flavor = "multi_thread")]
async fn exhaustive_interleavings_never_lose_or_duplicate_files() {
    // After an update, every sequence of toggle / undo / redo / cursor moves keeps all four
    // jar contents on disk exactly once, leaves no .part, and the app agrees with the disk.
    for (ops, len, foo_disabled) in [
        (vec![" ", "u", "<C-r>", "j", "k"], 3, false),
        (vec![" ", "u", "<C-r>"], 5, true),
    ] {
        let mut seqs: Vec<Vec<&str>> = vec![vec![]];
        for _ in 0..len {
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
            let mut t = two_mods_with(foo_disabled).await;
            keys(&mut t.app, ":update all<CR>");
            let eff = keys(&mut t.app, "y");
            drive(&mut t.app, eff, &t.env.cfg()).await;
            for (i, op) in seq.iter().enumerate() {
                keys(&mut t.app, op);
                if t.app.confirm.is_some() {
                    keys(&mut t.app, "y");
                }
                let ctx = format!(
                    "foo_disabled={foo_disabled} seq {seq:?} step {i} ({op}); files={:?} msg={}",
                    t.env
                        .all_files()
                        .iter()
                        .map(|f| f.0.clone())
                        .collect::<Vec<_>>(),
                    msg(&t.app)
                );
                for c in t.old.iter().chain(t.new.iter()) {
                    assert_eq!(
                        t.env.count_content(c),
                        1,
                        "content lost or duplicated: {ctx}"
                    );
                }
                t.env.no_part();
                let mut on_disk = t.env.mods_files();
                on_disk.sort();
                let mut known: Vec<String> = t
                    .app
                    .entries
                    .iter()
                    .map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned())
                    .collect();
                known.sort();
                assert_eq!(on_disk, known, "entries out of sync: {ctx}");
                assert_eq!(known.len(), 2, "{ctx}");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn toggle_between_update_and_undo_then_redo() {
    let (env, mut app, old, new) = one_mod().await;
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    drive(&mut app, eff, &env.cfg()).await;
    keys(&mut app, " "); // disable the updated mod
    assert_eq!(env.mods_files(), ["foo-2.0.jar.disabled"]);
    // undo pops the toggle first; second undo reverts the update
    keys(&mut app, "uu");
    assert_eq!(env.mods_files(), ["foo-1.0.jar"], "{}", msg(&app));
    assert_eq!(std::fs::read(env.mods.join("foo-1.0.jar")).unwrap(), old);
    assert_eq!(env.count_content(&new), 1);
    keys(&mut app, "<C-r><C-r>");
    assert_eq!(env.mods_files(), ["foo-2.0.jar.disabled"], "{}", msg(&app));
    assert_eq!(env.count_content(&old), 1);
    assert_eq!(env.count_content(&new), 1);
    env.no_part();
}

#[tokio::test(flavor = "multi_thread")]
async fn toggling_the_old_file_after_undo_does_not_break_redo() {
    let (env, mut app, old, new) = one_mod().await;
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    drive(&mut app, eff, &env.cfg()).await;
    keys(&mut app, "u");
    keys(&mut app, " "); // disable the restored old file (new op clears redo or not)
    assert_eq!(env.mods_files(), ["foo-1.0.jar.disabled"]);
    keys(&mut app, "<C-r>");
    assert_eq!(env.count_content(&old), 1);
    assert_eq!(env.count_content(&new), 1);
    env.no_part();
}

// ---------- CurseForge ----------

fn cf_available(app: &mut App, name: &str, website: Option<&str>) {
    status_msg(
        app,
        name,
        UpdateStatus::Available {
            source: Source::CurseForge,
            latest: "2.0".into(),
        },
        Some(UpdateInfo::CurseForge {
            mod_id: 11,
            file_id: 22,
            filename: "foo-2.0.jar".into(),
            website_url: website.map(String::from),
        }),
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn curseforge_flow_sends_api_key_only_to_cf_host() {
    let env = Env::new().await;
    let (old, new) = (old_jar("foo"), new_jar("foo"));
    std::fs::write(env.mods.join("foo-1.0.jar"), &old).unwrap();
    // separate download host
    let dl = spawn_bytes({
        let new = new.clone();
        move |_r| (200, new.clone())
    })
    .await;
    let body = serde_json::json!({"data": {
        "downloadUrl": format!("{}/files/foo-2.0.jar", dl.base),
        "fileName": "foo-2.0.jar",
        "hashes": [{"value": "ffffffffffffffffffffffffffffffffffffffff", "algo": 2},
                   {"value": sha(&new), "algo": 1}]
    }});
    env.serve("/v1/mods/11/files/22", body.to_string().as_bytes());
    let mut app = env.app();
    cf_available(&mut app, "foo", Some("https://example.invalid/foo"));
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    drive(&mut app, eff, &env.cfg()).await;
    assert_eq!(env.mods_files(), ["foo-2.0.jar"], "{}", msg(&app));
    assert_eq!(std::fs::read(env.mods.join("foo-2.0.jar")).unwrap(), new);
    let cf = env.srv.find("/v1/mods/11/files/22");
    assert_eq!(cf.len(), 1);
    assert_eq!(cf[0].method, "GET");
    assert_eq!(
        cf[0].headers.get("x-api-key").map(String::as_str),
        Some("SECRETKEY")
    );
    let dls = dl.all();
    assert_eq!(dls.len(), 1);
    assert!(
        !dls[0].headers.contains_key("x-api-key"),
        "key leaked to the download host: {:?}",
        dls[0].headers
    );
    assert!(dls[0].headers.values().all(|v| !v.contains("SECRETKEY")));
    env.no_part();
}

#[tokio::test(flavor = "multi_thread")]
async fn curseforge_null_download_url_needs_manual_download() {
    let env = Env::new().await;
    let old = old_jar("foo");
    std::fs::write(env.mods.join("foo-1.0.jar"), &old).unwrap();
    let body = serde_json::json!({"data": {"downloadUrl": null, "fileName": "foo-2.0.jar",
        "hashes": [{"value": "aa", "algo": 1}]}});
    env.serve("/v1/mods/11/files/22", body.to_string().as_bytes());
    let mut app = env.app();
    cf_available(
        &mut app,
        "foo",
        Some("https://www.curseforge.com/minecraft/mc-mods/foo"),
    );
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    let msgs = drive(&mut app, eff, &env.cfg()).await;
    let errs: Vec<String> = msgs
        .iter()
        .filter_map(|m| match m {
            UpdateMsg::Item { result: Err(e), .. } => Some(e.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(errs.len(), 1, "{msgs:?}");
    assert!(
        errs[0].contains("手動DL必要: https://www.curseforge.com/minecraft/mc-mods/foo"),
        "{}",
        errs[0]
    );
    let all_paths: Vec<String> = env.srv.all().into_iter().map(|r| r.path).collect();
    assert_eq!(all_paths, ["/v1/mods/11/files/22"], "no download attempted");
    assert_eq!(env.mods_files(), ["foo-1.0.jar"]);
    env.no_part();
}

#[tokio::test(flavor = "multi_thread")]
async fn curseforge_without_sha1_fails_cleanly() {
    let env = Env::new().await;
    let (old, new) = (old_jar("foo"), new_jar("foo"));
    std::fs::write(env.mods.join("foo-1.0.jar"), &old).unwrap();
    env.serve("/files/foo-2.0.jar", &new);
    let body = serde_json::json!({"data": {"downloadUrl": env.url("/files/foo-2.0.jar"),
        "fileName": "foo-2.0.jar", "hashes": [{"value": "d41d8cd98f00b204e9800998ecf8427e", "algo": 2}]}});
    env.serve("/v1/mods/11/files/22", body.to_string().as_bytes());
    let mut app = env.app();
    cf_available(&mut app, "foo", None);
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    drive(&mut app, eff, &env.cfg()).await;
    assert_eq!(env.mods_files(), ["foo-1.0.jar"]);
    env.no_part();
}

// ---------- dependency warnings ----------

fn with_deps(app: &mut App, name: &str, url: &str, new: &[u8], deps: &[(&str, &str)]) {
    status_msg(
        app,
        name,
        UpdateStatus::Available {
            source: Source::Modrinth,
            latest: "2.0".into(),
        },
        Some(UpdateInfo::Modrinth {
            version_id: "v2".into(),
            file: Some(DownloadFile {
                url: url.into(),
                filename: "foo-2.0.jar".into(),
                sha1: Some(sha(new)),
            }),
            dependencies: deps
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
        }),
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn new_required_dependencies_are_warned_but_optional_and_installed_are_not() {
    let (env, mut app, _old, new) = one_mod().await;
    env.routes.lock().unwrap().insert(
        "/v2/project/projX".into(),
        (
            200,
            br#"{"id":"projX","slug":"coollib","title":"Cool Lib"}"#.to_vec(),
        ),
    );
    env.routes.lock().unwrap().insert(
        "/v2/projects".into(),
        (
            200,
            br#"[{"id":"projX","slug":"coollib","title":"Cool Lib"}]"#.to_vec(),
        ),
    );
    with_deps(
        &mut app,
        "foo",
        &env.url("/dl/foo-2.0.jar"),
        &new,
        &[
            ("projX", "required"),
            ("projOpt", "optional"),
            ("projEmb", "embedded"),
            ("projInc", "incompatible"),
        ],
    );
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    let msgs = drive(&mut app, eff, &env.cfg()).await;
    let warnings: Vec<String> = msgs
        .iter()
        .filter_map(|m| match m {
            UpdateMsg::Finished { warnings, .. } => Some(warnings.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    let joined = warnings.join("\n");
    assert!(
        joined.contains("projX") || joined.contains("Cool Lib"),
        "{warnings:?}"
    );
    for no in ["projOpt", "projEmb", "projInc"] {
        assert!(
            !joined.contains(no),
            "{no} must not be warned: {warnings:?}"
        );
    }
    let shown = msg(&app);
    assert!(
        shown.contains("projX") || shown.contains("Cool Lib"),
        "message: {shown}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn installed_required_dependency_is_not_warned() {
    let env = Env::new().await;
    let (old, new) = (old_jar("foo"), new_jar("foo"));
    std::fs::write(env.mods.join("foo-1.0.jar"), &old).unwrap();
    std::fs::write(env.mods.join("lib.jar"), fabric_jar("lib", "lib", "1.0")).unwrap();
    env.serve("/dl/foo-2.0.jar", &new);
    let mut app = env.app();
    let lib_sha = entry(&app, "lib").sha1.clone();
    let generation = app.generation;
    app.handle_event(AppEvent::Check {
        generation,
        msg: CheckMsg::Project {
            sha1: lib_sha,
            info: mcmods_tui::api::ProjectInfo {
                id: "projLib".into(),
                slug: "lib".into(),
                title: "Lib".into(),
            },
            client_only: false,
        },
    });
    with_deps(
        &mut app,
        "foo",
        &env.url("/dl/foo-2.0.jar"),
        &new,
        &[("projLib", "required")],
    );
    // select foo (row 0 is foo, row 1 is lib)
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    let msgs = drive(&mut app, eff, &env.cfg()).await;
    for m in &msgs {
        if let UpdateMsg::Finished { warnings, .. } = m {
            assert!(
                warnings.iter().all(|w| !w.contains("projLib")),
                "{warnings:?}"
            );
        }
    }
}

// ---------- more interactions ----------

#[tokio::test(flavor = "multi_thread")]
async fn toggle_before_update_keeps_update_info_and_disabled_state() {
    let (env, mut app, _old, new) = one_mod().await;
    keys(&mut app, " "); // disabled: foo-1.0.jar.disabled
    assert_eq!(env.mods_files(), ["foo-1.0.jar.disabled"]);
    assert!(
        entry(&app, "foo").update.is_available(),
        "status survives a toggle"
    );
    assert!(
        entry(&app, "foo").update_info.is_some(),
        "update info survives a toggle"
    );
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    drive(&mut app, eff, &env.cfg()).await;
    assert_eq!(env.mods_files(), ["foo-2.0.jar.disabled"]);
    assert_eq!(env.count_content(&new), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_deps_recomputed_after_update_undo_redo() {
    let env = Env::new().await;
    let old = old_jar("foo");
    let new = Fab {
        depends: &["newdep"],
        version: "2.0",
        ..Fab::new("foo")
    }
    .jar(&[]);
    std::fs::write(env.mods.join("foo-1.0.jar"), &old).unwrap();
    env.serve("/dl/foo-2.0.jar", &new);
    let mut app = env.app();
    mr_available(
        &mut app,
        "foo",
        &env.url("/dl/foo-2.0.jar"),
        "foo-2.0.jar",
        Some(sha(&new)),
    );
    assert!(entry(&app, "foo").missing_deps.is_empty());
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    drive(&mut app, eff, &env.cfg()).await;
    assert_eq!(entry(&app, "foo").missing_deps, vec!["newdep".to_string()]);
    keys(&mut app, "u");
    assert!(entry(&app, "foo").missing_deps.is_empty());
    keys(&mut app, "<C-r>");
    assert_eq!(entry(&app, "foo").missing_deps, vec!["newdep".to_string()]);
}

#[tokio::test(flavor = "multi_thread")]
async fn update_can_satisfy_a_dependency_of_another_mod() {
    let env = Env::new().await;
    std::fs::write(
        env.mods.join("a_user.jar"),
        Fab {
            depends: &["lib"],
            ..Fab::new("user")
        }
        .jar(&[]),
    )
    .unwrap();
    std::fs::write(
        env.mods.join("b_other.jar"),
        fabric_jar("oldid", "oldid", "1.0"),
    )
    .unwrap();
    let new = Fab {
        provides: &["lib"],
        version: "2.0",
        ..Fab::new("oldid")
    }
    .jar(&[]);
    env.serve("/dl/o2.jar", &new);
    let mut app = env.app();
    assert_eq!(entry(&app, "user").missing_deps, vec!["lib".to_string()]);
    mr_available(
        &mut app,
        "oldid",
        &env.url("/dl/o2.jar"),
        "o2.jar",
        Some(sha(&new)),
    );
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    drive(&mut app, eff, &env.cfg()).await;
    assert!(
        entry(&app, "user").missing_deps.is_empty(),
        "other entries' deps are recomputed after an update"
    );
    keys(&mut app, "u");
    assert_eq!(entry(&app, "user").missing_deps, vec!["lib".to_string()]);
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_does_not_overwrite_a_file_that_appeared_at_the_old_name() {
    let (env, mut app, old, new) = one_mod().await;
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    drive(&mut app, eff, &env.cfg()).await;
    std::fs::write(env.mods.join("foo-1.0.jar"), b"user's own file").unwrap();
    keys(&mut app, "u");
    assert_eq!(env.count_content(b"user's own file"), 1, "{}", msg(&app));
    assert_eq!(env.count_content(&old), 1);
    assert_eq!(env.count_content(&new), 1);
    env.no_part();
}

#[tokio::test(flavor = "multi_thread")]
async fn redo_does_not_overwrite_a_file_that_appeared_at_the_new_name() {
    let (env, mut app, old, new) = one_mod().await;
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    drive(&mut app, eff, &env.cfg()).await;
    keys(&mut app, "u");
    std::fs::write(env.mods.join("foo-2.0.jar"), b"user's own file").unwrap();
    keys(&mut app, "<C-r>");
    assert_eq!(env.count_content(b"user's own file"), 1, "{}", msg(&app));
    assert_eq!(env.count_content(&old), 1);
    assert_eq!(env.count_content(&new), 1);
    env.no_part();
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_of_disabled_mod_update_restores_disabled_name() {
    let env = Env::new().await;
    let (old, new) = (old_jar("foo"), new_jar("foo"));
    std::fs::write(env.mods.join("foo-1.0.jar.disabled"), &old).unwrap();
    env.serve("/dl/foo-2.0.jar", &new);
    let mut app = env.app();
    mr_available(
        &mut app,
        "foo",
        &env.url("/dl/foo-2.0.jar"),
        "foo-2.0.jar",
        Some(sha(&new)),
    );
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    drive(&mut app, eff, &env.cfg()).await;
    keys(&mut app, "u");
    assert_eq!(env.mods_files(), ["foo-1.0.jar.disabled"]);
    keys(&mut app, "<C-r>");
    assert_eq!(env.mods_files(), ["foo-2.0.jar.disabled"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn old_file_deleted_externally_before_update_is_a_clean_failure() {
    let (env, mut app, _old, _new) = one_mod().await;
    std::fs::remove_file(env.mods.join("foo-1.0.jar")).unwrap();
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    drive(&mut app, eff, &env.cfg()).await;
    assert!(!app.updating);
    env.no_part();
    let _ = render(&mut app, 100, 10);
}

#[tokio::test(flavor = "multi_thread")]
async fn available_without_update_info_does_not_panic_or_prompt_wrongly() {
    let env = Env::new().await;
    std::fs::write(env.mods.join("foo-1.0.jar"), old_jar("foo")).unwrap();
    let mut app = env.app();
    status_msg(
        &mut app,
        "foo",
        UpdateStatus::Available {
            source: Source::Modrinth,
            latest: "2".into(),
        },
        None,
    );
    let eff = keys(&mut app, "U");
    assert!(eff.is_empty());
    if prompt(&app).is_some() {
        let eff = keys(&mut app, "y");
        assert!(eff.is_empty() || has_start_update(&eff));
    }
    assert_eq!(env.mods_files(), ["foo-1.0.jar"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn visual_range_counts_only_available_rows() {
    let env = Env::new().await;
    std::fs::write(env.mods.join("a.jar"), old_jar("a")).unwrap();
    std::fs::write(env.mods.join("b.jar"), old_jar("b")).unwrap();
    let new = new_jar("b");
    env.serve("/dl/b2.jar", &new);
    let mut app = env.app();
    status_msg(
        &mut app,
        "a",
        UpdateStatus::UpToDate(Source::Modrinth),
        None,
    );
    mr_available(
        &mut app,
        "b",
        &env.url("/dl/b2.jar"),
        "b2.jar",
        Some(sha(&new)),
    );
    keys(&mut app, "VjU");
    assert_eq!(
        prompt(&app).as_deref(),
        Some("1件を更新します。よろしいですか? (y/n)")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn client_only_and_status_survive_toggle_and_filter_views() {
    let env = Env::new().await;
    std::fs::write(env.mods.join("foo.jar"), old_jar("foo")).unwrap();
    let mut app = env.app();
    let s = entry(&app, "foo").sha1.clone();
    let generation = app.generation;
    app.handle_event(AppEvent::Check {
        generation,
        msg: CheckMsg::Project {
            sha1: s,
            info: mcmods_tui::api::ProjectInfo {
                id: "P".into(),
                slug: "foo".into(),
                title: "Foo".into(),
            },
            client_only: true,
        },
    });
    assert!(entry(&app, "foo").client_only);
    keys(&mut app, ":filter client<CR>");
    assert_eq!(visible_names(&app), ["foo"]);
    keys(&mut app, " ");
    assert!(
        entry(&app, "foo").client_only,
        "Modrinth-derived client-only flag survives a rename"
    );
    assert_eq!(visible_names(&app), ["foo"]);
    keys(&mut app, "u");
    assert_eq!(visible_names(&app), ["foo"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn pending_confirm_swallows_other_keys() {
    let (env, mut app, old, _new) = one_mod().await;
    keys(&mut app, "U");
    assert!(prompt(&app).is_some());
    for k in ["j", " ", "x", "q", ":", "F", "s"] {
        let eff = keys(&mut app, k);
        assert!(!has_start_update(&eff), "{k}");
        assert!(
            prompt(&app).is_some(),
            "key {k} must neither confirm nor dismiss"
        );
    }
    assert!(!app.should_quit);
    assert_eq!(std::fs::read(env.mods.join("foo-1.0.jar")).unwrap(), old);
    keys(&mut app, "n");
    assert!(prompt(&app).is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn quit_requested_during_update_still_lets_the_update_finish_consistently() {
    // The event loop (main) is responsible for waiting; the app must at least stay consistent
    // when the quit key arrives mid-update and the remaining results are still delivered.
    let (env, mut app, old, new) = one_mod().await;
    keys(&mut app, "U");
    let eff = keys(&mut app, "y");
    keys(&mut app, "q");
    drive(&mut app, eff, &env.cfg()).await;
    assert_eq!(env.mods_files(), ["foo-2.0.jar"]);
    assert_eq!(env.count_content(&old), 1);
    assert_eq!(env.count_content(&new), 1);
    env.no_part();
}
