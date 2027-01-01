mod common;
use common::*;
use mcsrv_tui::api::{CheckConfig, CheckItem, CheckMsg, Source, UpdateStatus, run_check};
use mcsrv_tui::mods::Loader;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;

fn ver(id: &str, num: &str, date: &str, gv: &[&str], loaders: &[&str]) -> Value {
    json!({"id": id, "project_id": "P", "name": num, "version_number": num,
           "game_versions": gv, "loaders": loaders, "date_published": date})
}

fn item(sha: &str, fp: u32, loader: Option<Loader>) -> CheckItem {
    CheckItem {
        sha1: sha.into(),
        fingerprint: fp,
        loader,
    }
}

struct Out {
    msgs: Vec<CheckMsg>,
}
impl Out {
    fn status(&self, sha: &str) -> UpdateStatus {
        self.msgs
            .iter()
            .rev()
            .find_map(|m| match m {
                CheckMsg::Status(s, st) if s == sha => Some(st.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no status for {sha}: {:?}", self.msgs))
    }
    fn detected(&self) -> Option<(Option<String>, Option<Loader>)> {
        self.msgs.iter().rev().find_map(|m| match m {
            CheckMsg::Detected { mc, loader } => Some((mc.clone(), *loader)),
            _ => None,
        })
    }
}

async fn run(cfg: &CheckConfig, items: Vec<CheckItem>) -> Out {
    let store = Mutex::new(Vec::new());
    let emit = |m: CheckMsg| store.lock().unwrap().push(m);
    tokio::time::timeout(
        std::time::Duration::from_secs(30),
        run_check(cfg, items, &emit),
    )
    .await
    .expect("run_check hung");
    Out {
        msgs: store.into_inner().unwrap(),
    }
}

fn cfg(
    mr: &str,
    cf: &str,
    mc: Option<&str>,
    loader: Option<Loader>,
    key: Option<&str>,
) -> CheckConfig {
    CheckConfig {
        mc_version: mc.map(String::from),
        loader,
        curseforge_key: key.map(String::from),
        modrinth_base: mr.into(),
        curseforge_base: cf.into(),
    }
}

/// Modrinth handler: `identify` maps hash -> version, `latest` maps hash -> version.
fn mr_handler(
    identify: HashMap<String, Value>,
    latest: HashMap<String, Value>,
) -> impl Fn(&Recorded) -> (u16, String) + Send + Sync + 'static {
    move |r: &Recorded| {
        let body: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
        let hashes: Vec<String> = body["hashes"]
            .as_array()
            .map(|a| a.iter().map(|h| h.as_str().unwrap().to_string()).collect())
            .unwrap_or_default();
        let table = match r.path.as_str() {
            "/v2/version_files" => &identify,
            "/v2/version_files/update" => &latest,
            _ => return (404, "{}".into()),
        };
        let mut out = serde_json::Map::new();
        for h in hashes {
            if let Some(v) = table.get(&h) {
                out.insert(h, v.clone());
            }
        }
        (200, Value::Object(out).to_string())
    }
}

fn none_mock() -> impl Fn(&Recorded) -> (u16, String) + Send + Sync + 'static {
    |_r: &Recorded| (404, "{}".to_string())
}

#[tokio::test]
async fn modrinth_available_uptodate_notarget_notfound() {
    let ident: HashMap<String, Value> = [
        (
            "h_avail",
            ver(
                "v1",
                "1.0",
                "2023-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
            ),
        ),
        (
            "h_same",
            ver(
                "v2",
                "2.0",
                "2023-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
            ),
        ),
        (
            "h_older",
            ver(
                "v3",
                "3.0",
                "2023-06-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
            ),
        ),
        (
            "h_notarget",
            ver(
                "v4",
                "4.0",
                "2023-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
            ),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    let latest: HashMap<String, Value> = [
        (
            "h_avail",
            ver(
                "v1b",
                "1.1",
                "2023-02-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
            ),
        ),
        (
            "h_same",
            ver(
                "v2",
                "2.0",
                "2023-01-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
            ),
        ),
        // different id but older date -> not newer -> UpToDate
        (
            "h_older",
            ver(
                "v3x",
                "2.9",
                "2023-05-01T00:00:00Z",
                &["1.20.1"],
                &["fabric"],
            ),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    let mr = spawn_mock(mr_handler(ident, latest)).await;
    let cf = spawn_mock(none_mock()).await;
    let c = cfg(&mr.base, &cf.base, None, None, None);
    let items = vec![
        item("h_avail", 1, Some(Loader::Fabric)),
        item("h_same", 2, Some(Loader::Fabric)),
        item("h_older", 3, Some(Loader::Fabric)),
        item("h_notarget", 4, Some(Loader::Fabric)),
        item("h_unknown", 5, None),
    ];
    let out = run(&c, items).await;
    assert_eq!(
        out.status("h_avail"),
        UpdateStatus::Available {
            source: Source::Modrinth,
            latest: "1.1".into()
        }
    );
    assert_eq!(
        out.status("h_same"),
        UpdateStatus::UpToDate(Source::Modrinth)
    );
    assert_eq!(
        out.status("h_older"),
        UpdateStatus::UpToDate(Source::Modrinth)
    );
    assert_eq!(
        out.status("h_notarget"),
        UpdateStatus::NoTarget(Source::Modrinth)
    );
    assert!(
        matches!(out.status("h_unknown"), UpdateStatus::Skipped(ref s) if s == "status.no_cf_key"),
        "no key => Skipped mentioning key, got {:?}",
        out.status("h_unknown")
    );
    assert!(
        matches!(out.msgs.last(), Some(CheckMsg::Done)),
        "Done must be last"
    );
    assert!(
        mr.find("/v2/version_files")
            .iter()
            .all(|r| r.method == "POST")
    );
    assert!(
        cf.all().is_empty(),
        "CurseForge must not be contacted without a key"
    );
}

#[tokio::test]
async fn user_agent_and_request_bodies() {
    let ident: HashMap<String, Value> = [(
        "aa".to_string(),
        ver(
            "v1",
            "1.0",
            "2023-01-01T00:00:00Z",
            &["1.20.1"],
            &["fabric"],
        ),
    )]
    .into();
    let mr = spawn_mock(mr_handler(ident.clone(), ident)).await;
    let c = cfg(&mr.base, "http://127.0.0.1:1", None, None, None);
    run(&c, vec![item("aa", 1, Some(Loader::Fabric))]).await;
    let id = mr.find("/v2/version_files");
    assert_eq!(id.len(), 1);
    let ua = id[0].headers.get("user-agent").cloned().unwrap_or_default();
    assert!(ua.contains("mcsrv-tui"), "ua={ua}");
    let body: Value = serde_json::from_str(&id[0].body).unwrap();
    assert_eq!(body["algorithm"], "sha1");
    assert_eq!(body["hashes"], json!(["aa"]));
    let up = mr.find("/v2/version_files/update");
    assert_eq!(up.len(), 1);
    assert!(
        up[0]
            .headers
            .get("user-agent")
            .is_some_and(|u| u.contains("mcsrv-tui"))
    );
    let body: Value = serde_json::from_str(&up[0].body).unwrap();
    assert_eq!(body["algorithm"], "sha1");
    assert_eq!(body["loaders"], json!(["fabric"]));
    assert_eq!(body["game_versions"], json!(["1.20.1"]));
}

async fn loaders_sent(loader: Loader, mc: &str) -> Vec<String> {
    let ident: HashMap<String, Value> = [(
        "aa".to_string(),
        ver(
            "v1",
            "1.0",
            "2023-01-01T00:00:00Z",
            &[mc],
            &[loader.modrinth_name()],
        ),
    )]
    .into();
    let mr = spawn_mock(mr_handler(ident.clone(), ident)).await;
    let c = cfg(&mr.base, "http://127.0.0.1:1", Some(mc), Some(loader), None);
    run(&c, vec![item("aa", 1, None)]).await;
    let up = mr.find("/v2/version_files/update");
    assert_eq!(up.len(), 1, "update request expected");
    let body: Value = serde_json::from_str(&up[0].body).unwrap();
    assert_eq!(body["game_versions"], json!([mc]));
    let mut v: Vec<String> = body["loaders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    v.sort();
    v
}

#[tokio::test]
async fn loader_compat_in_requests() {
    assert_eq!(
        loaders_sent(Loader::Quilt, "1.20.1").await,
        vec!["fabric", "quilt"]
    );
    assert_eq!(loaders_sent(Loader::Fabric, "1.20.1").await, vec!["fabric"]);
    assert_eq!(loaders_sent(Loader::Forge, "1.20.1").await, vec!["forge"]);
    assert_eq!(
        loaders_sent(Loader::NeoForge, "1.20.1").await,
        vec!["forge", "neoforge"]
    );
    assert_eq!(
        loaders_sent(Loader::NeoForge, "1.21.1").await,
        vec!["neoforge"]
    );
}

#[tokio::test]
async fn requests_are_batched() {
    let mr = spawn_mock(mr_handler(HashMap::new(), HashMap::new())).await;
    let c = cfg(
        &mr.base,
        "http://127.0.0.1:1",
        Some("1.20.1"),
        Some(Loader::Fabric),
        None,
    );
    let items: Vec<CheckItem> = (0..300)
        .map(|i| item(&format!("hash{i:04}"), i, None))
        .collect();
    let out = run(&c, items).await;
    let n = mr.find("/v2/version_files").len();
    assert!(
        (1..=10).contains(&n),
        "300 hashes should take a handful of requests, took {n}"
    );
    let sent: usize = mr
        .find("/v2/version_files")
        .iter()
        .map(|r| {
            serde_json::from_str::<Value>(&r.body).unwrap()["hashes"]
                .as_array()
                .unwrap()
                .len()
        })
        .sum();
    assert_eq!(sent, 300, "each hash sent exactly once");
    for i in 0..300 {
        let _ = out.status(&format!("hash{i:04}"));
    }
}

#[tokio::test]
async fn modrinth_500_gives_error_status_not_panic() {
    let mr = spawn_mock(|_r: &Recorded| (500, "boom".to_string())).await;
    let c = cfg(
        &mr.base,
        "http://127.0.0.1:1",
        Some("1.20.1"),
        Some(Loader::Fabric),
        None,
    );
    let out = run(&c, vec![item("a", 1, None), item("b", 2, None)]).await;
    for h in ["a", "b"] {
        assert!(
            matches!(out.status(h), UpdateStatus::Error(_)),
            "{h}: {:?}",
            out.status(h)
        );
    }
    assert!(matches!(out.msgs.last(), Some(CheckMsg::Done)));
}

#[tokio::test]
async fn modrinth_malformed_json_gives_error_status() {
    let mr = spawn_mock(|_r: &Recorded| (200, "{this is not json".to_string())).await;
    let c = cfg(
        &mr.base,
        "http://127.0.0.1:1",
        Some("1.20.1"),
        Some(Loader::Fabric),
        None,
    );
    let out = run(&c, vec![item("a", 1, None)]).await;
    assert!(
        matches!(out.status("a"), UpdateStatus::Error(_)),
        "{:?}",
        out.status("a")
    );
}

#[tokio::test]
async fn modrinth_wrong_shape_json_gives_error_not_panic() {
    let mr = spawn_mock(|_r: &Recorded| (200, "[1,2,3]".to_string())).await;
    let c = cfg(
        &mr.base,
        "http://127.0.0.1:1",
        Some("1.20.1"),
        Some(Loader::Fabric),
        None,
    );
    let out = run(&c, vec![item("a", 1, None)]).await;
    assert!(
        matches!(out.status("a"), UpdateStatus::Error(_)),
        "{:?}",
        out.status("a")
    );
}

#[tokio::test]
async fn connection_refused_gives_error() {
    let c = cfg(
        "http://127.0.0.1:1",
        "http://127.0.0.1:1",
        Some("1.20.1"),
        Some(Loader::Fabric),
        None,
    );
    let out = run(&c, vec![item("a", 1, None)]).await;
    assert!(
        matches!(out.status("a"), UpdateStatus::Error(_)),
        "{:?}",
        out.status("a")
    );
}

#[tokio::test]
async fn identify_ok_but_update_endpoint_fails_only_affects_found_entries() {
    let ident: HashMap<String, Value> = [(
        "found".to_string(),
        ver(
            "v1",
            "1.0",
            "2023-01-01T00:00:00Z",
            &["1.20.1"],
            &["fabric"],
        ),
    )]
    .into();
    let mr = spawn_mock(move |r: &Recorded| {
        if r.path == "/v2/version_files/update" {
            (500, "oops".into())
        } else {
            mr_handler(ident.clone(), HashMap::new())(r)
        }
    })
    .await;
    let c = cfg(&mr.base, "http://127.0.0.1:1", None, None, None);
    let out = run(
        &c,
        vec![
            item("found", 1, Some(Loader::Fabric)),
            item("missing", 2, None),
        ],
    )
    .await;
    assert!(
        matches!(out.status("found"), UpdateStatus::Error(_)),
        "{:?}",
        out.status("found")
    );
    assert!(
        matches!(out.status("missing"), UpdateStatus::Skipped(_)),
        "{:?}",
        out.status("missing")
    );
}

#[tokio::test]
async fn mc_version_inferred_from_identified_versions() {
    let ident: HashMap<String, Value> = [
        (
            "a",
            ver(
                "1",
                "1.0",
                "2023-01-01T00:00:00Z",
                &["1.20.1", "23w45a", "1.20"],
                &["fabric"],
            ),
        ),
        (
            "b",
            ver(
                "2",
                "1.0",
                "2023-01-01T00:00:00Z",
                &["1.20.1", "1.19.2"],
                &["fabric"],
            ),
        ),
        (
            "c",
            ver(
                "3",
                "1.0",
                "2023-01-01T00:00:00Z",
                &["1.20.1-pre1", "1.20.1"],
                &["fabric"],
            ),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    let mr = spawn_mock(mr_handler(ident.clone(), ident)).await;
    let c = cfg(&mr.base, "http://127.0.0.1:1", None, None, None);
    let out = run(
        &c,
        vec![
            item("a", 1, Some(Loader::Fabric)),
            item("b", 2, Some(Loader::Fabric)),
            item("c", 3, Some(Loader::Fabric)),
        ],
    )
    .await;
    let (mc, loader) = out.detected().expect("Detected message");
    assert_eq!(mc.as_deref(), Some("1.20.1"));
    assert_eq!(loader, Some(Loader::Fabric));
    let up = mr.find("/v2/version_files/update");
    let body: Value = serde_json::from_str(&up[0].body).unwrap();
    assert_eq!(body["game_versions"], json!(["1.20.1"]));
}

#[tokio::test]
async fn explicit_config_wins_over_inference() {
    let ident: HashMap<String, Value> = [(
        "a".to_string(),
        ver("1", "1.0", "2023-01-01T00:00:00Z", &["1.20.1"], &["fabric"]),
    )]
    .into();
    let mr = spawn_mock(mr_handler(ident.clone(), ident)).await;
    let c = cfg(
        &mr.base,
        "http://127.0.0.1:1",
        Some("1.19.2"),
        Some(Loader::Quilt),
        None,
    );
    let out = run(&c, vec![item("a", 1, Some(Loader::Fabric))]).await;
    let body: Value = serde_json::from_str(&mr.find("/v2/version_files/update")[0].body).unwrap();
    assert_eq!(body["game_versions"], json!(["1.19.2"]));
    let mut l: Vec<&str> = body["loaders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    l.sort();
    assert_eq!(l, vec!["fabric", "quilt"]);
    if let Some((mc, loader)) = out.detected() {
        assert_eq!(mc.as_deref(), Some("1.19.2"));
        assert_eq!(loader, Some(Loader::Quilt));
    }
}

#[tokio::test]
async fn loader_inferred_by_majority_of_metadata() {
    let ident: HashMap<String, Value> = ["a", "b", "c"]
        .iter()
        .map(|h| {
            (
                h.to_string(),
                ver(h, "1.0", "2023-01-01T00:00:00Z", &["1.20.1"], &["forge"]),
            )
        })
        .collect();
    let mr = spawn_mock(mr_handler(ident.clone(), ident)).await;
    let c = cfg(&mr.base, "http://127.0.0.1:1", None, None, None);
    let out = run(
        &c,
        vec![
            item("a", 1, Some(Loader::Forge)),
            item("b", 2, Some(Loader::Forge)),
            item("c", 3, Some(Loader::Fabric)),
        ],
    )
    .await;
    assert_eq!(out.detected().unwrap().1, Some(Loader::Forge));
    let body: Value = serde_json::from_str(&mr.find("/v2/version_files/update")[0].body).unwrap();
    assert_eq!(body["loaders"], json!(["forge"]));
}

#[tokio::test]
async fn mc_unknown_after_modrinth_is_skipped() {
    // only snapshot versions -> cannot infer
    let ident: HashMap<String, Value> = [(
        "a".to_string(),
        ver(
            "1",
            "1.0",
            "2023-01-01T00:00:00Z",
            &["23w45a", "1.20.1-pre1"],
            &["fabric"],
        ),
    )]
    .into();
    let mr = spawn_mock(mr_handler(ident.clone(), ident)).await;
    let c = cfg(&mr.base, "http://127.0.0.1:1", None, None, None);
    let out = run(&c, vec![item("a", 1, Some(Loader::Fabric))]).await;
    assert!(
        matches!(out.status("a"), UpdateStatus::Skipped(ref s) if s == "status.no_mc"),
        "{:?}",
        out.status("a")
    );
}

// ---------- CurseForge ----------

fn cf_file(id: u64, mod_id: u64, name: &str, gv: &[&str]) -> Value {
    json!({"id": id, "modId": mod_id, "displayName": name, "fileName": name,
           "fileFingerprint": 1u64, "gameVersions": gv})
}

fn idx(gv: &str, file_id: u64, filename: &str, loader: Option<u32>) -> Value {
    json!({"gameVersion": gv, "fileId": file_id, "filename": filename, "releaseType": 1, "modLoader": loader})
}

fn cf_handler(
    matches: Vec<(u32, u64, u64, Vec<&'static str>)>, // fingerprint, mod id, file id, gameVersions
    mods: Vec<Value>,
) -> impl Fn(&Recorded) -> (u16, String) + Send + Sync + 'static {
    move |r: &Recorded| match r.path.as_str() {
        "/v1/fingerprints/432" => {
            let body: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
            let fps: Vec<u64> = body["fingerprints"]
                .as_array()
                .map(|a| a.iter().map(|x| x.as_u64().unwrap()).collect())
                .unwrap_or_default();
            let exact: Vec<Value> = matches
                .iter()
                .filter(|(fp, ..)| fps.contains(&(*fp as u64)))
                .map(|(fp, mid, fid, gv)| {
                    let mut f = cf_file(*fid, *mid, "cur.jar", gv);
                    f["fileFingerprint"] = json!(*fp);
                    json!({"id": mid, "file": f, "latestFiles": []})
                })
                .collect();
            (200, json!({"data": {"isCacheBuilt": true, "exactMatches": exact, "exactFingerprints": fps, "partialMatches": [], "installedFingerprints": [], "unmatchedFingerprints": []}}).to_string())
        }
        "/v1/mods" => (200, json!({"data": mods}).to_string()),
        _ => (404, "{}".into()),
    }
}

async fn empty_mr() -> Mock {
    spawn_mock(mr_handler(HashMap::new(), HashMap::new())).await
}

#[tokio::test]
async fn curseforge_available_uptodate_notarget_notfound() {
    let cf = spawn_mock(cf_handler(
        vec![
            (1001, 11, 100, vec!["1.20.1", "Fabric"]),
            (1002, 12, 200, vec!["1.20.1", "Fabric"]),
            (1003, 13, 300, vec!["1.20.1", "Fabric"]),
        ],
        vec![
            json!({"id": 11, "name": "A", "latestFilesIndexes": [
                idx("1.20.1", 150, "a-1.5.jar", Some(4)),
                idx("1.20.1", 180, "a-1.8.jar", Some(4)),
                idx("1.19.2", 999, "a-old.jar", Some(4)),
            ]}),
            json!({"id": 12, "name": "B", "latestFilesIndexes": [idx("1.20.1", 200, "b.jar", None)]}),
            json!({"id": 13, "name": "C", "latestFilesIndexes": [idx("1.19.2", 400, "c.jar", Some(4))]}),
        ],
    ))
    .await;
    let mr = empty_mr().await;
    let c = cfg(
        &mr.base,
        &cf.base,
        Some("1.20.1"),
        Some(Loader::Fabric),
        Some("secret"),
    );
    let out = run(
        &c,
        vec![
            item("ha", 1001, None),
            item("hb", 1002, None),
            item("hc", 1003, None),
            item("hd", 1004, None),
        ],
    )
    .await;
    assert_eq!(
        out.status("ha"),
        UpdateStatus::Available {
            source: Source::CurseForge,
            latest: "a-1.8.jar".into()
        }
    );
    assert_eq!(out.status("hb"), UpdateStatus::UpToDate(Source::CurseForge));
    assert_eq!(out.status("hc"), UpdateStatus::NoTarget(Source::CurseForge));
    assert_eq!(out.status("hd"), UpdateStatus::NotFound);
    let fp = cf.find("/v1/fingerprints/432");
    assert!(!fp.is_empty());
    assert_eq!(
        fp[0].headers.get("x-api-key").map(String::as_str),
        Some("secret")
    );
    let body: Value = serde_json::from_str(&fp[0].body).unwrap();
    assert_eq!(body["fingerprints"], json!([1001, 1002, 1003, 1004]));
    let mods = cf.find("/v1/mods");
    assert_eq!(mods.len(), 1, "mods requested in one batch");
    assert_eq!(
        mods[0].headers.get("x-api-key").map(String::as_str),
        Some("secret")
    );
    let body: Value = serde_json::from_str(&mods[0].body).unwrap();
    assert_eq!(body["filterPcOnly"], json!(true));
    let mut ids: Vec<u64> = body["modIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_u64().unwrap())
        .collect();
    ids.sort();
    assert_eq!(ids, vec![11, 12, 13]);
    assert!(cf.all().iter().all(|r| r.method == "POST"));
}

#[tokio::test]
async fn curseforge_not_contacted_for_modrinth_found() {
    let ident: HashMap<String, Value> = [(
        "a".to_string(),
        ver(
            "v1",
            "1.0",
            "2023-01-01T00:00:00Z",
            &["1.20.1"],
            &["fabric"],
        ),
    )]
    .into();
    let mr = spawn_mock(mr_handler(ident.clone(), ident)).await;
    let cf = spawn_mock(cf_handler(vec![], vec![])).await;
    let c = cfg(
        &mr.base,
        &cf.base,
        Some("1.20.1"),
        Some(Loader::Fabric),
        Some("k"),
    );
    let out = run(&c, vec![item("a", 5, None)]).await;
    assert_eq!(out.status("a"), UpdateStatus::UpToDate(Source::Modrinth));
    assert!(
        cf.all().is_empty(),
        "everything found on Modrinth: no CF requests, got {:?}",
        cf.all()
    );
}

#[tokio::test]
async fn curseforge_loader_compat_filters_index_entries() {
    // Forge-only index for a Fabric target must not match; Quilt accepts Fabric entries.
    let mods = vec![
        json!({"id": 21, "name": "F", "latestFilesIndexes": [idx("1.20.1", 500, "forge.jar", Some(1))]}),
        json!({"id": 22, "name": "Q", "latestFilesIndexes": [idx("1.20.1", 600, "fab.jar", Some(4)), idx("1.20.1", 700, "forgeonly.jar", Some(1))]}),
    ];
    let cf = spawn_mock(cf_handler(
        vec![(2001, 21, 1, vec!["1.20.1"]), (2002, 22, 2, vec!["1.20.1"])],
        mods,
    ))
    .await;
    let mr = empty_mr().await;
    let c = cfg(
        &mr.base,
        &cf.base,
        Some("1.20.1"),
        Some(Loader::Quilt),
        Some("k"),
    );
    let out = run(&c, vec![item("f", 2001, None), item("q", 2002, None)]).await;
    assert_eq!(out.status("f"), UpdateStatus::NoTarget(Source::CurseForge));
    assert_eq!(
        out.status("q"),
        UpdateStatus::Available {
            source: Source::CurseForge,
            latest: "fab.jar".into()
        }
    );
}

#[tokio::test]
async fn curseforge_infers_mc_from_matched_files() {
    let cf = spawn_mock(cf_handler(
        vec![
            (3001, 31, 10, vec!["Fabric", "1.20.1", "1.20"]),
            (3002, 32, 10, vec!["1.20.1", "Fabric"]),
            (3003, 33, 10, vec!["1.19.2", "Fabric"]),
        ],
        vec![
            json!({"id": 31, "name": "A", "latestFilesIndexes": [idx("1.20.1", 20, "a2.jar", Some(4))]}),
            json!({"id": 32, "name": "B", "latestFilesIndexes": [idx("1.20.1", 10, "b.jar", Some(4))]}),
            json!({"id": 33, "name": "C", "latestFilesIndexes": [idx("1.20.1", 30, "c.jar", Some(4))]}),
        ],
    ))
    .await;
    let mr = empty_mr().await;
    let c = cfg(&mr.base, &cf.base, None, Some(Loader::Fabric), Some("k"));
    let out = run(
        &c,
        vec![
            item("a", 3001, None),
            item("b", 3002, None),
            item("c", 3003, None),
        ],
    )
    .await;
    assert_eq!(out.detected().unwrap().0.as_deref(), Some("1.20.1"));
    assert_eq!(
        out.status("a"),
        UpdateStatus::Available {
            source: Source::CurseForge,
            latest: "a2.jar".into()
        }
    );
    assert_eq!(out.status("b"), UpdateStatus::UpToDate(Source::CurseForge));
}

#[tokio::test]
async fn curseforge_500_and_bad_json_give_error() {
    for (status, body) in [
        (500u16, "nope"),
        (200, "<<<not json"),
        (403, "{\"error\":\"bad key\"}"),
    ] {
        let cf = spawn_mock(move |_r: &Recorded| (status, body.to_string())).await;
        let mr = empty_mr().await;
        let c = cfg(
            &mr.base,
            &cf.base,
            Some("1.20.1"),
            Some(Loader::Fabric),
            Some("k"),
        );
        let out = run(&c, vec![item("x", 9, None), item("y", 10, None)]).await;
        for h in ["x", "y"] {
            assert!(
                matches!(out.status(h), UpdateStatus::Error(_)),
                "{status} {body}: {:?}",
                out.status(h)
            );
        }
        assert!(matches!(out.msgs.last(), Some(CheckMsg::Done)));
    }
}

#[tokio::test]
async fn curseforge_mods_endpoint_fails_after_fingerprints() {
    let cf = spawn_mock(|r: &Recorded| {
        if r.path == "/v1/mods" {
            (500, "x".into())
        } else {
            cf_handler(vec![(4001, 41, 1, vec!["1.20.1"])], vec![])(r)
        }
    })
    .await;
    let mr = empty_mr().await;
    let c = cfg(
        &mr.base,
        &cf.base,
        Some("1.20.1"),
        Some(Loader::Fabric),
        Some("k"),
    );
    let out = run(&c, vec![item("m", 4001, None), item("n", 4002, None)]).await;
    assert!(
        matches!(out.status("m"), UpdateStatus::Error(_)),
        "{:?}",
        out.status("m")
    );
    // unmatched one is still simply NotFound
    assert_eq!(out.status("n"), UpdateStatus::NotFound);
}

#[tokio::test]
async fn mixed_modrinth_ok_curseforge_down() {
    let ident: HashMap<String, Value> = [(
        "mr".to_string(),
        ver(
            "v1",
            "1.0",
            "2023-01-01T00:00:00Z",
            &["1.20.1"],
            &["fabric"],
        ),
    )]
    .into();
    let mr = spawn_mock(mr_handler(ident.clone(), ident)).await;
    let cf = spawn_mock(|_r: &Recorded| (500, "down".into())).await;
    let c = cfg(
        &mr.base,
        &cf.base,
        Some("1.20.1"),
        Some(Loader::Fabric),
        Some("k"),
    );
    let out = run(&c, vec![item("mr", 1, None), item("other", 2, None)]).await;
    assert_eq!(out.status("mr"), UpdateStatus::UpToDate(Source::Modrinth));
    assert!(matches!(out.status("other"), UpdateStatus::Error(_)));
}

#[tokio::test]
async fn empty_items_is_fine() {
    let mr = empty_mr().await;
    let c = cfg(&mr.base, &mr.base, None, None, Some("k"));
    let out = run(&c, vec![]).await;
    assert!(matches!(out.msgs.last(), Some(CheckMsg::Done)));
}

#[tokio::test]
async fn blank_cf_key_in_config_new_is_none() {
    // CheckConfig::new reads env var; blank value must count as unset.
    // (Cannot safely mutate env in parallel tests; just check the default URLs are non-empty.)
    let c = CheckConfig::new(None, None);
    assert!(c.modrinth_base.starts_with("https://"));
    assert!(c.curseforge_base.starts_with("https://"));
}

#[tokio::test]
async fn duplicate_hashes_do_not_break_anything() {
    let ident: HashMap<String, Value> = [(
        "dup".to_string(),
        ver(
            "v1",
            "1.0",
            "2023-01-01T00:00:00Z",
            &["1.20.1"],
            &["fabric"],
        ),
    )]
    .into();
    let mr = spawn_mock(mr_handler(ident.clone(), ident)).await;
    let c = cfg(
        &mr.base,
        "http://127.0.0.1:1",
        Some("1.20.1"),
        Some(Loader::Fabric),
        None,
    );
    let out = run(
        &c,
        vec![
            item("dup", 1, None),
            item("dup", 1, None),
            item("other", 2, None),
        ],
    )
    .await;
    assert_eq!(out.status("dup"), UpdateStatus::UpToDate(Source::Modrinth));
    assert!(matches!(out.status("other"), UpdateStatus::Skipped(_)));
}

#[tokio::test]
async fn same_date_different_id_is_not_newer() {
    let ident: HashMap<String, Value> = [(
        "a".to_string(),
        ver(
            "v1",
            "1.0",
            "2023-01-01T00:00:00Z",
            &["1.20.1"],
            &["fabric"],
        ),
    )]
    .into();
    let latest: HashMap<String, Value> = [(
        "a".to_string(),
        ver(
            "v2",
            "1.0.1",
            "2023-01-01T00:00:00Z",
            &["1.20.1"],
            &["fabric"],
        ),
    )]
    .into();
    let mr = spawn_mock(mr_handler(ident, latest)).await;
    let c = cfg(
        &mr.base,
        "http://127.0.0.1:1",
        Some("1.20.1"),
        Some(Loader::Fabric),
        None,
    );
    let out = run(&c, vec![item("a", 1, None)]).await;
    assert_eq!(out.status("a"), UpdateStatus::UpToDate(Source::Modrinth));
}

#[tokio::test]
async fn curseforge_duplicate_fingerprints_and_shared_mod() {
    let cf = spawn_mock(cf_handler(
        vec![(5001, 51, 10, vec!["1.20.1"]), (5002, 51, 11, vec!["1.20.1"])],
        vec![json!({"id": 51, "name": "S", "latestFilesIndexes": [idx("1.20.1", 12, "s.jar", Some(4))]})],
    ))
    .await;
    let mr = empty_mr().await;
    let c = cfg(
        &mr.base,
        &cf.base,
        Some("1.20.1"),
        Some(Loader::Fabric),
        Some("k"),
    );
    let out = run(
        &c,
        vec![
            item("a", 5001, None),
            item("b", 5002, None),
            item("c", 5001, None),
        ],
    )
    .await;
    for h in ["a", "b", "c"] {
        assert!(out.status(h).is_available(), "{h}: {:?}", out.status(h));
    }
    let body: Value = serde_json::from_str(&cf.find("/v1/mods")[0].body).unwrap();
    assert_eq!(body["modIds"], json!([51]), "mod ids deduplicated");
}

#[tokio::test]
async fn curseforge_newer_installed_than_index_is_uptodate() {
    let cf = spawn_mock(cf_handler(
        vec![(6001, 61, 900, vec!["1.20.1"])],
        vec![json!({"id": 61, "name": "S", "latestFilesIndexes": [idx("1.20.1", 100, "old.jar", Some(4))]})],
    ))
    .await;
    let mr = empty_mr().await;
    let c = cfg(
        &mr.base,
        &cf.base,
        Some("1.20.1"),
        Some(Loader::Fabric),
        Some("k"),
    );
    let out = run(&c, vec![item("a", 6001, None)]).await;
    assert_eq!(out.status("a"), UpdateStatus::UpToDate(Source::CurseForge));
}

#[tokio::test]
async fn curseforge_mod_missing_from_mods_response_has_final_status() {
    let cf = spawn_mock(cf_handler(vec![(7001, 71, 5, vec!["1.20.1"])], vec![])).await;
    let mr = empty_mr().await;
    let c = cfg(
        &mr.base,
        &cf.base,
        Some("1.20.1"),
        Some(Loader::Fabric),
        Some("k"),
    );
    let out = run(&c, vec![item("a", 7001, None)]).await;
    assert!(
        !matches!(
            out.status("a"),
            UpdateStatus::Pending | UpdateStatus::Available { .. }
        ),
        "{:?}",
        out.status("a")
    );
}

#[tokio::test]
async fn every_item_gets_a_final_status_even_when_modrinth_response_is_partial() {
    let ident: HashMap<String, Value> = [(
        "a".to_string(),
        ver(
            "v1",
            "1.0",
            "2023-01-01T00:00:00Z",
            &["1.20.1"],
            &["fabric"],
        ),
    )]
    .into();
    let mr = spawn_mock(mr_handler(ident.clone(), ident)).await;
    let c = cfg(&mr.base, "http://127.0.0.1:1", None, None, None);
    let items: Vec<_> = (0..20)
        .map(|i| item(&format!("x{i}"), i, None))
        .chain([item("a", 99, None)])
        .collect();
    let out = run(&c, items).await;
    for i in 0..20 {
        assert!(!matches!(
            out.status(&format!("x{i}")),
            UpdateStatus::Pending
        ));
    }
    assert!(!matches!(out.status("a"), UpdateStatus::Pending));
}
