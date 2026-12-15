//! Black-box tests: what `run_check` emits for the v2 features (update info, client-only).
mod common;

use common::*;
use mcmods_tui::api::{
    CheckConfig, CheckItem, CheckMsg, DownloadFile, Source, UpdateInfo, UpdateStatus, run_check,
};
use mcmods_tui::mods::Loader;
use serde_json::{Value, json};
use std::sync::Mutex;

fn version(id: &str, pid: &str, num: &str, files: Value, deps: Value) -> Value {
    json!({"id": id, "project_id": pid, "name": num, "version_number": num,
           "game_versions": ["1.20.1"], "loaders": ["fabric"],
           "date_published": if num.starts_with('2') { "2024-01-01T00:00:00Z" } else { "2023-01-01T00:00:00Z" }, "files": files, "dependencies": deps})
}

fn file(url: &str, name: &str, primary: bool, sha1: &str) -> Value {
    json!({"url": url, "filename": name, "primary": primary, "hashes": {"sha1": sha1}})
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

struct Setup {
    /// (old sha1, old version, latest version, project json)
    mods: Vec<(String, Value, Value, Value)>,
    projects_status: u16,
}

fn handler(st: Setup) -> impl Fn(&Recorded) -> (u16, String) + Send + Sync + 'static {
    move |r: &Recorded| {
        if r.path.starts_with("/v2/projects") {
            if st.projects_status != 200 {
                return (st.projects_status, "{}".into());
            }
            let q = r.path.split_once("ids=").map(|x| x.1).unwrap_or("");
            let ids: Vec<String> = serde_json::from_str(&percent_decode(q)).unwrap_or_default();
            let arr: Vec<Value> = st
                .mods
                .iter()
                .map(|m| m.3.clone())
                .filter(|p| ids.iter().any(|i| p["id"] == *i))
                .collect();
            return (200, Value::Array(arr).to_string());
        }
        let body: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
        let hashes: Vec<String> = body["hashes"]
            .as_array()
            .map(|a| a.iter().map(|h| h.as_str().unwrap().to_string()).collect())
            .unwrap_or_default();
        let mut out = serde_json::Map::new();
        for h in hashes {
            if let Some(m) = st.mods.iter().find(|m| m.0 == h) {
                match r.path.as_str() {
                    "/v2/version_files" => out.insert(h, m.1.clone()),
                    "/v2/version_files/update" => out.insert(h, m.2.clone()),
                    _ => return (404, "{}".into()),
                };
            }
        }
        (200, Value::Object(out).to_string())
    }
}

fn cfg(base: &str) -> CheckConfig {
    CheckConfig {
        mc_version: Some("1.20.1".into()),
        loader: Some(Loader::Fabric),
        curseforge_key: None,
        modrinth_base: base.into(),
        curseforge_base: base.into(),
    }
}

async fn run(c: &CheckConfig, shas: &[&str]) -> Vec<CheckMsg> {
    let items: Vec<CheckItem> = shas
        .iter()
        .enumerate()
        .map(|(i, s)| CheckItem {
            sha1: s.to_string(),
            fingerprint: i as u32,
            loader: Some(Loader::Fabric),
        })
        .collect();
    let store = Mutex::new(Vec::new());
    let emit = |m: CheckMsg| store.lock().unwrap().push(m);
    tokio::time::timeout(
        std::time::Duration::from_secs(30),
        run_check(c, items, &emit),
    )
    .await
    .expect("hung");
    store.into_inner().unwrap()
}

fn project(id: &str, server: &str, client: &str) -> Value {
    json!({"id": id, "slug": format!("slug-{id}"), "title": format!("Title {id}"),
           "client_side": client, "server_side": server, "project_type": "mod"})
}

fn update_of(msgs: &[CheckMsg], sha: &str) -> Option<UpdateInfo> {
    msgs.iter().find_map(|m| match m {
        CheckMsg::Update(s, i) if s == sha => Some(i.clone()),
        _ => None,
    })
}

#[tokio::test]
async fn primary_file_and_dependencies_are_reported() {
    let files = json!([
        file("http://x/sources.jar", "m-2.0-sources.jar", false, "s1"),
        file("http://x/m-2.0.jar", "m-2.0.jar", true, "s2"),
    ]);
    let deps = json!([
        {"project_id": "DEP", "dependency_type": "required"},
        {"project_id": "OPT", "dependency_type": "optional"},
        {"project_id": null, "dependency_type": "required"}
    ]);
    let srv = spawn_mock(handler(Setup {
        mods: vec![(
            "h1".into(),
            version("v1", "P1", "1.0", json!([]), json!([])),
            version("v2", "P1", "2.0", files, deps),
            project("P1", "required", "required"),
        )],
        projects_status: 200,
    }))
    .await;
    let msgs = run(&cfg(&srv.base), &["h1"]).await;
    assert!(matches!(msgs.last(), Some(CheckMsg::Done)), "{msgs:?}");
    assert!(msgs.iter().any(|m| matches!(m, CheckMsg::Status(s, UpdateStatus::Available { source: Source::Modrinth, .. }) if s == "h1")), "{msgs:?}");
    match update_of(&msgs, "h1").expect("CheckMsg::Update") {
        UpdateInfo::Modrinth {
            version_id,
            file,
            dependencies,
        } => {
            assert_eq!(version_id, "v2");
            assert_eq!(
                file,
                Some(DownloadFile {
                    url: "http://x/m-2.0.jar".into(),
                    filename: "m-2.0.jar".into(),
                    sha1: Some("s2".into())
                })
            );
            assert!(
                dependencies.contains(&("DEP".to_string(), "required".to_string())),
                "{dependencies:?}"
            );
            assert!(
                !dependencies.iter().any(|d| d.0.is_empty() || d.0 == "null"),
                "{dependencies:?}"
            );
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn first_file_is_used_when_none_is_primary() {
    let files = json!([
        file("http://x/a.jar", "a.jar", false, "sa"),
        file("http://x/b.jar", "b.jar", false, "sb"),
    ]);
    let srv = spawn_mock(handler(Setup {
        mods: vec![(
            "h1".into(),
            version("v1", "P1", "1.0", json!([]), json!([])),
            version("v2", "P1", "2.0", files, json!([])),
            project("P1", "required", "required"),
        )],
        projects_status: 200,
    }))
    .await;
    let msgs = run(&cfg(&srv.base), &["h1"]).await;
    match update_of(&msgs, "h1").expect("update info") {
        UpdateInfo::Modrinth { file, .. } => assert_eq!(file.unwrap().filename, "a.jar"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn client_only_comes_from_server_side_unsupported_in_one_batched_call() {
    let mods = [
        ("h1", "P1", project("P1", "unsupported", "required")),
        ("h2", "P2", project("P2", "required", "required")),
        ("h3", "P3", project("P3", "optional", "unsupported")),
    ];
    let srv = spawn_mock(handler(Setup {
        mods: mods
            .iter()
            .map(|(h, p, pj)| {
                (
                    h.to_string(),
                    version(&format!("o{p}"), p, "1.0", json!([]), json!([])),
                    version(&format!("n{p}"), p, "1.0", json!([]), json!([])),
                    pj.clone(),
                )
            })
            .collect(),
        projects_status: 200,
    }))
    .await;
    let msgs = run(&cfg(&srv.base), &["h1", "h2", "h3"]).await;
    let client = |sha: &str| {
        msgs.iter().find_map(|m| match m {
            CheckMsg::Project {
                sha1,
                client_only,
                info,
            } if sha1 == sha => Some((*client_only, info.title.clone())),
            _ => None,
        })
    };
    assert_eq!(client("h1"), Some((true, "Title P1".into())), "{msgs:?}");
    assert_eq!(client("h2"), Some((false, "Title P2".into())));
    assert_eq!(
        client("h3"),
        Some((false, "Title P3".into())),
        "server_side != unsupported means not client-only"
    );
    let reqs: Vec<_> = srv
        .all()
        .into_iter()
        .filter(|r| r.path.starts_with("/v2/projects"))
        .collect();
    assert_eq!(
        reqs.len(),
        1,
        "projects are fetched in one batch: {:?}",
        reqs.iter().map(|r| &r.path).collect::<Vec<_>>()
    );
    assert_eq!(reqs[0].method, "GET");
    let q = reqs[0].path.split_once("?ids=").expect("ids query").1;
    assert!(
        !q.contains('[') && !q.contains('"'),
        "JSON must be URL-encoded: {q}"
    );
    let mut ids: Vec<String> = serde_json::from_str(&percent_decode(q)).expect("JSON array of ids");
    ids.sort();
    assert_eq!(ids, ["P1", "P2", "P3"]);
}

#[tokio::test]
async fn projects_failure_is_not_fatal() {
    for status in [404u16, 500] {
        let srv = spawn_mock(handler(Setup {
            mods: vec![(
                "h1".into(),
                version("v1", "P1", "1.0", json!([]), json!([])),
                version(
                    "v2",
                    "P1",
                    "2.0",
                    json!([file("http://x/a.jar", "a.jar", true, "sa")]),
                    json!([]),
                ),
                project("P1", "unsupported", "required"),
            )],
            projects_status: status,
        }))
        .await;
        let msgs = run(&cfg(&srv.base), &["h1"]).await;
        assert!(
            matches!(msgs.last(), Some(CheckMsg::Done)),
            "{status}: {msgs:?}"
        );
        assert!(
            msgs.iter().any(
                |m| matches!(m, CheckMsg::Status(s, UpdateStatus::Available { .. }) if s == "h1")
            ),
            "{status}: update status must survive a failing /v2/projects: {msgs:?}"
        );
        assert!(update_of(&msgs, "h1").is_some(), "{status}");
        assert!(
            !msgs.iter().any(|m| matches!(
                m,
                CheckMsg::Project {
                    client_only: true,
                    ..
                }
            )),
            "{status}"
        );
    }
}
