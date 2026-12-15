mod shellkit;

use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use mcsrv_tui::server::worlds::*;
use mcsrv_tui::tabs::TabId;
use serde::Serialize;
use shellkit::*;

// ---------- level.dat ----------

#[derive(Serialize)]
struct Ver {
    #[serde(rename = "Name")]
    name: String,
}
#[derive(Serialize)]
struct Data {
    #[serde(rename = "LevelName")]
    level_name: String,
    #[serde(rename = "LastPlayed")]
    last_played: i64,
    #[serde(rename = "Version")]
    version: Ver,
}
#[derive(Serialize)]
struct Root {
    #[serde(rename = "Data")]
    data: Data,
}

fn level_dat(name: &str, played: i64, ver: &str) -> Vec<u8> {
    let nbt = fastnbt::to_bytes(&Root {
        data: Data {
            level_name: name.into(),
            last_played: played,
            version: Ver { name: ver.into() },
        },
    })
    .unwrap();
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(&nbt).unwrap();
    e.finish().unwrap()
}

fn put(dir: &Path, rel: &str, bytes: &[u8]) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

#[test]
fn level_dat_fields_are_parsed() {
    let l = parse_level_dat(&level_dat("My World", 1_700_000_000_000, "1.21.4")).unwrap();
    assert_eq!(l.level_name.as_deref(), Some("My World"));
    assert_eq!(l.last_played_ms, Some(1_700_000_000_000));
    assert_eq!(l.version.as_deref(), Some("1.21.4"));
}

#[test]
fn broken_level_dat_never_panics() {
    assert!(parse_level_dat(b"").is_none());
    assert!(parse_level_dat(b"not gzip, not nbt").is_none());
    let d = level_dat("x", 1, "1");
    assert!(parse_level_dat(&d[..d.len() / 2]).is_none());
    // valid NBT without the fields we want parses to empty values
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(&fastnbt::to_bytes(&std::collections::HashMap::<String, i32>::new()).unwrap())
        .unwrap();
    let l = parse_level_dat(&e.finish().unwrap()).unwrap_or_default();
    assert_eq!(l.level_name, None);
    let t = tempfile::tempdir().unwrap();
    assert!(read_level_dat(&t.path().join("missing.dat")).is_none());
}

#[test]
fn worlds_are_found() {
    let t = tempfile::tempdir().unwrap();
    for w in ["world", "world_nether", "world_the_end", "creative"] {
        put(
            t.path(),
            &format!("{w}/level.dat"),
            &level_dat(w, 1, "1.21"),
        );
    }
    put(t.path(), "other/readme.txt", b"x"); // no level.dat: not a world
    put(t.path(), ".hidden/level.dat", b"x");
    put(t.path(), "broken/level.dat", b"garbage");
    let w = find_worlds(t.path(), "world");
    let names: Vec<_> = w.iter().map(|w| w.dir_name.as_str()).collect();
    assert_eq!(
        names,
        [
            "world",
            "world_nether",
            "world_the_end",
            "broken",
            "creative"
        ]
    );
    assert!(w[0].main && !w[1].main);
    assert_eq!(
        w[0].level.as_ref().unwrap().level_name.as_deref(),
        Some("world")
    );
    let broken = w.iter().find(|w| w.dir_name == "broken").unwrap();
    assert!(
        broken.has_level_dat && broken.level.is_none(),
        "shows 不明, no panic"
    );
    // main world without level.dat is still listed
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir(t.path().join("world")).unwrap();
    assert_eq!(find_worlds(t.path(), "world").len(), 1);
}

// ---------- backup ----------

fn make_server() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    put(d, "world/level.dat", &level_dat("world", 1, "1.21"));
    put(d, "world/region/r.0.0.mca", b"overworld-region");
    put(d, "world/session.lock", b"lock");
    put(d, "world/datapacks/pack/pack.mcmeta", b"{}");
    std::fs::create_dir_all(d.join("world/empty-dir")).unwrap();
    put(d, "world_nether/DIM-1/region/r.0.0.mca", b"nether");
    put(d, "world_the_end/DIM1/region/r.0.0.mca", b"end");
    put(d, "unrelated/file.txt", b"nope");
    put(d, "server.properties", b"level-name=world\n");
    t
}

fn zip_names(p: &Path) -> BTreeSet<String> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(p).unwrap()).unwrap();
    (0..z.len())
        .map(|i| z.by_index(i).unwrap().name().unwrap().into_owned())
        .collect()
}

#[test]
fn backup_contains_the_three_dirs_without_session_lock() {
    let t = make_server();
    let flag = AtomicBool::new(false);
    let last = std::cell::Cell::new(Progress::default());
    let p = create_backup(t.path(), "world", "20240101-120000", &flag, &|p| {
        last.set(p)
    })
    .unwrap();
    assert_eq!(p, t.path().join("backups/world-20240101-120000.zip"));
    let names = zip_names(&p);
    for n in [
        "world/level.dat",
        "world/region/r.0.0.mca",
        "world/datapacks/pack/pack.mcmeta",
        "world_nether/DIM-1/region/r.0.0.mca",
        "world_the_end/DIM1/region/r.0.0.mca",
        "world/empty-dir/",
    ] {
        assert!(names.contains(n), "{n} in {names:?}");
    }
    assert!(!names.iter().any(|n| n.contains("session.lock")));
    assert!(!names.iter().any(|n| n.starts_with("unrelated")));
    let l = last.get();
    assert_eq!(l.files, l.total_files);
    assert_eq!(l.bytes, l.total_bytes);
    assert!(l.total_files >= 5);
    // no part files left; a second backup in the same second gets another name
    let p2 = create_backup(t.path(), "world", "20240101-120000", &flag, &|_| {}).unwrap();
    assert_ne!(p, p2);
    assert!(p.exists() && p2.exists());
    let parts: Vec<_> = std::fs::read_dir(t.path().join("backups"))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".part")
        })
        .collect();
    assert!(parts.is_empty());
    assert_eq!(list_backups(t.path()).len(), 2);
}

#[test]
fn cancelled_backup_removes_the_part_file() {
    let t = make_server();
    // cancelled before starting
    let flag = AtomicBool::new(true);
    let r = create_backup(t.path(), "world", "s", &flag, &|_| {});
    assert!(matches!(r, Err(OpError::Cancelled)));
    // cancelled midway (from the progress callback)
    let flag = AtomicBool::new(false);
    let r = create_backup(t.path(), "world", "s", &flag, &|p| {
        if p.files >= 2 {
            flag.store(true, Ordering::Relaxed);
        }
    });
    assert!(matches!(r, Err(OpError::Cancelled)));
    let left: Vec<_> = std::fs::read_dir(t.path().join("backups"))
        .map(|rd| rd.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(left.is_empty(), "{left:?}");
    // world untouched
    assert!(t.path().join("world/region/r.0.0.mca").exists());
    // missing world
    let e = tempfile::tempdir().unwrap();
    assert!(matches!(
        create_backup(e.path(), "world", "s", &AtomicBool::new(false), &|_| {}),
        Err(OpError::Failed(_))
    ));
}

#[test]
fn delete_backup_only_removes_zips_inside_backups() {
    let t = make_server();
    let p = create_backup(t.path(), "world", "s", &AtomicBool::new(false), &|_| {}).unwrap();
    assert!(delete_backup(t.path(), &t.path().join("server.properties")).is_err());
    assert!(delete_backup(t.path(), &t.path().join("backups/../server.properties")).is_err());
    assert!(t.path().join("server.properties").exists());
    delete_backup(t.path(), &p).unwrap();
    assert!(!p.exists());
}

// ---------- restore ----------

fn tree(dir: &Path) -> BTreeSet<(String, Vec<u8>)> {
    let mut out = BTreeSet::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let rel = p.strip_prefix(dir).unwrap().to_string_lossy().into_owned();
                out.insert((rel, std::fs::read(&p).unwrap()));
            }
        }
    }
    out
}

#[test]
fn restore_swaps_worlds_and_keeps_the_old_ones() {
    let t = make_server();
    let d = t.path();
    let bk = create_backup(
        d,
        "world",
        "20240101-000000",
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap();
    // the world changes after the backup
    put(d, "world/region/r.0.0.mca", b"CHANGED");
    put(d, "world/new-file", b"new");
    std::fs::remove_dir_all(d.join("world_nether")).unwrap();
    put(d, "world_nether/DIM-1/region/r.0.0.mca", b"nether-changed");
    let before = tree(&d.join("world"));
    let rep = restore_backup(
        d,
        "world",
        &bk,
        "20240202-000000",
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap();
    assert_eq!(
        std::fs::read(d.join("world/region/r.0.0.mca")).unwrap(),
        b"overworld-region"
    );
    assert!(!d.join("world/new-file").exists());
    assert_eq!(
        std::fs::read(d.join("world_nether/DIM-1/region/r.0.0.mca")).unwrap(),
        b"nether"
    );
    // the previous state is preserved next to it
    assert_eq!(
        tree(&d.join("world.before-restore-20240202-000000")),
        before
    );
    assert!(
        d.join("world_nether.before-restore-20240202-000000")
            .is_dir()
    );
    assert_eq!(rep.moved_aside.len(), 3);
    assert_eq!(rep.restored.len(), 3);
    // no temp folder left, unrelated data untouched
    assert!(!d.join(".restore-tmp-20240202-000000").exists());
    assert!(d.join("unrelated/file.txt").exists());
    // a second restore with the same stamp does not overwrite the earlier backup folder
    let rep2 = restore_backup(
        d,
        "world",
        &bk,
        "20240202-000000",
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap();
    assert_eq!(
        rep2.moved_aside[0],
        "world.before-restore-20240202-000000-1"
    );
    assert_eq!(
        tree(&d.join("world.before-restore-20240202-000000")),
        before
    );
}

fn zip_with(path: &Path, files: &[(&str, &[u8])]) {
    let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let o = zip::write::SimpleFileOptions::default();
    for (n, b) in files {
        z.start_file(*n, o).unwrap();
        z.write_all(b).unwrap();
    }
    z.finish().unwrap();
}

#[test]
fn restore_rejects_unsafe_and_unexpected_archives_without_touching_anything() {
    let t = make_server();
    let d = t.path();
    let snapshot = tree(d);
    for (label, files) in [
        (
            "dotdot",
            vec![("world/level.dat", &b"x"[..]), ("../evil.txt", b"x")],
        ),
        (
            "dotdot-inner",
            vec![("world/level.dat", b"x"), ("world/../../evil", b"x")],
        ),
        (
            "absolute",
            vec![("world/level.dat", b"x"), ("/tmp/evil", b"x")],
        ),
        (
            "backslash",
            vec![("world/level.dat", b"x"), ("..\\evil", b"x")],
        ),
        ("no level.dat", vec![("world/region/r", b"x")]),
        (
            "foreign dir",
            vec![("world/level.dat", b"x"), ("unrelated/file.txt", b"x")],
        ),
    ] {
        let z = d.join(format!("bad-{label}.zip"));
        zip_with(&z, &files);
        let r = restore_backup(d, "world", &z, "s", &AtomicBool::new(false), &|_| {});
        assert!(matches!(r, Err(OpError::Failed(_))), "{label}");
        std::fs::remove_file(&z).unwrap();
        assert_eq!(tree(d), snapshot, "{label}: nothing changed");
        assert!(!d.parent().unwrap().join("evil.txt").exists());
        assert!(!d.join(".restore-tmp-s").exists(), "{label}: temp removed");
    }
    // not a zip at all
    let z = d.join("junk.zip");
    std::fs::write(&z, b"junk").unwrap();
    assert!(restore_backup(d, "world", &z, "s", &AtomicBool::new(false), &|_| {}).is_err());
    std::fs::remove_file(&z).unwrap();
    assert_eq!(tree(d), snapshot);
}

#[test]
fn cancelled_restore_leaves_the_world_alone() {
    let t = make_server();
    let d = t.path();
    let bk = create_backup(d, "world", "s", &AtomicBool::new(false), &|_| {}).unwrap();
    let snapshot: BTreeSet<_> = tree(d)
        .into_iter()
        .filter(|(n, _)| !n.starts_with("backups"))
        .collect();
    let flag = AtomicBool::new(false);
    let r = restore_backup(d, "world", &bk, "s2", &flag, &|p| {
        if p.files >= 1 {
            flag.store(true, Ordering::Relaxed);
        }
    });
    assert!(matches!(r, Err(OpError::Cancelled)));
    let now: BTreeSet<_> = tree(d)
        .into_iter()
        .filter(|(n, _)| !n.starts_with("backups"))
        .collect();
    assert_eq!(now, snapshot);
    assert!(!d.join(".restore-tmp-s2").exists());
}

#[test]
fn failed_swap_rolls_everything_back() {
    let t = make_server();
    let d = t.path();
    let snapshot = tree(d);
    // pretend the archive contained `world` and `world_the_end`, but only `world` was extracted:
    // placing the second one fails after the first moved into place.
    let tmp = d.join(".restore-tmp-x");
    put(&tmp, "world/level.dat", b"RESTORED");
    let mut ex = BTreeSet::new();
    ex.insert("world".to_string());
    ex.insert("world_the_end".to_string());
    let allowed = vec![
        "world".to_string(),
        "world_nether".to_string(),
        "world_the_end".to_string(),
    ];
    let r = swap_in(d, &tmp, &allowed, &ex, "x");
    assert!(r.is_err());
    std::fs::remove_dir_all(&tmp).unwrap();
    assert_eq!(tree(d), snapshot, "originals are back in place");
    assert!(!d.join("world.before-restore-x").exists());
}

#[test]
fn safe_rel_rules() {
    assert!(safe_rel("world/level.dat").is_some());
    assert!(safe_rel("world/").is_some());
    assert!(safe_rel("./world/a").is_some());
    for bad in ["", "/abs", "../x", "a/../b", "a\\b", "C:/x", "a/../../b"] {
        assert!(safe_rel(bad).is_none(), "{bad}");
    }
}

// ---------- datapacks ----------

#[test]
fn datapacks_are_listed_with_descriptions_and_toggled() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    put(
        d,
        "world/datapacks/dirpack/pack.mcmeta",
        br#"{"pack":{"description":"A directory pack","pack_format":48}}"#,
    );
    put(
        d,
        "world/datapacks/comp/pack.mcmeta",
        br#"{"pack":{"description":[{"text":"Hello "},{"text":"World"}]}}"#,
    );
    put(d, "world/datapacks/notpack.txt", b"x");
    let mut zbuf = Vec::new();
    {
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(&mut zbuf));
        z.start_file("pack.mcmeta", zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(br#"{"pack":{"description":{"text":"zipped","extra":[{"text":"!"}]}}}"#)
            .unwrap();
        z.finish().unwrap();
    }
    put(d, "world/datapacks.disabled/off.zip", &zbuf);
    let v = list_datapacks(d, "world");
    let names: Vec<_> = v.iter().map(|p| (p.name.as_str(), p.enabled)).collect();
    assert_eq!(
        names,
        [("comp", true), ("dirpack", true), ("off.zip", false)]
    );
    assert_eq!(v[0].description.as_deref(), Some("Hello World"));
    assert_eq!(v[1].description.as_deref(), Some("A directory pack"));
    assert_eq!(v[2].description.as_deref(), Some("zipped!"));

    toggle_datapack(d, "world", &v[1]).unwrap();
    assert!(
        d.join("world/datapacks.disabled/dirpack/pack.mcmeta")
            .exists()
    );
    assert!(!d.join("world/datapacks/dirpack").exists());
    toggle_datapack(d, "world", &v[2]).unwrap();
    assert!(d.join("world/datapacks/off.zip").exists());
    // a name clash is refused and nothing moves
    put(d, "world/datapacks.disabled/comp/x", b"x");
    assert!(toggle_datapack(d, "world", &v[0]).is_err());
    assert!(d.join("world/datapacks/comp/pack.mcmeta").exists());
}

// ---------- the tab ----------

fn shell_for(t: &tempfile::TempDir) -> mcsrv_tui::shell::Shell {
    let mut sh = server_shell(t.path());
    sk(&mut sh, "5gt");
    assert_eq!(sh.active_tab(), TabId::Worlds);
    sh
}

#[test]
fn tab_lists_worlds_and_creates_a_backup_with_b() {
    let t = make_server();
    let mut sh = shell_for(&t);
    let s = render(&mut sh, 140, 30);
    assert!(s.contains("world_nether") && s.contains("ワールド"), "{s}");
    assert!(s.contains("1.21"), "{s}");
    sk(&mut sh, "b");
    assert!(
        msg(&sh).contains("バックアップを作成しました"),
        "{}",
        msg(&sh)
    );
    assert_eq!(sh.worlds.backups.len(), 1);
    let s = render(&mut sh, 140, 30);
    assert!(s.contains("world-"), "{s}");
    sk(&mut sh, ":backup<CR>");
    assert_eq!(sh.worlds.backups.len(), 2);
}

#[test]
fn backup_asks_first_when_the_server_seems_to_be_running() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let t = make_server();
    put(
        t.path(),
        "server.properties",
        format!("server-port={}\n", l.local_addr().unwrap().port()).as_bytes(),
    );
    let mut sh = shell_for(&t);
    sk(&mut sh, "b");
    assert!(render(&mut sh, 160, 20).contains("バックアップが不完全になる可能性があります"));
    sk(&mut sh, "n");
    assert!(list_backups(t.path()).is_empty());
    sk(&mut sh, "by");
    assert_eq!(list_backups(t.path()).len(), 1);
}

#[test]
fn restore_is_refused_while_running_and_asks_otherwise() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let t = make_server();
    let bk = create_backup(
        t.path(),
        "world",
        "20240101-000000",
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap();
    put(t.path(), "world/region/r.0.0.mca", b"CHANGED");
    put(
        t.path(),
        "server.properties",
        format!("server-port={}\n", l.local_addr().unwrap().port()).as_bytes(),
    );
    let mut sh = shell_for(&t);
    sk(&mut sh, "]R"); // backups section
    assert!(msg(&sh).contains("復元できません"), "{}", msg(&sh));
    assert_eq!(
        std::fs::read(t.path().join("world/region/r.0.0.mca")).unwrap(),
        b"CHANGED"
    );
    drop(l);
    put(t.path(), "server.properties", b"server-port=1\n");
    let mut sh = shell_for(&t);
    sk(&mut sh, "]R");
    let s = render(&mut sh, 200, 20);
    assert!(
        s.contains("world を world-20240101-000000.zip の状態に戻します"),
        "{s}"
    );
    assert!(s.contains("before-restore-"), "{s}");
    sk(&mut sh, "n");
    assert_eq!(
        std::fs::read(t.path().join("world/region/r.0.0.mca")).unwrap(),
        b"CHANGED"
    );
    sk(&mut sh, "Ry");
    assert_eq!(
        std::fs::read(t.path().join("world/region/r.0.0.mca")).unwrap(),
        b"overworld-region"
    );
    assert!(msg(&sh).contains("復元しました"), "{}", msg(&sh));
    assert!(bk.exists());
    let aside = std::fs::read_dir(t.path())
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("world.before-restore-")
        })
        .count();
    assert_eq!(aside, 1);
}

#[test]
fn dd_deletes_a_backup_after_confirmation() {
    let t = make_server();
    create_backup(t.path(), "world", "a", &AtomicBool::new(false), &|_| {}).unwrap();
    let mut sh = shell_for(&t);
    sk(&mut sh, "]d");
    assert_eq!(list_backups(t.path()).len(), 1, "single d does nothing");
    sk(&mut sh, "d");
    let s = render(&mut sh, 160, 20);
    assert!(s.contains("完全に削除します"), "{s}");
    sk(&mut sh, "n");
    assert_eq!(list_backups(t.path()).len(), 1);
    sk(&mut sh, "ddy");
    assert!(list_backups(t.path()).is_empty());
}

#[test]
fn datapack_toggle_from_the_tab() {
    let t = make_server();
    let mut sh = shell_for(&t);
    sk(&mut sh, "]]<Space>");
    assert!(msg(&sh).contains("/reload"), "{}", msg(&sh));
    assert!(t.path().join("world/datapacks.disabled/pack").exists());
}

#[test]
fn tab_renders_at_small_sizes_and_with_no_world() {
    let t = make_server();
    let mut sh = shell_for(&t);
    for (w, h) in [(0, 0), (1, 1), (10, 3), (30, 6), (60, 12), (200, 60)] {
        render(&mut sh, w, h);
        sk(&mut sh, "]");
    }
    let e = tempfile::tempdir().unwrap();
    std::fs::create_dir(e.path().join("mods")).unwrap();
    let mut sh = server_shell(e.path());
    sk(&mut sh, "5gt");
    assert!(render(&mut sh, 100, 20).contains("がありません"));
    sk(&mut sh, "bR]Rdd");
}
