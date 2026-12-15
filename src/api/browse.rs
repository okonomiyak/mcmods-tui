//! Modrinth の閲覧 (検索・プロジェクト詳細・バージョン一覧)。読み取り専用。
//!
//! 将来インストール機能を足すときは、ここの `ProjectVersion` (ファイル情報を含める) と
//! `BrowseReq` に要求を足す。

use serde::Deserialize;

use super::modrinth::percent_encode;
use super::{build_client, get_json};

/// 1 ページの件数。
pub const PAGE: usize = 20;

/// 並び順 (Modrinth の `index`)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Relevance,
    Downloads,
    Follows,
    Newest,
    Updated,
}

impl Sort {
    pub const ALL: [Sort; 5] = [
        Sort::Relevance,
        Sort::Downloads,
        Sort::Follows,
        Sort::Newest,
        Sort::Updated,
    ];

    pub fn index(self) -> &'static str {
        match self {
            Sort::Relevance => "relevance",
            Sort::Downloads => "downloads",
            Sort::Follows => "follows",
            Sort::Newest => "newest",
            Sort::Updated => "updated",
        }
    }

    pub fn next(self) -> Sort {
        let i = Sort::ALL.iter().position(|s| *s == self).unwrap_or(0);
        Sort::ALL[(i + 1) % Sort::ALL.len()]
    }
}

/// 検索の条件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchParams {
    pub query: String,
    /// `mod` / `plugin`
    pub project_type: String,
    /// `versions:` ファセット (対応のみのとき)
    pub mc_version: Option<String>,
    /// `categories:` ファセット (OR で結ぶ)。空なら付けない。
    pub loaders: Vec<String>,
    pub sort: Sort,
    pub offset: usize,
}

impl SearchParams {
    /// ファセットの JSON (`[["project_type:mod"],["versions:1.20.1"],["categories:a","categories:b"]]`)。
    pub fn facets(&self) -> String {
        let mut groups: Vec<Vec<String>> =
            vec![vec![format!("project_type:{}", self.project_type)]];
        if let Some(v) = self.mc_version.as_ref().filter(|v| !v.is_empty()) {
            groups.push(vec![format!("versions:{v}")]);
        }
        if !self.loaders.is_empty() {
            groups.push(
                self.loaders
                    .iter()
                    .map(|l| format!("categories:{l}"))
                    .collect(),
            );
        }
        serde_json::to_string(&groups).unwrap_or_else(|_| "[]".into())
    }

    /// 送る `index`。検索語が空で関連度順のときは、人気順 (ダウンロード数) にする。
    pub fn effective_index(&self) -> &'static str {
        if self.query.trim().is_empty() && self.sort == Sort::Relevance {
            Sort::Downloads.index()
        } else {
            self.sort.index()
        }
    }

    /// `/v2/search?...` (基準 URL を含まない)。
    pub fn path_and_query(&self) -> String {
        let mut s = String::from("/v2/search?");
        if !self.query.trim().is_empty() {
            s.push_str(&format!("query={}&", percent_encode(self.query.trim())));
        }
        s.push_str(&format!(
            "facets={}&index={}&limit={}&offset={}",
            percent_encode(&self.facets()),
            self.effective_index(),
            PAGE,
            self.offset
        ));
        s
    }
}

fn de_u64<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    // null / 負数 / 文字列などでも落とさない
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_u64().unwrap_or(0))
}

fn de_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_str().unwrap_or_default().to_string())
}

/// 検索結果 1 件。
#[derive(Debug, Clone, Deserialize, Default, PartialEq, Eq)]
pub struct Hit {
    #[serde(default, deserialize_with = "de_string")]
    pub project_id: String,
    #[serde(default, deserialize_with = "de_string")]
    pub slug: String,
    #[serde(default, deserialize_with = "de_string")]
    pub title: String,
    #[serde(default, deserialize_with = "de_string")]
    pub author: String,
    #[serde(default, deserialize_with = "de_string")]
    pub description: String,
    #[serde(default, deserialize_with = "de_string")]
    pub project_type: String,
    #[serde(default, deserialize_with = "de_u64")]
    pub downloads: u64,
    #[serde(default, deserialize_with = "de_u64")]
    pub follows: u64,
    #[serde(default, deserialize_with = "de_string")]
    pub client_side: String,
    #[serde(default, deserialize_with = "de_string")]
    pub server_side: String,
    #[serde(default, deserialize_with = "de_string")]
    pub date_modified: String,
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(default)]
    pub categories: Vec<String>,
}

impl Hit {
    /// サーバーでは動かない (クライアント専用)。
    pub fn client_only(&self) -> bool {
        self.server_side == "unsupported"
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct SearchResponse {
    #[serde(default)]
    pub hits: Vec<Hit>,
    #[serde(default, deserialize_with = "de_u64")]
    pub total_hits: u64,
}

#[derive(Debug, Clone, Deserialize, Default, PartialEq, Eq)]
pub struct License {
    #[serde(default, deserialize_with = "de_string")]
    pub id: String,
    #[serde(default, deserialize_with = "de_string")]
    pub name: String,
}

/// `GET /v2/project/{id}`
#[derive(Debug, Clone, Deserialize, Default, PartialEq, Eq)]
pub struct ProjectDetail {
    #[serde(default, deserialize_with = "de_string")]
    pub id: String,
    #[serde(default, deserialize_with = "de_string")]
    pub slug: String,
    #[serde(default, deserialize_with = "de_string")]
    pub project_type: String,
    #[serde(default, deserialize_with = "de_string")]
    pub title: String,
    #[serde(default, deserialize_with = "de_string")]
    pub description: String,
    #[serde(default, deserialize_with = "de_string")]
    pub body: String,
    #[serde(default)]
    pub license: Option<License>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default, deserialize_with = "de_string")]
    pub client_side: String,
    #[serde(default, deserialize_with = "de_string")]
    pub server_side: String,
    #[serde(default, deserialize_with = "de_u64")]
    pub downloads: u64,
    #[serde(default, deserialize_with = "de_u64")]
    pub followers: u64,
    #[serde(default, deserialize_with = "de_string")]
    pub published: String,
    #[serde(default, deserialize_with = "de_string")]
    pub updated: String,
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub issues_url: Option<String>,
    #[serde(default)]
    pub wiki_url: Option<String>,
    #[serde(default)]
    pub discord_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default, PartialEq, Eq)]
pub struct PvDependency {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default, deserialize_with = "de_string")]
    pub dependency_type: String,
}

/// `GET /v2/project/{id}/version` の要素。
#[derive(Debug, Clone, Deserialize, Default, PartialEq, Eq)]
pub struct ProjectVersion {
    #[serde(default, deserialize_with = "de_string")]
    pub id: String,
    #[serde(default, deserialize_with = "de_string")]
    pub name: String,
    #[serde(default, deserialize_with = "de_string")]
    pub version_number: String,
    #[serde(default, deserialize_with = "de_string")]
    pub version_type: String,
    #[serde(default, deserialize_with = "de_string")]
    pub date_published: String,
    #[serde(default, deserialize_with = "de_u64")]
    pub downloads: u64,
    #[serde(default)]
    pub game_versions: Vec<String>,
    #[serde(default)]
    pub loaders: Vec<String>,
    #[serde(default)]
    pub dependencies: Vec<PvDependency>,
    #[serde(default)]
    pub files: Vec<super::modrinth::VersionFile>,
}

impl ProjectVersion {
    /// ダウンロードするファイル (primary、無ければ最初)。
    pub fn primary_file(&self) -> Option<&super::modrinth::VersionFile> {
        self.files.iter().find(|f| f.primary).or(self.files.first())
    }

    /// 必須依存のプロジェクト ID。
    pub fn required_dep_ids(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for d in &self.dependencies {
            if d.dependency_type == "required"
                && let Some(id) = d.project_id.as_ref().filter(|i| !i.is_empty())
                && !v.contains(id)
            {
                v.push(id.clone());
            }
        }
        v
    }

    /// サーバー (MC バージョン・ローダー) に対応しているか。分からない側は問わない。
    pub fn compatible(&self, mc: Option<&str>, loaders: &[String]) -> bool {
        let mc_ok = mc.is_none_or(|m| {
            self.game_versions.is_empty() || self.game_versions.iter().any(|g| g == m)
        });
        let loader_ok = loaders.is_empty()
            || self.loaders.is_empty()
            || self.loaders.iter().any(|l| loaders.contains(l));
        mc_ok && loader_ok
    }

    pub fn required_deps(&self) -> usize {
        self.dependencies
            .iter()
            .filter(|d| d.dependency_type == "required")
            .count()
    }
}

/// `/v2/project/{id}/version?...` (基準 URL を含まない)。
pub fn versions_path(id: &str, loaders: &[String], game_versions: &[String]) -> String {
    let mut s = format!("/v2/project/{}/version", percent_encode(id));
    let mut q = Vec::new();
    if !loaders.is_empty() {
        let j = serde_json::to_string(loaders).unwrap_or_default();
        q.push(format!("loaders={}", percent_encode(&j)));
    }
    if !game_versions.is_empty() {
        let j = serde_json::to_string(game_versions).unwrap_or_default();
        q.push(format!("game_versions={}", percent_encode(&j)));
    }
    if !q.is_empty() {
        s.push('?');
        s.push_str(&q.join("&"));
    }
    s
}

pub fn project_path(id: &str) -> String {
    format!("/v2/project/{}", percent_encode(id))
}

/// 背景で実行する要求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowseReq {
    Search(SearchParams),
    Project(String),
    Versions {
        id: String,
        loaders: Vec<String>,
        game_versions: Vec<String>,
    },
}

/// 要求の結果。
#[derive(Debug, Clone)]
pub enum BrowseRes {
    Search {
        params: SearchParams,
        result: Result<SearchResponse, String>,
    },
    Project {
        id: String,
        result: Result<Box<ProjectDetail>, String>,
    },
    Versions {
        id: String,
        loaders: Vec<String>,
        game_versions: Vec<String>,
        result: Result<Vec<ProjectVersion>, String>,
    },
}

/// 要求を実行する。
pub async fn run(base: &str, req: BrowseReq) -> BrowseRes {
    let base = base.trim_end_matches('/').to_string();
    let http = match build_client(&base) {
        Ok(h) => h,
        Err(e) => {
            let e = format!("{e}");
            return match req {
                BrowseReq::Search(params) => BrowseRes::Search {
                    params,
                    result: Err(e),
                },
                BrowseReq::Project(id) => BrowseRes::Project { id, result: Err(e) },
                BrowseReq::Versions {
                    id,
                    loaders,
                    game_versions,
                } => BrowseRes::Versions {
                    id,
                    loaders,
                    game_versions,
                    result: Err(e),
                },
            };
        }
    };
    let err = |e: anyhow::Error| format!("{e:#}");
    match req {
        BrowseReq::Search(params) => {
            let url = format!("{base}{}", params.path_and_query());
            let result = get_json::<SearchResponse>(http.get(url)).await.map_err(err);
            BrowseRes::Search { params, result }
        }
        BrowseReq::Project(id) => {
            let url = format!("{base}{}", project_path(&id));
            let result = get_json::<ProjectDetail>(http.get(url))
                .await
                .map(Box::new)
                .map_err(err);
            BrowseRes::Project { id, result }
        }
        BrowseReq::Versions {
            id,
            loaders,
            game_versions,
        } => {
            let url = format!("{base}{}", versions_path(&id, &loaders, &game_versions));
            let result = get_json::<Vec<ProjectVersion>>(http.get(url))
                .await
                .map_err(err);
            BrowseRes::Versions {
                id,
                loaders,
                game_versions,
                result,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(q: &str) -> SearchParams {
        SearchParams {
            query: q.into(),
            project_type: "mod".into(),
            mc_version: Some("1.20.1".into()),
            loaders: vec!["quilt".into(), "fabric".into()],
            sort: Sort::Downloads,
            offset: 40,
        }
    }

    #[test]
    fn facets_and_query() {
        let s = p("sodium lite").path_and_query();
        assert!(
            s.starts_with("/v2/search?query=sodium%20lite&facets="),
            "{s}"
        );
        assert!(s.ends_with("&index=downloads&limit=20&offset=40"), "{s}");
        assert_eq!(
            p("").facets(),
            r#"[["project_type:mod"],["versions:1.20.1"],["categories:quilt","categories:fabric"]]"#
        );
    }

    #[test]
    fn empty_query_browses_popular() {
        let mut x = p("");
        x.sort = Sort::Relevance;
        assert!(x.path_and_query().contains("index=downloads"));
        assert!(!x.path_and_query().contains("query="));
        x.query = "a".into();
        assert!(x.path_and_query().contains("index=relevance"));
    }

    #[test]
    fn tolerant_parsing() {
        let r: SearchResponse = serde_json::from_str(
            r#"{"hits":[{"project_id":"A","title":"T","downloads":null,"follows":5},{}],"total_hits":2}"#,
        )
        .unwrap();
        assert_eq!(r.hits.len(), 2);
        assert_eq!(r.hits[0].downloads, 0);
        assert_eq!(r.hits[0].follows, 5);
        assert_eq!(r.hits[1].title, "");
        let d: ProjectDetail = serde_json::from_str(r#"{"id":"A","license":null}"#).unwrap();
        assert!(d.license.is_none());
    }

    #[test]
    fn versions_query() {
        let s = versions_path("a b", &["fabric".into()], &["1.20.1".into()]);
        assert_eq!(
            s,
            "/v2/project/a%20b/version?loaders=%5B%22fabric%22%5D&game_versions=%5B%221.20.1%22%5D"
        );
        assert_eq!(versions_path("x", &[], &[]), "/v2/project/x/version");
    }

    #[test]
    fn sort_cycles() {
        let mut s = Sort::Relevance;
        let mut seen = vec![];
        for _ in 0..5 {
            seen.push(s.index());
            s = s.next();
        }
        assert_eq!(
            seen,
            ["relevance", "downloads", "follows", "newest", "updated"]
        );
        assert_eq!(s, Sort::Relevance);
    }
}
