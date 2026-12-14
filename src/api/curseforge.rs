//! CurseForge API v1 クライアント (フィンガープリント照合)。

use std::collections::HashMap;

use anyhow::Result;
use serde::Deserialize;
use serde_json::json;

use super::{
    CheckItem, Loader, Source, UpdateStatus, build_client, infer_loader, infer_mc_version,
    is_release_like, loader_from_cf_name, post_json,
};

pub const DEFAULT_BASE: &str = "https://api.curseforge.com";
/// Minecraft の gameId (432)。
const GAME_ID: u32 = 432;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CfFile {
    pub id: u64,
    #[serde(default)]
    pub mod_id: u64,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub file_name: String,
    #[serde(default)]
    pub file_fingerprint: u64,
    #[serde(default)]
    pub game_versions: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExactMatch {
    pub id: u64,
    pub file: CfFile,
    #[serde(default)]
    pub latest_files: Vec<CfFile>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileIndex {
    pub game_version: String,
    pub file_id: u64,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub release_type: u32,
    #[serde(default)]
    pub mod_loader: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CfMod {
    pub id: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub latest_files_indexes: Vec<FileIndex>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FingerprintData {
    #[serde(default)]
    exact_matches: Vec<ExactMatch>,
}

#[derive(Deserialize)]
struct Wrapper<T> {
    data: T,
}

pub struct CurseForgeClient {
    http: reqwest::Client,
    base: String,
    key: String,
}

impl CurseForgeClient {
    pub fn new(base: &str, key: &str) -> Self {
        Self {
            http: build_client(base).expect("HTTP クライアントを作れません"),
            base: base.trim_end_matches('/').to_string(),
            key: key.to_string(),
        }
    }

    /// `POST /v1/fingerprints/432`
    pub async fn fingerprints(&self, fps: &[u32]) -> Result<Vec<ExactMatch>> {
        let mut all = Vec::new();
        for chunk in fps.chunks(500) {
            let body = json!({"fingerprints": chunk});
            let w: Wrapper<FingerprintData> = post_json(
                self.http
                    .post(format!("{}/v1/fingerprints/{GAME_ID}", self.base))
                    .header("x-api-key", &self.key),
                &body,
            )
            .await?;
            all.extend(w.data.exact_matches);
        }
        Ok(all)
    }

    /// `POST /v1/mods`
    pub async fn mods(&self, ids: &[u64]) -> Result<Vec<CfMod>> {
        let mut all = Vec::new();
        for chunk in ids.chunks(100) {
            let body = json!({"modIds": chunk, "filterPcOnly": true});
            let w: Wrapper<Vec<CfMod>> = post_json(
                self.http
                    .post(format!("{}/v1/mods", self.base))
                    .header("x-api-key", &self.key),
                &body,
            )
            .await?;
            all.extend(w.data);
        }
        Ok(all)
    }
}

/// 最新ファイルを選ぶ。条件は gameVersion 一致かつ modLoader が互換 (または null)。
pub fn pick_latest<'a>(m: &'a CfMod, mc: &str, loader: Option<Loader>) -> Option<&'a FileIndex> {
    let ids: Option<Vec<u32>> = loader.map(|l| {
        l.compatible(mc)
            .into_iter()
            .map(Loader::curseforge_id)
            .collect()
    });
    m.latest_files_indexes
        .iter()
        .filter(|ix| ix.game_version == mc)
        .filter(|ix| match (&ids, ix.mod_loader) {
            (_, None) | (None, _) => true,
            (Some(ids), Some(l)) => ids.contains(&l),
        })
        .max_by_key(|ix| ix.file_id)
}

/// CurseForge で `items` を照合し、結果を `out` に入れる。
/// 照合済みファイルから推定できた (MC バージョン, ローダー) を返す。
pub async fn check(
    cf: &CurseForgeClient,
    items: &[&CheckItem],
    mc: Option<&str>,
    loader: Option<Loader>,
    out: &mut HashMap<String, UpdateStatus>,
) -> Option<(Option<String>, Option<Loader>)> {
    let fps: Vec<u32> = items.iter().map(|i| i.fingerprint).collect();
    let matches = match cf.fingerprints(&fps).await {
        Ok(m) => m,
        Err(e) => {
            let msg = format!("CurseForge: {e:#}");
            for i in items {
                out.insert(i.sha1.clone(), UpdateStatus::Error(msg.clone()));
            }
            return None;
        }
    };
    let by_fp: HashMap<u64, &ExactMatch> = matches
        .iter()
        .map(|m| (m.file.file_fingerprint, m))
        .collect();

    // MC バージョン / ローダーが未確定なら一致したファイルから推定する
    let detected_mc = if mc.is_none() {
        infer_mc_version(
            matches
                .iter()
                .flat_map(|m| m.file.game_versions.iter().map(String::as_str))
                .filter(|v| is_release_like(v)),
        )
    } else {
        None
    };
    let detected_loader = if loader.is_none() {
        infer_loader(
            matches
                .iter()
                .flat_map(|m| m.file.game_versions.iter())
                .filter_map(|v| loader_from_cf_name(v)),
        )
    } else {
        None
    };
    let mc_final = mc.map(String::from).or_else(|| detected_mc.clone());
    let loader_final = loader.or(detected_loader);

    let mod_ids: Vec<u64> = {
        let mut v: Vec<u64> = matches.iter().map(|m| m.id).collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    let mods = if mod_ids.is_empty() || mc_final.is_none() {
        Ok(Vec::new())
    } else {
        cf.mods(&mod_ids).await
    };
    let mods: HashMap<u64, CfMod> = match mods {
        Ok(v) => v.into_iter().map(|m| (m.id, m)).collect(),
        Err(e) => {
            let msg = format!("CurseForge: {e:#}");
            for i in items {
                let st = if by_fp.contains_key(&u64::from(i.fingerprint)) {
                    UpdateStatus::Error(msg.clone())
                } else {
                    UpdateStatus::NotFound
                };
                out.insert(i.sha1.clone(), st);
            }
            return Some((detected_mc, detected_loader));
        }
    };

    for i in items {
        let st = match by_fp.get(&u64::from(i.fingerprint)) {
            None => UpdateStatus::NotFound,
            Some(m) => match &mc_final {
                None => UpdateStatus::Skipped("MCバージョン不明".into()),
                Some(mc) => match mods
                    .get(&m.id)
                    .and_then(|cm| pick_latest(cm, mc, loader_final))
                {
                    None => UpdateStatus::NoTarget(Source::CurseForge),
                    Some(ix) if ix.file_id > m.file.id => UpdateStatus::Available {
                        source: Source::CurseForge,
                        latest: ix.filename.clone(),
                    },
                    Some(_) => UpdateStatus::UpToDate(Source::CurseForge),
                },
            },
        };
        out.insert(i.sha1.clone(), st);
    }
    Some((detected_mc, detected_loader))
}
