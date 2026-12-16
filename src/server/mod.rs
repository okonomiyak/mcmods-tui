//! サーバーディレクトリの判定と、サーバー種別・バージョンの検出。

pub mod config;
pub mod launch;
pub mod logs;
pub mod overview;
pub mod players;
pub mod proc;
pub mod props;
pub mod rcon;
pub mod status;
pub mod systemd;
pub mod worlds;

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::mods::Loader;

/// 起動モード。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirMode {
    /// サーバーディレクトリ (タブ付き)。
    Server,
    /// mods フォルダそのもの (従来どおり MOD 一覧のみ)。
    ModsOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerKind {
    Vanilla,
    Paper,
    Spigot,
    Bukkit,
    Purpur,
    Folia,
    Fabric,
    Quilt,
    Forge,
    NeoForge,
    Unknown,
}

impl ServerKind {
    pub fn label(self) -> String {
        match self {
            ServerKind::Vanilla => "Vanilla".to_string(),
            ServerKind::Paper => "Paper".to_string(),
            ServerKind::Spigot => "Spigot".to_string(),
            ServerKind::Bukkit => "Bukkit".to_string(),
            ServerKind::Purpur => "Purpur".to_string(),
            ServerKind::Folia => "Folia".to_string(),
            ServerKind::Fabric => "Fabric".to_string(),
            ServerKind::Quilt => "Quilt".to_string(),
            ServerKind::Forge => "Forge".to_string(),
            ServerKind::NeoForge => "NeoForge".to_string(),
            ServerKind::Unknown => crate::t!("overview.unknown"),
        }
    }

    /// MOD の更新チェックに使うローダー。
    pub fn loader(self) -> Option<Loader> {
        match self {
            ServerKind::Fabric => Some(Loader::Fabric),
            ServerKind::Quilt => Some(Loader::Quilt),
            ServerKind::Forge => Some(Loader::Forge),
            ServerKind::NeoForge => Some(Loader::NeoForge),
            _ => None,
        }
    }
}

impl ServerKind {
    /// プラグイン (`plugins/`) の更新確認に使うサーバー種別。
    pub fn plugin_loader(self) -> Option<Loader> {
        match self {
            ServerKind::Paper => Some(Loader::Paper),
            ServerKind::Spigot => Some(Loader::Spigot),
            ServerKind::Bukkit => Some(Loader::Bukkit),
            ServerKind::Purpur => Some(Loader::Purpur),
            ServerKind::Folia => Some(Loader::Folia),
            _ => None,
        }
    }

    /// Bukkit 系 (プラグインを読むサーバー) か。
    pub fn is_plugin_server(self) -> bool {
        self.plugin_loader().is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfo {
    pub kind: ServerKind,
    pub mc_version: Option<String>,
    pub loader_version: Option<String>,
    /// 判定の根拠にしたファイル名 (表示用)。
    pub evidence: Option<String>,
}

impl ServerInfo {
    pub fn unknown() -> Self {
        Self {
            kind: ServerKind::Unknown,
            mc_version: None,
            loader_version: None,
            evidence: None,
        }
    }
}

fn is_server_jar_name(n: &str) -> bool {
    let l = n.to_lowercase();
    if !l.ends_with(".jar") {
        return false;
    }
    l == "server.jar"
        || l.starts_with("minecraft_server")
        || l == "fabric-server-launch.jar"
        || l == "quilt-server-launch.jar"
        || ["paper-", "purpur-", "folia-", "spigot-", "craftbukkit-"]
            .iter()
            .any(|p| l.starts_with(p))
        || (l.starts_with("forge-") && l[6..].starts_with(|c: char| c.is_ascii_digit()))
        || (l.starts_with("neoforge-") && l[9..].starts_with(|c: char| c.is_ascii_digit()))
}

fn has_server_marker(dir: &Path) -> bool {
    if dir.join("server.properties").is_file()
        || dir.join("eula.txt").is_file()
        || dir.join("mods").is_dir()
        || dir.join("plugins").is_dir()
    {
        return true;
    }
    list_names(dir).iter().any(|n| is_server_jar_name(n))
}

fn list_names(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().to_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// DIR がサーバーディレクトリか、mods フォルダそのものかを判定する。
/// サーバーの目印が無く jar も無い (空など) 場合は従来どおり mods フォルダ扱い。
pub fn classify(dir: &Path) -> DirMode {
    if has_server_marker(dir) {
        DirMode::Server
    } else {
        DirMode::ModsOnly
    }
}

/// バージョン文字列を数値の並びとして比較する。
pub(crate) fn version_key(v: &str) -> Vec<u64> {
    v.split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().unwrap_or(0))
        .collect()
}

/// サブディレクトリ名のうち最も新しいものを返す。
fn newest_subdir(dir: &Path) -> Option<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .collect();
    names.sort_by_key(|n| version_key(n));
    names.pop()
}

/// NeoForge のバージョン (20.4.237 → 1.20.4, 21.1.5 → 1.21.1, 21.0.1 → 1.21)。
pub fn neoforge_mc_version(v: &str) -> Option<String> {
    let mut it = v.split(['.', '-']);
    let major: u32 = it.next()?.parse().ok()?;
    let minor: u32 = it.next()?.parse().ok()?;
    if major < 20 {
        return None;
    }
    Some(if minor == 0 {
        format!("1.{major}")
    } else {
        format!("1.{major}.{minor}")
    })
}

/// jar 内の `version.json` から Minecraft のバージョンを読む。
pub fn read_version_json(jar: &Path) -> Option<String> {
    let f = fs::File::open(jar).ok()?;
    let mut z = zip::ZipArchive::new(f).ok()?;
    let mut e = z.by_name("version.json").ok()?;
    let mut buf = String::new();
    e.by_ref().take(1 << 20).read_to_string(&mut buf).ok()?;
    let v: serde_json::Value = serde_json::from_str(&buf).ok()?;
    v.get("id")
        .or_else(|| v.get("name"))
        .and_then(|x| x.as_str())
        .map(str::to_string)
}

/// `minecraft-<mc>-<loader>` 形式のディレクトリ名 (.fabric/remappedJars など)。
fn parse_remapped(name: &str) -> Option<(String, String)> {
    let rest = name.strip_prefix("minecraft-")?;
    let (mc, loader) = rest.split_once('-')?;
    Some((mc.to_string(), loader.to_string()))
}

fn dot_loader_versions(root: &Path) -> (Option<String>, Option<String>) {
    // <root>/remappedJars/minecraft-<mc>-<loader>
    if let Some(n) = newest_subdir(&root.join("remappedJars"))
        && let Some((mc, l)) = parse_remapped(&n)
    {
        return (Some(mc), Some(l));
    }
    // <root>/server/<mc>-loader.<loader>-<mc>
    if let Some(n) = newest_subdir(&root.join("server"))
        && let Some((mc, rest)) = n.split_once("-loader.")
    {
        let l = rest.split('-').next().unwrap_or(rest);
        return (Some(mc.to_string()), Some(l.to_string()));
    }
    (None, None)
}

/// jar ファイル名 (`paper-1.20.4-496.jar` など) から MC バージョンを取る。
fn mc_from_jar_name(name: &str) -> Option<String> {
    let stem = name.strip_suffix(".jar")?;
    stem.split(['-', '_'])
        .find(|p| {
            p.starts_with("1.")
                && p.len() > 2
                && p[2..].chars().next().is_some_and(|c| c.is_ascii_digit())
                && p.chars().all(|c| c.is_ascii_digit() || c == '.')
        })
        .map(str::to_string)
}

fn vanilla_jar_candidates(dir: &Path, names: &[String]) -> Vec<PathBuf> {
    let mut v = vec![dir.join("server.jar")];
    for n in names {
        let l = n.to_lowercase();
        if l.starts_with("minecraft_server") && l.ends_with(".jar") {
            v.push(dir.join(n));
        }
    }
    v
}

fn finish(mut info: ServerInfo, dir: &Path, names: &[String]) -> ServerInfo {
    if info.mc_version.is_none() {
        for j in vanilla_jar_candidates(dir, names) {
            if let Some(v) = read_version_json(&j) {
                info.mc_version = Some(v);
                break;
            }
        }
    }
    if info.mc_version.is_none() {
        info.mc_version = names.iter().find_map(|n| {
            let l = n.to_lowercase();
            if l.starts_with("paper-")
                || l.starts_with("purpur-")
                || l.starts_with("folia-")
                || l.starts_with("minecraft_server")
                || l.starts_with("spigot-")
            {
                mc_from_jar_name(n)
            } else {
                None
            }
        });
    }
    if info.mc_version.is_none()
        && let Ok(rd) = fs::read_dir(dir.join("cache"))
    {
        info.mc_version = rd.flatten().find_map(|e| {
            let n = e.file_name().to_str()?.to_string();
            let v = n.strip_prefix("mojang_")?.strip_suffix(".jar")?;
            Some(v.to_string())
        });
    }
    info
}

/// サーバー種別とバージョンを (わかる範囲で) 検出する。
pub fn detect(dir: &Path) -> ServerInfo {
    let names = list_names(dir);
    let has = |n: &str| names.iter().any(|x| x == n);
    let mk = |kind, mc: Option<String>, lv: Option<String>, ev: &str| ServerInfo {
        kind,
        mc_version: mc,
        loader_version: lv,
        evidence: Some(ev.to_string()),
    };

    // NeoForge: libraries/net/neoforged/neoforge/<ver>/
    if let Some(v) = newest_subdir(&dir.join("libraries/net/neoforged/neoforge")) {
        let mc = neoforge_mc_version(&v);
        return finish(
            mk(
                ServerKind::NeoForge,
                mc,
                Some(v),
                "libraries/net/neoforged/neoforge",
            ),
            dir,
            &names,
        );
    }
    // Forge: libraries/net/minecraftforge/forge/<mc>-<forge>/
    if let Some(v) = newest_subdir(&dir.join("libraries/net/minecraftforge/forge")) {
        let (mc, fv) = match v.split_once('-') {
            Some((m, f)) => (Some(m.to_string()), Some(f.to_string())),
            None => (None, Some(v.clone())),
        };
        return finish(
            mk(
                ServerKind::Forge,
                mc,
                fv,
                "libraries/net/minecraftforge/forge",
            ),
            dir,
            &names,
        );
    }
    // 古い Forge: forge-<mc>-<forge>(-universal).jar
    if let Some(n) = names.iter().find(|n| {
        let l = n.to_lowercase();
        l.starts_with("forge-")
            && l.ends_with(".jar")
            && l[6..].starts_with(|c: char| c.is_ascii_digit())
    }) {
        let stem = n.trim_end_matches(".jar").trim_start_matches("forge-");
        let mut parts = stem.splitn(2, '-');
        let mc = parts.next().map(str::to_string);
        let fv = parts.next().map(|s| {
            s.trim_end_matches("-universal")
                .trim_end_matches("-server")
                .to_string()
        });
        return finish(mk(ServerKind::Forge, mc, fv, n), dir, &names);
    }
    // Quilt
    if has("quilt-server-launch.jar") || dir.join(".quilt").is_dir() {
        let (mc, lv) = dot_loader_versions(&dir.join(".quilt"));
        let ev = if has("quilt-server-launch.jar") {
            "quilt-server-launch.jar"
        } else {
            ".quilt"
        };
        return finish(mk(ServerKind::Quilt, mc, lv, ev), dir, &names);
    }
    // Fabric
    if has("fabric-server-launch.jar")
        || dir.join(".fabric").is_dir()
        || has("fabric-server-launcher.properties")
    {
        let (mc, lv) = dot_loader_versions(&dir.join(".fabric"));
        let ev = if has("fabric-server-launch.jar") {
            "fabric-server-launch.jar"
        } else if has("fabric-server-launcher.properties") {
            "fabric-server-launcher.properties"
        } else {
            ".fabric"
        };
        return finish(mk(ServerKind::Fabric, mc, lv, ev), dir, &names);
    }
    // Paper 系 / Spigot / Bukkit
    let jar_with = |prefixes: &[&str]| {
        names.iter().find(|n| {
            let l = n.to_lowercase();
            l.ends_with(".jar") && prefixes.iter().any(|p| l.starts_with(p))
        })
    };
    let cache_mojang = fs::read_dir(dir.join("cache"))
        .map(|rd| {
            rd.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("mojang_"))
        })
        .unwrap_or(false);
    let paper_cfg =
        dir.join("config/paper-global.yml").is_file() || dir.join("paper.yml").is_file();
    let candidates: [(ServerKind, Option<&String>); 4] = [
        (ServerKind::Folia, jar_with(&["folia-"])),
        (ServerKind::Purpur, jar_with(&["purpur-"])),
        (ServerKind::Paper, jar_with(&["paper-"])),
        (ServerKind::Spigot, jar_with(&["spigot-"])),
    ];
    for (kind, jar) in candidates {
        if let Some(j) = jar {
            return finish(mk(kind, None, None, j), dir, &names);
        }
    }
    if let Some(j) = jar_with(&["craftbukkit-", "bukkit-"]) {
        return finish(mk(ServerKind::Bukkit, None, None, j), dir, &names);
    }
    if dir.join("purpur.yml").is_file() {
        return finish(
            mk(ServerKind::Purpur, None, None, "purpur.yml"),
            dir,
            &names,
        );
    }
    if paper_cfg || cache_mojang {
        let ev = if paper_cfg {
            "config/paper-global.yml"
        } else {
            "cache/mojang_*.jar"
        };
        return finish(mk(ServerKind::Paper, None, None, ev), dir, &names);
    }
    if dir.join("spigot.yml").is_file() {
        return finish(
            mk(ServerKind::Spigot, None, None, "spigot.yml"),
            dir,
            &names,
        );
    }
    if dir.join("bukkit.yml").is_file() {
        return finish(
            mk(ServerKind::Bukkit, None, None, "bukkit.yml"),
            dir,
            &names,
        );
    }
    // Vanilla
    if let Some(n) = names.iter().find(|n| {
        let l = n.to_lowercase();
        l == "server.jar" || (l.starts_with("minecraft_server") && l.ends_with(".jar"))
    }) {
        return finish(mk(ServerKind::Vanilla, None, None, n), dir, &names);
    }
    finish(ServerInfo::unknown(), dir, &names)
}

/// UTC の `YYYY-MM-DD HH:MM` (秒は切り捨て)。
pub fn fmt_utc(secs: u64) -> String {
    let s = crate::update::utc_stamp(secs); // YYYYMMDD-HHMMSS
    format!(
        "{}-{}-{} {}:{}",
        &s[0..4],
        &s[4..6],
        &s[6..8],
        &s[9..11],
        &s[11..13]
    )
}

pub fn fmt_time(t: std::time::SystemTime) -> String {
    let secs = t
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{} UTC", fmt_utc(secs))
}

/// バイト数を `1.5 MB` のように表示する。
pub fn fmt_size(n: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}
