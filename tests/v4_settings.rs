mod shellkit;

use mcsrv_tui::server::props::{Props, Ty, escape, find_def, known_keys, validate};
use shellkit::*;

fn rt(s: &str) {
    assert_eq!(Props::parse(s.as_bytes()).to_bytes(), s.as_bytes(), "{s:?}");
}

// ---------- parser / writer ----------

#[test]
fn unchanged_files_round_trip_byte_for_byte() {
    for s in [
        "",
        "\n",
        "a=b",
        "a=b\n",
        "a=b\r\nc=d\r\n",
        "#comment\n!bang\n\n   \nkey=value\n",
        "key = value with spaces  \n",
        "key:value\nkey2 value2\nkey3\n",
        "  indented=1\n",
        "k\\:ey=v\\=al\n",
        "path=C\\:\\\\dir\\\\file\n",
        "uni=\\u00e9\\u3042\n",
        "long=abc\\\n    def\\\n  ghi\nnext=1\n",
        "trailing=\\\n",
        "mixed\r\nline\nendings\r\n",
        "dup=1\ndup=2\n",
        "#Minecraft server properties\n#Sat Mar 02 12:00:00 UTC 2024\nmotd=A Minecraft Server\n",
        "bad=\\uZZ\n",
        "日本語=値\n",
    ] {
        rt(s);
    }
    // not UTF-8 (Latin-1 bytes) is also preserved
    let bytes = b"motd=caf\xe9\n";
    assert_eq!(Props::parse(bytes).to_bytes(), bytes);
}

#[test]
fn parsing_keys_values_separators_and_escapes() {
    let p = Props::parse(b"a=1\nb : 2\nc 3\nd\ne=\n f = spaced \ng\\:h=i\\=j\nk=\\u0041\\t\\\\\n");
    assert_eq!(p.get("a").as_deref(), Some("1"));
    assert_eq!(p.get("b").as_deref(), Some("2"));
    assert_eq!(p.get("c").as_deref(), Some("3"));
    assert_eq!(p.get("d").as_deref(), Some(""));
    assert_eq!(p.get("e").as_deref(), Some(""));
    assert_eq!(
        p.get("f").as_deref(),
        Some("spaced "),
        "trailing space is part of the value"
    );
    assert_eq!(p.get("g:h").as_deref(), Some("i=j"));
    assert_eq!(p.get("k").as_deref(), Some("A\t\\"));
    assert_eq!(p.keys(), ["a", "b", "c", "d", "e", "f", "g:h", "k"]);
}

#[test]
fn continuation_lines_are_joined() {
    let p = Props::parse(b"a=one\\\n   two\\\n three\nb=x\n# c\\\nd=y\n");
    assert_eq!(p.get("a").as_deref(), Some("onetwothree"));
    assert_eq!(p.get("b").as_deref(), Some("x"));
    // a comment line ending in a backslash does not continue
    assert_eq!(p.get("d").as_deref(), Some("y"));
    // an even number of trailing backslashes is not a continuation
    let p = Props::parse(b"a=x\\\\\nb=y\n");
    assert_eq!(p.get("a").as_deref(), Some("x\\"));
    assert_eq!(p.get("b").as_deref(), Some("y"));
}

#[test]
fn comments_and_blank_lines_are_not_entries() {
    let p = Props::parse(b"#a=1\n!b=2\n\n   \nc=3\n");
    assert_eq!(p.keys(), ["c"]);
}

#[test]
fn duplicate_keys_use_the_last_definition() {
    let p = Props::parse(b"a=1\na=2\n");
    assert_eq!(p.get("a").as_deref(), Some("2"));
    assert_eq!(p.keys(), ["a"]);
}

#[test]
fn set_rewrites_only_the_changed_line() {
    let src = "#c1\nmotd=Hello\n\n# c2\nserver-port : 25565\nlong=a\\\n  b\nlast=1\n";
    let mut p = Props::parse(src.as_bytes());
    p.set("server-port", "25566");
    assert_eq!(
        String::from_utf8(p.to_bytes()).unwrap(),
        "#c1\nmotd=Hello\n\n# c2\nserver-port=25566\nlong=a\\\n  b\nlast=1\n"
    );
    // setting the same value changes nothing, even for odd formatting
    let mut p = Props::parse(src.as_bytes());
    p.set("server-port", "25565");
    p.set("long", "ab");
    assert_eq!(p.to_bytes(), src.as_bytes());
    // changing a continuation line replaces all its physical lines
    p.set("long", "zz");
    assert_eq!(
        String::from_utf8(p.to_bytes()).unwrap(),
        "#c1\nmotd=Hello\n\n# c2\nserver-port : 25565\nlong=zz\nlast=1\n"
    );
}

#[test]
fn set_appends_new_keys_and_keeps_crlf() {
    let mut p = Props::parse(b"a=1\r\nb=2\r\n");
    p.set("b", "3");
    p.set("c", "4");
    assert_eq!(p.to_bytes(), b"a=1\r\nb=3\r\nc=4\n");
    // missing final newline
    let mut p = Props::parse(b"a=1");
    p.set("b", "2");
    assert_eq!(p.to_bytes(), b"a=1\nb=2\n");
    let mut p = Props::parse(b"a=1");
    p.set("a", "2");
    assert_eq!(
        p.to_bytes(),
        b"a=2",
        "no newline invented for an edited last line"
    );
    let mut p = Props::empty();
    p.set("x", "y");
    assert_eq!(p.to_bytes(), b"x=y\n");
}

#[test]
fn escaping_of_written_values() {
    assert_eq!(escape("a:b=c", false, true), "a\\:b\\=c");
    assert_eq!(escape("back\\slash", false, true), "back\\\\slash");
    assert_eq!(escape(" lead", false, true), "\\ lead");
    assert_eq!(escape("a b", false, true), "a b");
    assert_eq!(escape("tab\there", false, true), "tab\\there");
    assert_eq!(escape("é", false, true), "é");
    assert_eq!(escape("é", false, false), "é");
    assert_eq!(escape("あ", false, false), "\\u3042");
    assert_eq!(escape("a b", true, true), "a\\ b");
    // what we write we read back
    for v in [
        "A Minecraft Server",
        "x: y = z",
        " pad ",
        "C:\\dir",
        "#hash",
        "!bang",
        "line1\nline2",
        "あいう",
        "",
    ] {
        let mut p = Props::parse(b"k=old\n");
        p.set("k", v);
        let q = Props::parse(&p.to_bytes());
        assert_eq!(
            q.get("k").as_deref(),
            Some(v),
            "{v:?} -> {:?}",
            String::from_utf8_lossy(&p.to_bytes())
        );
    }
    for k in ["a.b", "weird key", "k:ey", "k=ey"] {
        let mut p = Props::empty();
        p.set(k, "1");
        assert_eq!(
            Props::parse(&p.to_bytes()).get(k).as_deref(),
            Some("1"),
            "{k}"
        );
    }
}

#[test]
fn non_utf8_files_keep_their_encoding_when_edited() {
    let mut p = Props::parse(b"motd=caf\xe9\nb=1\n");
    assert_eq!(p.get("motd").as_deref(), Some("caf\u{e9}"));
    p.set("b", "2");
    assert_eq!(p.to_bytes(), b"motd=caf\xe9\nb=2\n");
    p.set("motd", "\u{3042}");
    assert_eq!(p.to_bytes(), b"motd=\\u3042\nb=2\n");
}

// ---------- known keys / validation ----------

#[test]
fn known_keys_cover_the_common_vanilla_keys() {
    let keys: Vec<_> = known_keys().iter().map(|d| d.key).collect();
    for k in [
        "motd",
        "server-port",
        "max-players",
        "difficulty",
        "gamemode",
        "hardcore",
        "pvp",
        "online-mode",
        "white-list",
        "enforce-whitelist",
        "view-distance",
        "simulation-distance",
        "spawn-protection",
        "level-name",
        "level-seed",
        "level-type",
        "allow-flight",
        "allow-nether",
        "enable-command-block",
        "max-world-size",
        "network-compression-threshold",
        "player-idle-timeout",
        "enable-rcon",
        "rcon.port",
        "rcon.password",
        "enable-query",
        "query.port",
        "resource-pack",
        "require-resource-pack",
        "sync-chunk-writes",
        "op-permission-level",
        "function-permission-level",
        "generate-structures",
        "spawn-monsters",
        "max-tick-time",
    ] {
        assert!(keys.contains(&k), "{k}");
    }
    let mut seen = std::collections::HashSet::new();
    for d in known_keys() {
        assert!(seen.insert(d.key), "duplicate def {}", d.key);
        let id = format!("prop.{}", d.key);
        assert_ne!(
            mcsrv_tui::i18n::tr(&id),
            id,
            "{} needs a description",
            d.key
        );
        // the default must validate against its own type
        assert!(
            validate(Some(&d), d.default).is_ok(),
            "default of {}",
            d.key
        );
    }
}

#[test]
fn validation_rules() {
    let v = |k: &str, s: &str| validate(find_def(k).as_ref(), s);
    assert_eq!(v("pvp", "TRUE").unwrap(), "true");
    assert_eq!(v("pvp", " false ").unwrap(), "false");
    assert!(v("pvp", "yes").is_err());
    assert_eq!(v("server-port", "25566").unwrap(), "25566");
    assert!(v("server-port", "0").is_err());
    assert!(v("server-port", "65536").is_err());
    assert!(v("server-port", "abc").is_err());
    assert!(v("server-port", "").is_err());
    assert_eq!(v("max-tick-time", "-1").unwrap(), "-1");
    assert!(v("view-distance", "2").is_err());
    assert!(v("view-distance", "33").is_err());
    assert_eq!(v("view-distance", " 12 ").unwrap(), "12");
    assert_eq!(v("difficulty", "HARD").unwrap(), "hard");
    assert!(v("difficulty", "impossible").is_err());
    assert!(v("op-permission-level", "5").is_err());
    assert_eq!(v("motd", "anything: goes").unwrap(), "anything: goes");
    assert_eq!(
        v("some.unknown", "x y").unwrap(),
        "x y",
        "unknown keys are strings"
    );
    assert!(matches!(
        find_def("op-permission-level").unwrap().ty,
        Ty::Int { min: 0, max: 4 }
    ));
}

// ---------- editing through the shell ----------

const SRC: &str = "#Minecraft server properties\nmotd=Hello\\: world\nserver-port=25565\ndifficulty=easy\npvp=true\nrcon.password=hunter2\nmy.unknown : thing\n";

fn settings_shell() -> (tempfile::TempDir, mcsrv_tui::shell::Shell) {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "server.properties", SRC);
    mkdir(d.path(), "mods");
    let mut sh = server_shell(d.path());
    sk(&mut sh, "3gt");
    (d, sh)
}

fn disk(d: &tempfile::TempDir) -> String {
    std::fs::read_to_string(d.path().join("server.properties")).unwrap()
}

#[test]
fn table_shows_values_and_markers() {
    let (_d, mut sh) = settings_shell();
    let s = render(&mut sh, 120, 30);
    assert!(s.contains("motd"), "{s}");
    assert!(s.contains("Hello: world"), "unescaped for display: {s}");
    assert!(s.contains("my.unknown"));
    assert!(
        s.contains("max-players"),
        "known keys missing from the file are listed"
    );
    assert!(!sh.settings.is_dirty());
}

#[test]
fn rcon_password_is_masked_except_while_editing() {
    let (_d, mut sh) = settings_shell();
    sk(&mut sh, "/rcon.pass<CR>");
    assert_eq!(sh.settings.current_key(), Some("rcon.password"));
    let s = render(&mut sh, 120, 30);
    assert!(s.contains("****"), "{s}");
    assert!(!s.contains("hunter2"), "{s}");
    assert_eq!(sh.settings.display_value("rcon.password"), "****");
    sk(&mut sh, "<CR>");
    let s = render(&mut sh, 120, 30);
    assert!(s.contains("hunter2"), "revealed while editing: {s}");
    sk(&mut sh, "<Esc>");
    let s = render(&mut sh, 120, 30);
    assert!(!s.contains("hunter2"), "hidden again: {s}");
}

#[test]
fn space_toggles_bool_and_cycles_enum() {
    let (d, mut sh) = settings_shell();
    sk(&mut sh, "/pvp<CR><Space>");
    assert_eq!(sh.settings.value_of("pvp"), "false");
    assert!(sh.settings.is_modified("pvp"));
    assert!(sh.settings.is_dirty());
    sk(&mut sh, "<Space>");
    assert_eq!(sh.settings.value_of("pvp"), "true");
    assert!(!sh.settings.is_dirty(), "back to the original is clean");
    sk(&mut sh, "/difficulty<CR><Space>");
    assert_eq!(sh.settings.value_of("difficulty"), "normal");
    assert_eq!(disk(&d), SRC, "nothing is written before :w");
}

#[test]
fn inline_editor_commits_validates_and_cancels() {
    let (_d, mut sh) = settings_shell();
    sk(&mut sh, "/server-port<CR><CR>");
    assert!(sh.settings.edit.is_some());
    // value starts as the current one; clear and type a bad value
    sk(&mut sh, "<C-u>abc<CR>");
    assert!(sh.settings.edit.is_some(), "invalid value is not committed");
    let s = render(&mut sh, 120, 30);
    assert!(s.contains("整数"), "{s}");
    assert_eq!(sh.settings.value_of("server-port"), "25565");
    sk(&mut sh, "<C-u>25570<CR>");
    assert!(sh.settings.edit.is_none());
    assert_eq!(sh.settings.value_of("server-port"), "25570");
    // Esc cancels
    sk(&mut sh, "c<C-u>1<Esc>");
    assert_eq!(sh.settings.value_of("server-port"), "25570");
    assert!(sh.settings.edit.is_none());
    // c and Enter both open it; editing keeps the original text
    sk(&mut sh, "c<BS><BS>99<CR>");
    assert_eq!(sh.settings.value_of("server-port"), "25599");
}

#[test]
fn editing_unknown_key_and_string_values() {
    let (_d, mut sh) = settings_shell();
    sk(&mut sh, "/my.unknown<CR><CR><C-u>new value: x<CR>");
    assert_eq!(sh.settings.value_of("my.unknown"), "new value: x");
    sk(&mut sh, "/motd<CR><CR><C-u>Hi<CR>");
    assert_eq!(sh.settings.value_of("motd"), "Hi");
}

#[test]
fn enum_picker_selects_with_jk_and_enter() {
    let (_d, mut sh) = settings_shell();
    sk(&mut sh, "/difficulty<CR><CR>");
    assert!(sh.settings.picker.is_some());
    let s = render(&mut sh, 120, 30);
    assert!(s.contains("peaceful") && s.contains("hard"), "{s}");
    sk(&mut sh, "jj<CR>");
    assert_eq!(sh.settings.value_of("difficulty"), "hard");
    sk(&mut sh, "<CR>k<Esc>");
    assert_eq!(
        sh.settings.value_of("difficulty"),
        "hard",
        "Esc cancels the picker"
    );
    assert!(sh.settings.picker.is_none());
}

#[test]
fn undo_and_redo() {
    let (_d, mut sh) = settings_shell();
    sk(&mut sh, "/pvp<CR><Space>/server-port<CR>c<C-u>1234<CR>");
    assert_eq!(sh.settings.value_of("server-port"), "1234");
    sk(&mut sh, "u");
    assert_eq!(sh.settings.value_of("server-port"), "25565");
    assert_eq!(sh.settings.value_of("pvp"), "false");
    sk(&mut sh, "u");
    assert_eq!(sh.settings.value_of("pvp"), "true");
    assert!(!sh.settings.is_dirty());
    sk(&mut sh, "u");
    assert!(msg(&sh).contains("戻せません"));
    sk(&mut sh, "<C-r>");
    assert_eq!(sh.settings.value_of("pvp"), "false");
    sk(&mut sh, "<C-r>");
    assert_eq!(sh.settings.value_of("server-port"), "1234");
    sk(&mut sh, "<C-r>");
    assert!(msg(&sh).contains("やり直せません"));
    // a new edit clears the redo stack
    sk(&mut sh, "u/pvp<CR><Space>");
    sk(&mut sh, "<C-r>");
    assert!(msg(&sh).contains("やり直せません"), "{}", msg(&sh));
}

#[test]
fn write_saves_backs_up_and_preserves_untouched_lines() {
    let (d, mut sh) = settings_shell();
    sk(&mut sh, "/server-port<CR>c<C-u>25570<CR>");
    sk(&mut sh, ":w<CR>");
    assert!(msg(&sh).contains("保存しました"), "{}", msg(&sh));
    assert_eq!(
        disk(&d),
        SRC.replace("server-port=25565", "server-port=25570")
    );
    assert_eq!(
        std::fs::read_to_string(d.path().join("server.properties.bak")).unwrap(),
        SRC,
        ".bak holds the original"
    );
    assert!(!sh.settings.is_dirty());
    assert!(!d.path().join("server.properties.tmp").exists());
    // second save keeps the first backup (the original)
    sk(&mut sh, "/pvp<CR><Space>:w<CR>");
    assert_eq!(
        std::fs::read_to_string(d.path().join("server.properties.bak")).unwrap(),
        SRC
    );
    assert!(disk(&d).contains("pvp=false"));
    // saving with nothing to save is a no-op
    sk(&mut sh, ":w<CR>");
    assert!(msg(&sh).contains("変更はありません"));
}

#[test]
fn write_works_from_the_settings_tab_only_and_wq_quits() {
    let (d, mut sh) = settings_shell();
    sk(&mut sh, "/pvp<CR><Space>");
    sk(&mut sh, ":wq<CR>");
    assert!(sh.should_quit);
    assert!(disk(&d).contains("pvp=false"));
    let (d, mut sh) = settings_shell();
    sk(&mut sh, "/pvp<CR><Space>:x<CR>");
    assert!(sh.should_quit);
    assert!(disk(&d).contains("pvp=false"));
}

#[test]
fn q_with_unsaved_edits_is_refused_and_q_bang_discards() {
    let (d, mut sh) = settings_shell();
    sk(&mut sh, "/pvp<CR><Space>:q<CR>");
    assert!(!sh.should_quit);
    assert_eq!(msg(&sh), "E37: 変更が保存されていません (:q! で破棄)");
    sk(&mut sh, "ZZ");
    assert!(!sh.should_quit);
    sk(&mut sh, "<C-c>");
    assert!(!sh.should_quit);
    sk(&mut sh, "q");
    assert!(!sh.should_quit);
    sk(&mut sh, ":q!<CR>");
    assert!(sh.should_quit);
    assert_eq!(disk(&d), SRC, "discarded");
    assert!(!d.path().join("server.properties.bak").exists());
}

#[test]
fn q_is_refused_from_the_mod_tab_when_settings_are_dirty() {
    let (_d, mut sh) = settings_shell();
    sk(&mut sh, "/pvp<CR><Space>gT");
    sk(&mut sh, ":q<CR>");
    assert!(!sh.should_quit);
    assert!(msg(&sh).contains("E37"), "{}", msg(&sh));
    sk(&mut sh, "q");
    assert!(!sh.should_quit);
    sk(&mut sh, ":q!<CR>");
    assert!(sh.should_quit);
}

#[test]
fn missing_file_is_reported_and_created_on_write() {
    let d = tempfile::tempdir().unwrap();
    mkdir(d.path(), "mods");
    let mut sh = server_shell(d.path());
    sk(&mut sh, "3gt");
    let s = render(&mut sh, 120, 30);
    assert!(s.contains("ファイルがありません"), "{s}");
    assert!(!sh.settings.file_exists);
    assert!(!sh.settings.is_dirty());
    sk(&mut sh, "/max-players<CR>c<C-u>5<CR>:w<CR>");
    assert!(msg(&sh).contains("作成しました"), "{}", msg(&sh));
    assert_eq!(disk(&d), "max-players=5\n");
    assert!(!d.path().join("server.properties.bak").exists());
}

#[test]
fn search_moves_between_keys() {
    let (_d, mut sh) = settings_shell();
    sk(&mut sh, "/port<CR>");
    assert_eq!(sh.settings.current_key(), Some("server-port"));
    sk(&mut sh, "n");
    assert_eq!(sh.settings.current_key(), Some("rcon.port"));
    sk(&mut sh, "N");
    assert_eq!(sh.settings.current_key(), Some("server-port"));
    sk(&mut sh, "/zzzz<CR>");
    assert!(msg(&sh).contains("E486"));
    sk(&mut sh, "gg");
    assert_eq!(sh.settings.cursor, 0);
    sk(&mut sh, "G");
    assert_eq!(sh.settings.cursor, sh.settings.row_count() - 1);
}

#[test]
fn running_server_warning_after_save() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let d = tempfile::tempdir().unwrap();
    write(
        d.path(),
        "server.properties",
        &format!("server-port={port}\npvp=true\n"),
    );
    let mut sh = server_shell(d.path());
    assert!(sh.running());
    sk(&mut sh, "3gt/pvp<CR><Space>:w<CR>");
    assert!(
        msg(&sh).contains("サーバー起動中: 再起動するまで反映されません"),
        "{}",
        msg(&sh)
    );
    drop(l);
    // not running: no warning
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "server.properties", "server-port=1\npvp=true\n");
    let mut sh = server_shell(d.path());
    sk(&mut sh, "3gt/pvp<CR><Space>:w<CR>");
    assert!(!msg(&sh).contains("起動中"), "{}", msg(&sh));
}

#[test]
fn reload_discards_edits() {
    let (_d, mut sh) = settings_shell();
    sk(&mut sh, "/pvp<CR><Space>:e!<CR>");
    assert!(!sh.settings.is_dirty());
    assert_eq!(sh.settings.value_of("pvp"), "true");
}

#[test]
fn modified_and_default_markers_in_the_table() {
    let (_d, mut sh) = settings_shell();
    sk(&mut sh, "/difficulty<CR><Space>");
    let s = render(&mut sh, 120, 30);
    let line = s
        .lines()
        .find(|l| l.contains("difficulty") && l.contains("normal"))
        .expect(&s);
    assert!(line.contains('*'), "{line}");
    assert!(sh.settings.is_default("pvp"));
    assert!(!sh.settings.is_default("difficulty") || sh.settings.value_of("difficulty") == "easy");
}

#[test]
fn description_shows_type_range_and_default() {
    let (_d, mut sh) = settings_shell();
    sk(&mut sh, "/view-distance<CR>");
    let s = render(&mut sh, 120, 30);
    assert!(s.contains("3 - 32"), "{s}");
    assert!(s.contains("既定値"), "{s}");
    sk(&mut sh, "/my.unknown<CR>");
    assert!(render(&mut sh, 120, 30).contains("未知のキー"));
}
