//! Server tab completion: sources, matching, keys and drawing.

mod shellkit;

use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;

use mcsrv_tui::completion::{Completer, help_reply, ids};
use mcsrv_tui::event::paste_keys;
use mcsrv_tui::tabs::{Out, Pane, Sender, ShellEffect, TabId};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use shellkit::*;
use zip::write::SimpleFileOptions;

fn zip_bytes(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in files {
        z.start_file(*name, SimpleFileOptions::default()).unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap().into_inner()
}

/// A bundled server.jar (lang in a nested jar), a mod jar and a broken jar.
fn jars(dir: &Path) {
    let lang = br#"{
      "item.minecraft.diamond": "D", "item.minecraft.diamond_sword": "S",
      "item.minecraft.potion.effect.water": "x", "block.minecraft.stone": "s",
      "entity.minecraft.zombie": "z", "effect.minecraft.speed": "s",
      "enchantment.minecraft.sharpness": "s", "enchantment.level.1": "I",
      "biome.minecraft.plains": "p", "gamerule.keepInventory": "k",
      "item.minecraft.bad\u001b[31m": "x" }"#;
    let inner = zip_bytes(&[("assets/minecraft/lang/en_us.json", lang.to_vec())]);
    let outer = zip_bytes(&[("META-INF/versions/1.21.1/server-1.21.1.jar", inner)]);
    fs::write(dir.join("server.jar"), outer).unwrap();
    fs::create_dir_all(dir.join("mods")).unwrap();
    let m = zip_bytes(&[(
        "assets/create/lang/en_us.json",
        br#"{"item.create.wrench": "w"}"#.to_vec(),
    )]);
    fs::write(dir.join("mods/create.jar"), m).unwrap();
    fs::write(dir.join("mods/broken.jar"), b"not a zip").unwrap();
}

fn texts(c: &Completer, input: &str) -> Vec<String> {
    c.analyze(input).2.into_iter().map(|c| c.text).collect()
}

fn completer(dir: &Path) -> Completer {
    let mut c = Completer::default();
    c.open(dir, Some("1.21.1"));
    c.set_ids(ids::load(dir, Some("1.21.1")));
    c
}

#[test]
fn ids_from_jars_and_matching() {
    let d = tempfile::tempdir().unwrap();
    jars(d.path());
    let ids = ids::load(d.path(), None);
    assert_eq!(ids.enchantments.len(), 1);
    assert_eq!(ids.items.len(), 3, "{:?}", ids.items);
    let c = completer(d.path());
    assert_eq!(texts(&c, "give @p diam"), ["diamond", "diamond_sword"]);
    assert_eq!(texts(&c, "give @p sword"), ["diamond_sword"]);
    assert_eq!(texts(&c, "give @p minecraft:dia")[0], "minecraft:diamond");
    assert_eq!(texts(&c, "give @p wren"), ["create:wrench"]);
    assert_eq!(texts(&c, "/summon zo"), ["zombie"]);
    assert_eq!(texts(&c, "/gam")[..2], ["gamemode", "gamerule"]);
    assert_eq!(texts(&c, "gamerule keep"), ["keepInventory"]);
    // without a server jar there are no ids, even if mods are present
    fs::remove_file(d.path().join("server.jar")).unwrap();
    assert!(texts(&completer(d.path()), "give @p w").is_empty());
}

#[test]
fn players_help_and_recent_commands() {
    let d = tempfile::tempdir().unwrap();
    fs::write(
        d.path().join("usercache.json"),
        r#"[{"name":"Offline"},{"name":"bad name"}]"#,
    )
    .unwrap();
    fs::write(
        d.path().join("banned-players.json"),
        r#"[{"name":"Grief"}]"#,
    )
    .unwrap();
    let mut c = completer(d.path());
    c.observe("[10:00:00] [Server thread/INFO]: Steve joined the game");
    c.observe("[10:00:00 INFO]: Alex joined the game");
    c.observe("[10:00:00 INFO]: <Alex> Fake joined the game");
    c.observe("[10:00:00 INFO]: Alex left the game");
    assert_eq!(texts(&c, "kick ")[..3], ["Steve", "Offline", "@a"]);
    assert_eq!(texts(&c, "kick ste"), ["Steve"]);
    assert_eq!(texts(&c, "pardon "), ["Grief"]);
    c.observe("[RCON] There are 2 of a max of 20 players online: Bob, Carol");
    assert_eq!(c.online().collect::<Vec<_>>(), ["Bob", "Carol"]);

    c.add_commands(help_reply("/spawn [<player>]/sethome <name>"));
    c.observe("[10:00:00 INFO]: /warp: Teleport to a warp");
    c.observe("[10:00:00 INFO]: <Eve> /evil <x>");
    assert!(texts(&c, "se").contains(&"sethome".to_string()));
    assert_eq!(texts(&c, "war"), ["warp"]);
    assert!(texts(&c, "evi").is_empty());
    assert_eq!(c.analyze("spawn ").1.usage.unwrap().0, "/spawn [<player>]");

    assert_eq!(texts(&c, "s")[0], "save-all");
    c.sent("/stop");
    assert_eq!(texts(&c, "s")[0], "stop");
}

#[test]
fn tab_cycles_and_enter_sends_only_the_line() {
    let d = fake_server();
    jars(d.path());
    let mut sh = server_shell(d.path());
    let mut fx = Vec::new();
    let mut press = |sh: &mut mcsrv_tui::shell::Shell, code: KeyCode, m: KeyModifiers| {
        let mut out = Out::new(d.path().to_path_buf(), true);
        out.sender = Sender::Child;
        sh.srv.on_key(KeyEvent::new(code, m), None, &mut out);
        fx.extend(out.effects);
        sh.srv.input.clone().unwrap_or_default()
    };
    let none = KeyModifiers::NONE;
    let typed = |s: &str| s.chars().map(KeyCode::Char).collect::<Vec<_>>();
    press(&mut sh, KeyCode::Char('i'), none);
    assert_eq!(press(&mut sh, KeyCode::Tab, none), "advancement");
    press(&mut sh, KeyCode::Char('u'), KeyModifiers::CONTROL);
    sh.srv
        .completion
        .set_ids(ids::load(d.path(), Some("1.21.1")));
    for k in typed("give @p minecraft:dia") {
        press(&mut sh, k, none);
    }
    assert_eq!(
        press(&mut sh, KeyCode::Tab, none),
        "give @p minecraft:diamond"
    );
    assert_eq!(
        press(&mut sh, KeyCode::Char('n'), KeyModifiers::CONTROL),
        "give @p minecraft:diamond_sword"
    );
    assert_eq!(
        press(&mut sh, KeyCode::Tab, none),
        "give @p minecraft:diamond"
    );
    assert_eq!(
        press(&mut sh, KeyCode::BackTab, KeyModifiers::SHIFT),
        "give @p minecraft:diamond_sword"
    );
    assert_eq!(
        press(&mut sh, KeyCode::Char(' '), none),
        "give @p minecraft:diamond_sword "
    );
    press(&mut sh, KeyCode::Char('u'), KeyModifiers::CONTROL);
    for k in typed("gam") {
        press(&mut sh, k, none);
    }
    press(&mut sh, KeyCode::Enter, none);
    let sent: Vec<_> = fx
        .iter()
        .filter_map(|e| match e {
            ShellEffect::Send { lines } => Some(lines.join(",")),
            _ => None,
        })
        .collect();
    assert_eq!(sent, ["gam"]);
}

#[test]
fn drawing_wide_text_and_tiny_terminals() {
    let d = fake_server();
    let mut sh = server_shell(d.path());
    let i = sh.tabs.iter().position(|t| *t == TabId::Server).unwrap();
    sh.goto_tab(i);
    sh.srv.input = Some("gamemode c".into());
    let s = render(&mut sh, 80, 20);
    assert!(s.contains("creative"), "{s}");
    assert!(s.contains("/gamemode <mode> [<target>]"), "{s}");
    let lines: Vec<&str> = s.lines().collect();
    let input = lines
        .iter()
        .position(|l| l.contains("> gamemode c"))
        .unwrap();
    assert!(lines[input - 1].contains("/gamemode"), "{s}");
    for input in ["", "g", "say こんにちは世界こんにちは世界", "give @p "] {
        sh.srv.input = Some(input.into());
        for w in [1, 5, 19, 21, 40] {
            for h in 1..12 {
                render(&mut sh, w, h);
            }
        }
    }
    sh.srv.completion.enabled = false;
    sh.srv.input = Some("gamemode c".into());
    assert!(!render(&mut sh, 80, 20).contains("creative"));
}

#[test]
fn pasted_tabs_do_not_complete() {
    let codes: Vec<KeyCode> = paste_keys("a\tb\r\n").iter().map(|k| k.code).collect();
    assert_eq!(
        codes,
        [
            KeyCode::Char('a'),
            KeyCode::Char(' '),
            KeyCode::Char('b'),
            KeyCode::Enter
        ]
    );
}
