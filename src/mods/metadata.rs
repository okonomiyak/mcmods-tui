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
    /// この jar 自身の MOD ID (Forge 系は複数あり得る)。
    pub mod_ids: Vec<String>,
    /// この jar が提供する ID (自身 + provides + 内包 jar の ID)。
    pub provides: Vec<String>,
    /// 必須依存の ID (サーバー向けのみ。バージョン範囲は見ない)。
    pub depends: Vec<String>,
    /// クライアント専用と宣言されているか。
    pub client_only: bool,
    /// jar 内のアイコンのパス (バイト列は必要になった時に読む)。
    pub icon: Option<String>,
}

const MAX_ENTRY_BYTES: u64 = 8 * 1024 * 1024;
const MAX_NESTED_BYTES: u64 = 128 * 1024 * 1024;
const MAX_DEPTH: usize = 3;

type Zip<'a> = ZipArchive<Cursor<&'a [u8]>>;

fn read_bytes(zip: &mut Zip, name: &str, limit: u64) -> Option<Vec<u8>> {
    let file = zip.by_name(name).ok()?;
    let mut buf = Vec::new();
    file.take(limit).read_to_end(&mut buf).ok()?;
    Some(buf)
}

fn read_entry(zip: &mut Zip, name: &str) -> Option<String> {
    let buf = read_bytes(zip, name, MAX_ENTRY_BYTES)?;
    let s = String::from_utf8_lossy(&buf).into_owned();
    Some(s.trim_start_matches('\u{feff}').to_string())
}

fn non_empty(s: Option<&str>) -> Option<String> {
    s.map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// jar のバイト列を解析する。zip として読めない場合は Err。
pub fn parse_jar(data: &[u8]) -> Result<JarMeta> {
    parse_jar_depth(data, 0)
}

fn parse_jar_depth(data: &[u8], depth: usize) -> Result<JarMeta> {
    let mut zip = ZipArchive::new(Cursor::new(data))?;
    let (mut meta, mut nested) = parse_entries(&mut zip);
    if let Some(v) = &meta.version
        && v.contains("${")
    {
        meta.version = Some(manifest_version(&mut zip).unwrap_or_else(|| "?".to_string()));
    }
    if let Some(t) = read_entry(&mut zip, "META-INF/jarjar/metadata.json")
        && let Ok(v) = serde_json::from_str::<Value>(&t)
        && let Some(jars) = v["jars"].as_array()
    {
        nested.extend(
            jars.iter()
                .filter_map(|j| j["path"].as_str().map(String::from)),
        );
    }
    if depth < MAX_DEPTH {
        for path in nested {
            if let Some(bytes) = read_bytes(&mut zip, &path, MAX_NESTED_BYTES)
                && let Ok(sub) = parse_jar_depth(&bytes, depth + 1)
            {
                for id in sub.provides {
                    push_unique(&mut meta.provides, id);
                }
            }
        }
    }
    Ok(meta)
}

fn push_unique(v: &mut Vec<String>, id: String) {
    if !id.is_empty() && !v.contains(&id) {
        v.push(id);
    }
}

fn manifest_version(zip: &mut Zip) -> Option<String> {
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

/// (メタデータ, 内包 jar のパス一覧)
fn parse_entries(zip: &mut Zip) -> (JarMeta, Vec<String>) {
    if let Some(m) = read_entry(zip, "fabric.mod.json").and_then(|t| parse_fabric(&t)) {
        return m;
    }
    if let Some(m) = read_entry(zip, "quilt.mod.json").and_then(|t| parse_quilt(&t)) {
        return m;
    }
    if let Some(m) =
        read_entry(zip, "META-INF/neoforge.mods.toml").and_then(|t| parse_mods_toml(&t, true))
    {
        return (m, Vec::new());
    }
    if let Some(m) = read_entry(zip, "META-INF/mods.toml").and_then(|t| parse_mods_toml(&t, false))
    {
        return (m, Vec::new());
    }
    if let Some(m) = read_entry(zip, "mcmod.info").and_then(|t| parse_mcmod_info(&t)) {
        return (m, Vec::new());
    }
    if let Some(m) = read_entry(zip, "paper-plugin.yml").and_then(|t| parse_plugin_yml(&t, true)) {
        return (m, Vec::new());
    }
    if let Some(m) = read_entry(zip, "plugin.yml").and_then(|t| parse_plugin_yml(&t, false)) {
        return (m, Vec::new());
    }
    (JarMeta::default(), Vec::new())
}

/// YAML のスカラーを文字列にする (`version: 1.0` のような数値も受け付ける)。
fn yaml_scalar(y: &yaml_rust2::Yaml) -> Option<String> {
    use yaml_rust2::Yaml;
    match y {
        Yaml::String(s) => non_empty(Some(s)),
        Yaml::Integer(i) => Some(i.to_string()),
        Yaml::Real(r) => Some(r.clone()),
        Yaml::Boolean(b) => Some(b.to_string()),
        _ => None,
    }
}

/// 文字列、または文字列のリスト。
fn yaml_names(y: &yaml_rust2::Yaml) -> Vec<String> {
    match y {
        yaml_rust2::Yaml::Array(a) => a.iter().filter_map(yaml_scalar).collect(),
        other => yaml_scalar(other).into_iter().collect(),
    }
}

/// `plugin.yml` / `paper-plugin.yml` (Bukkit 系プラグイン)。
/// 依存 ID はプラグイン名そのもの (大文字小文字を区別する)。
/// `plugin.yml` は `depend` が必須依存 (`softdepend` は任意なので見ない)、
/// `paper-plugin.yml` は `dependencies.server.<名前>.required` (省略時は必須)。
pub fn parse_plugin_yml(text: &str, paper: bool) -> Option<JarMeta> {
    use yaml_rust2::{Yaml, YamlLoader};
    let docs = YamlLoader::load_from_str(text).ok()?;
    let doc = docs.first()?;
    let name = yaml_scalar(&doc["name"])?;
    let mut provides = vec![name.clone()];
    for p in yaml_names(&doc["provides"]) {
        push_unique(&mut provides, p);
    }
    let mut depends = Vec::new();
    if paper {
        if let Yaml::Hash(h) = &doc["dependencies"]["server"] {
            for (k, v) in h {
                let Some(dep) = yaml_scalar(k) else { continue };
                // `required` を省略した場合は必須
                let required = v["required"].as_bool().unwrap_or(true);
                if required {
                    push_unique(&mut depends, dep);
                }
            }
        }
    } else {
        for d in yaml_names(&doc["depend"]) {
            push_unique(&mut depends, d);
        }
    }
    Some(JarMeta {
        name: Some(name.clone()),
        version: yaml_scalar(&doc["version"]),
        loader: Some(if paper { Loader::Paper } else { Loader::Bukkit }),
        mod_ids: vec![name],
        provides,
        depends,
        client_only: false,
        icon: None,
    })
}

/// アイコン指定 (文字列、またはサイズ → パスの表) から、最大サイズのパスを選ぶ。
pub fn pick_icon(v: &Value) -> Option<String> {
    let clean = |s: &str| {
        let t = s.trim().trim_start_matches('/');
        (!t.is_empty()).then(|| t.to_string())
    };
    match v {
        Value::String(s) => clean(s),
        Value::Object(o) => o
            .iter()
            .filter_map(|(k, p)| Some((k.trim().parse::<u32>().unwrap_or(0), clean(p.as_str()?)?)))
            .max_by_key(|(size, _)| *size)
            .map(|(_, p)| p),
        _ => None,
    }
}

fn str_or_id(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => non_empty(Some(s)),
        Value::Object(o) => non_empty(o.get("id").and_then(|x| x.as_str())),
        _ => None,
    }
}

fn parse_fabric(text: &str) -> Option<(JarMeta, Vec<String>)> {
    let v: Value = serde_json::from_str(text).ok()?;
    let id = non_empty(v["id"].as_str());
    let mut provides: Vec<String> = id.iter().cloned().collect();
    if let Some(a) = v["provides"].as_array() {
        for p in a.iter().filter_map(|p| p.as_str()) {
            push_unique(&mut provides, p.to_string());
        }
    }
    let depends = v["depends"]
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    let nested = v["jars"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|j| j["file"].as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    Some((
        JarMeta {
            name: non_empty(v["name"].as_str()).or_else(|| id.clone()),
            version: non_empty(v["version"].as_str()),
            loader: Some(Loader::Fabric),
            mod_ids: id.into_iter().collect(),
            provides,
            depends,
            client_only: v["environment"].as_str() == Some("client"),
            icon: pick_icon(&v["icon"]),
        },
        nested,
    ))
}

fn parse_quilt(text: &str) -> Option<(JarMeta, Vec<String>)> {
    let v: Value = serde_json::from_str(text).ok()?;
    let ql = &v["quilt_loader"];
    let id = non_empty(ql["id"].as_str());
    let mut provides: Vec<String> = id.iter().cloned().collect();
    if let Some(a) = ql["provides"].as_array() {
        for p in a.iter().filter_map(str_or_id) {
            push_unique(&mut provides, p);
        }
    }
    let depends = ql["depends"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|d| d["optional"].as_bool() != Some(true))
                .filter_map(str_or_id)
                .collect()
        })
        .unwrap_or_default();
    let nested = ql["jars"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|j| j.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    Some((
        JarMeta {
            name: non_empty(ql["metadata"]["name"].as_str()).or_else(|| id.clone()),
            version: non_empty(ql["version"].as_str()),
            loader: Some(Loader::Quilt),
            mod_ids: id.into_iter().collect(),
            provides,
            depends,
            client_only: v["minecraft"]["environment"].as_str() == Some("client"),
            icon: pick_icon(&ql["metadata"]["icon"]),
        },
        nested,
    ))
}

fn parse_mods_toml(text: &str, neoforge_file: bool) -> Option<JarMeta> {
    let v: toml::Value = toml::from_str(text).ok()?;
    let mods = v.get("mods")?.as_array()?;
    let first = mods.first()?;
    let str_of = |k: &str| non_empty(first.get(k).and_then(|x| x.as_str()));

    let mut loader = if neoforge_file {
        Loader::NeoForge
    } else {
        Loader::Forge
    };
    if !neoforge_file && depends_on_neoforge(&v) {
        loader = Loader::NeoForge;
    }
    let mod_ids: Vec<String> = mods
        .iter()
        .filter_map(|m| non_empty(m.get("modId").and_then(|x| x.as_str())))
        .collect();
    let client_only = match v.get("clientSideOnly") {
        Some(toml::Value::Boolean(b)) => *b,
        Some(toml::Value::String(s)) => s.eq_ignore_ascii_case("true"),
        _ => false,
    };
    Some(JarMeta {
        name: str_of("displayName").or_else(|| str_of("modId")),
        version: str_of("version"),
        loader: Some(loader),
        provides: mod_ids.clone(),
        depends: toml_required_deps(&v, neoforge_file),
        mod_ids,
        client_only,
        icon: str_of("logoFile")
            .or_else(|| non_empty(v.get("logoFile").and_then(|x| x.as_str())))
            .map(|p| p.trim_start_matches('/').to_string()),
    })
}

/// mods.toml の必須依存 (side = CLIENT は除外)。
fn toml_required_deps(v: &toml::Value, neoforge_file: bool) -> Vec<String> {
    let mut out = Vec::new();
    let Some(deps) = v.get("dependencies").and_then(|d| d.as_table()) else {
        return out;
    };
    for list in deps.values() {
        let Some(arr) = list.as_array() else { continue };
        for d in arr {
            let required = match d.get("mandatory").and_then(|m| m.as_bool()) {
                Some(m) => m,
                None => match d.get("type").and_then(|t| t.as_str()) {
                    Some(t) => t.eq_ignore_ascii_case("required"),
                    None => neoforge_file,
                },
            };
            let client = d
                .get("side")
                .and_then(|s| s.as_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("client"));
            if required
                && !client
                && let Some(id) = non_empty(d.get("modId").and_then(|m| m.as_str()))
            {
                push_unique(&mut out, id);
            }
        }
    }
    out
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
    let list: &Vec<Value> = match &v {
        Value::Array(a) => a,
        Value::Object(o) => o.get("modList")?.as_array()?,
        _ => return None,
    };
    let first = list.first()?;
    let mod_ids: Vec<String> = list
        .iter()
        .filter_map(|m| non_empty(m["modid"].as_str()))
        .collect();
    Some(JarMeta {
        name: non_empty(first["name"].as_str()).or_else(|| non_empty(first["modid"].as_str())),
        version: non_empty(first["version"].as_str()),
        loader: Some(Loader::Forge),
        provides: mod_ids.clone(),
        mod_ids,
        depends: Vec::new(),
        client_only: false,
        icon: non_empty(first["logoFile"].as_str()).map(|p| p.trim_start_matches('/').to_string()),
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
