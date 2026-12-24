//! `--list-addons` と `--check-addon` (TUI もネットワークも使わない)。

use std::fmt::Write;
use std::path::Path;

use super::api::{Owner, State};
use super::{discover, load_disabled, read_manifest, sanitize};
use crate::keymap::notation_seq;
use crate::lua::LuaHost;

pub fn list(dir: &Path, state_dir: Option<&Path>) -> String {
    let disabled = state_dir.map(load_disabled).unwrap_or_default();
    let mut out = String::new();
    for (name, path) in discover(dir) {
        let state = if disabled.contains(&name) {
            crate::t!("addon.state.disabled")
        } else {
            crate::t!("addon.state.loaded")
        };
        let from = super::install::read_record(&path)
            .map(|r| format!("\t{}", r.label()))
            .unwrap_or_default();
        let _ = match read_manifest(&path) {
            Ok(m) => writeln!(
                out,
                "{name}\t{}\t{state}\t{}{from}",
                sanitize(&m.version),
                sanitize(&m.description)
            ),
            Err(e) => writeln!(
                out,
                "{}\t-\t{}\t{e}",
                sanitize(&name),
                crate::t!("addon.state.failed")
            ),
        };
    }
    if out.is_empty() {
        out = format!("{}\n", crate::t!("addon.none"));
    }
    out
}

/// アドオンを読み込んで、登録されるものを返す。失敗は Err。
pub fn check(path: &Path) -> Result<String, String> {
    let dir = std::path::absolute(path).map_err(|e| e.to_string())?;
    // `dir/` や `dir/.` でもフォルダ名が取れるようにする
    let dir: std::path::PathBuf = dir.components().collect();
    let m = read_manifest(&dir)?;
    let mut host = LuaHost::new(None, false);
    {
        let mut sh = host.shared.borrow_mut();
        sh.reg.offline = true;
        sh.reg.owners.push(Owner::new(m.name.clone(), dir));
    }
    host.load_addon(1)?;
    let sh = host.shared.borrow();
    if sh.reg.owners[1].state != State::Loaded {
        return Err(sh.reg.owners[1].error.clone().unwrap_or_default());
    }
    let mut out = format!("OK {} {}\n", m.name, sanitize(&m.version));
    for c in &sh.reg.commands {
        let _ = writeln!(out, "command :{}  {}", c.name, c.desc);
    }
    for e in &sh.reg.events {
        let _ = writeln!(out, "event {}", e.event);
    }
    for t in &sh.reg.timers {
        let kind = if t.repeat { "every" } else { "after" };
        let _ = writeln!(out, "timer {kind} {}s", t.secs);
    }
    for t in &sh.reg.tabs {
        let _ = writeln!(out, "tab {}  {}", t.id, t.title);
    }
    for k in &sh.reg.keys {
        let _ = writeln!(out, "key {} {}", k.1, notation_seq(&k.2));
    }
    for e in &sh.errors {
        let _ = writeln!(out, "warning: {}", sanitize(e));
    }
    Ok(out)
}
