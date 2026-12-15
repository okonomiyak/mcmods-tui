mod common;
use common::*;
use mcmods_tui::api::{CheckConfig, Source, UpdateStatus};
use mcmods_tui::export::{ExportFormat, expand_tilde_with, render, run_cli};
use mcmods_tui::mods::Loader;
use mcmods_tui::mods::testutil::build_jar;
use serde_json::{Value, json};

fn fab(id: &str, name: &str, deps: &[&str]) -> Vec<u8> {
    let depends: serde_json::Map<String, Value> =
        deps.iter().map(|d| (d.to_string(), json!("*"))).collect();
    build_jar(&[(
        "fabric.mod.json",
        &json!({"id":id,"name":name,"version":"1.0","depends":depends}).to_string(),
    )])
}

fn setup() -> (tempfile::TempDir, mcmods_tui::app::App) {
    let d = tempfile::tempdir().unwrap();
    write_jar(d.path(), "plain.jar", &fab("plain", "Plain", &[]));
    write_jar(
        d.path(),
        "odd.jar",
        &fab("odd", "Od,d \"quoted\" | pipe", &["ghost"]),
    );
    write_jar(d.path(), "off.jar.disabled", &fab("off", "Off", &[]));
    let mut app = app_for(d.path());
    let i = app.entries.iter().position(|e| e.name == "Plain").unwrap();
    app.entries[i].update = UpdateStatus::Available {
        source: Source::Modrinth,
        latest: "2.0".into(),
    };
    app.entries[i].client_only = true;
    app.rebuild_view();
    (d, app)
}

#[test]
fn json_has_all_fields() {
    let (_d, app) = setup();
    let out = render(&app.visible_entries(), ExportFormat::Json);
    let v: Value = serde_json::from_str(&out).unwrap();
    let arr = v.as_array().unwrap();
    assert_eq!(arr.len(), 3);
    let plain = arr.iter().find(|r| r["name"] == "Plain").unwrap();
    assert_eq!(plain["enabled"], true);
    assert_eq!(plain["mod_ids"], json!(["plain"]));
    assert_eq!(plain["version"], "1.0");
    assert_eq!(plain["latest"], "2.0");
    assert_eq!(plain["status"], "⬆ 2.0");
    assert_eq!(plain["source"], "MR");
    assert_eq!(plain["client_only"], true);
    assert_eq!(plain["missing_deps"], json!([]));
    assert_eq!(plain["file_name"], "plain.jar");
    assert_eq!(plain["sha1"].as_str().unwrap().len(), 40);
    let odd = arr.iter().find(|r| r["file_name"] == "odd.jar").unwrap();
    assert_eq!(odd["missing_deps"], json!(["ghost"]));
    assert_eq!(odd["latest"], "");
    let off = arr.iter().find(|r| r["name"] == "Off").unwrap();
    assert_eq!(off["enabled"], false);
    assert!(out.contains("\n  "), "pretty printed");
}

#[test]
fn csv_quotes_fields() {
    let (_d, app) = setup();
    let out = render(&app.visible_entries(), ExportFormat::Csv);
    let mut lines = out.split("\r\n");
    assert_eq!(
        lines.next().unwrap(),
        "enabled,name,mod_ids,version,latest,status,source,client_only,missing_deps,file_name,sha1"
    );
    assert!(out.contains("\"Od,d \"\"quoted\"\" | pipe\""), "{out}");
    assert!(out.contains("true,Plain,plain,1.0,2.0,⬆ 2.0,MR,true,,plain.jar,"));
}

#[test]
fn markdown_escapes_pipes() {
    let (_d, app) = setup();
    let out = render(&app.visible_entries(), ExportFormat::Md);
    let first = out.lines().next().unwrap();
    assert!(first.starts_with("| enabled | name |"));
    assert!(out.lines().nth(1).unwrap().starts_with("| --- |"));
    assert!(out.contains("Od,d \"quoted\" \\| pipe"), "{out}");
    for l in out.lines().skip(2) {
        // escaped pipes must not create extra columns
        let cols = l.replace("\\|", "").matches('|').count();
        assert_eq!(cols, 12, "{l}");
    }
}

#[test]
fn export_command_writes_visible_rows_only() {
    let (d, mut app) = setup();
    let out = d.path().join("out.json");
    keys(&mut app, ":filter update<CR>");
    keys(&mut app, &format!(":export json {}<CR>", out.display()));
    assert_eq!(
        msg(&app),
        format!("1件を {} に書き出しました", out.display())
    );
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert_eq!(v[0]["name"], "Plain");
    // sort order is respected
    keys(&mut app, ":filter all<CR>:sort status<CR>");
    let out2 = d.path().join("o.csv");
    keys(&mut app, &format!(":export csv {}<CR>", out2.display()));
    let text = std::fs::read_to_string(&out2).unwrap();
    let last = text.trim_end().split("\r\n").last().unwrap().to_string();
    assert!(last.starts_with("false,Off"), "{last}");
    assert!(msg(&app).starts_with("3件を"));
}

#[test]
fn export_command_errors() {
    let (d, mut app) = setup();
    keys(&mut app, ":export<CR>");
    assert!(app.message.as_ref().unwrap().error);
    keys(&mut app, ":export xml<CR>");
    assert!(app.message.as_ref().unwrap().error);
    keys(
        &mut app,
        &format!(":export md {}/no/such/dir/x.md<CR>", d.path().display()),
    );
    let m = app.message.clone().unwrap();
    assert!(m.error && m.text.contains("書き出しに失敗"), "{}", m.text);
}

#[test]
fn default_path_is_in_cwd_and_message_shows_it() {
    // この binary で cwd を変えるのはこのテストだけ。
    let (d, mut app) = setup();
    let old = std::env::current_dir().unwrap();
    std::env::set_current_dir(d.path()).unwrap();
    keys(&mut app, ":export md<CR>");
    let m = msg(&app);
    std::env::set_current_dir(old).unwrap();
    assert_eq!(m, "3件を ./mods-list.md に書き出しました");
    assert!(d.path().join("mods-list.md").exists());
}

#[test]
fn tilde_expansion() {
    assert_eq!(
        expand_tilde_with("~/x/y.md", Some("/home/u")),
        std::path::PathBuf::from("/home/u/x/y.md")
    );
    assert_eq!(
        expand_tilde_with("~", Some("/home/u")),
        std::path::PathBuf::from("/home/u")
    );
    assert_eq!(
        expand_tilde_with("~x/y", Some("/home/u")),
        std::path::PathBuf::from("~x/y")
    );
    assert_eq!(
        expand_tilde_with("a/~/b", Some("/h")),
        std::path::PathBuf::from("a/~/b")
    );
    assert_eq!(
        expand_tilde_with("~/a", None),
        std::path::PathBuf::from("~/a")
    );
}

fn cfg(mr: &str) -> CheckConfig {
    CheckConfig {
        mc_version: None,
        loader: None,
        curseforge_key: None,
        modrinth_base: mr.into(),
        curseforge_base: "http://127.0.0.1:1".into(),
    }
}

#[tokio::test]
async fn cli_export_runs_update_check_against_mock() {
    let d = tempfile::tempdir().unwrap();
    let jar = fab("a", "A", &[]);
    write_jar(d.path(), "a.jar", &jar);
    let sha = mcmods_tui::mods::hash::sha1_hex(&jar);
    let sha2 = sha.clone();
    let mr = spawn_mock(move |r: &Recorded| {
        let v = |id: &str, n: &str, date: &str| {
            json!({"id":id,"project_id":"P","name":n,"version_number":n,
                   "game_versions":["1.20.1"],"loaders":["fabric"],"date_published":date,
                   "files":[],"dependencies":[]})
        };
        match r.path.split('?').next().unwrap() {
            "/v2/version_files" => (
                200,
                json!({ sha2.clone(): v("v1","1.0","2023-01-01T00:00:00Z") }).to_string(),
            ),
            "/v2/version_files/update" => (
                200,
                json!({ sha2.clone(): v("v2","1.5","2024-01-01T00:00:00Z") }).to_string(),
            ),
            "/v2/projects" => (
                200,
                json!([{"id":"P","slug":"a","title":"A","server_side":"unsupported"}]).to_string(),
            ),
            _ => (404, "{}".into()),
        }
    })
    .await;
    let out = d.path().join("list.json");
    run_cli(
        d.path(),
        &cfg(&mr.base),
        false,
        ExportFormat::Json,
        Some(&out),
    )
    .await
    .unwrap();
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(v[0]["latest"], "1.5");
    assert_eq!(v[0]["source"], "MR");
    assert_eq!(v[0]["client_only"], true);
    assert_eq!(v[0]["sha1"], sha.as_str());

    // --mc-version / --loader are honoured
    let mut c = cfg(&mr.base);
    c.mc_version = Some("1.21".into());
    c.loader = Some(Loader::Quilt);
    run_cli(
        d.path(),
        &c,
        false,
        ExportFormat::Csv,
        Some(&d.path().join("l.csv")),
    )
    .await
    .unwrap();
    let upd = mr.find("/v2/version_files/update");
    let body: Value = serde_json::from_str(&upd.last().unwrap().body).unwrap();
    assert_eq!(body["game_versions"], json!(["1.21"]));
    assert_eq!(body["loaders"], json!(["quilt", "fabric"]));
}

#[tokio::test]
async fn cli_export_offline_makes_no_requests_and_errors_on_bad_dir() {
    let d = tempfile::tempdir().unwrap();
    write_jar(d.path(), "a.jar", &fab("a", "A", &[]));
    let mr = spawn_mock(|_: &Recorded| (500, "x".into())).await;
    let out = d.path().join("o.md");
    run_cli(d.path(), &cfg(&mr.base), true, ExportFormat::Md, Some(&out))
        .await
        .unwrap();
    assert!(mr.all().is_empty());
    assert!(
        std::fs::read_to_string(&out)
            .unwrap()
            .contains("| true | A |")
    );
    let err = run_cli(
        &d.path().join("nope"),
        &cfg(&mr.base),
        true,
        ExportFormat::Md,
        None,
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("フォルダではありません"));
    // unwritable output
    assert!(
        run_cli(
            d.path(),
            &cfg(&mr.base),
            true,
            ExportFormat::Md,
            Some(&d.path().join("x/y/z.md"))
        )
        .await
        .is_err()
    );
}

#[test]
fn binary_export_flag_works_without_tui() {
    let d = tempfile::tempdir().unwrap();
    write_jar(d.path(), "a.jar", &fab("a", "A", &[]));
    let bin = env!("CARGO_BIN_EXE_mcmods-tui");
    let out = std::process::Command::new(bin)
        .arg(d.path())
        .args(["--export", "json", "--offline"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v[0]["name"], "A");
    // --output
    let f = d.path().join("o.csv");
    let st = std::process::Command::new(bin)
        .arg(d.path())
        .args(["--export", "csv", "--offline", "--output"])
        .arg(&f)
        .status()
        .unwrap();
    assert!(st.success());
    assert!(
        std::fs::read_to_string(&f)
            .unwrap()
            .starts_with("enabled,name")
    );
    // errors: non-zero + stderr
    let bad = std::process::Command::new(bin)
        .arg(d.path().join("missing"))
        .args(["--export", "md"])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(!bad.stderr.is_empty());
    // --output requires --export
    let bad = std::process::Command::new(bin)
        .arg(d.path())
        .args(["--output", "x"])
        .output()
        .unwrap();
    assert!(!bad.status.success());
}
