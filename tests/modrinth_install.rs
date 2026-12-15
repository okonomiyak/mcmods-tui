mod shellkit;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};

use mcsrv_tui::api::ProjectInfo;
use mcsrv_tui::mods::Loader;
use mcsrv_tui::shell::Shell;
use mcsrv_tui::tabs::TabId;
use sha1::{Digest, Sha1};
use shellkit::*;

type Log = Arc<Mutex<Vec<String>>>;

/// A thread-based mock: `route(path, base)` returns `(status, body bytes)`.
fn mock(route: impl Fn(&str, &str) -> (u16, Vec<u8>) + Send + Sync + 'static) -> (String, Log) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let log: Log = Arc::new(Mutex::new(Vec::new()));
    let (seen, b) = (log.clone(), base.clone());
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { break };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = s.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let head = String::from_utf8_lossy(&buf).to_string();
            let path = head
                .lines()
                .next()
                .unwrap_or("")
                .split(' ')
                .nth(1)
                .unwrap_or("")
                .to_string();
            seen.lock().unwrap().push(path.clone());
            let (code, body) = route(&path, &b);
            let head = format!(
                "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(&body);
        }
    });
    (base, log)
}

fn sha1_of(b: &[u8]) -> String {
    hex::encode(Sha1::digest(b))
}

fn jar(id: &str, ver: &str) -> Vec<u8> {
    mcsrv_tui::mods::testutil::fabric_jar(id, id, ver)
}

fn version_json(
    base: &str,
    id: &str,
    num: &str,
    file: &str,
    bytes: &[u8],
    gv: &str,
    deps: &str,
) -> String {
    format!(
        r#"{{"id":"{id}","version_number":"{num}","version_type":"release","date_published":"2024-03-04T00:00:00Z","downloads":5,"game_versions":["{gv}"],"loaders":["fabric"],"dependencies":{deps},"files":[{{"url":"{base}/files/{file}","filename":"{file}","primary":true,"hashes":{{"sha1":"{}"}}}}]}}"#,
        sha1_of(bytes)
    )
}

const HIT: &str = r#"{"hits":[{"project_id":"P1","slug":"mod-1","title":"Mod One","author":"a","project_type":"mod","downloads":1,"follows":1,"client_side":"optional","server_side":"required","date_modified":"2024-05-01T00:00:00Z"}],"total_hits":1}"#;

fn project(id: &str, title: &str) -> String {
    format!(
        r#"{{"id":"{id}","slug":"{id}-s","project_type":"mod","title":"{title}","description":"d","body":"b"}}"#
    )
}

/// Server with fabric 1.20.1 and (optionally) an installed jar `old.jar` identified as P1.
fn setup(api: &str, installed: bool) -> (tempfile::TempDir, Shell) {
    let d = fake_server();
    if installed {
        std::fs::write(d.path().join("mods/old.jar"), jar("old", "1.0.0")).unwrap();
    }
    let mut sh = server_shell(d.path());
    sh.mods.hint_mc = Some("1.20.1".into());
    sh.mods.hint_loader = Some(Loader::Fabric);
    sh.modrinth.base = api.into();
    sh.modrinth.offline = false;
    if installed {
        assert!(!sh.mods.entries.is_empty());
        sh.mods.entries[0].project = Some(ProjectInfo {
            id: "P1".into(),
            slug: "mod-1".into(),
            title: "Mod One".into(),
        });
    }
    (d, sh)
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn prompt(sh: &Shell) -> String {
    sh.modrinth.confirm_text().unwrap_or_default()
}

fn to_modrinth(sh: &mut Shell) {
    let i = sh.tabs.iter().position(|t| *t == TabId::Modrinth).unwrap();
    sk(sh, &format!("{}gt", i + 1));
}

fn search_a(sh: &mut Shell) {
    sk(sh, "i");
    sk(sh, "a");
    sk(sh, "<CR>");
}

#[test]
fn jump_from_an_identified_mod_opens_its_detail() {
    let new = jar("m", "2.0.0");
    let n2 = new.clone();
    let (api, log) = mock(move |p, b| {
        let body = if p.starts_with("/v2/search") {
            HIT.to_string()
        } else if p.starts_with("/v2/project/P1/version") {
            format!(
                "[{}]",
                version_json(b, "v2", "2.0.0", "m-2.0.0.jar", &n2, "1.20.1", "[]")
            )
        } else if p.starts_with("/v2/project/P1") {
            project("P1", "Mod One")
        } else {
            "{}".into()
        };
        (200, body.into_bytes())
    });
    let _ = new;
    let (_d, mut sh) = setup(&api, true);
    sk(&mut sh, "gt"); // MOD tab
    assert_eq!(sh.active_tab(), TabId::Mods);
    sk(&mut sh, "gm");
    assert_eq!(sh.active_tab(), TabId::Modrinth);
    let d = sh.modrinth.detail.as_ref().expect("detail is open");
    assert_eq!(d.id, "P1");
    let reqs = log.lock().unwrap().clone();
    assert!(reqs.iter().any(|p| p == "/v2/project/P1"), "{reqs:?}");
    assert!(
        reqs.iter()
            .any(|p| p.starts_with("/v2/project/P1/version?loaders=")),
        "{reqs:?}"
    );
    // Esc returns to the Modrinth list, not to the MOD tab
    sk(&mut sh, "<Esc>");
    assert_eq!(sh.active_tab(), TabId::Modrinth);
    assert!(sh.modrinth.detail.is_none());
    assert_eq!(
        sh.modrinth.hits.len(),
        1,
        "the list is loaded when going back"
    );
}

#[test]
fn jump_from_an_unidentified_mod_searches_by_name() {
    let (api, log) = mock(|_, _| (200, HIT.as_bytes().to_vec()));
    let (_d, mut sh) = setup(&api, true);
    sh.mods.entries[0].project = None;
    let name = sh.mods.entries[0].name.clone();
    sk(&mut sh, "gt");
    sk(&mut sh, "gm");
    assert_eq!(sh.active_tab(), TabId::Modrinth);
    assert!(sh.modrinth.detail.is_none());
    assert_eq!(sh.modrinth.query, name);
    let reqs = log.lock().unwrap().clone();
    assert!(
        reqs.iter().any(|p| p.starts_with("/v2/search?query=")),
        "{reqs:?}"
    );
    assert!(msg(&sh).contains("識別できていない"), "{}", msg(&sh));
}

fn install_mock(bytes: Vec<u8>, deps: &'static str, served: Vec<u8>) -> (String, Log) {
    mock(move |p, b| {
        if p.starts_with("/v2/search") {
            (200, HIT.as_bytes().to_vec())
        } else if p.starts_with("/v2/project/P1/version") {
            let v = version_json(
                b,
                "v2",
                "2.0.0",
                "mod-one-2.0.0.jar",
                &bytes,
                "1.20.1",
                deps,
            );
            (200, format!("[{v}]").into_bytes())
        } else if p == "/v2/project/P1" {
            (200, project("P1", "Mod One").into_bytes())
        } else if p == "/v2/project/DEP" {
            (200, project("DEP", "Dep Lib").into_bytes())
        } else if p.starts_with("/v2/project/DEP/version") {
            let dep = jar("dep", "1.5.0");
            let v = version_json(b, "d1", "1.5.0", "dep-1.5.0.jar", &dep, "1.20.1", "[]");
            (200, format!("[{v}]").into_bytes())
        } else if p == "/files/mod-one-2.0.0.jar" {
            (200, served.clone())
        } else if p == "/files/dep-1.5.0.jar" {
            (200, jar("dep", "1.5.0"))
        } else {
            (404, b"{}".to_vec())
        }
    })
}

#[test]
fn install_a_new_jar_from_the_list() {
    let bytes = jar("m", "2.0.0");
    let (api, _log) = install_mock(bytes.clone(), "[]", bytes.clone());
    let (d, mut sh) = setup(&api, false);
    to_modrinth(&mut sh);
    search_a(&mut sh);
    sk(&mut sh, "I");
    let prompt = prompt(&sh);
    assert!(
        prompt.contains("mod-one-2.0.0.jar")
            && prompt.contains("2.0.0")
            && prompt.contains("(y/n)"),
        "{prompt}"
    );
    assert!(prompt.contains("mods"), "{prompt}");
    assert!(!prompt.contains("置き換え"), "{prompt}");
    assert!(
        names(&d.path().join("mods")).is_empty(),
        "nothing is written before confirming"
    );
    sk(&mut sh, "y");
    assert_eq!(names(&d.path().join("mods")), ["mod-one-2.0.0.jar"]);
    assert_eq!(
        std::fs::read(d.path().join("mods/mod-one-2.0.0.jar")).unwrap(),
        bytes
    );
    assert!(msg(&sh).contains("インストールしました"), "{}", msg(&sh));
    assert!(
        sh.mods
            .entries
            .iter()
            .any(|e| e.file_name == "mod-one-2.0.0.jar"),
        "the MOD list is refreshed"
    );
    // the list row is now marked installed
    let s = render(&mut sh, 140, 24);
    assert!(s.contains("導入済み"), "{s}");
}

#[test]
fn cancel_installs_nothing() {
    let bytes = jar("m", "2.0.0");
    let (api, log) = install_mock(bytes.clone(), "[]", bytes);
    let (d, mut sh) = setup(&api, false);
    to_modrinth(&mut sh);
    search_a(&mut sh);
    sk(&mut sh, "I");
    sk(&mut sh, "n");
    assert!(names(&d.path().join("mods")).is_empty());
    assert!(!log.lock().unwrap().iter().any(|p| p.starts_with("/files/")));
}

#[test]
fn replacing_an_installed_jar_backs_up_the_old_one() {
    let bytes = jar("m", "2.0.0");
    let (api, _log) = install_mock(bytes.clone(), "[]", bytes.clone());
    let (d, mut sh) = setup(&api, true);
    to_modrinth(&mut sh);
    search_a(&mut sh);
    sk(&mut sh, "<CR>");
    sk(&mut sh, "I");
    let prompt = prompt(&sh);
    assert!(
        prompt.contains("置き換え") && prompt.contains("old.jar") && prompt.contains("mods_backup"),
        "{prompt}"
    );
    sk(&mut sh, "y");
    assert_eq!(names(&d.path().join("mods")), ["mod-one-2.0.0.jar"]);
    let backups = names(&d.path().join("mods_backup"));
    assert_eq!(backups.len(), 1, "{backups:?}");
    assert_eq!(
        names(&d.path().join("mods_backup").join(&backups[0])),
        ["old.jar"]
    );
}

#[test]
fn a_disabled_jar_stays_disabled_when_replaced() {
    let bytes = jar("m", "2.0.0");
    let (api, _log) = install_mock(bytes.clone(), "[]", bytes);
    let (d, mut sh) = setup(&api, true);
    // disable the installed jar and rescan
    let from = d.path().join("mods/old.jar");
    std::fs::rename(&from, d.path().join("mods/old.jar.disabled")).unwrap();
    sh.mods.entries[0].path = d.path().join("mods/old.jar.disabled");
    sh.mods.entries[0].enabled = false;
    to_modrinth(&mut sh);
    search_a(&mut sh);
    sk(&mut sh, "I");
    assert!(prompt(&sh).contains("無効のまま"), "{}", prompt(&sh));
    sk(&mut sh, "y");
    assert_eq!(
        names(&d.path().join("mods")),
        ["mod-one-2.0.0.jar.disabled"]
    );
}

#[test]
fn a_hash_mismatch_changes_nothing() {
    let good = jar("m", "2.0.0");
    let (api, _log) = install_mock(good, "[]", b"tampered".to_vec());
    let (d, mut sh) = setup(&api, true);
    to_modrinth(&mut sh);
    search_a(&mut sh);
    sk(&mut sh, "I");
    sk(&mut sh, "y");
    assert_eq!(
        names(&d.path().join("mods")),
        ["old.jar"],
        "old jar untouched, no .part left"
    );
    assert!(
        !d.path().join("mods_backup").exists() || names(&d.path().join("mods_backup")).is_empty()
    );
    assert!(
        msg(&sh).contains("失敗") || msg(&sh).to_lowercase().contains("sha1"),
        "{}",
        msg(&sh)
    );
}

#[test]
fn required_dependencies_are_installed_alongside() {
    let bytes = jar("m", "2.0.0");
    let (api, _log) = install_mock(
        bytes.clone(),
        r#"[{"project_id":"DEP","dependency_type":"required"},{"project_id":"OPT","dependency_type":"optional"}]"#,
        bytes,
    );
    let (d, mut sh) = setup(&api, false);
    to_modrinth(&mut sh);
    search_a(&mut sh);
    sk(&mut sh, "I");
    let prompt = prompt(&sh);
    assert!(
        prompt.contains("Dep Lib") && prompt.contains("1.5.0"),
        "{prompt}"
    );
    assert!(!prompt.contains("OPT"), "{prompt}");
    sk(&mut sh, "y");
    assert_eq!(
        names(&d.path().join("mods")),
        ["dep-1.5.0.jar", "mod-one-2.0.0.jar"]
    );
}

#[test]
fn an_incompatible_selection_only_warns() {
    let bytes = jar("m", "2.0.0");
    let b2 = bytes.clone();
    let (api, _log) = mock(move |p, b| {
        if p.starts_with("/v2/search") {
            (200, HIT.as_bytes().to_vec())
        } else if p.starts_with("/v2/project/P1/version") {
            let v = version_json(b, "v2", "2.0.0", "old-mc.jar", &b2, "1.19.2", "[]");
            (200, format!("[{v}]").into_bytes())
        } else if p == "/v2/project/P1" {
            (200, project("P1", "Mod One").into_bytes())
        } else {
            (200, b2.clone())
        }
    });
    let (d, mut sh) = setup(&api, false);
    to_modrinth(&mut sh);
    search_a(&mut sh);
    sk(&mut sh, "<CR>");
    sk(&mut sh, "F"); // all versions
    sk(&mut sh, "I");
    assert!(prompt(&sh).contains("非対応"), "{}", prompt(&sh));
    sk(&mut sh, "y");
    assert_eq!(names(&d.path().join("mods")), ["old-mc.jar"]);
}

#[test]
fn offline_refuses_to_install() {
    let (api, log) = mock(|_, _| (200, HIT.as_bytes().to_vec()));
    let (_d, mut sh) = setup(&api, false);
    sh.modrinth.offline = true;
    to_modrinth(&mut sh);
    search_a(&mut sh);
    let before = log.lock().unwrap().len();
    sk(&mut sh, "I");
    assert!(msg(&sh).contains("--offline"), "{}", msg(&sh));
    assert_eq!(log.lock().unwrap().len(), before);
}
