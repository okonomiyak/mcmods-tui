//! Black-box tests: `:export` (visible rows, formats, escaping).
#[path = "common/bb.rs"]
mod bb;
mod common;

use bb::*;
use common::*;
use mcmods_tui::api::{CheckMsg, Source, UpdateStatus};
use mcmods_tui::app::App;
use mcmods_tui::event::AppEvent;
use serde_json::Value;

const FIELDS: [&str; 11] = [
    "enabled",
    "name",
    "mod_ids",
    "version",
    "latest",
    "status",
    "source",
    "client_only",
    "missing_deps",
    "file_name",
    "sha1",
];

/// Minimal RFC 4180 parser.
fn parse_csv(s: &str) -> Vec<Vec<String>> {
    let mut rows = vec![];
    let mut row = vec![];
    let mut cell = String::new();
    let mut in_q = false;
    let mut chars = s.chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        any = true;
        if in_q {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cell.push('"');
                } else {
                    in_q = false;
                }
            } else {
                cell.push(c);
            }
        } else {
            match c {
                '"' => in_q = true,
                ',' => row.push(std::mem::take(&mut cell)),
                '\r' => {}
                '\n' => {
                    row.push(std::mem::take(&mut cell));
                    rows.push(std::mem::take(&mut row));
                    any = false;
                }
                _ => cell.push(c),
            }
        }
    }
    if any {
        row.push(cell);
        rows.push(row);
    }
    rows
}

fn status(app: &mut App, name: &str, st: UpdateStatus) {
    let sha = entry(app, name).sha1.clone();
    let generation = app.generation;
    app.handle_event(AppEvent::Check {
        generation,
        msg: CheckMsg::Status(sha, st),
    });
}

fn export(app: &mut App, fmt: &str, path: &std::path::Path) -> String {
    keys(app, &format!(":export {fmt} {}<CR>", path.display()));
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("export file missing ({e}); msg={}", msg(app)))
}

fn tricky_dir() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    Fab {
        name: "Comma, \"Quote\" | Pipe\nNewline",
        version: "1.0,beta",
        ..Fab::new("tricky")
    }
    .write(d.path(), "tricky, \"x\".jar");
    Fab {
        provides: &["alias"],
        depends: &["ghost1", "ghost2"],
        env: Some("client"),
        ..Fab::new("plain")
    }
    .write(d.path(), "plain.jar");
    fab(d.path(), "off.jar.disabled", "off", &[]);
    d
}

#[test]
fn csv_is_quoted_and_round_trips() {
    let d = tricky_dir();
    let mut app = online_app(d.path());
    status(
        &mut app,
        "Comma, \"Quote\" | Pipe\nNewline",
        UpdateStatus::Available {
            source: Source::Modrinth,
            latest: "2.0,x".into(),
        },
    );
    let out = tempfile::tempdir().unwrap();
    let text = export(&mut app, "csv", &out.path().join("o.csv"));
    let rows = parse_csv(&text);
    assert_eq!(rows.len(), 4, "header + 3 rows: {text:?}");
    assert_eq!(rows[0], FIELDS);
    for r in &rows {
        assert_eq!(r.len(), 11, "{r:?}");
    }
    let t = rows.iter().find(|r| r[1].starts_with("Comma")).unwrap();
    assert_eq!(t[1], "Comma, \"Quote\" | Pipe\nNewline");
    assert_eq!(t[3], "1.0,beta");
    assert_eq!(t[4], "2.0,x");
    assert_eq!(t[0], "true");
    assert_eq!(
        t[5],
        entry(&app, "Comma, \"Quote\" | Pipe\nNewline")
            .update
            .label()
    );
    assert_eq!(t[6], "MR");
    assert_eq!(t[9], "tricky, \"x\".jar");
    assert_eq!(t[10], entry(&app, "Comma, \"Quote\" | Pipe\nNewline").sha1);
    let p = rows.iter().find(|r| r[1] == "plain").unwrap();
    assert_eq!(p[0], "true");
    let off = rows.iter().find(|r| r[1] == "off").unwrap();
    assert_eq!(off[0], "false");
    assert_eq!(off[9], "off.jar.disabled");
    assert_eq!(p[4], "", "latest is empty without an update");
    assert_eq!(p[7], "true");
    assert_eq!(p[8], "ghost1;ghost2");
    assert!(p[2].split(';').any(|x| x == "plain"), "{:?}", p[2]);
    assert_eq!(p[9], "plain.jar");
}

#[test]
fn markdown_escapes_pipes_and_keeps_table_shape() {
    let d = tricky_dir();
    let mut app = online_app(d.path());
    let out = tempfile::tempdir().unwrap();
    let text = export(&mut app, "md", &out.path().join("o.md"));
    assert!(text.contains("\\|"), "{text}");
    // every unescaped pipe-separated line has the same number of cells
    let mut counts = vec![];
    for line in text.lines().filter(|l| l.trim_start().starts_with('|')) {
        let mut n = 0;
        let mut prev = ' ';
        for c in line.chars() {
            if c == '|' && prev != '\\' {
                n += 1;
            }
            prev = c;
        }
        counts.push(n);
    }
    assert!(counts.len() >= 4, "header + separator + 3 rows: {text}");
    // a literal newline in a cell would break the row; the newline name must stay on one line
    assert!(counts.iter().all(|&n| n == counts[0]), "{counts:?}\n{text}");
    assert!(
        text.lines()
            .any(|l| l.contains("Pipe") && l.contains("Newline")),
        "{text}"
    );
}

#[test]
fn json_is_array_with_all_fields() {
    let d = tricky_dir();
    let mut app = online_app(d.path());
    let out = tempfile::tempdir().unwrap();
    let text = export(&mut app, "json", &out.path().join("o.json"));
    let v: Value = serde_json::from_str(&text).unwrap();
    let a = v.as_array().expect("JSON array");
    assert_eq!(a.len(), 3);
    for o in a {
        for f in FIELDS {
            assert!(o.get(f).is_some(), "missing field {f} in {o}");
        }
        assert!(o["enabled"].is_boolean());
        assert!(o["client_only"].is_boolean());
    }
    let p = a.iter().find(|o| o["name"] == "plain").unwrap();
    assert_eq!(p["enabled"], true);
    assert_eq!(
        a.iter().find(|o| o["name"] == "off").unwrap()["enabled"],
        false
    );
    assert_eq!(p["client_only"], true);
    assert_eq!(p["latest"].as_str().unwrap_or(""), "");
    let md = &p["missing_deps"];
    let ok = md == &serde_json::json!(["ghost1", "ghost2"]) || md == "ghost1;ghost2";
    assert!(ok, "{md}");
    let t = a
        .iter()
        .find(|o| o["name"].as_str().unwrap().starts_with("Comma"))
        .unwrap();
    assert_eq!(t["name"], "Comma, \"Quote\" | Pipe\nNewline");
    assert_eq!(t["file_name"], "tricky, \"x\".jar");
}

#[test]
fn exports_only_visible_rows_in_view_order_and_reports_count() {
    let d = tempfile::tempdir().unwrap();
    for n in ["a", "b", "c", "d"] {
        fab(d.path(), &format!("{n}.jar"), n, &[]);
    }
    let mut app = online_app(d.path());
    status(
        &mut app,
        "d",
        UpdateStatus::Available {
            source: Source::Modrinth,
            latest: "2".into(),
        },
    );
    status(
        &mut app,
        "b",
        UpdateStatus::Available {
            source: Source::Modrinth,
            latest: "2".into(),
        },
    );
    keys(&mut app, ":filter update<CR>:sort name<CR>");
    let out = tempfile::tempdir().unwrap();
    let p = out.path().join("o.csv");
    let text = export(&mut app, "csv", &p);
    let rows = parse_csv(&text);
    assert_eq!(
        rows.iter()
            .skip(1)
            .map(|r| r[1].as_str())
            .collect::<Vec<_>>(),
        ["b", "d"]
    );
    assert_eq!(msg(&app), format!("2件を {} に書き出しました", p.display()));

    // sort affects order; filter all
    keys(&mut app, ":filter all<CR>:sort update<CR>");
    let text = export(&mut app, "json", &out.path().join("o.json"));
    let v: Value = serde_json::from_str(&text).unwrap();
    let order: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["name"].as_str().unwrap())
        .collect();
    assert_eq!(order, ["b", "d", "a", "c"]);
}

#[test]
fn export_of_empty_view_and_errors_do_not_panic() {
    let d = tempfile::tempdir().unwrap();
    fab(d.path(), "a.jar", "a", &[]);
    let mut app = app_for(d.path());
    keys(&mut app, ":filter client<CR>");
    let out = tempfile::tempdir().unwrap();
    let p = out.path().join("o.json");
    let text = export(&mut app, "json", &p);
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        serde_json::json!([])
    );
    assert!(msg(&app).starts_with("0件"), "{}", msg(&app));
    let p = out.path().join("o.csv");
    let text = export(&mut app, "csv", &p);
    assert_eq!(parse_csv(&text).len(), 1, "header only");

    keys(&mut app, ":export xml<CR>");
    assert!(
        app.message.as_ref().is_some_and(|m| m.error),
        "{}",
        msg(&app)
    );
    keys(
        &mut app,
        &format!(
            ":export csv {}<CR>",
            out.path().join("no/such/dir/x.csv").display()
        ),
    );
    assert!(
        app.message.as_ref().is_some_and(|m| m.error),
        "{}",
        msg(&app)
    );
    assert!(
        !out.path().join("no").exists(),
        "must not create parent directories silently"
    );
    keys(&mut app, ":export<CR>");
    // path with spaces
    let sp = out.path().join("with space.md");
    keys(&mut app, &format!(":export md {}<CR>", sp.display()));
    assert!(sp.exists(), "{}", msg(&app));
}
