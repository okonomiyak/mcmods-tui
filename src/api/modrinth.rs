//! Modrinth API v2 クライアント。

use std::collections::HashMap;

use anyhow::Result;
use serde::Deserialize;
use serde_json::json;

use super::{CHUNK, build_client, post_json};

pub const DEFAULT_BASE: &str = "https://api.modrinth.com";

/// Version オブジェクト (必要なフィールドのみ)。
#[derive(Debug, Clone, Deserialize)]
pub struct Version {
    pub id: String,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version_number: String,
    #[serde(default)]
    pub game_versions: Vec<String>,
    #[serde(default)]
    pub loaders: Vec<String>,
    #[serde(default)]
    pub date_published: String,
}

pub struct ModrinthClient {
    http: reqwest::Client,
    base: String,
}

impl ModrinthClient {
    pub fn new(base: &str) -> Self {
        Self {
            http: build_client(base).expect("HTTP クライアントを作れません"),
            base: base.trim_end_matches('/').to_string(),
        }
    }

    /// SHA1 から現在のバージョンを引く (`POST /v2/version_files`)。
    pub async fn identify(&self, hashes: &[String]) -> Result<HashMap<String, Version>> {
        let mut all = HashMap::new();
        for chunk in hashes.chunks(CHUNK) {
            let body = json!({"hashes": chunk, "algorithm": "sha1"});
            let part: HashMap<String, Version> = post_json(
                self.http.post(format!("{}/v2/version_files", self.base)),
                &body,
            )
            .await?;
            all.extend(part);
        }
        Ok(all)
    }

    /// 指定ローダー・MC バージョンでの最新版を引く (`POST /v2/version_files/update`)。
    pub async fn latest(
        &self,
        hashes: &[String],
        loaders: &[&str],
        game_version: &str,
    ) -> Result<HashMap<String, Version>> {
        let mut all = HashMap::new();
        for chunk in hashes.chunks(CHUNK) {
            let body = json!({
                "hashes": chunk,
                "algorithm": "sha1",
                "loaders": loaders,
                "game_versions": [game_version],
            });
            let part: HashMap<String, Version> = post_json(
                self.http
                    .post(format!("{}/v2/version_files/update", self.base)),
                &body,
            )
            .await?;
            all.extend(part);
        }
        Ok(all)
    }
}
