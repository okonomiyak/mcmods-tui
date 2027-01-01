//! 更新チェック: Modrinth を先に引き、見つからなかったものを CurseForge で照合する。

pub mod browse;
pub mod curseforge;
#[cfg(test)]
pub(crate) mod mock;
pub mod modrinth;

use std::collections::{BTreeSet, HashMap};

pub use crate::mods::Loader;

/// 情報源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Modrinth,
    CurseForge,
}

impl Source {
    pub fn short(self) -> &'static str {
        match self {
            Source::Modrinth => "MR",
            Source::CurseForge => "CF",
        }
    }
}

/// 更新チェックの状態。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    Pending,
    UpToDate(Source),
    Available { source: Source, latest: String },
    NoTarget(Source),
    NotFound,
    Skipped(String),
    Error(String),
}

impl UpdateStatus {
    /// 表の「更新」列に出す文字列。
    pub fn label(&self) -> String {
        match self {
            UpdateStatus::Pending => crate::t!("status.pending"),
            UpdateStatus::UpToDate(_) => crate::t!("status.latest"),
            UpdateStatus::Available { latest, .. } => format!("⬆ {latest}"),
            UpdateStatus::NoTarget(_) => crate::t!("status.no_target"),
            UpdateStatus::NotFound => crate::t!("status.not_found"),
            // 理由はカタログの ID で持つ ("-" はそのまま出る)
            UpdateStatus::Skipped(r) => crate::i18n::tr(r),
            UpdateStatus::Error(_) => crate::t!("status.error"),
        }
    }

    /// 「元」列 (MR/CF/-)。
    pub fn source_label(&self) -> &'static str {
        match self {
            UpdateStatus::UpToDate(s)
            | UpdateStatus::NoTarget(s)
            | UpdateStatus::Available { source: s, .. } => s.short(),
            _ => "-",
        }
    }

    pub fn is_available(&self) -> bool {
        matches!(self, UpdateStatus::Available { .. })
    }
}

/// Modrinth のプロジェクト情報。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectInfo {
    pub id: String,
    pub slug: String,
    pub title: String,
}

impl ProjectInfo {
    /// ページ URL (slug が分かる場合)。
    pub fn page_url(&self) -> Option<String> {
        (!self.slug.is_empty()).then(|| format!("https://modrinth.com/mod/{}", self.slug))
    }
}

/// ダウンロードするファイル。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadFile {
    pub url: String,
    pub filename: String,
    pub sha1: Option<String>,
}

/// 更新適用に必要な情報。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateInfo {
    Modrinth {
        version_id: String,
        file: Option<DownloadFile>,
        /// (project_id, dependency_type)
        dependencies: Vec<(String, String)>,
    },
    CurseForge {
        mod_id: u64,
        file_id: u64,
        filename: String,
        website_url: Option<String>,
    },
}

/// 更新チェックの設定。
#[derive(Debug, Clone)]
pub struct CheckConfig {
    /// CLI で指定された MC バージョン。
    pub mc_version: Option<String>,
    /// CLI で指定されたローダー。
    pub loader: Option<Loader>,
    /// CurseForge の API キー (環境変数 `CURSEFORGE_API_KEY`)。
    pub curseforge_key: Option<String>,
    pub modrinth_base: String,
    pub curseforge_base: String,
}

impl CheckConfig {
    pub fn new(mc_version: Option<String>, loader: Option<Loader>) -> Self {
        Self {
            mc_version,
            loader,
            curseforge_key: std::env::var("CURSEFORGE_API_KEY")
                .ok()
                .filter(|k| !k.trim().is_empty()),
            modrinth_base: modrinth::DEFAULT_BASE.to_string(),
            curseforge_base: curseforge::DEFAULT_BASE.to_string(),
        }
    }
}

/// チェック対象 1 件。
#[derive(Debug, Clone)]
pub struct CheckItem {
    pub sha1: String,
    pub fingerprint: u32,
    /// jar のメタデータから分かったローダー。
    pub loader: Option<Loader>,
}

/// チェック中に UI へ送るメッセージ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckMsg {
    Progress(String),
    /// 推定 (または指定) された MC バージョンとローダー。
    Detected {
        mc: Option<String>,
        loader: Option<Loader>,
    },
    Status(String, UpdateStatus),
    /// Modrinth で識別できたプロジェクトの情報 (sha1 ごと)。
    Project {
        sha1: String,
        info: ProjectInfo,
        client_only: bool,
    },
    /// 更新適用に必要な情報 (sha1 ごと)。
    Update(String, UpdateInfo),
    /// リモートのアイコン URL / ページ URL (sha1 ごと)。
    Remote {
        sha1: String,
        icon_url: Option<String>,
        page_url: Option<String>,
    },
    Done,
}

/// User-Agent (Modrinth は説明的な UA を要求する)。
pub fn user_agent() -> String {
    format!(
        "okonomiyak/mcsrv-tui/{} (github.com/okonomiyak/mcsrv-tui)",
        env!("CARGO_PKG_VERSION")
    )
}

/// HTTP クライアントを作る。ローカルのモックサーバー向けにはプロキシを使わない。
pub fn build_client(base: &str) -> reqwest::Result<reqwest::Client> {
    build_client_with_timeout(base, 60)
}

/// タイムアウト秒数を指定して HTTP クライアントを作る (ダウンロードは長めにする)。
pub fn build_client_with_timeout(base: &str, secs: u64) -> reqwest::Result<reqwest::Client> {
    let mut b = reqwest::Client::builder()
        .user_agent(user_agent())
        .timeout(std::time::Duration::from_secs(secs));
    if base.starts_with("http://127.0.0.1") || base.starts_with("http://localhost") {
        b = b.no_proxy();
    }
    b.build()
}

/// リリース版らしいバージョンか (数字 2〜3 個を `.` で連結)。
pub fn is_release_like(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    (2..=3).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

fn version_key(v: &str) -> Vec<u64> {
    v.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

/// 出現回数が最も多いリリース版バージョン (同数なら新しい方) を返す。
pub fn infer_mc_version<'a>(game_versions: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for v in game_versions {
        if is_release_like(v) {
            *counts.entry(v).or_default() += 1;
        }
    }
    counts
        .into_iter()
        .max_by(|(a, ca), (b, cb)| ca.cmp(cb).then_with(|| version_key(a).cmp(&version_key(b))))
        .map(|(v, _)| v.to_string())
}

/// 最も多いローダー (同数なら列挙順で先のもの)。
pub fn infer_loader(loaders: impl IntoIterator<Item = Loader>) -> Option<Loader> {
    let mut counts: HashMap<Loader, usize> = HashMap::new();
    for l in loaders {
        *counts.entry(l).or_default() += 1;
    }
    counts
        .into_iter()
        .max_by(|(a, ca), (b, cb)| ca.cmp(cb).then_with(|| b.cmp(a)))
        .map(|(l, _)| l)
}

/// Modrinth のローダー名から `Loader` へ。
pub fn loader_from_modrinth(name: &str) -> Option<Loader> {
    match name {
        "fabric" => Some(Loader::Fabric),
        "quilt" => Some(Loader::Quilt),
        "forge" => Some(Loader::Forge),
        "neoforge" => Some(Loader::NeoForge),
        "paper" => Some(Loader::Paper),
        "spigot" => Some(Loader::Spigot),
        "bukkit" => Some(Loader::Bukkit),
        "purpur" => Some(Loader::Purpur),
        "folia" => Some(Loader::Folia),
        _ => None,
    }
}

/// CurseForge の gameVersions 内のローダー名から `Loader` へ。
pub fn loader_from_cf_name(name: &str) -> Option<Loader> {
    match name {
        "Fabric" => Some(Loader::Fabric),
        "Quilt" => Some(Loader::Quilt),
        "Forge" => Some(Loader::Forge),
        "NeoForge" => Some(Loader::NeoForge),
        _ => None,
    }
}

const CHUNK: usize = 100;

/// 更新チェック本体。結果は `emit` で逐次通知する。API エラーでも panic しない。
pub async fn run_check(
    cfg: &CheckConfig,
    items: Vec<CheckItem>,
    emit: &(dyn Fn(CheckMsg) + Send + Sync),
) {
    // sha1 で重複排除
    let mut seen = BTreeSet::new();
    let items: Vec<CheckItem> = items
        .into_iter()
        .filter(|i| !i.sha1.is_empty() && seen.insert(i.sha1.clone()))
        .collect();

    let mut mc = cfg.mc_version.clone();
    let mut loader = cfg.loader;
    if loader.is_none() {
        loader = infer_loader(items.iter().filter_map(|i| i.loader));
    }
    if mc.is_some() || loader.is_some() {
        emit(CheckMsg::Detected {
            mc: mc.clone(),
            loader,
        });
    }

    // 1. Modrinth で識別
    emit(CheckMsg::Progress(crate::t!("status.checking_modrinth")));
    let mr = modrinth::ModrinthClient::new(&cfg.modrinth_base);
    let hashes: Vec<String> = items.iter().map(|i| i.sha1.clone()).collect();
    let mut identified: HashMap<String, modrinth::Version> = HashMap::new();
    let mut mr_error: Option<String> = None;
    if !hashes.is_empty() {
        match mr.identify(&hashes).await {
            Ok(m) => identified = m,
            Err(e) => mr_error = Some(format!("Modrinth: {e:#}")),
        }
    }

    // 2. MC バージョン / ローダーの推定
    let mut changed = false;
    if mc.is_none() {
        mc = infer_mc_version(
            identified
                .values()
                .flat_map(|v| v.game_versions.iter().map(String::as_str)),
        );
        changed |= mc.is_some();
    }
    if loader.is_none() {
        loader = infer_loader(
            identified
                .values()
                .flat_map(|v| v.loaders.iter().filter_map(|l| loader_from_modrinth(l))),
        );
        changed |= loader.is_some();
    }
    if changed {
        emit(CheckMsg::Detected {
            mc: mc.clone(),
            loader,
        });
    }

    // プロジェクト情報 (クライアント専用判定・ページ URL 用)。失敗しても続行する。
    if !identified.is_empty() {
        let mut ids: Vec<String> = identified.values().map(|v| v.project_id.clone()).collect();
        ids.sort();
        ids.dedup();
        ids.retain(|i| !i.is_empty());
        let projects: HashMap<String, modrinth::Project> = if ids.is_empty() {
            HashMap::new()
        } else {
            mr.projects(&ids)
                .await
                .map(|v| v.into_iter().map(|p| (p.id.clone(), p)).collect())
                .unwrap_or_default()
        };
        for (sha1, v) in &identified {
            let p = projects.get(&v.project_id);
            emit(CheckMsg::Project {
                sha1: sha1.clone(),
                info: ProjectInfo {
                    id: v.project_id.clone(),
                    slug: p.map(|p| p.slug.clone()).unwrap_or_default(),
                    title: p.map(|p| p.title.clone()).unwrap_or_default(),
                },
                client_only: p.is_some_and(|p| p.server_side == "unsupported"),
            });
            if let Some(url) = p.and_then(|p| p.icon_url.clone()).filter(|u| !u.is_empty()) {
                emit(CheckMsg::Remote {
                    sha1: sha1.clone(),
                    icon_url: Some(url),
                    page_url: None,
                });
            }
        }
    }

    // 3. Modrinth の最新版
    let found: Vec<String> = hashes
        .iter()
        .filter(|h| identified.contains_key(*h))
        .cloned()
        .collect();
    let mut remaining: Vec<&CheckItem> = items
        .iter()
        .filter(|i| !identified.contains_key(&i.sha1))
        .collect();
    let mut finished: HashMap<String, UpdateStatus> = HashMap::new();
    let mut infos: HashMap<String, UpdateInfo> = HashMap::new();
    if !found.is_empty() {
        modrinth_latest(
            &mr,
            &found,
            &identified,
            mc.as_deref(),
            loader,
            &mut finished,
            &mut infos,
        )
        .await;
    }
    for (h, st) in finished.drain() {
        emit(CheckMsg::Status(h, st));
    }
    for (h, info) in infos.drain() {
        emit(CheckMsg::Update(h, info));
    }

    // 4. 残りを CurseForge で照合
    if !remaining.is_empty() {
        match cfg.curseforge_key.as_deref() {
            None => {
                let st = match &mr_error {
                    Some(e) => UpdateStatus::Error(crate::t!("status.error_no_cf_key", e = e)),
                    None => UpdateStatus::Skipped("status.no_cf_key".into()),
                };
                for i in remaining.drain(..) {
                    emit(CheckMsg::Status(i.sha1.clone(), st.clone()));
                }
            }
            Some(key) => {
                emit(CheckMsg::Progress(crate::t!("status.checking_curseforge")));
                let cf = curseforge::CurseForgeClient::new(&cfg.curseforge_base, key);
                let mut out = HashMap::new();
                let mut cf_infos = HashMap::new();
                let mut cf_remotes = HashMap::new();
                let det = curseforge::check(
                    &cf,
                    &remaining,
                    mc.as_deref(),
                    loader,
                    &mut out,
                    &mut cf_infos,
                    &mut cf_remotes,
                )
                .await;
                if let Some((m, l)) = det
                    && ((mc.is_none() && m.is_some()) || (loader.is_none() && l.is_some()))
                {
                    emit(CheckMsg::Detected {
                        mc: mc.clone().or(m),
                        loader: loader.or(l),
                    });
                }
                for (h, st) in out {
                    emit(CheckMsg::Status(h, st));
                }
                for (h, info) in cf_infos {
                    emit(CheckMsg::Update(h, info));
                }
                for (h, (icon_url, page_url)) in cf_remotes {
                    emit(CheckMsg::Remote {
                        sha1: h,
                        icon_url,
                        page_url,
                    });
                }
            }
        }
    }
    emit(CheckMsg::Progress(crate::t!("status.checked")));
    emit(CheckMsg::Done);
}

async fn modrinth_latest(
    mr: &modrinth::ModrinthClient,
    found: &[String],
    identified: &HashMap<String, modrinth::Version>,
    mc: Option<&str>,
    loader: Option<Loader>,
    out: &mut HashMap<String, UpdateStatus>,
    infos: &mut HashMap<String, UpdateInfo>,
) {
    let (Some(mc), Some(loader)) = (mc, loader) else {
        let why = if mc.is_none() {
            "status.no_mc"
        } else {
            "status.no_loader"
        };
        for h in found {
            out.insert(h.clone(), UpdateStatus::Skipped(why.into()));
        }
        return;
    };
    let loaders: Vec<&str> = loader
        .compatible(mc)
        .into_iter()
        .map(Loader::modrinth_name)
        .collect();
    match mr.latest(found, &loaders, mc).await {
        Err(e) => {
            let msg = format!("Modrinth: {e:#}");
            for h in found {
                out.insert(h.clone(), UpdateStatus::Error(msg.clone()));
            }
        }
        Ok(latest) => {
            for h in found {
                let st = match (latest.get(h), identified.get(h)) {
                    (None, _) => UpdateStatus::NoTarget(Source::Modrinth),
                    (Some(l), Some(cur)) => {
                        if l.id == cur.id || l.date_published <= cur.date_published {
                            UpdateStatus::UpToDate(Source::Modrinth)
                        } else {
                            infos.insert(
                                h.clone(),
                                UpdateInfo::Modrinth {
                                    version_id: l.id.clone(),
                                    file: l.primary_file().map(|f| DownloadFile {
                                        url: f.url.clone(),
                                        filename: f.filename.clone(),
                                        sha1: f.hashes.get("sha1").cloned(),
                                    }),
                                    dependencies: l
                                        .dependencies
                                        .iter()
                                        .filter_map(|d| {
                                            Some((d.project_id.clone()?, d.dependency_type.clone()))
                                        })
                                        .collect(),
                                },
                            );
                            UpdateStatus::Available {
                                source: Source::Modrinth,
                                latest: l.version_number.clone(),
                            }
                        }
                    }
                    (Some(_), None) => UpdateStatus::UpToDate(Source::Modrinth),
                };
                out.insert(h.clone(), st);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_like() {
        assert!(is_release_like("1.20.1"));
        assert!(is_release_like("1.20"));
        assert!(is_release_like("26.1"));
        assert!(is_release_like("26.1.2"));
        assert!(!is_release_like("1.20.1-pre1"));
        assert!(!is_release_like("24w14a"));
        assert!(!is_release_like("1"));
        assert!(!is_release_like("1.2.3.4"));
        assert!(!is_release_like("1..2"));
    }

    #[test]
    fn mc_majority_and_tiebreak() {
        let vs = ["1.20.1", "1.20.1", "1.19.2", "24w14a", "1.20"];
        assert_eq!(infer_mc_version(vs).as_deref(), Some("1.20.1"));
        // 同数なら新しい方 (数値比較)
        let vs = ["1.9.4", "1.20.1", "1.19.2"];
        assert_eq!(infer_mc_version(vs).as_deref(), Some("1.20.1"));
        let vs = ["1.21.4", "26.1"];
        assert_eq!(infer_mc_version(vs).as_deref(), Some("26.1"));
        assert_eq!(infer_mc_version(["snapshot", "1.2.3.4"]), None);
    }

    #[test]
    fn loader_majority() {
        let l = [Loader::Fabric, Loader::Forge, Loader::Fabric];
        assert_eq!(infer_loader(l), Some(Loader::Fabric));
        assert_eq!(infer_loader([]), None);
    }

    #[test]
    fn labels() {
        assert_eq!(UpdateStatus::Pending.label(), "照合中…");
        assert_eq!(
            UpdateStatus::Available {
                source: Source::Modrinth,
                latest: "1.2".into()
            }
            .label(),
            "⬆ 1.2"
        );
        assert_eq!(UpdateStatus::NotFound.source_label(), "-");
        assert_eq!(
            UpdateStatus::UpToDate(Source::CurseForge).source_label(),
            "CF"
        );
    }
}

/// GET して JSON を受け取る共通処理。
pub(crate) async fn get_json<T: serde::de::DeserializeOwned>(
    req: reqwest::RequestBuilder,
) -> anyhow::Result<T> {
    let resp = req
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("通信エラー: {e}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| anyhow::anyhow!("応答の読み取りエラー: {e}"))?;
    if !status.is_success() {
        let snippet: String = text.chars().take(120).collect();
        anyhow::bail!("HTTP {}: {}", status.as_u16(), snippet);
    }
    serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("応答の解析エラー: {e}"))
}

/// JSON を POST して JSON を受け取る共通処理。HTTP エラーは本文の先頭を含めて Err にする。
pub(crate) async fn post_json<T: serde::de::DeserializeOwned>(
    req: reqwest::RequestBuilder,
    body: &serde_json::Value,
) -> anyhow::Result<T> {
    let resp = req
        .json(body)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("通信エラー: {e}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| anyhow::anyhow!("応答の読み取りエラー: {e}"))?;
    if !status.is_success() {
        let snippet: String = text.chars().take(120).collect();
        anyhow::bail!("HTTP {}: {}", status.as_u16(), snippet);
    }
    serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("応答の解析エラー: {e}"))
}

#[cfg(test)]
mod pipeline_tests {
    use super::mock::{Recorded, spawn};
    use super::*;
    use serde_json::{Value, json};
    use std::sync::Mutex;

    fn mr_version(id: &str, num: &str, date: &str, gv: &[&str], loaders: &[&str]) -> Value {
        json!({
            "id": id, "project_id": "P1", "name": num, "version_number": num,
            "game_versions": gv, "loaders": loaders, "date_published": date,
            "files": [], "dependencies": []
        })
    }

    fn items() -> Vec<CheckItem> {
        vec![
            CheckItem {
                sha1: "aaa".into(),
                fingerprint: 111,
                loader: Some(Loader::Fabric),
            },
            CheckItem {
                sha1: "bbb".into(),
                fingerprint: 222,
                loader: Some(Loader::Fabric),
            },
            CheckItem {
                sha1: "ccc".into(),
                fingerprint: 333,
                loader: None,
            },
            CheckItem {
                sha1: "ddd".into(),
                fingerprint: 444,
                loader: None,
            },
        ]
    }

    async fn collect(cfg: &CheckConfig, items: Vec<CheckItem>) -> Vec<CheckMsg> {
        let msgs = Mutex::new(Vec::new());
        run_check(cfg, items, &|m| msgs.lock().unwrap().push(m)).await;
        msgs.into_inner().unwrap()
    }

    fn statuses(msgs: &[CheckMsg]) -> HashMap<String, UpdateStatus> {
        msgs.iter()
            .filter_map(|m| match m {
                CheckMsg::Status(h, s) => Some((h.clone(), s.clone())),
                _ => None,
            })
            .collect()
    }

    fn mr_handler(r: &Recorded) -> (u16, String) {
        match r.path.as_str() {
            "/v2/version_files" => (
                200,
                json!({
                    "aaa": mr_version("v1", "1.0", "2023-01-01T00:00:00Z", &["1.20.1", "1.20"], &["fabric"]),
                    "bbb": mr_version("v2", "2.0", "2023-02-01T00:00:00Z", &["1.20.1"], &["fabric"]),
                })
                .to_string(),
            ),
            "/v2/version_files/update" => (
                200,
                json!({
                    "aaa": mr_version("v1b", "1.1", "2023-06-01T00:00:00Z", &["1.20.1"], &["fabric"]),
                    "bbb": mr_version("v2", "2.0", "2023-02-01T00:00:00Z", &["1.20.1"], &["fabric"]),
                })
                .to_string(),
            ),
            _ => (404, "{}".into()),
        }
    }

    #[tokio::test]
    async fn modrinth_only_without_cf_key() {
        let mr = spawn(mr_handler).await;
        let mut cfg = CheckConfig::new(None, None);
        cfg.curseforge_key = None;
        cfg.modrinth_base = mr.base.clone();
        let msgs = collect(&cfg, items()).await;
        let st = statuses(&msgs);
        assert_eq!(
            st["aaa"],
            UpdateStatus::Available {
                source: Source::Modrinth,
                latest: "1.1".into()
            }
        );
        assert_eq!(st["bbb"], UpdateStatus::UpToDate(Source::Modrinth));
        assert_eq!(st["ccc"], UpdateStatus::Skipped("status.no_cf_key".into()));
        assert_eq!(st["ddd"], UpdateStatus::Skipped("status.no_cf_key".into()));
        assert!(msgs.contains(&CheckMsg::Detected {
            mc: Some("1.20.1".into()),
            loader: Some(Loader::Fabric)
        }));
        assert_eq!(msgs.last(), Some(&CheckMsg::Done));

        let upd = &mr.find("/v2/version_files/update")[0];
        let body: Value = serde_json::from_str(&upd.body).unwrap();
        assert_eq!(body["algorithm"], "sha1");
        assert_eq!(body["loaders"], json!(["fabric"]));
        assert_eq!(body["game_versions"], json!(["1.20.1"]));
        assert_eq!(body["hashes"], json!(["aaa", "bbb"]));
        let ident: Value = serde_json::from_str(&mr.find("/v2/version_files")[0].body).unwrap();
        assert_eq!(ident["hashes"].as_array().unwrap().len(), 4);
        assert!(upd.headers["user-agent"].starts_with("okonomiyak/mcsrv-tui/"));
        assert!(upd.headers["user-agent"].contains("github.com/okonomiyak/mcsrv-tui"));
    }

    #[tokio::test]
    async fn cli_overrides_and_missing_latest_is_no_target() {
        let mr = spawn(|r: &Recorded| match r.path.as_str() {
            "/v2/version_files" => (
                200,
                json!({"aaa": mr_version("v1", "1.0", "2023-01-01T00:00:00Z", &["1.20.1"], &["fabric"])}).to_string(),
            ),
            _ => (200, "{}".into()),
        })
        .await;
        let mut cfg = CheckConfig::new(Some("1.21.1".into()), Some(Loader::Quilt));
        cfg.curseforge_key = None;
        cfg.modrinth_base = mr.base.clone();
        let msgs = collect(&cfg, items()[..1].to_vec()).await;
        assert_eq!(
            statuses(&msgs)["aaa"],
            UpdateStatus::NoTarget(Source::Modrinth)
        );
        let body: Value =
            serde_json::from_str(&mr.find("/v2/version_files/update")[0].body).unwrap();
        assert_eq!(body["loaders"], json!(["quilt", "fabric"]));
        assert_eq!(body["game_versions"], json!(["1.21.1"]));
    }

    fn cf_file(id: u64, mod_id: u64, fp: u64, gv: &[&str]) -> Value {
        json!({
            "id": id, "modId": mod_id, "displayName": "x", "fileName": format!("f{id}.jar"),
            "fileFingerprint": fp, "gameVersions": gv, "fileDate": "2023-01-01T00:00:00Z"
        })
    }

    fn cf_handler(r: &Recorded) -> (u16, String) {
        match r.path.as_str() {
            "/v1/fingerprints/432" => (
                200,
                json!({"data": {
                    "isCacheBuilt": true,
                    "exactMatches": [{
                        "id": 900,
                        "file": cf_file(10, 900, 333, &["1.20.1", "Fabric", "Server"]),
                        "latestFiles": [cf_file(12, 900, 999, &["1.20.1", "Fabric"])]
                    }],
                    "exactFingerprints": [333],
                    "unmatchedFingerprints": [444]
                }})
                .to_string(),
            ),
            "/v1/mods" => (
                200,
                json!({"data": [{
                    "id": 900, "name": "CF Mod",
                    "latestFilesIndexes": [
                        {"gameVersion": "1.20.1", "fileId": 12, "filename": "cfmod-2.0-fabric.jar", "releaseType": 1, "modLoader": 4},
                        {"gameVersion": "1.20.1", "fileId": 15, "filename": "cfmod-2.0-forge.jar", "releaseType": 1, "modLoader": 1},
                        {"gameVersion": "1.19.2", "fileId": 20, "filename": "old.jar", "releaseType": 1, "modLoader": 4}
                    ]
                }]})
                .to_string(),
            ),
            _ => (404, "{}".into()),
        }
    }

    #[tokio::test]
    async fn curseforge_fallback() {
        let mr = spawn(mr_handler).await;
        let cf = spawn(cf_handler).await;
        let mut cfg = CheckConfig::new(None, None);
        cfg.curseforge_key = Some("secret-key".into());
        cfg.modrinth_base = mr.base.clone();
        cfg.curseforge_base = cf.base.clone();
        let msgs = collect(&cfg, items()).await;
        let st = statuses(&msgs);
        assert_eq!(
            st["ccc"],
            UpdateStatus::Available {
                source: Source::CurseForge,
                latest: "cfmod-2.0-fabric.jar".into()
            }
        );
        assert_eq!(st["ddd"], UpdateStatus::NotFound);
        let fp = &cf.find("/v1/fingerprints/432")[0];
        assert_eq!(fp.headers["x-api-key"], "secret-key");
        let body: Value = serde_json::from_str(&fp.body).unwrap();
        assert_eq!(body["fingerprints"], json!([333, 444]));
        let mods: Value = serde_json::from_str(&cf.find("/v1/mods")[0].body).unwrap();
        assert_eq!(mods["modIds"], json!([900]));
        assert_eq!(mods["filterPcOnly"], json!(true));
        assert!(msgs.contains(&CheckMsg::Progress("CurseForge 照合中…".into())));
    }

    #[tokio::test]
    async fn curseforge_only_infers_mc_and_loader() {
        // Modrinth には何も無い → CF の一致ファイルから推定
        let mr = spawn(|_: &Recorded| (200, "{}".into())).await;
        let cf = spawn(cf_handler).await;
        let mut cfg = CheckConfig::new(None, None);
        cfg.curseforge_key = Some("k".into());
        cfg.modrinth_base = mr.base.clone();
        cfg.curseforge_base = cf.base.clone();
        let msgs = collect(&cfg, items()[2..].to_vec()).await;
        assert!(msgs.contains(&CheckMsg::Detected {
            mc: Some("1.20.1".into()),
            loader: Some(Loader::Fabric)
        }));
        assert_eq!(
            statuses(&msgs)["ccc"],
            UpdateStatus::Available {
                source: Source::CurseForge,
                latest: "cfmod-2.0-fabric.jar".into()
            }
        );
    }

    #[tokio::test]
    async fn curseforge_up_to_date_and_no_target() {
        let cf = spawn(|r: &Recorded| match r.path.as_str() {
            "/v1/fingerprints/432" => (
                200,
                json!({"data": {"exactMatches": [{
                    "id": 900, "file": cf_file(12, 900, 333, &["1.20.1","Fabric"]), "latestFiles": []
                }]}}).to_string(),
            ),
            _ => (200, json!({"data":[{"id":900,"name":"m","latestFilesIndexes":[
                {"gameVersion":"1.20.1","fileId":12,"filename":"a.jar","releaseType":1,"modLoader":null}]}]}).to_string()),
        }).await;
        let mr = spawn(|_: &Recorded| (200, "{}".into())).await;
        let mut cfg = CheckConfig::new(Some("1.20.1".into()), Some(Loader::Fabric));
        cfg.curseforge_key = Some("k".into());
        cfg.modrinth_base = mr.base.clone();
        cfg.curseforge_base = cf.base.clone();
        let st = statuses(&collect(&cfg, items()[2..3].to_vec()).await);
        assert_eq!(st["ccc"], UpdateStatus::UpToDate(Source::CurseForge));
        // 別の MC バージョンでは対応版なし
        cfg.mc_version = Some("1.21.1".into());
        let st = statuses(&collect(&cfg, items()[2..3].to_vec()).await);
        assert_eq!(st["ccc"], UpdateStatus::NoTarget(Source::CurseForge));
    }

    #[tokio::test]
    async fn api_errors_do_not_crash() {
        let mr = spawn(|_: &Recorded| (500, "boom".into())).await;
        let cf = spawn(|_: &Recorded| (403, "forbidden".into())).await;
        let mut cfg = CheckConfig::new(Some("1.20.1".into()), Some(Loader::Fabric));
        cfg.curseforge_key = Some("k".into());
        cfg.modrinth_base = mr.base.clone();
        cfg.curseforge_base = cf.base.clone();
        let msgs = collect(&cfg, items()).await;
        let st = statuses(&msgs);
        assert_eq!(st.len(), 4);
        for s in st.values() {
            match s {
                UpdateStatus::Error(m) => assert!(m.contains("CurseForge") && m.contains("403")),
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(msgs.last(), Some(&CheckMsg::Done));
    }

    #[tokio::test]
    async fn modrinth_latest_error_marks_identified_only() {
        let mr = spawn(|r: &Recorded| match r.path.as_str() {
            "/v2/version_files" => (
                200,
                json!({"aaa": mr_version("v1", "1.0", "2023-01-01T00:00:00Z", &["1.20.1"], &["fabric"])}).to_string(),
            ),
            _ => (503, "down".into()),
        })
        .await;
        let mut cfg = CheckConfig::new(None, None);
        cfg.curseforge_key = None;
        cfg.modrinth_base = mr.base.clone();
        let st = statuses(&collect(&cfg, items()[..2].to_vec()).await);
        assert!(matches!(&st["aaa"], UpdateStatus::Error(m) if m.contains("503")));
        assert_eq!(st["bbb"], UpdateStatus::Skipped("status.no_cf_key".into()));
    }

    #[tokio::test]
    async fn unknown_mc_is_skipped() {
        let mr = spawn(|r: &Recorded| match r.path.as_str() {
            "/v2/version_files" => (
                200,
                json!({"aaa": mr_version("v1", "1.0", "2023-01-01T00:00:00Z", &["24w14a"], &["fabric"])}).to_string(),
            ),
            _ => (200, "{}".into()),
        })
        .await;
        let mut cfg = CheckConfig::new(None, None);
        cfg.curseforge_key = None;
        cfg.modrinth_base = mr.base.clone();
        let st = statuses(&collect(&cfg, items()[..1].to_vec()).await);
        assert_eq!(st["aaa"], UpdateStatus::Skipped("status.no_mc".into()));
    }
}
