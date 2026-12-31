//! Modrinth API v2 クライアント。

use std::collections::HashMap;

use anyhow::Result;
use serde::Deserialize;
use serde_json::json;

use super::{CHUNK, build_client, get_json, post_json};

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
    #[serde(default)]
    pub files: Vec<VersionFile>,
    #[serde(default)]
    pub dependencies: Vec<VersionDependency>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct VersionFile {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub primary: bool,
    #[serde(default)]
    pub hashes: HashMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VersionDependency {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub dependency_type: String,
}

/// `GET /v2/projects` の要素 (必要なフィールドのみ)。
#[derive(Debug, Clone, Deserialize)]
pub struct Project {
    pub id: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub server_side: String,
    #[serde(default)]
    pub client_side: String,
    #[serde(default)]
    pub icon_url: Option<String>,
}

impl Version {
    /// primary ファイル (無ければ最初のファイル)。
    pub fn primary_file(&self) -> Option<&VersionFile> {
        self.files.iter().find(|f| f.primary).or(self.files.first())
    }
}

/// クエリ値用のパーセントエンコード。
pub fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub struct ModrinthClient {
    http: reqwest::Client,
    base: String,
}

impl ModrinthClient {
    pub fn new(base: &str) -> Self {
        Self {
            http: build_client(base).expect("cannot create the HTTP client"),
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

    /// プロジェクト情報をまとめて取得する (`GET /v2/projects?ids=[...]`)。
    pub async fn projects(&self, ids: &[String]) -> Result<Vec<Project>> {
        let mut all = Vec::new();
        for chunk in ids.chunks(CHUNK) {
            let json = serde_json::to_string(chunk)?;
            let url = format!("{}/v2/projects?ids={}", self.base, percent_encode(&json));
            let part: Vec<Project> = get_json(self.http.get(url)).await?;
            all.extend(part);
        }
        Ok(all)
    }
}
