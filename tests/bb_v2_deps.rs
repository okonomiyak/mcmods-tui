//! Black-box tests: dependency check, disable guard, client-only metadata.
#[path = "common/bb.rs"]
mod bb;
mod common;

use bb::*;
use common::*;
use mcmods_tui::mods::testutil::build_jar_bytes;
use serde_json::json;

fn missing(app: &mcmods_tui::app::App, name: &str) -> Vec<String> {
    let mut v = entry(app, name).missing_deps.clone();
    v.sort();
    v
}

#[test]
fn fabric_missing_dep_and_builtin_ids_ignored() {
    let d = tempfile::tempdir().unwrap();
    fab(
        d.path(),
        "a.jar",
        "a",
        &[
            "minecraft",
            "java",
            "fabricloader",
            "fabric-loader",
            "quilt_loader",
            "forge",
            "neoforge",
            "fml",
            "javafml",
            "lowcodefml",
            "mcp",
            "zlib",
        ],
    );
    let app = app_for(d.path());
    assert_eq!(missing(&app, "a"), vec!["zlib"]);
}

#[test]
fn present_dep_satisfies_and_disabled_provider_does_not() {
    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "a.jar", "a", &["b"]);
    fab(d.path(), "b.jar", "b", &[]);
    let app = app_for(d.path());
    assert!(missing(&app, "a").is_empty());

    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "a.jar", "a", &["b"]);
    fab(d.path(), "b.jar.disabled", "b", &[]);
    let app = app_for(d.path());
    assert_eq!(missing(&app, "a"), vec!["b"]);
}

#[test]
fn disabled_mod_is_not_checked() {
    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "a.jar.disabled", "a", &["nothing"]);
    let app = app_for(d.path());
    assert!(missing(&app, "a").is_empty());
}

#[test]
fn fabric_provides_and_nested_jars_provide() {
    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "a.jar", "a", &["alias", "inner", "deep"]);
    // `deep` is the id of the 2nd-level nested mod
    let deep2 = Fab::new("deep").jar(&[]);
    let inner = Fab {
        jars: &["META-INF/jars/deep.jar"],
        ..Fab::new("inner")
    }
    .jar(&[("META-INF/jars/deep.jar", &deep2)]);
    let outer = Fab {
        provides: &["alias"],
        jars: &["META-INF/jars/inner.jar"],
        ..Fab::new("outer")
    }
    .jar(&[("META-INF/jars/inner.jar", &inner)]);
    std::fs::write(d.path().join("outer.jar"), outer).unwrap();
    let app = app_for(d.path());
    assert!(
        missing(&app, "a").is_empty(),
        "got {:?}",
        missing(&app, "a")
    );
}

#[test]
fn quilt_depends_provides_and_optional() {
    let d = tempfile::tempdir().unwrap();
    let q = json!({"schema_version":1,"quilt_loader":{
        "group":"g","id":"q","version":"1.0",
        "provides":["qalias", {"id":"qalias2"}],
        "depends":["plain", {"id":"obj"}, {"id":"opt","optional":true}, "qalias", {"id":"qalias2"}]
    }});
    std::fs::write(d.path().join("q.jar"), quilt_jar(&q)).unwrap();
    let app = app_for(d.path());
    let m = missing(&app, &app.entries[0].name.clone());
    assert_eq!(m, vec!["obj", "plain"]);
}

#[test]
fn quilt_nested_jars_provide() {
    let d = tempfile::tempdir().unwrap();
    let inner = Fab::new("innerlib").jar(&[]);
    let q = json!({"schema_version":1,"quilt_loader":{
        "group":"g","id":"q","version":"1.0","depends":["innerlib"],
        "jars":["META-INF/jars/inner.jar"]}});
    let qs = q.to_string();
    let jar = build_jar_bytes(&[
        ("quilt.mod.json", qs.as_bytes()),
        ("META-INF/jars/inner.jar", &inner),
    ]);
    std::fs::write(d.path().join("q.jar"), jar).unwrap();
    let app = app_for(d.path());
    assert!(app.entries[0].missing_deps.is_empty());
}

const FORGE_TOML: &str = r#"
modLoader="javafml"
loaderVersion="[1,)"
[[mods]]
modId="m1"
version="1.0"
displayName="M1"
[[mods]]
modId="m2"
version="1.0"
displayName="M2"
[[dependencies.m1]]
modId="req_mandatory"
mandatory=true
versionRange="[1,)"
[[dependencies.m1]]
modId="req_type"
type="required"
[[dependencies.m1]]
modId="opt_mandatory_false"
mandatory=false
[[dependencies.m1]]
modId="opt_type"
type="optional"
[[dependencies.m1]]
modId="client_dep"
mandatory=true
side="CLIENT"
[[dependencies.m1]]
modId="forge"
mandatory=true
[[dependencies.m1]]
modId="minecraft"
mandatory=true
[[dependencies.m2]]
modId="m1"
mandatory=true
[[dependencies.m2]]
modId="fromjarjar"
mandatory=true
"#;

#[test]
fn forge_mods_toml_dependency_rules_and_multiple_mods() {
    let d = tempfile::tempdir().unwrap();
    let meta =
        json!({"jars":[{"path":"META-INF/jarjar/fromjarjar.jar","identifier":{}}]}).to_string();
    let nested = Fab::new("fromjarjar").jar(&[]);
    let jar = forge_jar(
        FORGE_TOML,
        &[
            ("META-INF/jarjar/metadata.json", meta.as_bytes()),
            ("META-INF/jarjar/fromjarjar.jar", &nested),
        ],
    );
    std::fs::write(d.path().join("f.jar"), jar).unwrap();
    let app = app_for(d.path());
    let e = &app.entries[0];
    assert!(e.mod_ids.contains(&"m1".to_string()) && e.mod_ids.contains(&"m2".to_string()));
    // m1 and m2 are both inside this jar; m2 -> m1 is satisfied internally.
    let mut m = e.missing_deps.clone();
    m.sort();
    assert_eq!(m, vec!["req_mandatory", "req_type"]);
}

#[test]
fn neoforge_toml_works_too() {
    let d = tempfile::tempdir().unwrap();
    let toml = r#"
modLoader="javafml"
[[mods]]
modId="n1"
version="1"
[[dependencies.n1]]
modId="neoforge"
type="required"
[[dependencies.n1]]
modId="needed"
type="required"
"#;
    std::fs::write(d.path().join("n.jar"), neoforge_jar(toml, &[])).unwrap();
    let app = app_for(d.path());
    assert_eq!(app.entries[0].missing_deps, vec!["needed".to_string()]);
}

#[test]
fn client_only_metadata_detection() {
    let d = tempfile::tempdir().unwrap();
    Fab {
        env: Some("client"),
        ..Fab::new("fc")
    }
    .write(d.path(), "fc.jar");
    Fab {
        env: Some("*"),
        ..Fab::new("fstar")
    }
    .write(d.path(), "fstar.jar");
    Fab::new("fnone").write(d.path(), "fnone.jar");
    let q = json!({"schema_version":1,"quilt_loader":{"group":"g","id":"qc","version":"1"},
                   "minecraft":{"environment":"client"}});
    std::fs::write(d.path().join("qc.jar"), quilt_jar(&q)).unwrap();
    let q2 = json!({"schema_version":1,"quilt_loader":{"group":"g","id":"qs","version":"1"},
                   "minecraft":{"environment":"*"}});
    std::fs::write(d.path().join("qs.jar"), quilt_jar(&q2)).unwrap();
    let toml_c =
        "modLoader=\"javafml\"\nclientSideOnly=true\n[[mods]]\nmodId=\"tc\"\nversion=\"1\"\n";
    std::fs::write(d.path().join("tc.jar"), forge_jar(toml_c, &[])).unwrap();
    let toml_n = "modLoader=\"javafml\"\n[[mods]]\nmodId=\"tn\"\nversion=\"1\"\n";
    std::fs::write(d.path().join("tn.jar"), forge_jar(toml_n, &[])).unwrap();
    let app = app_for(d.path());
    let co = |n: &str| entry(&app, n).client_only;
    assert!(co("fc"));
    assert!(!co("fstar"));
    assert!(!co("fnone"));
    assert!(co("qc"));
    assert!(!co("qs"));
    assert!(co("tc"));
    assert!(!co("tn"));
}

// ---------- disable guard ----------

fn guard_dir() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    // names sort: app (needs lib), lib, other
    fab(d.path(), "a_app.jar", "app", &["lib"]);
    fab(d.path(), "b_lib.jar", "lib", &[]);
    fab(d.path(), "c_other.jar", "other", &[]);
    d
}

fn on_disk(d: &tempfile::TempDir) -> Vec<String> {
    names_on_disk(d.path())
}

#[test]
fn guard_prompts_and_confirm_variants() {
    for (answer, disables) in [
        ("y", true),
        ("Y", true),
        ("n", false),
        ("N", false),
        ("<Esc>", false),
    ] {
        let d = guard_dir();
        let mut app = app_for(d.path());
        keys(&mut app, "j"); // lib
        keys(&mut app, " ");
        assert_eq!(
            prompt(&app).as_deref(),
            Some("app が lib に依存しています。無効にしますか? (y/n)"),
            "names={:?}",
            names(&app)
        );
        assert_eq!(on_disk(&d), ["a_app.jar", "b_lib.jar", "c_other.jar"]);
        keys(&mut app, answer);
        assert!(prompt(&app).is_none());
        if disables {
            assert!(on_disk(&d).contains(&"b_lib.jar.disabled".to_string()));
            assert_eq!(entry(&app, "app").missing_deps, vec!["lib".to_string()]);
        } else {
            assert_eq!(on_disk(&d), ["a_app.jar", "b_lib.jar", "c_other.jar"]);
            assert!(entry(&app, "app").missing_deps.is_empty());
        }
    }
}

#[test]
fn guard_not_triggered_for_unrelated_or_enabling_or_dependent() {
    let d = guard_dir();
    let mut app = app_for(d.path());
    keys(&mut app, " "); // app itself: nobody depends on it
    assert!(prompt(&app).is_none());
    keys(&mut app, "jj ");
    assert!(prompt(&app).is_none(), "unrelated mod");
    // Disable lib (app is disabled now, so no dependents)
    keys(&mut app, "k ");
    assert!(prompt(&app).is_none(), "dependent already disabled");
    // Enable lib again: no prompt
    keys(&mut app, " ");
    assert!(prompt(&app).is_none());
}

#[test]
fn guard_lists_up_to_three_then_count() {
    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "lib.jar", "lib", &[]);
    for i in 0..5 {
        fab(d.path(), &format!("u{i}.jar"), &format!("u{i}"), &["lib"]);
    }
    let mut app = app_for(d.path());
    let idx = app.entries.iter().position(|e| e.name == "lib").unwrap();
    keys(&mut app, &format!("{}G", idx + 1));
    keys(&mut app, " ");
    let p = prompt(&app).expect("prompt");
    assert!(
        p.contains("lib に依存しています。無効にしますか? (y/n)"),
        "{p}"
    );
    assert!(p.contains("他2件"), "{p}");
    let listed = (0..5).filter(|i| p.contains(&format!("u{i}"))).count();
    assert_eq!(listed, 3, "{p}");

    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "lib.jar", "lib", &[]);
    for i in 0..3 {
        fab(d.path(), &format!("u{i}.jar"), &format!("u{i}"), &["lib"]);
    }
    let mut app = app_for(d.path());
    let idx = app.entries.iter().position(|e| e.name == "lib").unwrap();
    keys(&mut app, &format!("{}G", idx + 1));
    keys(&mut app, " ");
    let p = prompt(&app).expect("prompt");
    assert!(
        !p.contains("他"),
        "exactly 3 dependents must not say 他N件: {p}"
    );
}

#[test]
fn guard_mutual_dependencies() {
    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "a.jar", "a", &["b"]);
    fab(d.path(), "b.jar", "b", &["a"]);
    let mut app = app_for(d.path());
    keys(&mut app, " ");
    assert!(prompt(&app).is_some(), "single toggle of a mutual dep");
    keys(&mut app, "n");
    assert_eq!(on_disk(&d), ["a.jar", "b.jar"]);
    // visual range containing both: no prompt, both disabled
    keys(&mut app, "Vj ");
    assert!(prompt(&app).is_none());
    assert_eq!(on_disk(&d), ["a.jar.disabled", "b.jar.disabled"]);
}

#[test]
fn guard_visual_range_dependency_and_dependent_together() {
    let d = guard_dir(); // app -> lib, other
    let mut app = app_for(d.path());
    keys(&mut app, "Vj "); // app + lib
    assert!(prompt(&app).is_none(), "{:?}", prompt(&app));
    assert_eq!(
        on_disk(&d),
        ["a_app.jar.disabled", "b_lib.jar.disabled", "c_other.jar"]
    );
}

#[test]
fn guard_visual_range_with_outside_dependent_prompts_once() {
    let d = guard_dir();
    let mut app = app_for(d.path());
    keys(&mut app, "jVj "); // lib + other; app (enabled, outside) depends on lib
    let p = prompt(&app).expect("prompt");
    assert!(p.contains("app が lib に依存"), "{p}");
    assert_eq!(
        on_disk(&d),
        ["a_app.jar", "b_lib.jar", "c_other.jar"],
        "nothing renamed before answer"
    );
    keys(&mut app, "n");
    assert_eq!(
        on_disk(&d),
        ["a_app.jar", "b_lib.jar", "c_other.jar"],
        "cancel renames nothing, not even `other`"
    );
    keys(&mut app, "<Esc>gg");
    keys(&mut app, "jVj ");
    keys(&mut app, "y");
    assert_eq!(
        on_disk(&d),
        ["a_app.jar", "b_lib.jar.disabled", "c_other.jar.disabled"]
    );
    // one undo reverts the whole operation
    keys(&mut app, "u");
    assert_eq!(on_disk(&d), ["a_app.jar", "b_lib.jar", "c_other.jar"]);
}

#[test]
fn guard_not_applied_to_undo_redo_and_deps_recomputed() {
    let d = guard_dir();
    let mut app = app_for(d.path());
    keys(&mut app, "j ");
    keys(&mut app, "y"); // lib disabled, app missing lib
    assert_eq!(entry(&app, "app").missing_deps, vec!["lib".to_string()]);
    keys(&mut app, "u");
    assert!(prompt(&app).is_none());
    assert!(entry(&app, "app").missing_deps.is_empty());
    keys(&mut app, "<C-r>");
    assert!(prompt(&app).is_none(), "redo must not prompt");
    assert_eq!(
        on_disk(&d),
        ["a_app.jar", "b_lib.jar.disabled", "c_other.jar"]
    );
    assert_eq!(entry(&app, "app").missing_deps, vec!["lib".to_string()]);
}

#[test]
fn guard_provides_via_nested_jar() {
    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "a_user.jar", "user", &["innerlib"]);
    let inner = Fab::new("innerlib").jar(&[]);
    let host = Fab {
        jars: &["META-INF/jars/i.jar"],
        ..Fab::new("host")
    }
    .jar(&[("META-INF/jars/i.jar", &inner)]);
    std::fs::write(d.path().join("b_host.jar"), host).unwrap();
    let mut app = app_for(d.path());
    keys(&mut app, " ");
    let p = prompt(&app).expect("host provides innerlib via nested jar");
    assert!(p.contains("user が"), "{p}");
    assert!(p.contains("innerlib") || p.contains("host"), "{p}");
}

#[test]
fn guard_with_alternative_provider_still_enabled() {
    // Two providers of the same id: disabling one leaves the dep satisfied.
    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "a_user.jar", "user", &["lib"]);
    fab(d.path(), "b_lib1.jar", "lib", &[]);
    Fab {
        provides: &["lib"],
        ..Fab::new("libfork")
    }
    .write(d.path(), "c_libfork.jar");
    let mut app = app_for(d.path());
    assert_eq!(names(&app)[0], "lib");
    keys(&mut app, " ");
    assert!(
        prompt(&app).is_none(),
        "another enabled mod still provides `lib`: {:?}",
        prompt(&app)
    );
}

#[test]
fn deps_recomputed_after_reload_and_marker_rendering() {
    let d = guard_dir();
    let mut app = app_for(d.path());
    keys(&mut app, "j ");
    keys(&mut app, "y");
    let out = render(&mut app, 120, 20);
    assert!(out.contains('⚠'), "{out}");
    // select the app row: bottom line shows missing deps
    keys(&mut app, "k");
    app.message = None;
    let out: String = render(&mut app, 120, 20).split_whitespace().collect();
    assert!(out.contains("依存不足:lib"), "{out}");
    // external re-enable + rescan
    std::fs::rename(
        d.path().join("b_lib.jar.disabled"),
        d.path().join("b_lib.jar"),
    )
    .unwrap();
    let entries = mcmods_tui::mods::scan_dir(d.path()).unwrap();
    app.set_entries(entries);
    assert!(entry(&app, "app").missing_deps.is_empty());
}

#[test]
fn client_marker_rendered() {
    let d = tempfile::tempdir().unwrap();
    Fab {
        env: Some("client"),
        ..Fab::new("clientmod")
    }
    .write(d.path(), "c.jar");
    let mut app = app_for(d.path());
    let out = render(&mut app, 100, 10);
    let row = out.lines().find(|l| l.contains("clientmod")).unwrap();
    assert!(row.contains('C'), "{row}");
    let _ = &mut app;
}

// ---------- edge cases ----------

#[test]
fn malformed_metadata_does_not_panic() {
    let d = tempfile::tempdir().unwrap();
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("f1.jar", build_jar_bytes(&[("fabric.mod.json", b"{\"id\":\"f1\",\"version\":\"1\",\"depends\":[\"x\"],\"provides\":{\"a\":1},\"jars\":[1,{\"file\":3},{}]}")])),
        ("f2.jar", build_jar_bytes(&[("fabric.mod.json", b"{\"id\":\"f2\",\"depends\":null,\"provides\":null,\"jars\":null,\"environment\":5}")])),
        ("f3.jar", build_jar_bytes(&[("fabric.mod.json", b"{\"id\":\"f3\",\"jars\":[{\"file\":\"missing.jar\"},{\"file\":\"META-INF/bad.jar\"}]}"), ("META-INF/bad.jar", b"not a zip")])),
        ("q1.jar", build_jar_bytes(&[("quilt.mod.json", b"{\"quilt_loader\":{\"id\":\"q1\",\"depends\":[1,null,{\"x\":1}],\"provides\":[2,{}]}}")])),
        ("t1.jar", build_jar_bytes(&[("META-INF/mods.toml", b"[[mods]]\nmodId=\"t1\"\n[[dependencies.t1]]\nmodId=5\nmandatory=\"yes\"\n[dependencies]\nx=1\n")])),
        ("t2.jar", build_jar_bytes(&[("META-INF/mods.toml", b"this is = = not toml [[[")])),
        ("j1.jar", build_jar_bytes(&[("META-INF/mods.toml", b"[[mods]]\nmodId=\"j1\"\n"), ("META-INF/jarjar/metadata.json", b"{\"jars\":[{\"path\":\"nope.jar\"},{\"path\":5},{}]}")])),
        ("j2.jar", build_jar_bytes(&[("META-INF/mods.toml", b"[[mods]]\nmodId=\"j2\"\n"), ("META-INF/jarjar/metadata.json", b"garbage")])),
    ];
    for (n, b) in cases {
        std::fs::write(d.path().join(n), b).unwrap();
    }
    let mut app = app_for(d.path());
    assert_eq!(app.entries.len(), 8);
    keys(
        &mut app,
        ":filter deps<CR>:filter client<CR>:export json /dev/null<CR>",
    );
    let _ = render(&mut app, 100, 20);
}

#[test]
fn nested_jar_chain_depth_one_to_three_provides() {
    // outer -> n1 -> n2 -> n3 ; each level has its own id
    let n3 = Fab::new("lvl3").jar(&[]);
    let n2 = Fab {
        jars: &["x/n3.jar"],
        ..Fab::new("lvl2")
    }
    .jar(&[("x/n3.jar", &n3)]);
    let n1 = Fab {
        jars: &["x/n2.jar"],
        ..Fab::new("lvl1")
    }
    .jar(&[("x/n2.jar", &n2)]);
    let outer = Fab {
        jars: &["x/n1.jar"],
        ..Fab::new("outer")
    }
    .jar(&[("x/n1.jar", &n1)]);
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("outer.jar"), outer).unwrap();
    fab(d.path(), "user.jar", "user", &["lvl1", "lvl2", "lvl3"]);
    let app = app_for(d.path());
    assert!(
        entry(&app, "user").missing_deps.is_empty(),
        "{:?}",
        entry(&app, "user").missing_deps
    );
}

#[test]
fn deeply_nested_chain_terminates() {
    let mut inner = Fab::new("l9").jar(&[]);
    for i in (0..9).rev() {
        let id = format!("l{i}");
        inner = Fab {
            jars: &["x/n.jar"],
            ..Fab::new(&id)
        }
        .jar(&[("x/n.jar", &inner)]);
    }
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("outer.jar"), inner).unwrap();
    let app = app_for(d.path());
    assert_eq!(app.entries.len(), 1);
}

#[test]
fn forge_dependency_without_mandatory_or_type_is_not_required() {
    let toml = "modLoader=\"javafml\"\n[[mods]]\nmodId=\"m\"\nversion=\"1\"\n[[dependencies.m]]\nmodId=\"unspecified\"\n[[dependencies.m]]\nmodId=\"req\"\nmandatory=true\n";
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("m.jar"), forge_jar(toml, &[])).unwrap();
    let app = app_for(d.path());
    assert_eq!(app.entries[0].missing_deps, vec!["req".to_string()]);
}

#[test]
fn guard_with_two_providers_both_in_range_prompts() {
    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "a_user.jar", "user", &["lib"]);
    fab(d.path(), "b_lib1.jar", "lib", &[]);
    Fab {
        provides: &["lib"],
        ..Fab::new("libfork")
    }
    .write(d.path(), "c_libfork.jar");
    let mut app = app_for(d.path());
    assert_eq!(names(&app), ["lib", "libfork", "user"]);
    keys(&mut app, "Vj ");
    assert!(
        prompt(&app).is_some(),
        "both providers of `lib` are being disabled"
    );
    keys(&mut app, "n");
    assert_eq!(
        on_disk_of(&d),
        ["a_user.jar", "b_lib1.jar", "c_libfork.jar"]
    );
}

fn on_disk_of(d: &tempfile::TempDir) -> Vec<String> {
    names_on_disk(d.path())
}

#[test]
fn guard_ignores_self_dependency() {
    let d = tempfile::tempdir().unwrap();
    let inner = Fab::new("inner").jar(&[]);
    let host = Fab {
        jars: &["x/i.jar"],
        depends: &["inner"],
        ..Fab::new("host")
    }
    .jar(&[("x/i.jar", &inner)]);
    std::fs::write(d.path().join("host.jar"), host).unwrap();
    let mut app = app_for(d.path());
    assert!(app.entries[0].missing_deps.is_empty());
    keys(&mut app, " ");
    assert!(prompt(&app).is_none(), "{:?}", prompt(&app));
}

#[test]
fn guard_four_dependents_says_one_more() {
    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "lib.jar", "lib", &[]);
    for i in 0..4 {
        fab(d.path(), &format!("u{i}.jar"), &format!("u{i}"), &["lib"]);
    }
    let mut app = app_for(d.path());
    let idx = app.entries.iter().position(|e| e.name == "lib").unwrap();
    keys(&mut app, &format!("{}G ", idx + 1));
    let p = prompt(&app).unwrap();
    assert!(p.contains("他1件"), "{p}");
}

#[test]
fn guard_in_filtered_view_and_cancel_keeps_cursor_valid() {
    let d = guard_dir();
    let mut app = app_for(d.path());
    keys(&mut app, ":filter all<CR>j ");
    assert!(prompt(&app).is_some());
    keys(&mut app, "<Esc>");
    assert!(app.current_entry().is_some());
    keys(&mut app, "<Esc>u");
    assert_eq!(on_disk(&d), ["a_app.jar", "b_lib.jar", "c_other.jar"]);
}

#[test]
fn disabled_dependent_toggled_on_while_dep_disabled_shows_missing() {
    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "a.jar.disabled", "a", &["b"]);
    fab(d.path(), "b.jar.disabled", "b", &[]);
    let mut app = app_for(d.path());
    keys(&mut app, " ");
    assert!(prompt(&app).is_none(), "enabling never prompts");
    assert_eq!(entry(&app, "a").missing_deps, vec!["b".to_string()]);
    keys(&mut app, "j ");
    assert!(prompt(&app).is_none());
    assert!(entry(&app, "a").missing_deps.is_empty());
}
