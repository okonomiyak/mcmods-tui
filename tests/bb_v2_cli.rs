//! Black-box tests of the binary: `--export` / `--output`.
#[path = "common/bb.rs"]
mod bb;
mod common;

use bb::*;
use serde_json::Value;
use std::process::{Command, Output, Stdio};

fn run(args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_mcmods-tui"));
    c.args(args)
        .stdin(Stdio::null())
        .env_remove("CURSEFORGE_API_KEY");
    c.output().unwrap()
}

fn mods() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "a.jar", "a", &["ghost"]);
    fab(d.path(), "b.jar.disabled", "b", &[]);
    d
}

#[test]
fn export_json_to_stdout_offline() {
    let d = mods();
    let o = run(&["--export", "json", "--offline", d.path().to_str().unwrap()]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_slice(&o.stdout).expect("stdout is only the JSON");
    assert_eq!(v.as_array().unwrap().len(), 2);
    assert_eq!(v[0]["name"], "a");
}

#[test]
fn export_csv_and_md_to_file() {
    let d = mods();
    let out = tempfile::tempdir().unwrap();
    for (fmt, ext) in [("csv", "csv"), ("md", "md")] {
        let p = out.path().join(format!("x.{ext}"));
        let o = run(&[
            "--export",
            fmt,
            "--output",
            p.to_str().unwrap(),
            "--offline",
            d.path().to_str().unwrap(),
        ]);
        assert!(
            o.status.success(),
            "{fmt}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        assert!(
            o.stdout.is_empty(),
            "nothing on stdout when --output is given"
        );
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.contains("ghost"), "{t}");
        assert!(t.contains("a.jar") && t.contains("b.jar.disabled"), "{t}");
    }
}

#[test]
fn does_not_modify_mods_dir() {
    let d = mods();
    let before = common::names_on_disk(d.path());
    let o = run(&["--export", "csv", "--offline", d.path().to_str().unwrap()]);
    assert!(o.status.success());
    assert_eq!(common::names_on_disk(d.path()), before);
}

#[test]
fn output_without_export_is_an_error() {
    let d = mods();
    let out = tempfile::tempdir().unwrap();
    let p = out.path().join("x.json");
    let o = run(&[
        "--output",
        p.to_str().unwrap(),
        "--offline",
        d.path().to_str().unwrap(),
    ]);
    assert!(!o.status.success());
    assert!(!p.exists());
    assert!(!o.stderr.is_empty());
}

#[test]
fn errors_go_to_stderr_with_nonzero_exit() {
    let d = mods();
    let out = tempfile::tempdir().unwrap();
    // missing mods dir
    let o = run(&[
        "--export",
        "json",
        "--offline",
        out.path().join("nope").to_str().unwrap(),
    ]);
    assert!(!o.status.success());
    assert!(
        o.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&o.stdout)
    );
    assert!(!o.stderr.is_empty());
    // mods path is a file
    let f = out.path().join("file.txt");
    std::fs::write(&f, "x").unwrap();
    let o = run(&["--export", "json", "--offline", f.to_str().unwrap()]);
    assert!(!o.status.success());
    assert!(!o.stderr.is_empty());
    // unwritable output
    let bad = out.path().join("no/such/dir/x.json");
    let o = run(&[
        "--export",
        "json",
        "--offline",
        "--output",
        bad.to_str().unwrap(),
        d.path().to_str().unwrap(),
    ]);
    assert!(!o.status.success());
    assert!(!o.stderr.is_empty());
    // bad format
    let o = run(&["--export", "xml", "--offline", d.path().to_str().unwrap()]);
    assert!(!o.status.success());
}

#[test]
fn empty_dir_exports_empty_array_with_exit_zero() {
    let d = tempfile::tempdir().unwrap();
    let o = run(&["--export", "json", "--offline", d.path().to_str().unwrap()]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v, serde_json::json!([]));
}
