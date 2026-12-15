mod common;
use common::*;
use mcmods_tui::api::{Source, UpdateStatus};
use mcmods_tui::mods::toggle::{toggle_entry, toggled_name};
use mcmods_tui::mods::{scan_dir, sort_entries};

#[test]
fn toggled_name_roundtrip() {
    assert_eq!(toggled_name("foo.jar", true), "foo.jar.disabled");
    assert_eq!(toggled_name("foo.jar.disabled", false), "foo.jar");
}

#[test]
fn toggle_entry_renames_and_preserves_status() {
    let d = tempfile::tempdir().unwrap();
    write_fabric(d.path(), "foo.jar", "Foo", "1.0");
    let mut e = scan_dir(d.path()).unwrap().remove(0);
    e.update = UpdateStatus::UpToDate(Source::Modrinth);
    let sha = e.sha1.clone();
    toggle_entry(&mut e).unwrap();
    assert!(!e.enabled);
    assert_eq!(e.file_name, "foo.jar.disabled");
    assert_eq!(names_on_disk(d.path()), vec!["foo.jar.disabled"]);
    assert_eq!(e.update, UpdateStatus::UpToDate(Source::Modrinth));
    assert_eq!(e.sha1, sha);
    toggle_entry(&mut e).unwrap();
    assert!(e.enabled);
    assert_eq!(names_on_disk(d.path()), vec!["foo.jar"]);
}

#[test]
fn toggle_conflict_refuses_and_changes_nothing() {
    let d = tempfile::tempdir().unwrap();
    write_jar(d.path(), "foo.jar", b"A");
    write_jar(d.path(), "foo.jar.disabled", b"B");
    let mut entries = scan_dir(d.path()).unwrap();
    sort_entries(&mut entries);
    let mut e = entries
        .into_iter()
        .find(|e| e.file_name == "foo.jar")
        .unwrap();
    assert!(toggle_entry(&mut e).is_err());
    assert!(e.enabled);
    assert_eq!(e.file_name, "foo.jar");
    assert_eq!(std::fs::read(d.path().join("foo.jar")).unwrap(), b"A");
    assert_eq!(
        std::fs::read(d.path().join("foo.jar.disabled")).unwrap(),
        b"B"
    );
}

#[test]
fn toggle_conflict_other_direction() {
    let d = tempfile::tempdir().unwrap();
    write_jar(d.path(), "foo.jar", b"A");
    write_jar(d.path(), "foo.jar.disabled", b"B");
    let mut e = scan_dir(d.path())
        .unwrap()
        .into_iter()
        .find(|e| e.file_name == "foo.jar.disabled")
        .unwrap();
    assert!(toggle_entry(&mut e).is_err());
    assert!(!e.enabled);
    assert_eq!(std::fs::read(d.path().join("foo.jar")).unwrap(), b"A");
    assert_eq!(
        std::fs::read(d.path().join("foo.jar.disabled")).unwrap(),
        b"B"
    );
}

#[test]
fn toggle_missing_file_is_error_not_panic() {
    let d = tempfile::tempdir().unwrap();
    write_fabric(d.path(), "foo.jar", "Foo", "1.0");
    let mut e = scan_dir(d.path()).unwrap().remove(0);
    std::fs::remove_file(d.path().join("foo.jar")).unwrap();
    assert!(toggle_entry(&mut e).is_err());
    assert!(e.enabled, "entry unchanged on failure");
}

#[test]
fn space_toggles_selected_on_disk() {
    let (d, mut app) = numbered_app(3);
    keys(&mut app, "j<Space>");
    assert_eq!(enabled_flags(&app), vec![true, false, true]);
    assert!(names_on_disk(d.path()).contains(&"name01.jar.disabled".to_string()));
    keys(&mut app, "<CR>");
    assert_eq!(enabled_flags(&app), vec![true, true, true]);
    assert!(names_on_disk(d.path()).contains(&"name01.jar".to_string()));
}

#[test]
fn app_toggle_conflict_shows_error_and_keeps_disk() {
    let d = tempfile::tempdir().unwrap();
    write_jar(d.path(), "a.jar", b"A");
    write_jar(d.path(), "a.jar.disabled", b"B");
    let mut app = app_for(d.path());
    keys(&mut app, "<Space>");
    assert!(
        app.message.as_ref().is_some_and(|m| m.error),
        "msg {:?}",
        msg(&app)
    );
    assert_eq!(names_on_disk(d.path()), vec!["a.jar", "a.jar.disabled"]);
    // failed toggle must not be undoable (nothing happened)
    keys(&mut app, "u");
    assert_eq!(names_on_disk(d.path()), vec!["a.jar", "a.jar.disabled"]);
    assert_eq!(std::fs::read(d.path().join("a.jar")).unwrap(), b"A");
    assert_eq!(
        std::fs::read(d.path().join("a.jar.disabled")).unwrap(),
        b"B"
    );
}

#[test]
fn visual_range_partial_conflict_toggles_others() {
    let d = tempfile::tempdir().unwrap();
    write_jar(d.path(), "a.jar", b"A");
    write_jar(d.path(), "b.jar", b"B");
    write_jar(d.path(), "b.jar.disabled", b"B2"); // b.jar conflicts
    write_jar(d.path(), "c.jar", b"C");
    let mut app = app_for(d.path());
    // entries: a.jar, b.jar, b.jar.disabled, c.jar
    keys(&mut app, "vGj<Space>");
    let disk = names_on_disk(d.path());
    assert!(disk.contains(&"a.jar.disabled".to_string()), "{disk:?}");
    assert!(disk.contains(&"c.jar.disabled".to_string()), "{disk:?}");
    assert_eq!(std::fs::read(d.path().join("b.jar")).unwrap(), b"B");
    assert_eq!(
        std::fs::read(d.path().join("b.jar.disabled")).unwrap(),
        b"B2"
    );
    assert!(app.message.as_ref().is_some_and(|m| m.error));
}
