mod common;
use common::*;
use mcmods_tui::app::Mode;

#[test]
fn visual_range_follows_movement_both_directions() {
    let (_d, mut app) = numbered_app(10);
    keys(&mut app, "3jv2j");
    assert!(matches!(app.mode, Mode::Visual { .. }));
    assert_eq!(app.visual_range(), Some((3, 5)));
    keys(&mut app, "4k");
    assert_eq!(app.visual_range(), Some((1, 3)));
    keys(&mut app, "G");
    assert_eq!(app.visual_range(), Some((3, 9)));
}

#[test]
fn visual_toggle_range_then_normal() {
    let (d, mut app) = numbered_app(6);
    keys(&mut app, "j");
    keys(&mut app, "v2j<Space>");
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(
        enabled_flags(&app),
        vec![true, false, false, false, true, true]
    );
    let disk = names_on_disk(d.path());
    assert_eq!(disk.iter().filter(|n| n.ends_with(".disabled")).count(), 3);
    assert_eq!(app.visual_range(), None);
}

#[test]
fn visual_enter_also_toggles_and_upper_v_works() {
    let (_d, mut app) = numbered_app(4);
    keys(&mut app, "Vj<CR>");
    assert_eq!(enabled_flags(&app), vec![false, false, true, true]);
    assert!(matches!(app.mode, Mode::Normal));
}

#[test]
fn visual_exit_without_toggle() {
    for exit in ["<Esc>", "v", "V"] {
        let (d, mut app) = numbered_app(4);
        keys(&mut app, &format!("vjj{exit}"));
        assert!(matches!(app.mode, Mode::Normal), "exit via {exit}");
        assert_eq!(enabled_flags(&app), vec![true; 4]);
        assert!(names_on_disk(d.path()).iter().all(|n| n.ends_with(".jar")));
        keys(&mut app, "u");
        assert_eq!(enabled_flags(&app), vec![true; 4]);
    }
}

#[test]
fn undo_redo_single_toggle() {
    let (d, mut app) = numbered_app(3);
    keys(&mut app, "<Space>");
    assert!(!app.entries[0].enabled);
    keys(&mut app, "u");
    assert!(app.entries[0].enabled);
    assert!(names_on_disk(d.path()).iter().all(|n| n.ends_with(".jar")));
    keys(&mut app, "<C-r>");
    assert!(!app.entries[0].enabled);
    assert!(names_on_disk(d.path()).contains(&"name00.jar.disabled".to_string()));
}

#[test]
fn visual_range_is_one_undo_operation() {
    let (d, mut app) = numbered_app(5);
    keys(&mut app, "<Space>"); // op 1: toggle 0
    keys(&mut app, "jvjj<Space>"); // op 2: toggle 1..=3
    assert_eq!(enabled_flags(&app), vec![false, false, false, false, true]);
    keys(&mut app, "u");
    assert_eq!(
        enabled_flags(&app),
        vec![false, true, true, true, true],
        "whole range undone at once"
    );
    keys(&mut app, "u");
    assert_eq!(enabled_flags(&app), vec![true; 5]);
    assert!(names_on_disk(d.path()).iter().all(|n| n.ends_with(".jar")));
    keys(&mut app, "<C-r>");
    assert_eq!(enabled_flags(&app), vec![false, true, true, true, true]);
    keys(&mut app, "<C-r>");
    assert_eq!(enabled_flags(&app), vec![false, false, false, false, true]);
    assert_eq!(
        names_on_disk(d.path())
            .iter()
            .filter(|n| n.ends_with(".disabled"))
            .count(),
        4
    );
}

#[test]
fn fresh_toggle_clears_redo() {
    let (_d, mut app) = numbered_app(3);
    keys(&mut app, "<Space>u");
    assert_eq!(enabled_flags(&app), vec![true; 3]);
    keys(&mut app, "j<Space>"); // fresh toggle
    keys(&mut app, "<C-r>");
    assert_eq!(
        enabled_flags(&app),
        vec![true, false, true],
        "redo must be a no-op"
    );
}

#[test]
fn undo_redo_with_nothing_to_do() {
    let (_d, mut app) = numbered_app(3);
    keys(&mut app, "u<C-r>u<C-r>");
    assert_eq!(enabled_flags(&app), vec![true; 3]);
    assert!(!app.should_quit);
    keys(&mut app, "<Space>u u<C-r><C-r>");
    assert_eq!(enabled_flags(&app), vec![false, true, true]);
}

#[test]
fn undo_after_scrolling_away_still_affects_original_mod() {
    let (_d, mut app) = numbered_app(8);
    keys(&mut app, "3j<Space>G");
    assert!(!app.entries[3].enabled);
    keys(&mut app, "u");
    assert!(app.entries[3].enabled);
}

#[test]
fn undo_survives_reload_resort() {
    // After a toggle the sort order may change (name.jar vs name.jar.disabled);
    // undo must track the mod, not the row index.
    let d = tempfile::tempdir().unwrap();
    write_fabric(d.path(), "a.jar", "Alpha", "1");
    write_fabric(d.path(), "b.jar", "Beta", "1");
    let mut app = app_for(d.path());
    keys(&mut app, "<Space>");
    app.set_entries(mcmods_tui::mods::scan_dir(d.path()).unwrap());
    keys(&mut app, "u");
    let disk = names_on_disk(d.path());
    assert_eq!(disk, vec!["a.jar", "b.jar"]);
}

#[test]
fn cursor_stays_in_range_after_everything() {
    let (_d, mut app) = numbered_app(5);
    keys(&mut app, "GvggG<Space>uu<C-r>");
    assert!(app.cursor < 5);
}
