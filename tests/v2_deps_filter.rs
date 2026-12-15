mod common;
use common::*;
use mcmods_tui::api::{
    CheckConfig, CheckItem, CheckMsg, ProjectInfo, Source, UpdateInfo, UpdateStatus, run_check,
};
use mcmods_tui::mods::metadata::parse_jar;
use mcmods_tui::mods::testutil::{build_jar, build_jar_bytes};
use mcmods_tui::mods::{Loader, scan_dir};
use mcmods_tui::view::{Filter, SortKey};
use serde_json::{Value, json};
use std::sync::Mutex;

fn fabric(id: &str, deps: &[&str], provides: &[&str]) -> Vec<u8> {
    let depends: serde_json::Map<String, Value> =
        deps.iter().map(|d| (d.to_string(), json!("*"))).collect();
    build_jar(&[(
        "fabric.mod.json",
        &json!({"schemaVersion":1,"id":id,"name":id,"version":"1.0","depends":depends,"provides":provides})
            .to_string(),
    )])
}

// ---------- metadata ----------

#[test]
fn fabric_deps_provides_and_nested_jars() {
    let inner = fabric("inner-api", &[], &["inner-alias"]);
    let outer = build_jar_bytes(&[
        (
            "fabric.mod.json",
            json!({"id":"outer","name":"Outer","version":"1","provides":["outer-old"],
                   "depends":{"minecraft":">=1.20","fabric-api":"*"},
                   "jars":[{"file":"META-INF/jars/inner.jar"}]})
            .to_string()
            .as_bytes(),
        ),
        ("META-INF/jars/inner.jar", &inner),
    ]);
    let m = parse_jar(&outer).unwrap();
    assert_eq!(m.mod_ids, ["outer"]);
    assert_eq!(
        m.provides,
        ["outer", "outer-old", "inner-api", "inner-alias"]
    );
    assert!(m.depends.contains(&"fabric-api".to_string()));
    assert!(!m.client_only);
}

#[test]
fn nested_depth_is_limited() {
    // depth0 -> d1 -> d2 -> d3 -> d4 : d4 must not be read (limit 3)
    let mut jar = fabric("lvl4", &[], &[]);
    for lvl in (0..4).rev() {
        let id = format!("lvl{lvl}");
        jar = build_jar_bytes(&[
            (
                "fabric.mod.json",
                json!({"id":id,"version":"1","jars":[{"file":"n.jar"}]})
                    .to_string()
                    .as_bytes(),
            ),
            ("n.jar", &jar),
        ]);
    }
    let m = parse_jar(&jar).unwrap();
    assert!(m.provides.contains(&"lvl3".to_string()));
    assert!(!m.provides.contains(&"lvl4".to_string()));
}

#[test]
fn fabric_client_environment() {
    let jar = build_jar(&[(
        "fabric.mod.json",
        r#"{"id":"c","version":"1","environment":"client"}"#,
    )]);
    assert!(parse_jar(&jar).unwrap().client_only);
    let jar = build_jar(&[(
        "fabric.mod.json",
        r#"{"id":"c","version":"1","environment":"*"}"#,
    )]);
    assert!(!parse_jar(&jar).unwrap().client_only);
}

#[test]
fn quilt_deps_and_provides() {
    let jar = build_jar(&[(
        "quilt.mod.json",
        &json!({"quilt_loader":{"id":"q","version":"1",
            "provides":["q-old",{"id":"q-obj","version":"1"}],
            "depends":["dep-a",{"id":"dep-b"},{"id":"opt","optional":true}]},
            "minecraft":{"environment":"client"}})
        .to_string(),
    )]);
    let m = parse_jar(&jar).unwrap();
    assert_eq!(m.provides, ["q", "q-old", "q-obj"]);
    assert_eq!(m.depends, ["dep-a", "dep-b"]);
    assert!(m.client_only);
}

#[test]
fn forge_toml_required_deps_and_client_side() {
    let toml = r#"
clientSideOnly = true
[[mods]]
modId="one"
version="1"
[[mods]]
modId="two"
[[dependencies.one]]
modId="forge"
mandatory=true
[[dependencies.one]]
modId="needed"
mandatory=true
[[dependencies.one]]
modId="optional"
mandatory=false
[[dependencies.one]]
modId="clientonly"
mandatory=true
side="CLIENT"
[[dependencies.two]]
modId="needed2"
mandatory=true
side="BOTH"
"#;
    let m = parse_jar(&build_jar(&[("META-INF/mods.toml", toml)])).unwrap();
    assert_eq!(m.mod_ids, ["one", "two"]);
    assert_eq!(m.provides, ["one", "two"]);
    assert_eq!(m.depends, ["forge", "needed", "needed2"]);
    assert!(m.client_only);
}

#[test]
fn neoforge_toml_type_required() {
    let toml = r#"
[[mods]]
modId="nf"
[[dependencies.nf]]
modId="neoforge"
type="required"
[[dependencies.nf]]
modId="lib"
type="required"
[[dependencies.nf]]
modId="soft"
type="optional"
"#;
    let m = parse_jar(&build_jar(&[("META-INF/neoforge.mods.toml", toml)])).unwrap();
    assert_eq!(m.depends, ["neoforge", "lib"]);
    assert!(!m.client_only);
}

#[test]
fn jarjar_nested_ids_are_provided() {
    let inner = build_jar(&[("META-INF/mods.toml", "[[mods]]\nmodId=\"shaded\"\n")]);
    let outer = build_jar_bytes(&[
        ("META-INF/mods.toml", b"[[mods]]\nmodId=\"host\"\n"),
        (
            "META-INF/jarjar/metadata.json",
            br#"{"jars":[{"identifier":{"group":"g","artifact":"a"},"version":{"range":"[1,)"},"path":"META-INF/jarjar/shaded.jar"}]}"#,
        ),
        ("META-INF/jarjar/shaded.jar", &inner),
    ]);
    let m = parse_jar(&outer).unwrap();
    assert_eq!(m.provides, ["host", "shaded"]);
}

// ---------- dependency check on the app ----------

fn dir_with(files: &[(&str, Vec<u8>)]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for (n, b) in files {
        write_jar(d.path(), n, b);
    }
    d
}

fn idx(app: &mcmods_tui::app::App, name: &str) -> usize {
    app.entries.iter().position(|e| e.name == name).unwrap()
}

#[test]
fn missing_deps_flagged_and_builtin_ignored() {
    let d = dir_with(&[
        (
            "a.jar",
            fabric("a", &["minecraft", "fabricloader", "java", "b"], &[]),
        ),
        ("b.jar", fabric("b", &[], &[])),
        ("c.jar", fabric("c", &["ghost", "ghost2"], &[])),
    ]);
    let app = app_for(d.path());
    assert!(app.entries[idx(&app, "a")].missing_deps.is_empty());
    assert_eq!(
        app.entries[idx(&app, "c")].missing_deps,
        ["ghost", "ghost2"]
    );
}

#[test]
fn only_enabled_mods_provide_and_are_checked() {
    let d = dir_with(&[
        ("a.jar", fabric("a", &["b"], &[])),
        ("b.jar.disabled", fabric("b", &[], &[])),
        ("c.jar.disabled", fabric("c", &["nothing"], &[])),
    ]);
    let mut app = app_for(d.path());
    assert_eq!(app.entries[idx(&app, "a")].missing_deps, ["b"]);
    assert!(app.entries[idx(&app, "c")].missing_deps.is_empty());
    // enabling b resolves a
    let k = format!("{}G<Space>", idx(&app, "b") + 1);
    keys(&mut app, &k);
    assert!(app.entries[idx(&app, "a")].missing_deps.is_empty());
    // undo makes it missing again
    keys(&mut app, "u");
    assert_eq!(app.entries[idx(&app, "a")].missing_deps, ["b"]);
    keys(&mut app, "<C-r>");
    assert!(app.entries[idx(&app, "a")].missing_deps.is_empty());
}

#[test]
fn provides_alias_satisfies_dependency() {
    let d = dir_with(&[
        ("a.jar", fabric("a", &["old-name"], &[])),
        ("b.jar", fabric("b", &[], &["old-name"])),
    ]);
    let app = app_for(d.path());
    assert!(app.entries[idx(&app, "a")].missing_deps.is_empty());
}

#[test]
fn bottom_line_shows_missing_deps() {
    let d = dir_with(&[("c.jar", fabric("c", &["x", "y"], &[]))]);
    let mut app = app_for(d.path());
    let out = render_text(&mut app, 100, 8);
    assert!(out.contains("依存不足: x, y"), "{out}");
    assert!(out.contains("⚠"));
}

fn render_text(app: &mut mcmods_tui::app::App, w: u16, h: u16) -> String {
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

// ---------- disable guard ----------

fn guard_app() -> (tempfile::TempDir, mcmods_tui::app::App) {
    let d = dir_with(&[
        ("sodium.jar", fabric("sodium", &[], &[])),
        ("sodium-extra.jar", fabric("sodium-extra", &["sodium"], &[])),
        ("zzz.jar", fabric("zzz", &[], &[])),
    ]);
    let app = app_for(d.path());
    (d, app)
}

fn guard_names(app: &mcmods_tui::app::App) -> Vec<(String, bool)> {
    app.entries
        .iter()
        .map(|e| (e.name.clone(), e.enabled))
        .collect()
}

#[test]
fn disabling_a_required_mod_asks_for_confirmation() {
    let (d, mut app) = guard_app();
    // sodium は name 順で 1 番目
    assert_eq!(app.entries[0].name, "sodium");
    keys(&mut app, "<Space>");
    let c = app.confirm.clone().expect("confirm expected");
    assert_eq!(
        c.prompt,
        "sodium-extra が sodium に依存しています。無効にしますか? (y/n)"
    );
    assert!(app.entries[0].enabled, "nothing happens before answering");
    let out = render_text(&mut app, 120, 8);
    assert!(
        out.contains("sodium-extra が sodium に依存しています。無効にしますか? (y/n)"),
        "{out}"
    );
    // n cancels
    keys(&mut app, "n");
    assert!(app.confirm.is_none());
    assert!(app.entries[0].enabled);
    assert!(msg(&app).contains("キャンセル"));
    // Esc cancels
    keys(&mut app, "<Space><Esc>");
    assert!(app.confirm.is_none() && app.entries[0].enabled);
    // other keys keep waiting; y proceeds
    keys(&mut app, "<Space>x");
    assert!(app.confirm.is_some());
    keys(&mut app, "y");
    assert!(app.confirm.is_none());
    assert!(!app.entries[0].enabled);
    assert!(d.path().join("sodium.jar.disabled").exists());
    // sodium-extra now reports the missing dependency
    assert_eq!(app.entries[1].missing_deps, ["sodium"]);
    // undo never prompts
    keys(&mut app, "u");
    assert!(app.confirm.is_none());
    assert!(app.entries[0].enabled);
}

#[test]
fn enabling_and_unrelated_toggles_do_not_prompt() {
    let (_d, mut app) = guard_app();
    keys(&mut app, "G<Space>");
    assert!(app.confirm.is_none());
    assert!(!app.entries[2].enabled);
    keys(&mut app, "<Space>");
    assert!(app.confirm.is_none());
    assert!(app.entries[2].enabled);
}

#[test]
fn range_disabling_provider_and_dependent_together_skips_prompt() {
    let (_d, mut app) = guard_app();
    keys(&mut app, "vj<Space>");
    assert!(app.confirm.is_none());
    let st = guard_names(&app);
    assert_eq!(st[0], ("sodium".into(), false));
    assert_eq!(st[1], ("sodium-extra".into(), false));
}

#[test]
fn range_disabling_only_provider_prompts_and_lists_dependents() {
    let d = dir_with(&[
        ("lib.jar", fabric("lib", &[], &[])),
        ("m1.jar", fabric("m1", &["lib"], &[])),
        ("m2.jar", fabric("m2", &["lib"], &[])),
        ("m3.jar", fabric("m3", &["lib"], &[])),
        ("m4.jar", fabric("m4", &["lib"], &[])),
        ("m5.jar", fabric("m5", &["lib"], &[])),
    ]);
    let mut app = app_for(d.path());
    keys(&mut app, "<Space>");
    assert_eq!(
        app.confirm.as_ref().unwrap().prompt,
        "m1, m2, m3 他2件 が lib に依存しています。無効にしますか? (y/n)"
    );
    keys(&mut app, "Y");
    assert!(!app.entries[0].enabled);
}

// ---------- filter / sort ----------

fn filter_app() -> (tempfile::TempDir, mcmods_tui::app::App) {
    let d = dir_with(&[
        ("a.jar", fabric("a", &[], &[])),
        ("b.jar.disabled", fabric("b", &[], &[])),
        ("c.jar", fabric("c", &["ghost"], &[])),
        ("d.jar", fabric("d", &[], &[])),
    ]);
    let mut app = app_for(d.path());
    let i = idx(&app, "d");
    app.entries[i].update = UpdateStatus::Available {
        source: Source::Modrinth,
        latest: "2".into(),
    };
    let i = idx(&app, "a");
    app.entries[i].update = UpdateStatus::NotFound;
    let i = idx(&app, "c");
    app.entries[i].client_only = true;
    app.rebuild_view();
    (d, app)
}

fn visible(app: &mcmods_tui::app::App) -> Vec<String> {
    app.view
        .iter()
        .map(|&i| app.entries[i].name.clone())
        .collect()
}

#[test]
fn each_filter_selects_the_right_rows() {
    let (_d, mut app) = filter_app();
    let cases = [
        (":filter update<CR>", Filter::Updates, vec!["d"]),
        (":filter disabled<CR>", Filter::Disabled, vec!["b"]),
        (":filter notfound<CR>", Filter::NotFound, vec!["a"]),
        (":filter deps<CR>", Filter::MissingDeps, vec!["c"]),
        (":filter client<CR>", Filter::ClientOnly, vec!["c"]),
        (":filter all<CR>", Filter::All, vec!["a", "b", "c", "d"]),
    ];
    for (k, f, want) in cases {
        keys(&mut app, k);
        assert_eq!(app.filter, f);
        assert_eq!(visible(&app), want, "{k}");
    }
    keys(&mut app, ":filter bogus<CR>");
    assert!(msg(&app).starts_with("E474"));
}

#[test]
fn f_key_cycles_through_all_filters() {
    let (_d, mut app) = filter_app();
    let mut seen = vec![app.filter];
    for _ in 0..6 {
        keys(&mut app, "F");
        seen.push(app.filter);
    }
    assert_eq!(seen[..6], Filter::ALL);
    assert_eq!(seen[6], Filter::All);
}

#[test]
fn sort_orders() {
    let (_d, mut app) = filter_app();
    keys(&mut app, ":sort status<CR>");
    assert_eq!(visible(&app), ["a", "c", "d", "b"]);
    keys(&mut app, ":sort update<CR>");
    assert_eq!(visible(&app), ["d", "a", "b", "c"]);
    let i = idx(&app, "c");
    app.entries[i].update = UpdateStatus::UpToDate(Source::CurseForge);
    let i = idx(&app, "b");
    app.entries[i].update = UpdateStatus::UpToDate(Source::Modrinth);
    keys(&mut app, ":sort source<CR>");
    // MR(b, d) -> CF(c) -> none(a)
    assert_eq!(visible(&app), ["b", "d", "c", "a"]);
    keys(&mut app, "s");
    assert_eq!(app.sort, SortKey::Name);
    assert_eq!(visible(&app), ["a", "b", "c", "d"]);
    keys(&mut app, ":sort nope<CR>");
    assert!(msg(&app).starts_with("E474"));
}

#[test]
fn title_shows_filter_and_sort() {
    let (_d, mut app) = filter_app();
    keys(&mut app, ":filter update<CR>:sort status<CR>");
    let out = render_text(&mut app, 120, 8);
    assert!(out.contains("絞込:更新あり 並び:状態"), "{out}");
    assert!(out.contains("1/1"));
}

#[test]
fn navigation_search_and_visual_use_visible_rows() {
    let d = numbered_dir(10);
    let mut app = app_for(d.path());
    for i in [1, 4, 7] {
        app.entries[i].update = UpdateStatus::Available {
            source: Source::Modrinth,
            latest: "9".into(),
        };
    }
    keys(&mut app, ":filter update<CR>");
    assert_eq!(app.ruler(), "1/3");
    keys(&mut app, "G");
    assert_eq!(app.ruler(), "3/3");
    keys(&mut app, "gg/name04<CR>");
    assert_eq!(app.current_entry().unwrap().name, "name04");
    // filtered-out rows are not search targets
    keys(&mut app, "/name05<CR>");
    assert!(msg(&app).starts_with("E486"));
    keys(&mut app, "gg100j");
    assert_eq!(app.current_entry().unwrap().name, "name07");
    // visual range toggles only visible rows
    keys(&mut app, "ggvj<Space>");
    let flags = enabled_flags(&app);
    assert_eq!(flags.iter().filter(|f| !**f).count(), 2);
    assert!(!flags[1] && !flags[4] && flags[7]);
    // H/M/L stay within visible rows
    keys(&mut app, "L");
    assert!(app.cursor < app.view.len());
}

#[test]
fn undo_works_for_hidden_entries_and_cursor_stays_sane() {
    let d = numbered_dir(5);
    let mut app = app_for(d.path());
    keys(&mut app, "3G<Space>");
    assert!(!app.entries[2].enabled);
    keys(&mut app, ":filter disabled<CR>");
    assert_eq!(visible(&app), ["name02"]);
    // toggling in the disabled filter removes the row: cursor is clamped, no panic
    keys(&mut app, "<Space>");
    assert!(app.view.is_empty());
    assert_eq!(app.cursor, 0);
    assert_eq!(app.ruler(), "0/0");
    keys(&mut app, "jkGgg<Space>vV<Esc>");
    // undo re-disables the (now hidden) entry and makes it visible again
    keys(&mut app, "u");
    assert_eq!(visible(&app), ["name02"]);
    keys(&mut app, "uu");
    assert!(app.entries.iter().all(|e| e.enabled));
}

#[test]
fn cursor_clamps_to_nearby_row_when_row_leaves_filter() {
    let d = numbered_dir(6);
    let mut app = app_for(d.path());
    keys(&mut app, "1G<Space>3G<Space>6G<Space>");
    keys(&mut app, ":filter disabled<CR>");
    assert_eq!(app.view.len(), 3);
    keys(&mut app, "G<Space>");
    assert_eq!(app.view.len(), 2);
    assert_eq!(app.cursor, 1);
    assert!(app.current_entry().is_some());
}

// ---------- Modrinth projects / client-only / update info ----------

fn mr_version(id: &str, num: &str, date: &str, files: Value, deps: Value) -> Value {
    json!({"id":id,"project_id":"PROJ","name":num,"version_number":num,
           "game_versions":["1.20.1"],"loaders":["fabric"],"date_published":date,
           "files":files,"dependencies":deps})
}

#[tokio::test]
async fn pipeline_reports_projects_client_only_and_update_info() {
    let mr = spawn_mock(|r: &Recorded| {
        let body: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
        let path = r.path.split('?').next().unwrap().to_string();
        match path.as_str() {
            "/v2/version_files" => (
                200,
                json!({
                    "h1": mr_version("v1","1.0","2023-01-01T00:00:00Z", json!([]), json!([])),
                    "h2": {"id":"w1","project_id":"P2","name":"x","version_number":"1","game_versions":["1.20.1"],"loaders":["fabric"],"date_published":"2023-01-01T00:00:00Z"}
                })
                .to_string(),
            ),
            "/v2/version_files/update" => {
                let h = body["hashes"].as_array().unwrap();
                let mut o = serde_json::Map::new();
                if h.iter().any(|x| x == "h1") {
                    o.insert("h1".into(), mr_version("v2","1.1","2023-06-01T00:00:00Z",
                        json!([
                            {"url":"http://x/other.jar","filename":"other.jar","primary":false,"hashes":{"sha1":"bb"}},
                            {"url":"http://x/main.jar","filename":"main.jar","primary":true,"hashes":{"sha1":"aa","sha512":"zz"}}
                        ]),
                        json!([{"project_id":"DEP1","dependency_type":"required"},
                               {"project_id":null,"dependency_type":"embedded"}])));
                }
                (200, Value::Object(o).to_string())
            }
            "/v2/projects" => (
                200,
                json!([
                    {"id":"PROJ","slug":"cool-mod","title":"Cool Mod","client_side":"required","server_side":"unsupported","project_type":"mod"},
                    {"id":"P2","slug":"srv","title":"Server Mod","client_side":"optional","server_side":"required","project_type":"mod"}
                ])
                .to_string(),
            ),
            _ => (404, "{}".into()),
        }
    })
    .await;
    let cfg = CheckConfig {
        mc_version: None,
        loader: None,
        curseforge_key: None,
        modrinth_base: mr.base.clone(),
        curseforge_base: "http://127.0.0.1:1".into(),
    };
    let items = vec![
        CheckItem {
            sha1: "h1".into(),
            fingerprint: 1,
            loader: Some(Loader::Fabric),
        },
        CheckItem {
            sha1: "h2".into(),
            fingerprint: 2,
            loader: Some(Loader::Fabric),
        },
    ];
    let msgs = Mutex::new(Vec::new());
    run_check(&cfg, items, &|m| msgs.lock().unwrap().push(m)).await;
    let msgs = msgs.into_inner().unwrap();

    let proj = |sha: &str| {
        msgs.iter().find_map(|m| match m {
            CheckMsg::Project {
                sha1,
                info,
                client_only,
            } if sha1 == sha => Some((info.clone(), *client_only)),
            _ => None,
        })
    };
    let (p1, c1) = proj("h1").unwrap();
    assert_eq!(
        p1,
        ProjectInfo {
            id: "PROJ".into(),
            slug: "cool-mod".into(),
            title: "Cool Mod".into()
        }
    );
    assert_eq!(p1.page_url().unwrap(), "https://modrinth.com/mod/cool-mod");
    assert!(c1);
    let (p2, c2) = proj("h2").unwrap();
    assert_eq!(p2.slug, "srv");
    assert!(!c2);

    let info = msgs.iter().find_map(|m| match m {
        CheckMsg::Update(s, i) if s == "h1" => Some(i.clone()),
        _ => None,
    });
    match info.expect("update info") {
        UpdateInfo::Modrinth {
            version_id,
            file,
            dependencies,
        } => {
            assert_eq!(version_id, "v2");
            let f = file.unwrap();
            assert_eq!(f.url, "http://x/main.jar");
            assert_eq!(f.filename, "main.jar");
            assert_eq!(f.sha1.as_deref(), Some("aa"));
            assert_eq!(dependencies, [("DEP1".to_string(), "required".to_string())]);
        }
        other => panic!("{other:?}"),
    }
    // the projects request: GET, ids as URL-encoded JSON array
    let reqs: Vec<_> = mr
        .all()
        .into_iter()
        .filter(|r| r.path.starts_with("/v2/projects"))
        .collect();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].method, "GET");
    let q = reqs[0].path.split_once("?ids=").unwrap().1;
    assert!(q.starts_with("%5B%22"), "{q}");
    let decoded = q
        .replace("%5B", "[")
        .replace("%5D", "]")
        .replace("%22", "\"")
        .replace("%2C", ",");
    let ids: Vec<String> = serde_json::from_str(&decoded).unwrap();
    assert_eq!(ids, ["P2", "PROJ"]);
}

#[tokio::test]
async fn projects_failure_is_not_fatal() {
    let mr = spawn_mock(|r: &Recorded| match r.path.split('?').next().unwrap() {
        "/v2/version_files" => (
            200,
            json!({"h1": mr_version("v1","1.0","2023-01-01T00:00:00Z", json!([]), json!([]))})
                .to_string(),
        ),
        "/v2/version_files/update" => (
            200,
            json!({"h1": mr_version("v1","1.0","2023-01-01T00:00:00Z", json!([]), json!([]))})
                .to_string(),
        ),
        _ => (500, "boom".into()),
    })
    .await;
    let cfg = CheckConfig {
        mc_version: None,
        loader: None,
        curseforge_key: None,
        modrinth_base: mr.base.clone(),
        curseforge_base: "http://127.0.0.1:1".into(),
    };
    let msgs = Mutex::new(Vec::new());
    run_check(
        &cfg,
        vec![CheckItem {
            sha1: "h1".into(),
            fingerprint: 1,
            loader: None,
        }],
        &|m| msgs.lock().unwrap().push(m),
    )
    .await;
    let msgs = msgs.into_inner().unwrap();
    assert!(msgs.contains(&CheckMsg::Status(
        "h1".into(),
        UpdateStatus::UpToDate(Source::Modrinth)
    )));
    assert!(msgs.iter().any(|m| matches!(
        m,
        CheckMsg::Project {
            client_only: false,
            ..
        }
    )));
}

#[test]
fn app_applies_project_and_update_info_messages() {
    let d = dir_with(&[("a.jar", fabric("a", &[], &[]))]);
    let mut app = app_for(d.path());
    let sha = app.entries[0].sha1.clone();
    app.entries[0].update = UpdateStatus::Pending;
    app.handle_event(mcmods_tui::event::AppEvent::Check {
        generation: app.generation,
        msg: CheckMsg::Project {
            sha1: sha.clone(),
            info: ProjectInfo {
                id: "P".into(),
                slug: "s".into(),
                title: "T".into(),
            },
            client_only: true,
        },
    });
    assert!(app.entries[0].client_only);
    assert_eq!(app.entries[0].project.as_ref().unwrap().slug, "s");
    app.handle_event(mcmods_tui::event::AppEvent::Check {
        generation: app.generation,
        msg: CheckMsg::Status(
            sha.clone(),
            UpdateStatus::Available {
                source: Source::Modrinth,
                latest: "2".into(),
            },
        ),
    });
    app.handle_event(mcmods_tui::event::AppEvent::Check {
        generation: app.generation,
        msg: CheckMsg::Update(
            sha,
            UpdateInfo::CurseForge {
                mod_id: 1,
                file_id: 2,
                filename: "f".into(),
                website_url: None,
            },
        ),
    });
    assert!(app.entries[0].update_info.is_some());
    let out = render_text(&mut app, 100, 8);
    assert!(out.contains('C'));
    let _ = scan_dir(d.path());
}
