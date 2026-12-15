mod common;
mod shellkit;

use mcsrv_tui::server::players::*;
use mcsrv_tui::tabs::TabId;
use md5::{Digest, Md5};
use serde_json::Value;
use shellkit::*;

// ---------- UUIDs ----------

/// Java's `UUID.nameUUIDFromBytes` (what Minecraft uses for offline players).
fn reference_name_uuid(bytes: &[u8]) -> String {
    let mut b: [u8; 16] = Md5::digest(bytes).into();
    b[6] &= 0x0f;
    b[6] |= 0x30;
    b[8] &= 0x3f;
    b[8] |= 0x80;
    let h = hex::encode(b);
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

#[test]
fn offline_uuid_matches_minecraft() {
    assert_eq!(
        offline_uuid("Notch"),
        "b50ad385-829d-3141-a216-7e7d7539ba7f"
    );
    for n in ["Notch", "jeb_", "Steve", "a", "Name_With_16_chr"] {
        assert_eq!(
            offline_uuid(n),
            reference_name_uuid(format!("OfflinePlayer:{n}").as_bytes())
        );
    }
    // version 3, variant 2
    let u = offline_uuid("x");
    assert_eq!(&u[14..15], "3");
    assert!("89ab".contains(&u[19..20]));
}

#[test]
fn dashed_and_names() {
    assert_eq!(
        dashed("069a79f444e94726a5befca90e38aaf5"),
        "069a79f4-44e9-4726-a5be-fca90e38aaf5"
    );
    assert!(valid_player_name("Notch") && valid_player_name("a_b.c"));
    assert!(
        !valid_player_name("")
            && !valid_player_name("seventeen_chars_x")
            && !valid_player_name("a b")
            && !valid_player_name("a/b")
    );
}

#[tokio::test]
async fn mojang_lookup_against_a_mock() {
    let mock = common::spawn_mock(|r| match r.path.as_str() {
        "/users/profiles/minecraft/Notch" => (
            200,
            r#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"Notch"}"#.into(),
        ),
        "/users/profiles/minecraft/Ghost" => (
            404,
            r#"{"errorMessage":"Couldn't find any profile"}"#.into(),
        ),
        "/users/profiles/minecraft/Weird" => (200, r#"{"id":"zz"}"#.into()),
        _ => (500, "{}".into()),
    })
    .await;
    assert_eq!(
        mojang_lookup(&mock.base, "Notch").await.unwrap(),
        Some((
            "069a79f4-44e9-4726-a5be-fca90e38aaf5".into(),
            "Notch".into()
        ))
    );
    assert_eq!(mojang_lookup(&mock.base, "Ghost").await.unwrap(), None);
    assert!(mojang_lookup(&mock.base, "Weird").await.is_err());
    assert!(
        mojang_lookup(&mock.base, "Boom")
            .await
            .unwrap_err()
            .contains("500")
    );
    assert!(mojang_lookup("http://127.0.0.1:1", "Notch").await.is_err());
    let reqs = mock.find("/users/profiles/minecraft/Notch");
    assert!(reqs[0].headers["user-agent"].contains("mcsrv-tui"));
}

#[test]
fn usercache_is_case_insensitive_and_corrects_the_name() {
    let t = tempfile::tempdir().unwrap();
    write(
        t.path(),
        "usercache.json",
        r#"[{"name":"Notch","uuid":"069a79f4-44e9-4726-a5be-fca90e38aaf5","expiresOn":"x"}]"#,
    );
    assert_eq!(
        usercache_lookup(t.path(), "nOTCH"),
        Some((
            "069a79f4-44e9-4726-a5be-fca90e38aaf5".into(),
            "Notch".into()
        ))
    );
    assert_eq!(usercache_lookup(t.path(), "other"), None);
    write(t.path(), "usercache.json", "garbage");
    assert_eq!(usercache_lookup(t.path(), "Notch"), None);
}

// ---------- file writing ----------

const OPS: &str = "[\n  {\n    \"uuid\": \"u-1\",\n    \"name\": \"Alice\",\n    \"level\": 4,\n    \"bypassesPlayerLimit\": false,\n    \"customField\": {\"x\": [1, 2]}\n  },\n  {\n    \"name\": \"Bob\",\n    \"uuid\": \"u-2\",\n    \"level\": 2,\n    \"bypassesPlayerLimit\": true\n  }\n]";

#[test]
fn changes_preserve_unknown_fields_and_order_and_make_a_bak() {
    let t = tempfile::tempdir().unwrap();
    write(t.path(), "ops.json", OPS);
    let mut bak = false;
    let r = apply_change(
        t.path(),
        ListKind::Ops,
        &Change::SetLevel("alice".into(), 3),
        &mut bak,
    )
    .unwrap();
    assert!(matches!(r, Applied::Done(_)));
    assert!(bak);
    let after: Value =
        serde_json::from_str(&std::fs::read_to_string(t.path().join("ops.json")).unwrap()).unwrap();
    assert_eq!(after[0]["level"], 3);
    assert_eq!(after[0]["customField"]["x"][1], 2, "unknown field kept");
    assert_eq!(after[1]["name"], "Bob");
    let keys: Vec<_> = after[1].as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        ["name", "uuid", "level", "bypassesPlayerLimit"],
        "field order kept"
    );
    // original is in .bak, verbatim
    assert_eq!(
        std::fs::read_to_string(t.path().join("ops.json.bak")).unwrap(),
        OPS
    );
    // second change does not overwrite the .bak
    apply_change(
        t.path(),
        ListKind::Ops,
        &Change::ToggleBypass("Bob".into()),
        &mut bak,
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(t.path().join("ops.json.bak")).unwrap(),
        OPS
    );
    let l = load_list(t.path(), ListKind::Ops).unwrap();
    assert_eq!(l.entries[1]["bypassesPlayerLimit"], false);
    assert!(!t.path().join("ops.json.tmp").exists());
    // 2-space pretty JSON
    let text = std::fs::read_to_string(t.path().join("ops.json")).unwrap();
    assert!(text.starts_with("[\n  {\n    \""), "{text}");
}

#[test]
fn add_remove_duplicates_and_missing_files() {
    let t = tempfile::tempdir().unwrap();
    let mut bak = false;
    let e = new_entry(ListKind::Whitelist, "Alice", "u-1", "", 4);
    assert!(matches!(
        apply_change(
            t.path(),
            ListKind::Whitelist,
            &Change::Add(e.clone()),
            &mut bak
        )
        .unwrap(),
        Applied::Done(_)
    ));
    assert!(!bak, "a missing file has nothing to back up");
    assert!(!t.path().join("whitelist.json.bak").exists());
    // duplicate by name (case-insensitive) and by uuid
    assert!(matches!(
        apply_change(
            t.path(),
            ListKind::Whitelist,
            &Change::Add(new_entry(ListKind::Whitelist, "ALICE", "u-9", "", 4)),
            &mut bak
        )
        .unwrap(),
        Applied::Nothing(_)
    ));
    assert!(matches!(
        apply_change(
            t.path(),
            ListKind::Whitelist,
            &Change::Add(new_entry(ListKind::Whitelist, "Other", "U-1", "", 4)),
            &mut bak
        )
        .unwrap(),
        Applied::Nothing(_)
    ));
    assert_eq!(
        load_list(t.path(), ListKind::Whitelist)
            .unwrap()
            .entries
            .len(),
        1
    );
    assert!(matches!(
        apply_change(
            t.path(),
            ListKind::Whitelist,
            &Change::Remove("nobody".into()),
            &mut bak
        )
        .unwrap(),
        Applied::Nothing(_)
    ));
    apply_change(
        t.path(),
        ListKind::Whitelist,
        &Change::Remove("alice".into()),
        &mut bak,
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(t.path().join("whitelist.json")).unwrap(),
        "[]"
    );
}

#[test]
fn malformed_files_are_never_overwritten() {
    let t = tempfile::tempdir().unwrap();
    write(t.path(), "banned-players.json", "{ this is not json");
    let mut bak = false;
    let e = new_entry(ListKind::Bans, "X", "u", "r", 4);
    assert!(apply_change(t.path(), ListKind::Bans, &Change::Add(e), &mut bak).is_err());
    assert_eq!(
        std::fs::read_to_string(t.path().join("banned-players.json")).unwrap(),
        "{ this is not json"
    );
    write(t.path(), "ops.json", "[1, 2]");
    assert!(load_list(t.path(), ListKind::Ops).is_err());
    write(t.path(), "whitelist.json", "  \n");
    assert_eq!(
        load_list(t.path(), ListKind::Whitelist)
            .unwrap()
            .entries
            .len(),
        0
    );
}

#[test]
fn new_entries_have_minecrafts_shape() {
    let b = new_entry(ListKind::Bans, "Alice", "u", "griefing", 4);
    let keys: Vec<_> = b.keys().cloned().collect();
    assert_eq!(
        keys,
        ["uuid", "name", "created", "source", "expires", "reason"]
    );
    assert_eq!(b["expires"], "forever");
    assert_eq!(b["source"], "mcsrv-tui");
    let created = b["created"].as_str().unwrap();
    // yyyy-MM-dd HH:mm:ss +0000
    assert_eq!(created.len(), 25, "{created}");
    assert!(
        created.ends_with(" +0000")
            && created.as_bytes()[10] == b' '
            && created.as_bytes()[13] == b':'
    );
    assert_eq!(created_stamp(0), "1970-01-01 00:00:00 +0000");
    let ip = new_entry(ListKind::IpBans, "1.2.3.4", "", "", 4);
    assert_eq!(
        ip.keys().cloned().collect::<Vec<_>>(),
        ["ip", "created", "source", "expires", "reason"]
    );
    let op = new_entry(ListKind::Ops, "A", "u", "", 3);
    assert_eq!(op["level"], 3);
    assert_eq!(op["bypassesPlayerLimit"], false);
}

// ---------- the tab ----------

fn shell_for(t: &tempfile::TempDir) -> mcsrv_tui::shell::Shell {
    let mut sh = server_shell(t.path());
    sk(&mut sh, "6gt");
    assert_eq!(sh.active_tab(), TabId::Players);
    sh
}

fn server(online: bool) -> tempfile::TempDir {
    let t = fake_server();
    write(
        t.path(),
        "server.properties",
        &format!("online-mode={online}\nserver-port=1\nwhite-list=true\n"),
    );
    t
}

fn read(t: &tempfile::TempDir, f: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(t.path().join(f)).unwrap()).unwrap()
}

#[test]
fn add_to_whitelist_with_usercache_and_offline_uuid() {
    let t = server(true);
    write(
        t.path(),
        "usercache.json",
        r#"[{"name":"Notch","uuid":"069a79f4-44e9-4726-a5be-fca90e38aaf5","expiresOn":"x"}]"#,
    );
    let mut sh = shell_for(&t);
    let s = render(&mut sh, 120, 12);
    assert!(
        s.contains("online-mode: true") && s.contains("white-list: true"),
        "{s}"
    );
    sk(&mut sh, "anotch<CR>");
    let w = read(&t, "whitelist.json");
    assert_eq!(w[0]["name"], "Notch", "name corrected from usercache");
    assert_eq!(w[0]["uuid"], "069a79f4-44e9-4726-a5be-fca90e38aaf5");
    // duplicate
    sk(&mut sh, "aNOTCH<CR>");
    assert!(msg(&sh).contains("既に"), "{}", msg(&sh));
    assert_eq!(read(&t, "whitelist.json").as_array().unwrap().len(), 1);
    // offline-mode server: offline uuid
    let t = server(false);
    let mut sh = shell_for(&t);
    sk(&mut sh, "aNotch<CR>");
    assert_eq!(
        read(&t, "whitelist.json")[0]["uuid"],
        "b50ad385-829d-3141-a216-7e7d7539ba7f"
    );
    assert!(!t.path().join("whitelist.json.bak").exists());
}

#[test]
fn invalid_names_are_rejected() {
    let t = server(false);
    let mut sh = shell_for(&t);
    sk(&mut sh, "abad name!<CR>");
    assert!(msg(&sh).contains("不正"), "{}", msg(&sh));
    assert!(!t.path().join("whitelist.json").exists());
    sk(&mut sh, "a<Esc>");
    assert!(sh.players.prompt.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn online_mode_uses_the_mojang_api() {
    let mock = common::spawn_mock(|r| match r.path.as_str() {
        "/users/profiles/minecraft/Notch" => (
            200,
            r#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"Notch"}"#.into(),
        ),
        _ => (404, "{}".into()),
    })
    .await;
    let t = server(true);
    let mut sh = shell_for(&t);
    sh.players.mojang_base = mock.base.clone();
    sk(&mut sh, "aNotch<CR>");
    let w = read(&t, "whitelist.json");
    assert_eq!(w[0]["uuid"], "069a79f4-44e9-4726-a5be-fca90e38aaf5");
    assert_eq!(w[0]["name"], "Notch");
    sk(&mut sh, "aGhost<CR>");
    assert!(
        msg(&sh).contains("プレイヤーが見つかりません"),
        "{}",
        msg(&sh)
    );
    assert_eq!(read(&t, "whitelist.json").as_array().unwrap().len(), 1);
}

#[test]
fn ops_level_cycle_and_bypass() {
    let t = server(false);
    write(t.path(), "ops.json", OPS);
    let mut sh = shell_for(&t);
    sk(&mut sh, "]");
    assert_eq!(sh.players.kind, ListKind::Ops);
    sk(&mut sh, "<CR>"); // Alice 4 -> 1
    assert_eq!(read(&t, "ops.json")[0]["level"], 1);
    sk(&mut sh, "<CR><CR><CR>");
    assert_eq!(read(&t, "ops.json")[0]["level"], 4);
    sk(&mut sh, "p");
    assert_eq!(read(&t, "ops.json")[0]["bypassesPlayerLimit"], true);
    assert_eq!(read(&t, "ops.json")[0]["customField"]["x"][0], 1);
    sk(&mut sh, "aSteve<CR>");
    let v = read(&t, "ops.json");
    assert_eq!(v[2]["name"], "Steve");
    assert_eq!(v[2]["level"], 4);
}

#[test]
fn bans_ask_for_a_reason_and_ip_bans_validate() {
    let t = server(false);
    let mut sh = shell_for(&t);
    sk(&mut sh, "]]aGriefer<CR>");
    assert!(render(&mut sh, 100, 10).contains("理由"));
    sk(&mut sh, "being rude<CR>");
    let b = read(&t, "banned-players.json");
    assert_eq!(b[0]["name"], "Griefer");
    assert_eq!(b[0]["reason"], "being rude");
    assert_eq!(b[0]["expires"], "forever");
    assert_eq!(b[0]["source"], "mcsrv-tui");
    sk(&mut sh, "aOther<CR><CR>"); // empty reason
    assert_eq!(read(&t, "banned-players.json")[1]["reason"], "");
    sk(&mut sh, "]a999.1.1.1<CR>");
    assert!(msg(&sh).contains("IP"), "{}", msg(&sh));
    sk(&mut sh, "a10.0.0.1<CR>spam<CR>");
    let ip = read(&t, "banned-ips.json");
    assert_eq!(ip[0]["ip"], "10.0.0.1");
    assert!(ip[0].get("uuid").is_none());
    sk(&mut sh, "a10.0.0.1<CR>");
    assert!(msg(&sh).contains("既に"));
}

#[test]
fn dd_removes_after_confirmation_and_keeps_a_bak() {
    let t = server(false);
    write(
        t.path(),
        "whitelist.json",
        r#"[{"uuid":"1","name":"A"},{"uuid":"2","name":"B"}]"#,
    );
    let mut sh = shell_for(&t);
    sk(&mut sh, "d");
    assert_eq!(
        read(&t, "whitelist.json").as_array().unwrap().len(),
        2,
        "single d is a no-op"
    );
    sk(&mut sh, "d");
    assert!(render(&mut sh, 120, 10).contains("A を ホワイトリスト から削除します"));
    sk(&mut sh, "n");
    assert_eq!(read(&t, "whitelist.json").as_array().unwrap().len(), 2);
    sk(&mut sh, "ddy");
    let w = read(&t, "whitelist.json");
    assert_eq!(w.as_array().unwrap().len(), 1);
    assert_eq!(w[0]["name"], "B");
    assert!(t.path().join("whitelist.json.bak").exists());
}

#[test]
fn writes_ask_first_while_the_server_seems_to_run() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let t = fake_server();
    write(
        t.path(),
        "server.properties",
        &format!(
            "online-mode=false\nserver-port={}\n",
            l.local_addr().unwrap().port()
        ),
    );
    let mut sh = shell_for(&t);
    assert!(sh.running());
    sk(&mut sh, "aSteve<CR>");
    let s = render(&mut sh, 220, 10);
    assert!(
        s.contains("サーバー起動中: サーバーが変更を上書きする可能性があります (確実なのは v6 のコンソール)。続けますか? (y/n)"),
        "{s}"
    );
    assert!(
        !t.path().join("whitelist.json").exists(),
        "nothing written before y"
    );
    sk(&mut sh, "n");
    assert!(!t.path().join("whitelist.json").exists());
    sk(&mut sh, "aSteve<CR>y");
    assert_eq!(read(&t, "whitelist.json")[0]["name"], "Steve");
    sk(&mut sh, "ddn");
    assert_eq!(read(&t, "whitelist.json").as_array().unwrap().len(), 1);
}

#[test]
fn broken_file_is_reported_and_not_touched() {
    let t = server(false);
    write(t.path(), "whitelist.json", "{oops");
    let mut sh = shell_for(&t);
    assert!(render(&mut sh, 120, 10).contains("解析できません"));
    sk(&mut sh, "a");
    assert!(sh.players.prompt.is_none());
    assert_eq!(
        std::fs::read_to_string(t.path().join("whitelist.json")).unwrap(),
        "{oops"
    );
}

#[test]
fn players_tab_renders_small() {
    let t = server(false);
    write(t.path(), "ops.json", OPS);
    let mut sh = shell_for(&t);
    for k in 0..4 {
        let _ = k;
        for (w, h) in [(0, 0), (1, 1), (10, 3), (40, 6), (200, 50)] {
            render(&mut sh, w, h);
        }
        sk(&mut sh, "]");
    }
    sk(&mut sh, "a");
    render(&mut sh, 20, 4);
}
