mod common;
use common::*;
use mcmods_tui::api::UpdateStatus;
use mcmods_tui::mods::hash::{curseforge_fingerprint, murmur2, sha1_hex};
use mcmods_tui::mods::metadata::parse_jar;
use mcmods_tui::mods::{Loader, classify, file_stem_of, load_entry, scan_dir};

fn meta(files: &[(&str, &str)]) -> mcmods_tui::mods::metadata::JarMeta {
    parse_jar(&jar_with(files)).unwrap()
}

#[test]
fn fabric_name_then_id() {
    let m = meta(&[(
        "fabric.mod.json",
        r#"{"id":"abc","name":"ABC Mod","version":"1.2.3"}"#,
    )]);
    assert_eq!(
        (m.name.as_deref(), m.version.as_deref(), m.loader),
        (Some("ABC Mod"), Some("1.2.3"), Some(Loader::Fabric))
    );
    let m = meta(&[("fabric.mod.json", r#"{"id":"abc","version":"1.2.3"}"#)]);
    assert_eq!(m.name.as_deref(), Some("abc"));
}

#[test]
fn quilt() {
    let m = meta(&[(
        "quilt.mod.json",
        r#"{"quilt_loader":{"id":"qid","version":"2.0","metadata":{"name":"Quilty"}}}"#,
    )]);
    assert_eq!(
        (m.name.as_deref(), m.version.as_deref(), m.loader),
        (Some("Quilty"), Some("2.0"), Some(Loader::Quilt))
    );
    let m = meta(&[(
        "quilt.mod.json",
        r#"{"quilt_loader":{"id":"qid","version":"2.0"}}"#,
    )]);
    assert_eq!(m.name.as_deref(), Some("qid"));
}

#[test]
fn priority_fabric_over_quilt_over_forge() {
    let both = meta(&[
        (
            "quilt.mod.json",
            r#"{"quilt_loader":{"id":"q","version":"1"}}"#,
        ),
        ("fabric.mod.json", r#"{"id":"f","version":"1"}"#),
        (
            "META-INF/mods.toml",
            "[[mods]]\nmodId=\"m\"\nversion=\"1\"\n",
        ),
    ]);
    assert_eq!(both.loader, Some(Loader::Fabric));
    let qf = meta(&[
        (
            "quilt.mod.json",
            r#"{"quilt_loader":{"id":"q","version":"1"}}"#,
        ),
        (
            "META-INF/mods.toml",
            "[[mods]]\nmodId=\"m\"\nversion=\"1\"\n",
        ),
        ("mcmod.info", r#"[{"modid":"x","name":"X","version":"1"}]"#),
    ]);
    assert_eq!(qf.loader, Some(Loader::Quilt));
}

#[test]
fn neoforge_toml() {
    let m = meta(&[(
        "META-INF/neoforge.mods.toml",
        "[[mods]]\nmodId=\"nf\"\ndisplayName=\"Neo Thing\"\nversion=\"3.1\"\n",
    )]);
    assert_eq!(
        (m.name.as_deref(), m.version.as_deref(), m.loader),
        (Some("Neo Thing"), Some("3.1"), Some(Loader::NeoForge))
    );
}

#[test]
fn neoforge_beats_forge_toml_when_both_present() {
    let m = meta(&[
        (
            "META-INF/mods.toml",
            "[[mods]]\nmodId=\"f\"\nversion=\"1\"\n",
        ),
        (
            "META-INF/neoforge.mods.toml",
            "[[mods]]\nmodId=\"n\"\nversion=\"2\"\n",
        ),
    ]);
    assert_eq!(m.loader, Some(Loader::NeoForge));
    assert_eq!(m.version.as_deref(), Some("2"));
}

#[test]
fn forge_toml_display_name_or_mod_id() {
    let m = meta(&[(
        "META-INF/mods.toml",
        "modLoader=\"javafml\"\n[[mods]]\nmodId=\"fid\"\ndisplayName=\"Forge Mod\"\nversion=\"4\"\n[[mods]]\nmodId=\"second\"\ndisplayName=\"Second\"\nversion=\"9\"\n",
    )]);
    assert_eq!(
        (m.name.as_deref(), m.version.as_deref(), m.loader),
        (Some("Forge Mod"), Some("4"), Some(Loader::Forge))
    );
    let m = meta(&[(
        "META-INF/mods.toml",
        "[[mods]]\nmodId=\"fid\"\nversion=\"4\"\n",
    )]);
    assert_eq!(m.name.as_deref(), Some("fid"));
}

#[test]
fn forge_toml_with_neoforge_dependency_is_neoforge() {
    let toml = r#"
modLoader="javafml"
[[mods]]
modId="thing"
displayName="Thing"
version="1.0"
[[dependencies.thing]]
modId="neoforge"
mandatory=true
versionRange="[20.4,)"
"#;
    let m = meta(&[("META-INF/mods.toml", toml)]);
    assert_eq!(m.loader, Some(Loader::NeoForge));
    let toml_forge = toml.replace("\"neoforge\"", "\"forge\"");
    let m = meta(&[("META-INF/mods.toml", &toml_forge)]);
    assert_eq!(m.loader, Some(Loader::Forge));
}

#[test]
fn mcmod_info_array_and_modlist() {
    let m = meta(&[(
        "mcmod.info",
        r#"[{"modid":"old","name":"Old Mod","version":"0.9"}]"#,
    )]);
    assert_eq!(
        (m.name.as_deref(), m.version.as_deref(), m.loader),
        (Some("Old Mod"), Some("0.9"), Some(Loader::Forge))
    );
    let m = meta(&[(
        "mcmod.info",
        r#"{"modListVersion":2,"modList":[{"modid":"old2","name":"Old Two","version":"0.8"}]}"#,
    )]);
    assert_eq!(
        (m.name.as_deref(), m.version.as_deref(), m.loader),
        (Some("Old Two"), Some("0.8"), Some(Loader::Forge))
    );
}

#[test]
fn no_metadata_has_no_loader_or_name() {
    let m = meta(&[("readme.txt", "hi")]);
    assert_eq!(m.loader, None);
    assert!(m.name.is_none());
}

#[test]
fn utf8_bom_and_garbage_json_do_not_panic() {
    let _ = meta(&[(
        "fabric.mod.json",
        "\u{feff}{\"id\":\"bom\",\"version\":\"1\"}",
    )]);
    let _ = meta(&[("fabric.mod.json", "{not json")]);
    let _ = meta(&[("META-INF/mods.toml", "= = broken [[")]);
    let _ = meta(&[("mcmod.info", "[1,2,3]")]);
    let _ = meta(&[("mcmod.info", "{}")]);
    let _ = meta(&[("fabric.mod.json", "[]")]);
}

#[test]
fn bom_fabric_json_still_parsed() {
    let m = meta(&[(
        "fabric.mod.json",
        "\u{feff}{\"id\":\"bom\",\"name\":\"Bom\",\"version\":\"1\"}",
    )]);
    assert_eq!(m.name.as_deref(), Some("Bom"));
}

fn entry_for(files: &[(&str, &str)]) -> mcmods_tui::mods::ModEntry {
    let d = tempfile::tempdir().unwrap();
    write_jar(d.path(), "thing.jar", &jar_with(files));
    scan_dir(d.path()).unwrap().remove(0)
}

#[test]
fn placeholder_version_falls_back_to_manifest() {
    let e = entry_for(&[
        (
            "fabric.mod.json",
            r#"{"id":"x","name":"X","version":"${version}"}"#,
        ),
        (
            "META-INF/MANIFEST.MF",
            "Manifest-Version: 1.0\r\nImplementation-Version: 7.7.7\r\n\r\n",
        ),
    ]);
    assert_eq!(e.version, "7.7.7");
}

#[test]
fn placeholder_version_without_manifest_is_question_mark() {
    let e = entry_for(&[(
        "fabric.mod.json",
        r#"{"id":"x","name":"X","version":"${file.jarVersion}"}"#,
    )]);
    assert_eq!(e.version, "?");
    let e = entry_for(&[
        (
            "fabric.mod.json",
            r#"{"id":"x","name":"X","version":"1.0-${mcver}"}"#,
        ),
        (
            "META-INF/MANIFEST.MF",
            "Manifest-Version: 1.0\r\nMain-Class: x\r\n\r\n",
        ),
    ]);
    assert_eq!(
        e.version, "?",
        "partial placeholder, no Implementation-Version"
    );
}

#[test]
fn missing_version_is_question_mark() {
    let e = entry_for(&[("fabric.mod.json", r#"{"id":"x","name":"X"}"#)]);
    assert_eq!(e.version, "?");
}

#[test]
fn filename_fallback_names() {
    let d = tempfile::tempdir().unwrap();
    write_jar(d.path(), "plain-1.0.jar", &jar_with(&[("a.txt", "x")]));
    write_jar(d.path(), "off.jar.disabled", &jar_with(&[("a.txt", "x")]));
    let es = scan_dir(d.path()).unwrap();
    let plain = es.iter().find(|e| e.file_name == "plain-1.0.jar").unwrap();
    assert_eq!(
        (plain.name.as_str(), plain.version.as_str()),
        ("plain-1.0", "?")
    );
    let off = es
        .iter()
        .find(|e| e.file_name == "off.jar.disabled")
        .unwrap();
    assert_eq!(off.name, "off");
    assert!(!off.enabled);
}

#[test]
fn non_zip_and_empty_files_are_listed_with_error() {
    let d = tempfile::tempdir().unwrap();
    write_jar(d.path(), "broken.jar", b"this is not a zip");
    write_jar(d.path(), "empty.jar.disabled", b"");
    write_jar(
        d.path(),
        "trunc.jar",
        &jar_with(&[("a.txt", "hello world")])[..20],
    );
    let es = scan_dir(d.path()).unwrap();
    assert_eq!(es.len(), 3);
    for e in &es {
        assert!(
            matches!(e.update, UpdateStatus::Error(_)),
            "{} -> {:?}",
            e.file_name,
            e.update
        );
        assert!(!e.name.is_empty());
    }
    assert_eq!(
        es.iter()
            .find(|e| e.file_name == "broken.jar")
            .unwrap()
            .name,
        "broken"
    );
    assert_eq!(
        es.iter()
            .find(|e| e.file_name == "empty.jar.disabled")
            .unwrap()
            .name,
        "empty"
    );
}

#[test]
fn directory_named_like_jar_does_not_panic() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("dir.jar")).unwrap();
    write_fabric(d.path(), "ok.jar", "Ok", "1");
    let es = scan_dir(d.path()).unwrap();
    assert!(es.iter().any(|e| e.file_name == "ok.jar"));
}

#[test]
fn scan_ignores_other_files_and_sorts_case_insensitively() {
    let d = tempfile::tempdir().unwrap();
    write_fabric(d.path(), "b.jar", "banana", "1");
    write_fabric(d.path(), "a.jar.disabled", "Apple", "1");
    write_fabric(d.path(), "c.jar", "cherry", "1");
    write_fabric(d.path(), "d.jar", "Date", "1");
    write_jar(d.path(), "notes.txt", b"x");
    write_jar(d.path(), "x.zip", b"x");
    write_jar(d.path(), "y.jar.bak", b"x");
    write_jar(d.path(), "jar", b"x");
    write_jar(d.path(), ".jar", b"x");
    let es = scan_dir(d.path()).unwrap();
    let names: Vec<&str> = es.iter().map(|e| e.name.as_str()).collect();
    assert!(!names.contains(&"notes"));
    let listed: Vec<&str> = es.iter().map(|e| e.file_name.as_str()).collect();
    assert!(
        !listed.contains(&"notes.txt")
            && !listed.contains(&"x.zip")
            && !listed.contains(&"y.jar.bak")
    );
    let mods: Vec<&str> = es
        .iter()
        .filter(|e| ["a.jar.disabled", "b.jar", "c.jar", "d.jar"].contains(&e.file_name.as_str()))
        .map(|e| e.name.as_str())
        .collect();
    assert_eq!(mods, vec!["Apple", "banana", "cherry", "Date"]);
}

#[test]
fn sort_ties_broken_by_file_name() {
    let d = tempfile::tempdir().unwrap();
    write_fabric(d.path(), "z.jar", "Same", "1");
    write_fabric(d.path(), "a.jar", "same", "1");
    write_fabric(d.path(), "m.jar.disabled", "SAME", "1");
    let es = scan_dir(d.path()).unwrap();
    let files: Vec<&str> = es.iter().map(|e| e.file_name.as_str()).collect();
    assert_eq!(files, vec!["a.jar", "m.jar.disabled", "z.jar"]);
}

#[test]
fn scan_nonexistent_dir_is_err() {
    assert!(scan_dir(std::path::Path::new("/definitely/not/here")).is_err());
}

#[test]
fn classify_and_stem() {
    assert_eq!(classify("a.jar"), Some(true));
    assert_eq!(classify("a.jar.disabled"), Some(false));
    assert_eq!(classify("a.txt"), None);
    assert_eq!(classify("a.disabled"), None);
    assert_eq!(file_stem_of("a-b.c.jar"), "a-b.c");
    assert_eq!(file_stem_of("a-b.c.jar.disabled"), "a-b.c");
}

#[test]
fn load_entry_hashes_match_file() {
    let d = tempfile::tempdir().unwrap();
    let bytes = jar_with(&[("fabric.mod.json", r#"{"id":"h","version":"1"}"#)]);
    write_jar(d.path(), "h.jar", &bytes);
    let e = load_entry(&d.path().join("h.jar"), true);
    assert_eq!(e.sha1, sha1_hex(&bytes));
    assert_eq!(e.cf_fingerprint, curseforge_fingerprint(&bytes));
}

#[test]
fn sha1_known_vectors() {
    assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
}

#[test]
fn fingerprint_ignores_whitespace_bytes() {
    let a = curseforge_fingerprint(b"hello world\r\n\t");
    let b = curseforge_fingerprint(b"helloworld");
    assert_eq!(a, b, "0x09 0x0A 0x0D 0x20 are stripped");
    assert_eq!(
        curseforge_fingerprint(b"ab\x0bc"),
        curseforge_fingerprint(b"ab\x0bc")
    );
    assert_ne!(
        curseforge_fingerprint(b"ab\x0bc"),
        curseforge_fingerprint(b"abc"),
        "0x0b is not stripped"
    );
    assert_eq!(
        curseforge_fingerprint(b" \n\r\t"),
        curseforge_fingerprint(b"")
    );
}

#[test]
fn murmur2_reference_vectors() {
    // Reference MurmurHash2 (32 bit, seed 1) computed independently below.
    fn reference(data: &[u8], seed: u32) -> u32 {
        const M: u32 = 0x5bd1e995;
        let mut h: u32 = seed ^ (data.len() as u32);
        let mut chunks = data.chunks_exact(4);
        for c in &mut chunks {
            let mut k = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            k = k.wrapping_mul(M);
            k ^= k >> 24;
            k = k.wrapping_mul(M);
            h = h.wrapping_mul(M);
            h ^= k;
        }
        let rem = chunks.remainder();
        if rem.len() >= 3 {
            h ^= (rem[2] as u32) << 16;
        }
        if rem.len() >= 2 {
            h ^= (rem[1] as u32) << 8;
        }
        if !rem.is_empty() {
            h ^= rem[0] as u32;
            h = h.wrapping_mul(M);
        }
        h ^= h >> 13;
        h = h.wrapping_mul(M);
        h ^= h >> 15;
        h
    }
    for data in [
        &b""[..],
        b"a",
        b"ab",
        b"abc",
        b"abcd",
        b"abcde",
        b"hello world!!",
        &[0xffu8; 33][..],
    ] {
        assert_eq!(murmur2(data, 1), reference(data, 1), "{data:?}");
        assert_eq!(murmur2(data, 0), reference(data, 0));
    }
    // fingerprint = murmur2(stripped, 1)
    let raw = b"The quick brown fox\n jumps\r\n";
    let stripped: Vec<u8> = raw
        .iter()
        .copied()
        .filter(|b| ![9, 10, 13, 32].contains(b))
        .collect();
    assert_eq!(curseforge_fingerprint(raw), reference(&stripped, 1));
}

#[test]
fn large_jar_hashing_ok() {
    let big = vec![0xabu8; 3 * 1024 * 1024];
    let d = tempfile::tempdir().unwrap();
    write_jar(d.path(), "big.jar", &big);
    let es = scan_dir(d.path()).unwrap();
    assert_eq!(es[0].sha1, sha1_hex(&big));
}
