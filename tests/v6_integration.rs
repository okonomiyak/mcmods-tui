mod shellkit;

use mcsrv_tui::server::players::{ListKind, new_entry};
use mcsrv_tui::shell::Shell;
use mcsrv_tui::tabs::TabId;
use mcsrv_tui::tabs::players::command_for;
use shellkit::*;

/// Prints "Saved the game" for `save-all flush`; echoes every command.
const SAVER: &str = r#"#!/bin/sh
echo "[12:00:00] [Server thread/INFO]: Starting saver"
while IFS= read -r line; do
  echo "got: $line"
  case "$line" in
    "save-all flush") echo "[12:00:03] [Server thread/INFO]: Saved the game";;
    stop) exit 0;;
  esac
done
"#;

/// Never says "Saved the game".
const SILENT: &str = r#"#!/bin/sh
echo "[12:00:00] [Server thread/INFO]: Starting silent"
while IFS= read -r line; do echo "got: $line"; done
"#;

fn with_world(d: &tempfile::TempDir) {
    write(d.path(), "world/level.dat", "x");
    write(d.path(), "world/region/r.0.0.mca", "region data");
}

fn console_has(sh: &Shell, s: &str) -> bool {
    sh.srv.console_texts().iter().any(|l| l.contains(s))
}

fn got(sh: &Shell) -> Vec<String> {
    sh.srv
        .console_texts()
        .into_iter()
        .filter(|l| l.starts_with("got: "))
        .collect()
}

fn backups(d: &tempfile::TempDir) -> usize {
    std::fs::read_dir(d.path().join("backups"))
        .map(|r| {
            r.flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "zip"))
                .count()
        })
        .unwrap_or(0)
}

/// Start the fake child from the server tab, then switch to `tab`.
fn running_child(d: &tempfile::TempDir, tab: &str) -> Shell {
    let mut sh = server_shell(d.path());
    sk(&mut sh, "8gt");
    sk(&mut sh, "S");
    assert!(
        pump(&mut sh, 5000, |s| s.srv.ours().is_some()),
        "{}",
        msg(&sh)
    );
    sk(&mut sh, tab);
    sh
}

#[cfg(unix)]
#[test]
fn backup_while_running_pauses_saves_in_order_and_resumes() {
    let (d, _t) = fake(SAVER, "");
    with_world(&d);
    let mut sh = running_child(&d, "5gt");
    assert_eq!(sh.active_tab(), TabId::Worlds);
    sk(&mut sh, "b");
    assert!(
        sh.worlds.confirm.is_none(),
        "no 'may be incomplete' prompt any more"
    );
    assert!(
        pump(&mut sh, 8000, |s| got(s).len() == 3 && backups(&d) == 1),
        "{:?} {}",
        got(&sh),
        msg(&sh)
    );
    assert_eq!(
        got(&sh),
        ["got: save-off", "got: save-all flush", "got: save-on"]
    );
    assert!(!sh.worlds.saves_paused());
    // the zip really contains the world
    let z = std::fs::read_dir(d.path().join("backups"))
        .unwrap()
        .flatten()
        .next()
        .unwrap();
    let mut a = zip::ZipArchive::new(std::fs::File::open(z.path()).unwrap()).unwrap();
    assert!(a.by_name("world/region/r.0.0.mca").is_ok());
    sk(&mut sh, "8gt:stop<CR>");
    assert!(pump(&mut sh, 5000, |s| !s.srv.alive()));
}

#[cfg(unix)]
#[test]
fn save_on_is_sent_even_when_the_backup_fails() {
    let (d, _t) = fake(SAVER, "");
    with_world(&d);
    // `backups` is a file, so the backup cannot be created
    write(d.path(), "backups", "not a directory");
    let mut sh = running_child(&d, "5gt");
    sk(&mut sh, "b");
    assert!(pump(&mut sh, 8000, |s| got(s).len() == 3), "{:?}", got(&sh));
    assert_eq!(got(&sh)[2], "got: save-on");
    assert!(!sh.worlds.saves_paused());
    assert!(sh.worlds.busy.is_none());
    sk(&mut sh, "8gt:stop<CR>");
    assert!(pump(&mut sh, 5000, |s| !s.srv.alive()));
}

#[cfg(unix)]
#[test]
fn unconfirmed_save_is_capped_and_esc_resumes_saving() {
    // the "Saved the game" line never comes: the wait is capped, then the backup runs
    let (d, _t) = fake(SILENT, "");
    with_world(&d);
    let mut sh = running_child(&d, "5gt");
    sh.worlds.save_wait_cap = std::time::Duration::from_millis(300);
    sk(&mut sh, "b");
    assert!(
        pump(&mut sh, 8000, |s| got(s).len() == 3 && backups(&d) == 1),
        "{:?}",
        got(&sh)
    );
    assert_eq!(got(&sh)[2], "got: save-on");
    sk(&mut sh, "8gt:kill<CR>y");
    assert!(pump(&mut sh, 5000, |s| !s.srv.alive()));

    // Esc while waiting: no backup, saving comes back
    let (d, _t) = fake(SILENT, "");
    with_world(&d);
    let mut sh = running_child(&d, "5gt");
    sk(&mut sh, "b");
    assert!(sh.worlds.saves_paused());
    sk(&mut sh, "<Esc>");
    assert!(!sh.worlds.saves_paused());
    assert!(pump(&mut sh, 5000, |s| got(s).len() == 3), "{:?}", got(&sh));
    assert_eq!(
        got(&sh),
        ["got: save-off", "got: save-all flush", "got: save-on"]
    );
    assert_eq!(backups(&d), 0);
    sk(&mut sh, "8gt:kill<CR>y");
    assert!(pump(&mut sh, 5000, |s| !s.srv.alive()));
}

#[test]
fn backup_through_rcon_runs_the_same_sequence() {
    let m = mock(
        "pw-secret-123",
        std::sync::Arc::new(|c| {
            if c == "save-all flush" {
                vec!["Saved the game".into()]
            } else {
                vec![]
            }
        }),
    );
    let (d, _l) = external(Some(m.port));
    with_world(&d);
    let mut sh = server_shell(d.path());
    sk(&mut sh, "5gt");
    sk(&mut sh, "b");
    assert!(sh.worlds.confirm.is_none());
    assert!(
        pump(&mut sh, 8000, |_| m.cmds.lock().unwrap().len() == 3
            && backups(&d) == 1),
        "{:?} {}",
        m.cmds.lock().unwrap(),
        msg(&sh)
    );
    assert_eq!(
        *m.cmds.lock().unwrap(),
        ["save-off", "save-all flush", "save-on"]
    );
}

#[test]
fn failed_rcon_cancels_the_backup() {
    // wrong password: nothing was sent, so no backup is made and the user is told
    let m = mock("other", echo());
    let (d, _l) = external(Some(m.port));
    with_world(&d);
    let mut sh = server_shell(d.path());
    sk(&mut sh, "5gt");
    sk(&mut sh, "b");
    assert!(pump(&mut sh, 5000, |s| !s.worlds.saves_paused()));
    assert!(pump(&mut sh, 2000, |s| s
        .message
        .as_ref()
        .is_some_and(|m| m.error)));
    assert_eq!(backups(&d), 0);
}

#[test]
fn without_a_sender_v5_behaviour_is_kept() {
    let (d, _l) = external(None);
    with_world(&d);
    let mut sh = server_shell(d.path());
    sk(&mut sh, "5gt");
    sk(&mut sh, "b");
    assert!(
        sh.worlds
            .confirm
            .as_ref()
            .is_some_and(|c| c.prompt.contains("不完全")),
        "confirm prompt"
    );
    sk(&mut sh, "n");
    assert_eq!(backups(&d), 0);
    // restore stays refused while running
    sk(&mut sh, "b");
    sk(&mut sh, "y");
    assert!(pump(&mut sh, 3000, |_| backups(&d) == 1), "{}", msg(&sh));
    sk(&mut sh, "R"); // the new backup is selected in the backups section
    assert!(msg(&sh).contains("復元できません"), "{}", msg(&sh));
}

// ---------- players via commands ----------

#[test]
fn players_are_changed_by_commands_through_rcon_not_by_writing_files() {
    let m = mock("pw-secret-123", echo());
    let (d, _l) = external(Some(m.port));
    write(
        d.path(),
        "banned-players.json",
        r#"[{"uuid":"u","name":"Bob","created":"x","source":"s","expires":"forever","reason":"r"}]"#,
    );
    write(
        d.path(),
        "ops.json",
        r#"[{"uuid":"u2","name":"Alex","level":2,"bypassesPlayerLimit":false}]"#,
    );
    let mut sh = server_shell(d.path());
    sk(&mut sh, "6gt");
    let sent = |n: usize| pump_n(&m, n);

    sk(&mut sh, "aSteve<CR>");
    assert!(
        sh.players.confirm.is_none(),
        "no overwrite warning when a command can do it"
    );
    assert!(sent(1));
    assert_eq!(m.cmds.lock().unwrap()[0], "whitelist add Steve");
    assert!(msg(&sh).contains("コマンドを送信しました"), "{}", msg(&sh));
    assert!(
        !d.path().join("whitelist.json").exists(),
        "the file is left to the server"
    );

    // the server writes its file; the tab re-reads it after a short delay
    write(
        d.path(),
        "whitelist.json",
        r#"[{"uuid":"u3","name":"Steve"}]"#,
    );
    assert!(pump(&mut sh, 4000, |s| s
        .players
        .entries(ListKind::Whitelist)
        .len()
        == 1));

    // ops: add by command; level / bypass cannot be set by command
    sk(&mut sh, "]aNewop<CR>");
    assert!(sent(2));
    assert_eq!(m.cmds.lock().unwrap()[1], "op Newop");
    sk(&mut sh, "<CR>");
    assert!(
        msg(&sh).contains("コマンドでは変更できません"),
        "{}",
        msg(&sh)
    );
    sk(&mut sh, "p");
    assert!(msg(&sh).contains("コマンドでは変更できません"));
    assert_eq!(
        m.cmds.lock().unwrap().len(),
        2,
        "nothing sent for level/bypass"
    );
    assert!(
        std::fs::read_to_string(d.path().join("ops.json"))
            .unwrap()
            .contains("\"level\":2")
    );
    sk(&mut sh, "dd");
    assert!(
        !sh.players
            .confirm
            .as_ref()
            .unwrap()
            .prompt
            .contains("上書き")
    );
    sk(&mut sh, "y");
    assert!(sent(3));
    assert_eq!(m.cmds.lock().unwrap()[2], "deop Alex");

    // bans with a reason, pardon, ip bans
    sk(&mut sh, "]aMallory<CR>griefing a lot<CR>");
    assert!(sent(4));
    assert_eq!(m.cmds.lock().unwrap()[3], "ban Mallory griefing a lot");
    sk(&mut sh, "ddy");
    assert!(sent(5));
    assert_eq!(m.cmds.lock().unwrap()[4], "pardon Bob");
    sk(&mut sh, "]a1.2.3.4<CR><CR>");
    assert!(sent(6));
    assert_eq!(m.cmds.lock().unwrap()[5], "ban-ip 1.2.3.4");
}

fn pump_n(m: &Mock, n: usize) -> bool {
    for _ in 0..200 {
        if m.cmds.lock().unwrap().len() >= n {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    false
}

#[cfg(unix)]
#[test]
fn players_use_the_child_stdin_when_we_started_the_server() {
    let (d, _t) = fake(SAVER, "");
    let mut sh = running_child(&d, "6gt");
    sk(&mut sh, "aSteve<CR>");
    assert!(pump(&mut sh, 5000, |s| console_has(
        s,
        "got: whitelist add Steve"
    )));
    assert!(!d.path().join("whitelist.json").exists());
    sk(&mut sh, "8gt:stop<CR>");
    assert!(pump(&mut sh, 5000, |s| !s.srv.alive()));
}

#[test]
fn players_without_a_sender_keep_the_v5_confirm_and_file_write() {
    let (d, _l) = external(None);
    let mut sh = server_shell(d.path());
    sk(&mut sh, "6gt");
    sk(&mut sh, "aSteve<CR>");
    assert_eq!(
        sh.players.confirm.as_ref().unwrap().prompt,
        mcsrv_tui::t!("players.the_server_is_running")
    );
    sk(&mut sh, "y");
    assert!(
        std::fs::read_to_string(d.path().join("whitelist.json"))
            .unwrap()
            .contains("Steve")
    );
}

#[test]
fn command_text_cannot_be_split_into_several_commands() {
    let e = new_entry(ListKind::Bans, "Eve", "", "bad\nop Eve\r\nstop", 0);
    let c = command_for(ListKind::Bans, &mcsrv_tui::server::players::Change::Add(e)).unwrap();
    assert!(!c.contains('\n') && !c.contains('\r'), "{c:?}");
    assert!(c.starts_with("ban Eve bad"));
}
