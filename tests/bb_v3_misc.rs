//! Black-box: backup stamp is UTC and matches the message; pane width proportion.
#[path = "common/bb.rs"]
mod bb;
mod common;

use bb::*;
use common::*;

fn utc_now_parts() -> (i64, u32, u32, u32, u32, u32) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    // civil from days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (
        y,
        m,
        d,
        (rem / 3600) as u32,
        ((rem % 3600) / 60) as u32,
        (rem % 60) as u32,
    )
}

#[test]
fn backup_dir_name_is_current_utc_and_message_names_the_real_dir() {
    let root = tempfile::tempdir().unwrap();
    let mods = root.path().join("mods");
    std::fs::create_dir(&mods).unwrap();
    for i in 0..4 {
        fab(&mods, &format!("a{i}.jar"), &format!("a{i}"), &[]);
    }
    let mut app = app_for(&mods);
    let before = utc_now_parts();
    keys(&mut app, "3dd");
    keys(&mut app, "y");
    let after = utc_now_parts();
    let dirs: Vec<String> = std::fs::read_dir(root.path().join("mods_backup"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(dirs.len(), 1);
    let stamp = &dirs[0];
    let ymd: i64 = stamp[..8].parse().unwrap();
    let want_b = before.0 * 10000 + before.1 as i64 * 100 + before.2 as i64;
    let want_a = after.0 * 10000 + after.1 as i64 * 100 + after.2 as i64;
    assert!(ymd == want_b || ymd == want_a, "{stamp} vs {before:?}");
    let hms: u32 = stamp[9..15].parse().unwrap();
    let hb = before.3 * 10000 + before.4 * 100 + before.5;
    let ha = after.3 * 10000 + after.4 * 100 + after.5;
    assert!(
        hms >= hb.saturating_sub(100) && hms <= ha + 100,
        "{stamp} {hb} {ha}"
    );
    assert_eq!(
        msg(&app),
        format!("3件を削除しました (mods_backup/{stamp}/ に移動、u で元に戻せます)")
    );
    // the second operation within the same second gets its own dir and its own message
    keys(&mut app, "dd");
    keys(&mut app, "y");
    let mut dirs: Vec<String> = std::fs::read_dir(root.path().join("mods_backup"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    dirs.sort();
    assert_eq!(dirs.len(), 2, "{dirs:?}");
    assert!(msg(&app).starts_with("1件を削除しました (mods_backup/"));
    let second = dirs.iter().find(|d| *d != stamp).unwrap();
    assert!(
        msg(&app).contains(&format!("mods_backup/{second}/")),
        "{} vs {dirs:?}",
        msg(&app)
    );
}

#[test]
fn pane_takes_roughly_forty_percent_on_the_right() {
    let root = tempfile::tempdir().unwrap();
    let mods = root.path().join("mods");
    std::fs::create_dir(&mods).unwrap();
    Fab {
        name: "Nm",
        ..Fab::new("markerid")
    }
    .write(&mods, "a1.jar");
    let mut app = app_for(&mods);
    keys(&mut app, "i");
    for w in [100u16, 200] {
        let s = render(&mut app, w, 30);
        let line = s
            .lines()
            .find(|l| l.contains("markerid"))
            .expect("pane shows id");
        let col = line
            .find("markerid")
            .map(|b| line[..b].chars().count())
            .unwrap();
        let ratio = col as f64 / w as f64;
        assert!(
            (0.5..0.75).contains(&ratio),
            "w={w} id column {col} ratio {ratio}\n{s}"
        );
    }
}

#[test]
fn late_check_and_icon_results_for_a_deleted_mod_are_harmless() {
    use mcmods_tui::api::{CheckMsg, Source, UpdateStatus};
    use mcmods_tui::event::AppEvent;
    use mcmods_tui::icon::{IconOutcome, IconSlot};
    let root = tempfile::tempdir().unwrap();
    let mods = root.path().join("mods");
    std::fs::create_dir(&mods).unwrap();
    for i in 0..3 {
        fab(&mods, &format!("a{i}.jar"), &format!("a{i}"), &[]);
    }
    let mut app = online_app(&mods);
    app.picker = Some(ratatui_image::picker::Picker::halfblocks());
    keys(&mut app, "i");
    render(&mut app, 120, 30);
    let _ = app.icon_request(); // in flight for a0
    let gone = entry(&app, "a0").sha1.clone();
    keys(&mut app, "dd");
    keys(&mut app, "y");
    let generation = app.generation;
    app.handle_event(AppEvent::Check {
        generation,
        msg: CheckMsg::Status(
            gone.clone(),
            UpdateStatus::Available {
                source: Source::Modrinth,
                latest: "2".into(),
            },
        ),
    });
    app.handle_event(AppEvent::Icon(IconOutcome {
        sha1: gone.clone(),
        image: Some(std::sync::Arc::new(image::DynamicImage::new_rgba8(4, 4))),
        failed_url: Some("http://x/y.png".into()),
    }));
    let _ = IconSlot::Missing;
    for (w, h) in [(120, 30), (79, 5), (0, 0)] {
        let _ = render(&mut app, w, h);
    }
    // the next row gets its own icon request after the delete
    render(&mut app, 120, 30);
    if let Some(mcmods_tui::app::Effect::LoadIcon(r)) = app.icon_request() {
        assert_eq!(r.sha1, app.current_entry().unwrap().sha1);
        assert_ne!(r.sha1, gone);
    }
    keys(&mut app, "u");
    assert_eq!(app.entries.len(), 3);
    let _ = render(&mut app, 120, 30);
}
