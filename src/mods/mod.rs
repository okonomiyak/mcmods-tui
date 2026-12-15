//! mods フォルダの走査とエントリ定義。

pub mod deps;
pub mod hash;
pub mod metadata;
pub mod testutil;
pub mod toggle;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::ValueEnum;

use crate::api::{ProjectInfo, UpdateInfo, UpdateStatus};

/// Mod ローダー。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, ValueEnum)]
pub enum Loader {
    #[value(name = "fabric")]
    Fabric,
    #[value(name = "quilt")]
    Quilt,
    #[value(name = "forge")]
    Forge,
    #[value(name = "neoforge")]
    NeoForge,
    // プラグインサーバー (plugins/ の更新確認用)
    #[value(name = "paper")]
    Paper,
    #[value(name = "spigot")]
    Spigot,
    #[value(name = "bukkit")]
    Bukkit,
    #[value(name = "purpur")]
    Purpur,
    #[value(name = "folia")]
    Folia,
}

impl Loader {
    /// 表示名。
    pub fn label(self) -> &'static str {
        match self {
            Loader::Fabric => "Fabric",
            Loader::Quilt => "Quilt",
            Loader::Forge => "Forge",
            Loader::NeoForge => "NeoForge",
            Loader::Paper => "Paper",
            Loader::Spigot => "Spigot",
            Loader::Bukkit => "Bukkit",
            Loader::Purpur => "Purpur",
            Loader::Folia => "Folia",
        }
    }

    /// Modrinth の loaders 名。
    pub fn modrinth_name(self) -> &'static str {
        match self {
            Loader::Fabric => "fabric",
            Loader::Quilt => "quilt",
            Loader::Forge => "forge",
            Loader::NeoForge => "neoforge",
            Loader::Paper => "paper",
            Loader::Spigot => "spigot",
            Loader::Bukkit => "bukkit",
            Loader::Purpur => "purpur",
            Loader::Folia => "folia",
        }
    }

    /// CurseForge の modLoaderType ID。
    pub fn curseforge_id(self) -> u32 {
        match self {
            Loader::Forge => 1,
            Loader::Fabric => 4,
            Loader::Quilt => 5,
            Loader::NeoForge => 6,
            // CurseForge にはプラグイン用のローダー ID が無い (modLoader が null のものだけ一致する)
            Loader::Paper | Loader::Spigot | Loader::Bukkit | Loader::Purpur | Loader::Folia => 0,
        }
    }

    /// このローダーで動かす場合に受け入れるローダー一覧。
    pub fn compatible(self, mc: &str) -> Vec<Loader> {
        match self {
            Loader::Quilt => vec![Loader::Quilt, Loader::Fabric],
            Loader::NeoForge if mc == "1.20.1" => vec![Loader::NeoForge, Loader::Forge],
            Loader::Paper => vec![Loader::Paper, Loader::Spigot, Loader::Bukkit],
            Loader::Purpur => vec![
                Loader::Purpur,
                Loader::Paper,
                Loader::Spigot,
                Loader::Bukkit,
            ],
            Loader::Spigot => vec![Loader::Spigot, Loader::Bukkit],
            other => vec![other],
        }
    }
}

/// mods フォルダ内の 1 ファイル。
#[derive(Debug, Clone)]
pub struct ModEntry {
    pub path: PathBuf,
    pub file_name: String,
    pub enabled: bool,
    pub name: String,
    pub version: String,
    pub loader: Option<Loader>,
    pub sha1: String,
    pub cf_fingerprint: u32,
    pub update: UpdateStatus,
    /// 自身の MOD ID。
    pub mod_ids: Vec<String>,
    /// 提供する ID (自身 + provides + 内包 jar)。
    pub provides: Vec<String>,
    /// 必須依存の ID。
    pub depends: Vec<String>,
    /// クライアント専用か (メタデータまたは Modrinth の情報)。
    pub client_only: bool,
    /// 有効な MOD から提供されていない必須依存 (全体から再計算される)。
    pub missing_deps: Vec<String>,
    /// Modrinth のプロジェクト情報。
    pub project: Option<ProjectInfo>,
    /// 更新適用に必要な情報 (`UpdateStatus::Available` のとき)。
    pub update_info: Option<UpdateInfo>,
    /// jar 内のアイコンのパス。
    pub icon_path: Option<String>,
    /// リモートのアイコン URL (Modrinth / CurseForge)。
    pub icon_url: Option<String>,
    /// ページ URL (CurseForge など、slug から作れない場合)。
    pub page_url: Option<String>,
}

/// `.jar` / `.jar.disabled` かを判定し、有効かどうかを返す。
pub fn classify(file_name: &str) -> Option<bool> {
    let lower = file_name.to_lowercase();
    if lower.ends_with(".jar") {
        Some(true)
    } else if lower.ends_with(".jar.disabled") {
        Some(false)
    } else {
        None
    }
}

/// 拡張子 (`.disabled`, `.jar`) を取り除いたファイル名。
pub fn file_stem_of(file_name: &str) -> String {
    let mut s = file_name;
    if s.to_lowercase().ends_with(".disabled") {
        s = &s[..s.len() - ".disabled".len()];
    }
    if s.to_lowercase().ends_with(".jar") {
        s = &s[..s.len() - ".jar".len()];
    }
    s.to_string()
}

/// 1 ファイルを読み込んで `ModEntry` を作る。失敗してもエントリは返す。
pub fn load_entry(path: &Path, enabled: bool) -> ModEntry {
    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = file_stem_of(&file_name);
    let mut entry = ModEntry {
        path: path.to_path_buf(),
        file_name,
        enabled,
        name: stem.clone(),
        version: "?".to_string(),
        loader: None,
        sha1: String::new(),
        cf_fingerprint: 0,
        update: UpdateStatus::Pending,
        mod_ids: Vec::new(),
        provides: Vec::new(),
        depends: Vec::new(),
        client_only: false,
        missing_deps: Vec::new(),
        project: None,
        update_info: None,
        icon_path: None,
        icon_url: None,
        page_url: None,
    };
    match std::fs::read(path) {
        Err(e) => {
            entry.update = UpdateStatus::Error(crate::i18n::tr_args(
                "logs.cannot_read",
                &[("e", (e).to_string())],
            ));
        }
        Ok(data) => {
            entry.sha1 = hash::sha1_hex(&data);
            entry.cf_fingerprint = hash::curseforge_fingerprint(&data);
            match metadata::parse_jar(&data) {
                Ok(meta) => {
                    entry.name = meta.name.unwrap_or(stem);
                    entry.version = meta.version.unwrap_or_else(|| "?".to_string());
                    entry.loader = meta.loader;
                    entry.mod_ids = meta.mod_ids;
                    entry.provides = meta.provides;
                    entry.depends = meta.depends;
                    entry.client_only = meta.client_only;
                    entry.icon_path = meta.icon;
                }
                Err(e) => {
                    entry.update = UpdateStatus::Error(crate::i18n::tr_args(
                        "mods.cannot_parse_the_jar",
                        &[("e", (e).to_string())],
                    ));
                }
            }
        }
    }
    entry
}

/// フォルダ内の jar を走査する (ファイルごとに並列処理)。
pub fn scan_dir(dir: &Path) -> Result<Vec<ModEntry>> {
    let mut targets = Vec::new();
    let rd = std::fs::read_dir(dir).with_context(|| {
        crate::i18n::tr_args("mods.cannot_open", &[("0", (dir.display()).to_string())])
    })?;
    for item in rd {
        let item = item?;
        let name = item.file_name().to_string_lossy().into_owned();
        if let Some(enabled) = classify(&name)
            && item.path().is_file()
        {
            targets.push((item.path(), enabled));
        }
    }

    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(targets.len().max(1));
    let chunk = targets.len().div_ceil(threads).max(1);
    let mut entries: Vec<ModEntry> = std::thread::scope(|s| {
        let handles: Vec<_> = targets
            .chunks(chunk)
            .map(|part| {
                s.spawn(move || {
                    part.iter()
                        .map(|(p, en)| load_entry(p, *en))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    });
    sort_entries(&mut entries);
    Ok(entries)
}

/// 名前 (大文字小文字無視) → ファイル名 の順に並べる。
pub fn sort_entries(entries: &mut [ModEntry]) {
    entries.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.file_name.cmp(&b.file_name))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_names() {
        assert_eq!(classify("a.jar"), Some(true));
        assert_eq!(classify("a.jar.disabled"), Some(false));
        assert_eq!(classify("a.txt"), None);
        assert_eq!(file_stem_of("foo-1.0.jar.disabled"), "foo-1.0");
    }

    #[test]
    fn loader_compat() {
        assert_eq!(
            Loader::Quilt.compatible("1.20.1"),
            vec![Loader::Quilt, Loader::Fabric]
        );
        assert_eq!(
            Loader::NeoForge.compatible("1.20.1"),
            vec![Loader::NeoForge, Loader::Forge]
        );
        assert_eq!(
            Loader::NeoForge.compatible("1.21.1"),
            vec![Loader::NeoForge]
        );
        assert_eq!(Loader::Fabric.compatible("1.20.1"), vec![Loader::Fabric]);
        let names = |l: Loader| -> Vec<&'static str> {
            l.compatible("1.21.1")
                .into_iter()
                .map(Loader::modrinth_name)
                .collect()
        };
        assert_eq!(names(Loader::Paper), ["paper", "spigot", "bukkit"]);
        assert_eq!(
            names(Loader::Purpur),
            ["purpur", "paper", "spigot", "bukkit"]
        );
        assert_eq!(names(Loader::Folia), ["folia"]);
        assert_eq!(names(Loader::Spigot), ["spigot", "bukkit"]);
        assert_eq!(names(Loader::Bukkit), ["bukkit"]);
        assert_eq!(Loader::Forge.curseforge_id(), 1);
        assert_eq!(Loader::Fabric.curseforge_id(), 4);
        assert_eq!(Loader::Quilt.curseforge_id(), 5);
        assert_eq!(Loader::NeoForge.curseforge_id(), 6);
    }

    #[test]
    fn scan_sorts_and_handles_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("b.jar"), b"not a zip").unwrap();
        std::fs::write(dir.path().join("A.jar.disabled"), b"xx").unwrap();
        std::fs::write(dir.path().join("readme.txt"), b"x").unwrap();
        let v = scan_dir(dir.path()).unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].file_name, "A.jar.disabled");
        assert!(!v[0].enabled);
        assert_eq!(v[1].name, "b");
        assert!(matches!(v[1].update, UpdateStatus::Error(_)));
        assert!(!v[1].sha1.is_empty());
    }
}
