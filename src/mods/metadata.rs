//! jar 内のメタデータ解析 (fabric.mod.json / quilt.mod.json / mods.toml / mcmod.info)。

use std::io::{Cursor, Read};

use anyhow::Result;
use serde_json::Value;
use zip::ZipArchive;

use super::Loader;

/// jar から取り出したメタデータ。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JarMeta {
    pub name: Option<String>,
    pub version: Option<String>,
    pub loader: Option<Loader>,
}

const MAX_ENTRY_BYTES: u64 = 8 * 1024 * 1024;

fn read_entry(zip: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> Option<String> {
    let file = zip.by_name(name).ok()?;
    let mut buf = Vec::new();
    file.take(MAX_ENTRY_BYTES).read_to_end(&mut buf).ok()?;
    let s = String::from_utf8_lossy(&buf).into_owned();
    Some(s.trim_start_matches('\u{feff}').to_string())
}

fn non_empty(s: Option<&str>) -> Option<String> {
    s.map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// jar のバイト列を解析する。zip として読めない場合は Err。
pub fn parse_jar(data: &[u8]) -> Result<JarMeta> {
    let mut zip = ZipArchive::new(Cursor::new(data))?;
    let mut meta = parse_entries(&mut zip);
    if let Some(v) = &meta.version
        && v.contains("${")
    {
        meta.version = Some(manifest_version(&mut zip).unwrap_or_else(|| "?".to_string()));
    }
    Ok(meta)
}

fn manifest_version(zip: &mut ZipArchive<Cursor<&[u8]>>) -> Option<String> {
    let text = read_entry(zip, "META-INF/MANIFEST.MF")?;
    text.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        if k.trim().eq_ignore_ascii_case("Implementation-Version") {
            non_empty(Some(v))
        } else {
            None
        }
    })
}

fn parse_entries(zip: &mut ZipArchive<Cursor<&[u8]>>) -> JarMeta {
    if let Some(m) = read_entry(zip, "fabric.mod.json").and_then(|t| parse_fabric(&t)) {
        return m;
    }
    if let Some(m) = read_entry(zip, "quilt.mod.json").and_then(|t| parse_quilt(&t)) {
        return m;
    }
    if let Some(m) =
        read_entry(zip, "META-INF/neoforge.mods.toml").and_then(|t| parse_mods_toml(&t, true))
    {
        return m;
    }
    if let Some(m) = read_entry(zip, "META-INF/mods.toml").and_then(|t| parse_mods_toml(&t, false))
    {
        return m;
    }
    if let Some(m) = read_entry(zip, "mcmod.info").and_then(|t| parse_mcmod_info(&t)) {
        return m;
    }
    JarMeta::default()
}

fn parse_fabric(text: &str) -> Option<JarMeta> {
    let v: Value = serde_json::from_str(text).ok()?;
    Some(JarMeta {
        name: non_empty(v["name"].as_str()).or_else(|| non_empty(v["id"].as_str())),
        version: non_empty(v["version"].as_str()),
        loader: Some(Loader::Fabric),
    })
}

fn parse_quilt(text: &str) -> Option<JarMeta> {
    let v: Value = serde_json::from_str(text).ok()?;
    let ql = &v["quilt_loader"];
    Some(JarMeta {
        name: non_empty(ql["metadata"]["name"].as_str()).or_else(|| non_empty(ql["id"].as_str())),
        version: non_empty(ql["version"].as_str()),
        loader: Some(Loader::Quilt),
    })
}

fn parse_mods_toml(text: &str, neoforge_file: bool) -> Option<JarMeta> {
    let v: toml::Value = toml::from_str(text).ok()?;
    let first = v.get("mods")?.as_array()?.first()?;
    let str_of = |k: &str| non_empty(first.get(k).and_then(|x| x.as_str()));

    let mut loader = if neoforge_file {
        Loader::NeoForge
    } else {
        Loader::Forge
    };
    if !neoforge_file && depends_on_neoforge(&v) {
        loader = Loader::NeoForge;
    }
    Some(JarMeta {
        name: str_of("displayName").or_else(|| str_of("modId")),
        version: str_of("version"),
        loader: Some(loader),
    })
}

fn depends_on_neoforge(v: &toml::Value) -> bool {
    let Some(deps) = v.get("dependencies").and_then(|d| d.as_table()) else {
        return false;
    };
    deps.values().any(|list| {
        list.as_array().is_some_and(|a| {
            a.iter()
                .any(|d| d.get("modId").and_then(|m| m.as_str()) == Some("neoforge"))
        })
    })
}

fn parse_mcmod_info(text: &str) -> Option<JarMeta> {
    let v: Value = serde_json::from_str(text).ok()?;
    let first = match &v {
        Value::Array(a) => a.first()?,
        Value::Object(o) => o.get("modList")?.as_array()?.first()?,
        _ => return None,
    };
    Some(JarMeta {
        name: non_empty(first["name"].as_str()).or_else(|| non_empty(first["modid"].as_str())),
        version: non_empty(first["version"].as_str()),
        loader: Some(Loader::Forge),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mods::testutil::build_jar;

    #[test]
    fn fabric() {
        let jar = build_jar(&[(
            "fabric.mod.json",
            r#"{"schemaVersion":1,"id":"sodium","name":"Sodium","version":"0.5.3"}"#,
        )]);
        let m = parse_jar(&jar).unwrap();
        assert_eq!(m.name.as_deref(), Some("Sodium"));
        assert_eq!(m.version.as_deref(), Some("0.5.3"));
        assert_eq!(m.loader, Some(Loader::Fabric));
    }

    #[test]
    fn fabric_name_falls_back_to_id() {
        let jar = build_jar(&[("fabric.mod.json", r#"{"id":"lithium","version":"1.0"}"#)]);
        assert_eq!(parse_jar(&jar).unwrap().name.as_deref(), Some("lithium"));
    }

    #[test]
    fn quilt() {
        let jar = build_jar(&[(
            "quilt.mod.json",
            r#"{"quilt_loader":{"id":"qmod","version":"2.1","metadata":{"name":"Q Mod"}}}"#,
        )]);
        let m = parse_jar(&jar).unwrap();
        assert_eq!(m.name.as_deref(), Some("Q Mod"));
        assert_eq!(m.version.as_deref(), Some("2.1"));
        assert_eq!(m.loader, Some(Loader::Quilt));
        let jar = build_jar(&[(
            "quilt.mod.json",
            r#"{"quilt_loader":{"id":"qmod","version":"2.1"}}"#,
        )]);
        assert_eq!(parse_jar(&jar).unwrap().name.as_deref(), Some("qmod"));
    }

    const FORGE_TOML: &str = r#"
modLoader="javafml"
loaderVersion="[47,)"
[[mods]]
modId="examplemod"
version="${file.jarVersion}"
displayName="Example Mod"
[[dependencies.examplemod]]
modId="forge"
mandatory=true
"#;

    #[test]
    fn forge_with_manifest_version() {
        let jar = build_jar(&[
            ("META-INF/mods.toml", FORGE_TOML),
            (
                "META-INF/MANIFEST.MF",
                "Manifest-Version: 1.0\r\nImplementation-Version: 3.2.1\r\n",
            ),
        ]);
        let m = parse_jar(&jar).unwrap();
        assert_eq!(m.name.as_deref(), Some("Example Mod"));
        assert_eq!(m.version.as_deref(), Some("3.2.1"));
        assert_eq!(m.loader, Some(Loader::Forge));
    }

    #[test]
    fn forge_placeholder_without_manifest_is_unknown() {
        let jar = build_jar(&[("META-INF/mods.toml", FORGE_TOML)]);
        assert_eq!(parse_jar(&jar).unwrap().version.as_deref(), Some("?"));
    }

    #[test]
    fn mods_toml_with_neoforge_dependency_is_neoforge() {
        let toml = r#"
[[mods]]
modId="nf"
version="1.0"
[[dependencies.nf]]
modId="neoforge"
"#;
        let jar = build_jar(&[("META-INF/mods.toml", toml)]);
        let m = parse_jar(&jar).unwrap();
        assert_eq!(m.loader, Some(Loader::NeoForge));
        assert_eq!(m.name.as_deref(), Some("nf"));
    }

    #[test]
    fn neoforge_mods_toml() {
        let toml = r#"
[[mods]]
modId="nf2"
version="2.0"
displayName="NF Two"
"#;
        let jar = build_jar(&[("META-INF/neoforge.mods.toml", toml)]);
        let m = parse_jar(&jar).unwrap();
        assert_eq!(m.loader, Some(Loader::NeoForge));
        assert_eq!(m.name.as_deref(), Some("NF Two"));
        assert_eq!(m.version.as_deref(), Some("2.0"));
    }

    #[test]
    fn mcmod_info_array_and_modlist() {
        let jar = build_jar(&[(
            "mcmod.info",
            r#"[{"modid":"old","name":"Old Mod","version":"1.7"}]"#,
        )]);
        let m = parse_jar(&jar).unwrap();
        assert_eq!(m.name.as_deref(), Some("Old Mod"));
        assert_eq!(m.loader, Some(Loader::Forge));
        let jar = build_jar(&[(
            "mcmod.info",
            r#"{"modListVersion":2,"modList":[{"modid":"old2","version":"0.1"}]}"#,
        )]);
        let m = parse_jar(&jar).unwrap();
        assert_eq!(m.name.as_deref(), Some("old2"));
        assert_eq!(m.version.as_deref(), Some("0.1"));
    }

    #[test]
    fn no_metadata_gives_empty_meta() {
        let jar = build_jar(&[("foo.class", "x")]);
        assert_eq!(parse_jar(&jar).unwrap(), JarMeta::default());
    }

    #[test]
    fn corrupt_zip_is_error() {
        assert!(parse_jar(b"nope").is_err());
    }
}
