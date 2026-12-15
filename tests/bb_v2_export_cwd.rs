//! Single test per binary: it changes the process cwd and HOME.
#[path = "common/bb.rs"]
mod bb;
mod common;

use bb::*;
use common::*;

#[test]
fn default_path_is_cwd_and_tilde_is_expanded() {
    let mods = tempfile::tempdir().unwrap();
    fab(mods.path(), "a.jar", "a", &[]);
    let cwd = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    std::env::set_current_dir(cwd.path()).unwrap();
    unsafe { std::env::set_var("HOME", home.path()) };
    let mut app = app_for(mods.path());

    for (fmt, ext) in [("md", "md"), ("csv", "csv"), ("json", "json")] {
        keys(&mut app, &format!(":export {fmt}<CR>"));
        let f = cwd.path().join(format!("mods-list.{ext}"));
        assert!(f.exists(), "{fmt}: msg={}", msg(&app));
        assert!(msg(&app).starts_with("1件を "), "{}", msg(&app));
        assert!(msg(&app).ends_with("に書き出しました"), "{}", msg(&app));
    }
    keys(&mut app, ":export csv ~/out.csv<CR>");
    assert!(home.path().join("out.csv").exists(), "{}", msg(&app));
    assert!(!cwd.path().join("~").exists());
    keys(&mut app, ":export json ~<CR>");
    // exporting onto a directory must fail cleanly
    assert!(
        app.message.as_ref().is_some_and(|m| m.error),
        "{}",
        msg(&app)
    );
    // relative path resolves against cwd
    keys(&mut app, ":export json rel.json<CR>");
    assert!(cwd.path().join("rel.json").exists(), "{}", msg(&app));
}
