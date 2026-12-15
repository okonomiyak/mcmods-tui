//! 更新の適用: ダウンロード → SHA1 検証 → 旧ファイルをバックアップ → 差し替え。

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sha1::{Digest, Sha1};

use crate::api::curseforge::CurseForgeClient;
use crate::api::modrinth::ModrinthClient;
use crate::api::{CheckConfig, Source, UpdateInfo, build_client_with_timeout};

/// 更新 1 件ぶんの指示。
#[derive(Debug, Clone)]
pub struct UpdateJob {
    /// `base_key` (有効/無効に依らないパス)。
    pub key: PathBuf,
    /// 現在のファイルのパス。
    pub path: PathBuf,
    pub enabled: bool,
    pub name: String,
    pub source: Source,
    pub info: UpdateInfo,
}

/// 適用結果 (成功時)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub old_path: PathBuf,
    pub new_path: PathBuf,
    /// 旧ファイルを退避した先。
    pub backup_path: PathBuf,
}

#[derive(Debug, Clone)]
pub enum UpdateMsg {
    Progress(String),
    Item {
        key: PathBuf,
        result: Result<Installed, String>,
    },
    Finished {
        backup_dir: Option<PathBuf>,
        warnings: Vec<String>,
    },
}

/// 1 回の更新操作で共有するバックアップ先 (必要になった時点で作る)。
pub struct Backup {
    root: PathBuf,
    pub dir: Option<PathBuf>,
}

/// 退避先フォルダ名 (`plugins/` なら `plugins_backup`、それ以外は `mods_backup`)。
pub fn backup_root_name(dir: &Path) -> &'static str {
    let canon = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if canon.file_name().is_some_and(|n| n == "plugins") {
        "plugins_backup"
    } else {
        "mods_backup"
    }
}

impl Backup {
    pub fn new(mods_dir: &Path) -> Self {
        let canon = std::fs::canonicalize(mods_dir).unwrap_or_else(|_| mods_dir.to_path_buf());
        let base = canon.parent().unwrap_or(&canon).to_path_buf();
        Self {
            root: base.join(backup_root_name(&canon)),
            dir: None,
        }
    }

    pub fn ensure(&mut self) -> std::io::Result<PathBuf> {
        if let Some(d) = &self.dir {
            return Ok(d.clone());
        }
        std::fs::create_dir_all(&self.root)?;
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let stamp = utc_stamp(secs);
        for n in 0..1000 {
            let name = if n == 0 {
                stamp.clone()
            } else {
                format!("{stamp}-{n}")
            };
            let d = self.root.join(name);
            match std::fs::create_dir(&d) {
                Ok(()) => {
                    self.dir = Some(d.clone());
                    return Ok(d);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(std::io::Error::other(crate::t!(
            "update.cannot_create_the_backup"
        )))
    }

    /// 何も退避しなかった場合は空のディレクトリを片付ける。
    pub fn cleanup_if_empty(&mut self) {
        if let Some(d) = &self.dir
            && std::fs::remove_dir(d).is_ok()
        {
            self.dir = None;
        }
    }
}

/// UTC の `YYYYMMDD-HHMMSS`。
pub fn utc_stamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // days since 1970-01-01 -> civil date (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn sha1_hex(data: &[u8]) -> String {
    hex::encode(Sha1::digest(data))
}

/// リネーム。別デバイスなどで失敗したらコピー + fsync + 削除にフォールバックする。
pub fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to)?;
    let sync = std::fs::File::open(to).and_then(|f| f.sync_all());
    if let Err(e) = sync {
        let _ = std::fs::remove_file(to);
        return Err(e);
    }
    if let Err(e) = std::fs::remove_file(from) {
        let _ = std::fs::remove_file(to);
        return Err(e);
    }
    Ok(())
}

/// 衝突しない名前を返す。
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if first.symlink_metadata().is_err() {
        return first;
    }
    (1..)
        .map(|n| dir.join(format!("{name}.{n}")))
        .find(|p| p.symlink_metadata().is_err())
        .unwrap_or(first)
}

fn valid_filename(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

/// ダウンロード済みのバイト列を検証して差し替える (同期処理)。
fn install(
    backup: &mut Backup,
    old: &Path,
    enabled: bool,
    filename: &str,
    bytes: &[u8],
    expected_sha1: &str,
) -> Result<Installed, String> {
    let parent = old
        .parent()
        .ok_or(crate::t!("update.destination_unknown"))?;
    place(
        backup,
        parent,
        Some((old, enabled)),
        filename,
        bytes,
        expected_sha1,
    )
}

/// `dir` に新しく置く (同名があれば失敗)。`old_path` と `backup_path` は空になる。
pub fn install_new(
    dir: &Path,
    filename: &str,
    bytes: &[u8],
    expected_sha1: &str,
) -> Result<Installed, String> {
    let mut unused = Backup::new(dir);
    place(&mut unused, dir, None, filename, bytes, expected_sha1)
}

/// 検証して置く。`old` があれば先にバックアップへ退避する (失敗したら元に戻す)。
fn place(
    backup: &mut Backup,
    parent: &Path,
    old: Option<(&Path, bool)>,
    filename: &str,
    bytes: &[u8],
    expected_sha1: &str,
) -> Result<Installed, String> {
    if !valid_filename(filename) {
        return Err(crate::i18n::tr_args(
            "update.invalid_file_name",
            &[("filename", (filename).to_string())],
        ));
    }
    let enabled = old.is_none_or(|(_, e)| e);
    let final_name = if enabled {
        filename.to_string()
    } else {
        format!("{filename}.disabled")
    };
    let final_path = parent.join(&final_name);
    if Some(final_path.as_path()) != old.map(|(o, _)| o) && final_path.symlink_metadata().is_ok() {
        return Err(crate::i18n::tr_args(
            "update.cannot_update_because_already",
            &[("final_name", (final_name).to_string())],
        ));
    }

    let part = parent.join(format!("{filename}.part"));
    let write = std::fs::File::create(&part).and_then(|mut f| {
        f.write_all(bytes)?;
        f.sync_all()
    });
    if let Err(e) = write {
        let _ = std::fs::remove_file(&part);
        return Err(crate::i18n::tr_args(
            "update.cannot_write_the_downloaded",
            &[("e", (e).to_string())],
        ));
    }

    let actual = sha1_hex(bytes);
    if !actual.eq_ignore_ascii_case(expected_sha1) {
        let _ = std::fs::remove_file(&part);
        return Err(crate::i18n::tr_args(
            "update.sha1_mismatch_expected_got",
            &[
                ("expected_sha1", (expected_sha1).to_string()),
                ("actual", (actual).to_string()),
            ],
        ));
    }

    let result = (|| {
        let Some((old, _)) = old else {
            std::fs::rename(&part, &final_path).map_err(|e| {
                crate::i18n::tr_args("update.cannot_place_the_new", &[("e", (e).to_string())])
            })?;
            return Ok(Installed {
                old_path: PathBuf::new(),
                new_path: final_path.clone(),
                backup_path: PathBuf::new(),
            });
        };
        let dir = backup.ensure().map_err(|e| {
            crate::i18n::tr_args("app.cannot_create_the_backup", &[("e", (e).to_string())])
        })?;
        let old_name = old
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let backup_path = unique_path(&dir, &old_name);
        move_file(old, &backup_path).map_err(|e| {
            crate::i18n::tr_args("update.cannot_move_the_old", &[("e", (e).to_string())])
        })?;
        if let Err(e) = std::fs::rename(&part, &final_path) {
            let _ = move_file(&backup_path, old);
            return Err(crate::i18n::tr_args(
                "update.cannot_place_the_new",
                &[("e", (e).to_string())],
            ));
        }
        Ok(Installed {
            old_path: old.to_path_buf(),
            new_path: final_path.clone(),
            backup_path,
        })
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

/// Modrinth ビューアからの導入 1 件ぶんの指示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallItem {
    pub project_id: String,
    pub title: String,
    pub version_number: String,
    pub filename: String,
    pub url: String,
    pub sha1: String,
    /// 置き換える既存のファイル (パス, 有効か)。
    pub replaces: Option<(PathBuf, bool)>,
    /// 新規に置くフォルダ (`replaces` が無いとき)。
    pub dir: PathBuf,
}

#[derive(Debug, Clone)]
pub enum InstallMsg {
    Progress(String),
    Item {
        project_id: String,
        title: String,
        version: String,
        result: Result<Installed, String>,
    },
    Finished {
        backup_dir: Option<PathBuf>,
    },
}

/// 導入を順番に実行する (置き換えるものは旧ファイルをバックアップへ退避)。結果は `emit` で通知。
pub async fn run_installs(items: Vec<InstallItem>, emit: &(dyn Fn(InstallMsg) + Send + Sync)) {
    let mut backups: Vec<(PathBuf, Backup)> = Vec::new();
    let total = items.len();
    for (i, it) in items.iter().enumerate() {
        emit(InstallMsg::Progress(crate::i18n::tr_args(
            "update.installing",
            &[
                ("0", (i + 1).to_string()),
                ("1", total.to_string()),
                ("2", it.title.clone()),
            ],
        )));
        let dir = match &it.replaces {
            Some((p, _)) => p.parent().map(Path::to_path_buf).unwrap_or(it.dir.clone()),
            None => it.dir.clone(),
        };
        let result = async {
            if it.sha1.is_empty() {
                return Err(crate::t!("update.cannot_verify_no_sha1"));
            }
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let bytes = download(&it.url).await?;
            let idx = match backups.iter().position(|(d, _)| d == &dir) {
                Some(i) => i,
                None => {
                    backups.push((dir.clone(), Backup::new(&dir)));
                    backups.len() - 1
                }
            };
            match &it.replaces {
                Some((old, enabled)) => install(
                    &mut backups[idx].1,
                    old,
                    *enabled,
                    &it.filename,
                    &bytes,
                    &it.sha1,
                ),
                None => install_new(&dir, &it.filename, &bytes, &it.sha1),
            }
        }
        .await;
        emit(InstallMsg::Item {
            project_id: it.project_id.clone(),
            title: it.title.clone(),
            version: it.version_number.clone(),
            result,
        });
    }
    let mut dir = None;
    for (_, b) in &mut backups {
        b.cleanup_if_empty();
        if dir.is_none() {
            dir = b.dir.clone();
        }
    }
    emit(InstallMsg::Finished { backup_dir: dir });
}

async fn download(url: &str) -> Result<Vec<u8>, String> {
    let client = build_client_with_timeout(url, 600).map_err(|e| e.to_string())?;
    let resp =
        client.get(url).send().await.map_err(|e| {
            crate::i18n::tr_args("update.download_failed", &[("e", (e).to_string())])
        })?;
    let status = resp.status();
    if !status.is_success() {
        return Err(crate::i18n::tr_args(
            "update.download_failed_http",
            &[("0", (status.as_u16()).to_string())],
        ));
    }
    resp.bytes()
        .await
        .map(|b| b.to_vec())
        .map_err(|e| crate::i18n::tr_args("update.download_failed", &[("e", (e).to_string())]))
}

/// (バイト列, ファイル名, 期待する SHA1)
async fn fetch(cfg: &CheckConfig, job: &UpdateJob) -> Result<(Vec<u8>, String, String), String> {
    match &job.info {
        UpdateInfo::Modrinth { file, .. } => {
            let f = file
                .as_ref()
                .ok_or(crate::t!("update.no_downloadable_file"))?;
            let sha1 = f
                .sha1
                .clone()
                .filter(|s| !s.is_empty())
                .ok_or(crate::t!("update.cannot_verify_no_sha1"))?;
            let bytes = download(&f.url).await?;
            Ok((bytes, f.filename.clone(), sha1))
        }
        UpdateInfo::CurseForge {
            mod_id,
            file_id,
            filename,
            website_url,
        } => {
            let key = cfg
                .curseforge_key
                .as_deref()
                .ok_or(crate::t!("update.curseforge_api_key_is"))?;
            let cf = CurseForgeClient::new(&cfg.curseforge_base, key);
            let detail = cf
                .file(*mod_id, *file_id)
                .await
                .map_err(|e| format!("CurseForge: {e:#}"))?;
            let Some(url) = detail.download_url.clone().filter(|u| !u.is_empty()) else {
                return Err(crate::i18n::tr_args(
                    "update.manual_download_required",
                    &[(
                        "0",
                        (website_url
                            .as_deref()
                            .unwrap_or(&crate::t!("update.url_unknown")))
                        .to_string(),
                    )],
                ));
            };
            let sha1 = detail
                .sha1()
                .map(String::from)
                .filter(|s| !s.is_empty())
                .ok_or(crate::t!("update.cannot_verify_no_sha1"))?;
            let name = if detail.file_name.is_empty() {
                filename.clone()
            } else {
                detail.file_name.clone()
            };
            // API キーはダウンロード先には送らない
            let bytes = download(&url).await?;
            Ok((bytes, name, sha1))
        }
    }
}

/// 更新を順番に適用する。結果は `emit` で通知する。
pub async fn run_updates(
    cfg: &CheckConfig,
    mods_dir: &Path,
    jobs: Vec<UpdateJob>,
    known_projects: HashSet<String>,
    emit: &(dyn Fn(UpdateMsg) + Send + Sync),
) {
    let mut backup = Backup::new(mods_dir);
    let total = jobs.len();
    let mut new_deps: Vec<String> = Vec::new();
    for (i, job) in jobs.iter().enumerate() {
        emit(UpdateMsg::Progress(crate::i18n::tr_args(
            "update.updating",
            &[
                ("0", (i + 1).to_string()),
                ("1", (total).to_string()),
                ("2", (job.name).to_string()),
            ],
        )));
        let result = match fetch(cfg, job).await {
            Err(e) => Err(e),
            Ok((bytes, filename, sha1)) => install(
                &mut backup,
                &job.path,
                job.enabled,
                &filename,
                &bytes,
                &sha1,
            ),
        };
        if result.is_ok()
            && let UpdateInfo::Modrinth { dependencies, .. } = &job.info
        {
            for (pid, ty) in dependencies {
                if ty == "required" && !known_projects.contains(pid) && !new_deps.contains(pid) {
                    new_deps.push(pid.clone());
                }
            }
        }
        emit(UpdateMsg::Item {
            key: job.key.clone(),
            result,
        });
    }
    backup.cleanup_if_empty();

    let mut warnings = Vec::new();
    if !new_deps.is_empty() {
        let mr = ModrinthClient::new(&cfg.modrinth_base);
        let titles = mr.projects(&new_deps).await.unwrap_or_default();
        let names: Vec<String> = new_deps
            .iter()
            .map(|id| {
                titles
                    .iter()
                    .find(|p| &p.id == id)
                    .map(|p| p.title.clone())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| id.clone())
            })
            .collect();
        warnings.push(crate::i18n::tr_args(
            "update.new_required_dependencies",
            &[("0", (names.join(", ")).to_string())],
        ));
    }
    emit(UpdateMsg::Finished {
        backup_dir: backup.dir.clone(),
        warnings,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::mock::{Recorded, spawn_bytes};
    use crate::api::{DownloadFile, ProjectInfo, UpdateStatus};
    use crate::app::{App, Effect, Options};
    use crate::event::AppEvent;
    use crate::mods::testutil::fabric_jar;
    use crate::mods::{load_entry, scan_dir};
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use serde_json::json;
    use std::sync::Mutex;

    #[test]
    fn stamp_format() {
        assert_eq!(utc_stamp(0), "19700101-000000");
        assert_eq!(utc_stamp(1_700_000_000), "20231114-221320");
        assert_eq!(utc_stamp(951_782_400), "20000229-000000");
    }

    struct Env {
        _tmp: tempfile::TempDir,
        server: PathBuf,
        mods: PathBuf,
    }

    fn env() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let server = std::fs::canonicalize(tmp.path()).unwrap();
        let mods = server.join("mods");
        std::fs::create_dir(&mods).unwrap();
        Env {
            _tmp: tmp,
            server,
            mods,
        }
    }

    fn new_jar(id: &str, ver: &str) -> Vec<u8> {
        fabric_jar(id, id, ver)
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    fn no_part(dir: &Path) {
        assert!(
            !names(dir).iter().any(|n| n.ends_with(".part")),
            "leftover .part in {dir:?}: {:?}",
            names(dir)
        );
    }

    fn cfg(mr: &str, cf: &str, key: Option<&str>) -> CheckConfig {
        CheckConfig {
            mc_version: None,
            loader: None,
            curseforge_key: key.map(String::from),
            modrinth_base: mr.into(),
            curseforge_base: cf.into(),
        }
    }

    fn mr_job(e: &ModEntryRef, url: &str, filename: &str, bytes: &[u8]) -> UpdateJob {
        UpdateJob {
            key: crate::app::base_key(&e.path),
            path: e.path.clone(),
            enabled: e.enabled,
            name: e.name.clone(),
            source: Source::Modrinth,
            info: UpdateInfo::Modrinth {
                version_id: "v2".into(),
                file: Some(DownloadFile {
                    url: url.into(),
                    filename: filename.into(),
                    sha1: Some(sha1_hex(bytes)),
                }),
                dependencies: vec![],
            },
        }
    }

    type ModEntryRef = crate::mods::ModEntry;

    fn write_old(env: &Env, file: &str, id: &str) -> ModEntryRef {
        let p = env.mods.join(file);
        std::fs::write(&p, new_jar(id, "1.0")).unwrap();
        load_entry(&p, !file.ends_with(".disabled"))
    }

    async fn run(
        cfg: &CheckConfig,
        env: &Env,
        jobs: Vec<UpdateJob>,
        known: HashSet<String>,
    ) -> Vec<UpdateMsg> {
        let msgs = Mutex::new(Vec::new());
        run_updates(cfg, &env.mods, jobs, known, &|m| {
            msgs.lock().unwrap().push(m)
        })
        .await;
        msgs.into_inner().unwrap()
    }

    fn item_results(msgs: &[UpdateMsg]) -> Vec<Result<Installed, String>> {
        msgs.iter()
            .filter_map(|m| match m {
                UpdateMsg::Item { result, .. } => Some(result.clone()),
                _ => None,
            })
            .collect()
    }

    fn finished(msgs: &[UpdateMsg]) -> (Option<PathBuf>, Vec<String>) {
        match msgs.last().unwrap() {
            UpdateMsg::Finished {
                backup_dir,
                warnings,
            } => (backup_dir.clone(), warnings.clone()),
            other => panic!("last msg {other:?}"),
        }
    }

    fn serve(path: &'static str, bytes: Vec<u8>) -> impl Fn(&Recorded) -> (u16, Vec<u8>) {
        move |r: &Recorded| {
            if r.path == path {
                (200, bytes.clone())
            } else {
                (404, b"{}".to_vec())
            }
        }
    }

    #[tokio::test]
    async fn success_moves_old_to_backup_and_installs_verified_file() {
        let env = env();
        let old = write_old(&env, "sodium-1.0.jar", "sodium");
        let old_bytes = std::fs::read(&old.path).unwrap();
        let new = new_jar("sodium", "2.0");
        let mr = spawn_bytes(serve("/dl/sodium-2.0.jar", new.clone())).await;
        let job = mr_job(
            &old,
            &format!("{}/dl/sodium-2.0.jar", mr.base),
            "sodium-2.0.jar",
            &new,
        );
        let msgs = run(
            &cfg(&mr.base, &mr.base, None),
            &env,
            vec![job],
            HashSet::new(),
        )
        .await;

        let r = item_results(&msgs);
        let inst = r[0].clone().unwrap();
        assert_eq!(inst.new_path, env.mods.join("sodium-2.0.jar"));
        assert_eq!(std::fs::read(&inst.new_path).unwrap(), new);
        assert!(!env.mods.join("sodium-1.0.jar").exists());
        let (backup_dir, warnings) = finished(&msgs);
        assert!(warnings.is_empty());
        let dir = backup_dir.unwrap();
        // <parent of mods>/mods_backup/<YYYYMMDD-HHMMSS>/
        assert_eq!(dir.parent().unwrap(), env.server.join("mods_backup"));
        let stamp = dir.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(stamp.len(), 15);
        assert_eq!(&stamp[8..9], "-");
        assert_eq!(
            std::fs::read(dir.join("sodium-1.0.jar")).unwrap(),
            old_bytes
        );
        assert_eq!(inst.backup_path, dir.join("sodium-1.0.jar"));
        no_part(&env.mods);
        assert_eq!(names(&env.mods), ["sodium-2.0.jar"]);
        // progress messages
        assert!(
            msgs.iter()
                .any(|m| matches!(m, UpdateMsg::Progress(p) if p == "更新中 1/1: sodium"))
        );
        // User-Agent is sent on downloads too
        let req = &mr.find("/dl/sodium-2.0.jar")[0];
        assert!(req.headers["user-agent"].starts_with("okonomiyak/mcsrv-tui/"));
    }

    #[tokio::test]
    async fn hash_mismatch_fails_and_leaves_everything_untouched() {
        let env = env();
        let old = write_old(&env, "a-1.0.jar", "a");
        let new = new_jar("a", "2.0");
        let mr = spawn_bytes(serve("/dl/a.jar", b"tampered bytes".to_vec())).await;
        let job = mr_job(&old, &format!("{}/dl/a.jar", mr.base), "a-2.0.jar", &new);
        let msgs = run(
            &cfg(&mr.base, &mr.base, None),
            &env,
            vec![job],
            HashSet::new(),
        )
        .await;
        let err = item_results(&msgs)[0].clone().unwrap_err();
        assert!(err.contains("SHA1"), "{err}");
        assert_eq!(names(&env.mods), ["a-1.0.jar"]);
        assert!(
            !env.server.join("mods_backup").exists(),
            "no backup dir for failures"
        );
        assert_eq!(finished(&msgs).0, None);
    }

    #[tokio::test]
    async fn missing_hash_fails_without_downloading() {
        let env = env();
        let old = write_old(&env, "a-1.0.jar", "a");
        let mr = spawn_bytes(serve("/dl/a.jar", b"x".to_vec())).await;
        let mut job = mr_job(&old, &format!("{}/dl/a.jar", mr.base), "a-2.0.jar", b"x");
        if let UpdateInfo::Modrinth { file: Some(f), .. } = &mut job.info {
            f.sha1 = None;
        }
        let msgs = run(
            &cfg(&mr.base, &mr.base, None),
            &env,
            vec![job],
            HashSet::new(),
        )
        .await;
        assert!(item_results(&msgs)[0].clone().unwrap_err().contains("SHA1"));
        assert!(mr.all_requests().is_empty());
        assert_eq!(names(&env.mods), ["a-1.0.jar"]);
        no_part(&env.mods);
    }

    #[tokio::test]
    async fn http_error_fails_cleanly() {
        let env = env();
        let old = write_old(&env, "a-1.0.jar", "a");
        let mr = spawn_bytes(|_: &Recorded| (404, b"nope".to_vec())).await;
        let job = mr_job(&old, &format!("{}/dl/a.jar", mr.base), "a-2.0.jar", b"x");
        let msgs = run(
            &cfg(&mr.base, &mr.base, None),
            &env,
            vec![job],
            HashSet::new(),
        )
        .await;
        assert!(item_results(&msgs)[0].clone().unwrap_err().contains("404"));
        assert_eq!(names(&env.mods), ["a-1.0.jar"]);
        no_part(&env.mods);
    }

    #[tokio::test]
    async fn filename_conflict_fails_before_touching_anything() {
        let env = env();
        let old = write_old(&env, "a-1.0.jar", "a");
        std::fs::write(env.mods.join("a-2.0.jar"), b"someone else's file").unwrap();
        let new = new_jar("a", "2.0");
        let mr = spawn_bytes(serve("/dl/a.jar", new.clone())).await;
        let job = mr_job(&old, &format!("{}/dl/a.jar", mr.base), "a-2.0.jar", &new);
        let msgs = run(
            &cfg(&mr.base, &mr.base, None),
            &env,
            vec![job],
            HashSet::new(),
        )
        .await;
        assert!(
            item_results(&msgs)[0]
                .clone()
                .unwrap_err()
                .contains("既に存在")
        );
        assert_eq!(names(&env.mods), ["a-1.0.jar", "a-2.0.jar"]);
        assert_eq!(
            std::fs::read(env.mods.join("a-2.0.jar")).unwrap(),
            b"someone else's file"
        );
        assert!(!env.server.join("mods_backup").exists());
    }

    #[tokio::test]
    async fn unsafe_filenames_are_rejected() {
        let env = env();
        let old = write_old(&env, "a-1.0.jar", "a");
        let new = new_jar("a", "2.0");
        let mr = spawn_bytes(serve("/dl/a.jar", new.clone())).await;
        for bad in ["../evil.jar", "sub/dir.jar", "..", ""] {
            let job = mr_job(&old, &format!("{}/dl/a.jar", mr.base), bad, &new);
            let msgs = run(
                &cfg(&mr.base, &mr.base, None),
                &env,
                vec![job],
                HashSet::new(),
            )
            .await;
            assert!(item_results(&msgs)[0].is_err(), "{bad}");
        }
        assert_eq!(names(&env.mods), ["a-1.0.jar"]);
        assert!(!env.server.join("evil.jar").exists());
    }

    #[tokio::test]
    async fn disabled_mod_stays_disabled() {
        let env = env();
        let old = write_old(&env, "a-1.0.jar.disabled", "a");
        assert!(!old.enabled);
        let new = new_jar("a", "2.0");
        let mr = spawn_bytes(serve("/dl/a.jar", new.clone())).await;
        let job = mr_job(&old, &format!("{}/dl/a.jar", mr.base), "a-2.0.jar", &new);
        let msgs = run(
            &cfg(&mr.base, &mr.base, None),
            &env,
            vec![job],
            HashSet::new(),
        )
        .await;
        let inst = item_results(&msgs)[0].clone().unwrap();
        assert_eq!(inst.new_path, env.mods.join("a-2.0.jar.disabled"));
        assert_eq!(names(&env.mods), ["a-2.0.jar.disabled"]);
        assert!(
            finished(&msgs)
                .0
                .unwrap()
                .join("a-1.0.jar.disabled")
                .exists()
        );
        no_part(&env.mods);
    }

    #[tokio::test]
    async fn same_filename_update_replaces_in_place() {
        let env = env();
        let old = write_old(&env, "a.jar", "a");
        let old_bytes = std::fs::read(&old.path).unwrap();
        let new = new_jar("a", "2.0");
        let mr = spawn_bytes(serve("/dl/a.jar", new.clone())).await;
        let job = mr_job(&old, &format!("{}/dl/a.jar", mr.base), "a.jar", &new);
        let msgs = run(
            &cfg(&mr.base, &mr.base, None),
            &env,
            vec![job],
            HashSet::new(),
        )
        .await;
        item_results(&msgs)[0].clone().unwrap();
        assert_eq!(std::fs::read(env.mods.join("a.jar")).unwrap(), new);
        assert_eq!(
            std::fs::read(finished(&msgs).0.unwrap().join("a.jar")).unwrap(),
            old_bytes
        );
        no_part(&env.mods);
    }

    #[tokio::test]
    async fn multi_item_with_one_failure_shares_one_backup_dir() {
        let env = env();
        let a = write_old(&env, "a-1.jar", "a");
        let b = write_old(&env, "b-1.jar", "b");
        let c = write_old(&env, "c-1.jar", "c");
        let (na, nc) = (new_jar("a", "2"), new_jar("c", "2"));
        let (nac, ncc) = (na.clone(), nc.clone());
        let mr = spawn_bytes(move |r: &Recorded| match r.path.as_str() {
            "/dl/a" => (200, nac.clone()),
            "/dl/b" => (200, b"corrupted".to_vec()),
            "/dl/c" => (200, ncc.clone()),
            _ => (404, vec![]),
        })
        .await;
        let jobs = vec![
            mr_job(&a, &format!("{}/dl/a", mr.base), "a-2.jar", &na),
            mr_job(
                &b,
                &format!("{}/dl/b", mr.base),
                "b-2.jar",
                &new_jar("b", "2"),
            ),
            mr_job(&c, &format!("{}/dl/c", mr.base), "c-2.jar", &nc),
        ];
        let msgs = run(&cfg(&mr.base, &mr.base, None), &env, jobs, HashSet::new()).await;
        let r = item_results(&msgs);
        assert!(r[0].is_ok() && r[1].is_err() && r[2].is_ok());
        assert_eq!(names(&env.mods), ["a-2.jar", "b-1.jar", "c-2.jar"]);
        let dir = finished(&msgs).0.unwrap();
        assert_eq!(names(&dir), ["a-1.jar", "c-1.jar"]);
        assert_eq!(
            std::fs::read_dir(env.server.join("mods_backup"))
                .unwrap()
                .count(),
            1
        );
        no_part(&env.mods);
        let progress: Vec<_> = msgs
            .iter()
            .filter_map(|m| match m {
                UpdateMsg::Progress(p) => Some(p.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            progress,
            ["更新中 1/3: a", "更新中 2/3: b", "更新中 3/3: c"]
        );
    }

    fn cf_job(e: &ModEntryRef, website: Option<&str>) -> UpdateJob {
        UpdateJob {
            key: crate::app::base_key(&e.path),
            path: e.path.clone(),
            enabled: e.enabled,
            name: e.name.clone(),
            source: Source::CurseForge,
            info: UpdateInfo::CurseForge {
                mod_id: 900,
                file_id: 77,
                filename: "fallback.jar".into(),
                website_url: website.map(String::from),
            },
        }
    }

    #[tokio::test]
    async fn curseforge_download_flow_and_key_scoping() {
        let env = env();
        let old = write_old(&env, "cf-1.jar", "cf");
        let new = new_jar("cf", "2");
        let sha = sha1_hex(&new);
        let new2 = new.clone();
        let srv = spawn_bytes(move |r: &Recorded| match r.path.as_str() {
            "/v1/mods/900/files/77" => (
                200,
                json!({"data":{"id":77,"downloadUrl":null,"fileName":"cf-2.jar","hashes":[
                    {"value":"ignored-md5","algo":2},{"value":sha,"algo":1}]}})
                .to_string()
                .into_bytes(),
            ),
            "/cdn/cf-2.jar" => (200, new2.clone()),
            _ => (404, vec![]),
        })
        .await;
        // downloadUrl is filled in with the mock's base on the fly via a second server
        let srv2_base = srv.base.clone();
        let sha2 = sha1_hex(&new);
        let api = spawn_bytes(move |r: &Recorded| match r.path.as_str() {
            "/v1/mods/900/files/77" => (
                200,
                json!({"data":{"id":77,"downloadUrl":format!("{srv2_base}/cdn/cf-2.jar"),
                    "fileName":"cf-2.jar","hashes":[{"value":sha2,"algo":1}]}})
                .to_string()
                .into_bytes(),
            ),
            _ => (404, vec![]),
        })
        .await;
        let msgs = run(
            &cfg("http://127.0.0.1:1", &api.base, Some("SECRET")),
            &env,
            vec![cf_job(
                &old,
                Some("https://www.curseforge.com/minecraft/mc-mods/cf"),
            )],
            HashSet::new(),
        )
        .await;
        let inst = item_results(&msgs)[0].clone().unwrap();
        assert_eq!(inst.new_path, env.mods.join("cf-2.jar"));
        assert_eq!(std::fs::read(&inst.new_path).unwrap(), new);
        // the API key goes to the API host only, never to the download host
        assert_eq!(
            api.find("/v1/mods/900/files/77")[0].headers["x-api-key"],
            "SECRET"
        );
        let dl = &srv.find("/cdn/cf-2.jar")[0];
        assert!(!dl.headers.contains_key("x-api-key"));
        no_part(&env.mods);
    }

    #[tokio::test]
    async fn curseforge_null_download_url_needs_manual_download() {
        let env = env();
        let old = write_old(&env, "cf-1.jar", "cf");
        let api = spawn_bytes(|r: &Recorded| match r.path.as_str() {
            "/v1/mods/900/files/77" => (
                200,
                json!({"data":{"id":77,"downloadUrl":null,"fileName":"cf-2.jar","hashes":[{"value":"aa","algo":1}]}})
                    .to_string()
                    .into_bytes(),
            ),
            _ => (404, vec![]),
        })
        .await;
        let url = "https://www.curseforge.com/minecraft/mc-mods/cf";
        let msgs = run(
            &cfg("http://127.0.0.1:1", &api.base, Some("k")),
            &env,
            vec![cf_job(&old, Some(url))],
            HashSet::new(),
        )
        .await;
        assert_eq!(
            item_results(&msgs)[0].clone().unwrap_err(),
            format!("手動DL必要: {url}")
        );
        assert_eq!(
            api.all_requests().len(),
            1,
            "only the metadata request was made"
        );
        assert_eq!(names(&env.mods), ["cf-1.jar"]);
        assert!(!env.server.join("mods_backup").exists());
    }

    #[tokio::test]
    async fn curseforge_without_key_fails() {
        let env = env();
        let old = write_old(&env, "cf-1.jar", "cf");
        let msgs = run(
            &cfg("http://127.0.0.1:1", "http://127.0.0.1:1", None),
            &env,
            vec![cf_job(&old, None)],
            HashSet::new(),
        )
        .await;
        assert!(item_results(&msgs)[0].is_err());
    }

    #[tokio::test]
    async fn new_required_modrinth_dependencies_are_warned_with_titles() {
        let env = env();
        let old = write_old(&env, "a-1.jar", "a");
        let new = new_jar("a", "2");
        let newc = new.clone();
        let mr = spawn_bytes(
            move |r: &Recorded| match r.path.split('?').next().unwrap() {
                "/dl/a" => (200, newc.clone()),
                "/v2/projects" => (
                    200,
                    json!([{"id":"LIB1","slug":"lib","title":"Fancy Lib"}])
                        .to_string()
                        .into_bytes(),
                ),
                _ => (404, vec![]),
            },
        )
        .await;
        let mut job = mr_job(&old, &format!("{}/dl/a", mr.base), "a-2.jar", &new);
        if let UpdateInfo::Modrinth { dependencies, .. } = &mut job.info {
            *dependencies = vec![
                ("LIB1".into(), "required".into()),
                ("LIB2".into(), "required".into()),
                ("INSTALLED".into(), "required".into()),
                ("OPT".into(), "optional".into()),
                ("EMB".into(), "embedded".into()),
            ];
        }
        let known: HashSet<String> = ["INSTALLED".to_string()].into();
        let msgs = run(&cfg(&mr.base, &mr.base, None), &env, vec![job], known).await;
        let (_, warnings) = finished(&msgs);
        assert_eq!(warnings, ["新しい必須依存があります: Fancy Lib, LIB2"]);
    }

    #[tokio::test]
    async fn failed_items_do_not_produce_dependency_warnings() {
        let env = env();
        let old = write_old(&env, "a-1.jar", "a");
        let mr = spawn_bytes(|_: &Recorded| (500, vec![])).await;
        let mut job = mr_job(&old, &format!("{}/dl/a", mr.base), "a-2.jar", b"x");
        if let UpdateInfo::Modrinth { dependencies, .. } = &mut job.info {
            *dependencies = vec![("LIB".into(), "required".into())];
        }
        let msgs = run(
            &cfg(&mr.base, &mr.base, None),
            &env,
            vec![job],
            HashSet::new(),
        )
        .await;
        assert!(finished(&msgs).1.is_empty());
    }

    // ---------- App integration ----------

    fn press(app: &mut App, keys: &str) -> Vec<Effect> {
        let mut out = Vec::new();
        let chars: Vec<char> = keys.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let code =
                if chars[i] == '<' {
                    let end = chars[i..].iter().position(|&c| c == '>').unwrap() + i;
                    let tok: String = chars[i + 1..end].iter().collect();
                    i = end;
                    match tok.as_str() {
                        "Esc" => KeyCode::Esc,
                        "CR" => KeyCode::Enter,
                        "C-r" => {
                            out.extend(app.handle_key(KeyEvent::new(
                                KeyCode::Char('r'),
                                KeyModifiers::CONTROL,
                            )));
                            i += 1;
                            continue;
                        }
                        t => panic!("{t}"),
                    }
                } else {
                    KeyCode::Char(chars[i])
                };
            i += 1;
            out.extend(app.handle_key(KeyEvent::new(code, KeyModifiers::NONE)));
        }
        out
    }

    fn prompt(app: &App) -> String {
        app.confirm
            .as_ref()
            .map(|c| c.prompt.clone())
            .unwrap_or_default()
    }

    /// Effect::StartUpdate を実行して結果を App に流し込む。
    async fn drive(app: &mut App, effects: Vec<Effect>, cfg: &CheckConfig) {
        for eff in effects {
            if let Effect::StartUpdate {
                generation,
                dir,
                jobs,
                known_projects,
            } = eff
            {
                let msgs = Mutex::new(Vec::new());
                run_updates(cfg, &dir, jobs, known_projects, &|m| {
                    msgs.lock().unwrap().push(m)
                })
                .await;
                for m in msgs.into_inner().unwrap() {
                    app.handle_event(AppEvent::Update { generation, msg: m });
                }
            }
        }
    }

    fn app_in(env: &Env) -> App {
        let mut app = App::new(env.mods.clone(), None, None, Options::default());
        app.set_entries(scan_dir(&env.mods).unwrap());
        app
    }

    fn make_available(app: &mut App, name: &str, url: &str, filename: &str, bytes: &[u8]) {
        let e = app.entries.iter_mut().find(|e| e.name == name).unwrap();
        e.update = UpdateStatus::Available {
            source: Source::Modrinth,
            latest: "2.0".into(),
        };
        e.update_info = Some(UpdateInfo::Modrinth {
            version_id: "v2".into(),
            file: Some(DownloadFile {
                url: url.into(),
                filename: filename.into(),
                sha1: Some(sha1_hex(bytes)),
            }),
            dependencies: vec![],
        });
        app.rebuild_view();
    }

    #[tokio::test]
    async fn key_flow_confirm_update_undo_redo() {
        let env = env();
        write_old(&env, "a-1.jar", "a");
        write_old(&env, "b-1.jar", "b");
        let (na, nb) = (new_jar("a", "2.0"), new_jar("b", "2.0"));
        let (c1, c2) = (na.clone(), nb.clone());
        let mr = spawn_bytes(move |r: &Recorded| match r.path.as_str() {
            "/dl/a" => (200, c1.clone()),
            "/dl/b" => (200, c2.clone()),
            _ => (404, vec![]),
        })
        .await;
        let c = cfg(&mr.base, &mr.base, None);
        let mut app = app_in(&env);
        // nothing available -> message, no prompt
        press(&mut app, "U");
        assert!(app.confirm.is_none());
        assert!(app.message.as_ref().unwrap().text.contains("更新できる"));
        make_available(&mut app, "a", &format!("{}/dl/a", mr.base), "a-2.jar", &na);
        make_available(&mut app, "b", &format!("{}/dl/b", mr.base), "b-2.jar", &nb);

        // `n` cancels, nothing downloaded
        press(&mut app, "U");
        assert_eq!(prompt(&app), "1件を更新します。よろしいですか? (y/n)");
        assert!(press(&mut app, "n").is_empty());
        assert!(mr.all_requests().is_empty());
        assert!(!app.updating);

        // :update all with y
        press(&mut app, ":update all<CR>");
        assert_eq!(prompt(&app), "2件を更新します。よろしいですか? (y/n)");
        let eff = press(&mut app, "y");
        assert!(app.updating);
        // other operations are refused while updating
        press(&mut app, " ");
        assert!(app.entries.iter().all(|e| e.enabled));
        assert!(app.message.as_ref().unwrap().error);
        drive(&mut app, eff, &c).await;
        assert!(!app.updating);
        assert_eq!(names(&env.mods), ["a-2.jar", "b-2.jar"]);
        assert!(
            app.message
                .as_ref()
                .unwrap()
                .text
                .starts_with("2件を更新しました (バックアップ: ")
        );
        assert!(
            app.entries
                .iter()
                .all(|e| e.update == UpdateStatus::UpToDate(Source::Modrinth))
        );
        assert!(app.entries.iter().all(|e| e.version == "2.0"));
        let backup = std::fs::read_dir(env.server.join("mods_backup"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(names(&backup), ["a-1.jar", "b-1.jar"]);

        // undo: old files restored by rename, new files parked in undone/
        press(&mut app, "u");
        assert_eq!(names(&env.mods), ["a-1.jar", "b-1.jar"]);
        assert_eq!(names(&backup), ["undone"]);
        assert_eq!(names(&backup.join("undone")), ["a-2.jar", "b-2.jar"]);
        assert!(app.entries.iter().all(|e| e.version == "1.0"));
        assert!(
            app.message
                .as_ref()
                .unwrap()
                .text
                .contains("2件の更新を元に戻しました")
        );
        let requests_before = mr.all_requests().len();

        // redo: swaps back, no re-download
        press(&mut app, "<C-r>");
        assert_eq!(names(&env.mods), ["a-2.jar", "b-2.jar"]);
        assert_eq!(names(&backup), ["a-1.jar", "b-1.jar", "undone"]);
        assert!(names(&backup.join("undone")).is_empty());
        assert!(app.entries.iter().all(|e| e.version == "2.0"));
        assert_eq!(mr.all_requests().len(), requests_before);
        // and undo again works
        press(&mut app, "u");
        assert_eq!(names(&env.mods), ["a-1.jar", "b-1.jar"]);
        no_part(&env.mods);
    }

    #[tokio::test]
    async fn visual_range_update_and_selection_scope() {
        let env = env();
        for n in ["a", "b", "c"] {
            write_old(&env, &format!("{n}-1.jar"), n);
        }
        let jars: Vec<Vec<u8>> = ["a", "b", "c"].iter().map(|n| new_jar(n, "2.0")).collect();
        let j2 = jars.clone();
        let mr = spawn_bytes(move |r: &Recorded| match r.path.as_str() {
            "/dl/a" => (200, j2[0].clone()),
            "/dl/b" => (200, j2[1].clone()),
            "/dl/c" => (200, j2[2].clone()),
            _ => (404, vec![]),
        })
        .await;
        let c = cfg(&mr.base, &mr.base, None);
        let mut app = app_in(&env);
        for (i, n) in ["a", "b", "c"].iter().enumerate() {
            make_available(
                &mut app,
                n,
                &format!("{}/dl/{n}", mr.base),
                &format!("{n}-2.jar"),
                &jars[i],
            );
        }
        // U on a single row updates only that one
        press(&mut app, "jU");
        assert_eq!(prompt(&app), "1件を更新します。よろしいですか? (y/n)");
        press(&mut app, "<Esc>");
        // visual range a..b
        press(&mut app, "ggvjU");
        assert_eq!(prompt(&app), "2件を更新します。よろしいですか? (y/n)");
        let eff = press(&mut app, "Y");
        drive(&mut app, eff, &c).await;
        assert_eq!(names(&env.mods), ["a-2.jar", "b-2.jar", "c-1.jar"]);
        // :update (selected) on c
        press(&mut app, "G:update<CR>");
        assert_eq!(prompt(&app), "1件を更新します。よろしいですか? (y/n)");
        let eff = press(&mut app, "y");
        drive(&mut app, eff, &c).await;
        assert_eq!(names(&env.mods), ["a-2.jar", "b-2.jar", "c-2.jar"]);
        // two operations -> two backup dirs? same second may collide; both must exist and be distinct
        assert_eq!(
            std::fs::read_dir(env.server.join("mods_backup"))
                .unwrap()
                .count(),
            2
        );
        // undo only reverts the last operation
        press(&mut app, "u");
        assert_eq!(names(&env.mods), ["a-2.jar", "b-2.jar", "c-1.jar"]);
    }

    #[tokio::test]
    async fn update_all_ignores_filter_and_failure_is_reported() {
        let env = env();
        write_old(&env, "a-1.jar", "a");
        write_old(&env, "b-1.jar", "b");
        let na = new_jar("a", "2.0");
        let nac = na.clone();
        let mr = spawn_bytes(move |r: &Recorded| match r.path.as_str() {
            "/dl/a" => (200, nac.clone()),
            _ => (500, b"err".to_vec()),
        })
        .await;
        let c = cfg(&mr.base, &mr.base, None);
        let mut app = app_in(&env);
        make_available(&mut app, "a", &format!("{}/dl/a", mr.base), "a-2.jar", &na);
        make_available(
            &mut app,
            "b",
            &format!("{}/dl/b", mr.base),
            "b-2.jar",
            b"zzz",
        );
        press(&mut app, ":filter disabled<CR>");
        assert!(app.view.is_empty());
        press(&mut app, ":update all<CR>");
        assert_eq!(prompt(&app), "2件を更新します。よろしいですか? (y/n)");
        let eff = press(&mut app, "y");
        drive(&mut app, eff, &c).await;
        let m = app.message.clone().unwrap();
        assert!(m.error);
        assert!(m.text.starts_with("1件を更新、1件失敗: b: "), "{}", m.text);
        assert!(m.text.contains("500"));
        assert_eq!(names(&env.mods), ["a-2.jar", "b-1.jar"]);
        // the failed one keeps its Available status
        let b = app.entries.iter().find(|e| e.name == "b").unwrap();
        assert!(b.update.is_available());
        no_part(&env.mods);
    }

    #[tokio::test]
    async fn undo_reports_missing_files_and_skips() {
        let env = env();
        write_old(&env, "a-1.jar", "a");
        write_old(&env, "b-1.jar", "b");
        let (na, nb) = (new_jar("a", "2.0"), new_jar("b", "2.0"));
        let (c1, c2) = (na.clone(), nb.clone());
        let mr = spawn_bytes(move |r: &Recorded| match r.path.as_str() {
            "/dl/a" => (200, c1.clone()),
            "/dl/b" => (200, c2.clone()),
            _ => (404, vec![]),
        })
        .await;
        let c = cfg(&mr.base, &mr.base, None);
        let mut app = app_in(&env);
        make_available(&mut app, "a", &format!("{}/dl/a", mr.base), "a-2.jar", &na);
        make_available(&mut app, "b", &format!("{}/dl/b", mr.base), "b-2.jar", &nb);
        press(&mut app, ":update all<CR>");
        let eff = press(&mut app, "y");
        drive(&mut app, eff, &c).await;
        let backup = std::fs::read_dir(env.server.join("mods_backup"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        std::fs::remove_file(backup.join("a-1.jar")).unwrap();
        press(&mut app, "u");
        let m = app.message.clone().unwrap();
        assert!(m.error, "{}", m.text);
        assert!(m.text.contains("a: ") && m.text.contains("見つかりません"));
        assert!(m.text.starts_with("1件の更新を元に戻しました"));
        // a stays updated, b is restored
        assert_eq!(names(&env.mods), ["a-2.jar", "b-1.jar"]);
    }

    #[tokio::test]
    async fn disabled_mod_toggled_after_update_still_undoes() {
        let env = env();
        write_old(&env, "a-1.jar", "a");
        let na = new_jar("a", "2.0");
        let nac = na.clone();
        let mr = spawn_bytes(move |_: &Recorded| (200, nac.clone())).await;
        let c = cfg(&mr.base, &mr.base, None);
        let mut app = app_in(&env);
        make_available(&mut app, "a", &format!("{}/dl/a", mr.base), "a-2.jar", &na);
        press(&mut app, "U");
        let eff = press(&mut app, "y");
        drive(&mut app, eff, &c).await;
        // user disables the new file, then undoes twice (toggle, then update)
        press(&mut app, " ");
        assert_eq!(names(&env.mods), ["a-2.jar.disabled"]);
        press(&mut app, "u");
        assert_eq!(names(&env.mods), ["a-2.jar"]);
        press(&mut app, "u");
        assert_eq!(names(&env.mods), ["a-1.jar"]);
    }

    #[test]
    fn move_file_falls_back_to_copy_when_rename_is_impossible() {
        // rename は宛先ディレクトリが無いと失敗する → コピーも失敗するのでエラーになり、元は残る
        let d = tempfile::tempdir().unwrap();
        let from = d.path().join("x.jar");
        std::fs::write(&from, b"1").unwrap();
        assert!(move_file(&from, &d.path().join("nodir/x.jar")).is_err());
        assert!(from.exists());
        let to = d.path().join("y.jar");
        move_file(&from, &to).unwrap();
        assert!(!from.exists() && to.exists());
    }

    #[test]
    fn project_info_is_used_for_known_projects() {
        let mut app = App::new(PathBuf::from("."), None, None, Options::default());
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.jar"), new_jar("a", "1")).unwrap();
        app.set_entries(scan_dir(d.path()).unwrap());
        app.entries[0].project = Some(ProjectInfo {
            id: "PID".into(),
            slug: "s".into(),
            title: "T".into(),
        });
        app.entries[0].update = UpdateStatus::Available {
            source: Source::Modrinth,
            latest: "2".into(),
        };
        app.entries[0].update_info = Some(UpdateInfo::Modrinth {
            version_id: "v".into(),
            file: None,
            dependencies: vec![],
        });
        press(&mut app, "U");
        let eff = press(&mut app, "y");
        match &eff[0] {
            Effect::StartUpdate { known_projects, .. } => {
                assert!(known_projects.contains("PID"));
            }
            _ => panic!(),
        }
    }
}
