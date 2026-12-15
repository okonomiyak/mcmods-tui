//! ワールドの検出・level.dat の解析・バックアップ・復元・データパック。
//!
//! ユーザーのデータを動かす処理なので、現在のワールドは決して削除しない
//! (復元時は `<名前>.before-restore-<時刻>` へ退避する)。

use std::collections::BTreeSet;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use serde::Deserialize;

// ---------- level.dat ----------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LevelDat {
    pub level_name: Option<String>,
    /// 最終プレイ (ミリ秒、UNIX 時刻)。
    pub last_played_ms: Option<i64>,
    pub version: Option<String>,
}

#[derive(Deserialize, Default)]
struct RootNbt {
    #[serde(rename = "Data", default)]
    data: DataNbt,
}

#[derive(Deserialize, Default)]
struct DataNbt {
    #[serde(rename = "LevelName", default)]
    level_name: Option<String>,
    #[serde(rename = "LastPlayed", default)]
    last_played: Option<i64>,
    #[serde(rename = "Version", default)]
    version: Option<VersionNbt>,
}

#[derive(Deserialize, Default)]
struct VersionNbt {
    #[serde(rename = "Name", default)]
    name: Option<String>,
}

/// gzip 圧縮された NBT のバイト列から必要な項目を読む。壊れていれば None。
pub fn parse_level_dat(bytes: &[u8]) -> Option<LevelDat> {
    let mut raw = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .take(32 * 1024 * 1024)
        .read_to_end(&mut raw)
        .ok()?;
    // gzip でない NBT も受け付ける
    let nbt: RootNbt = fastnbt::from_bytes(&raw).ok()?;
    Some(LevelDat {
        level_name: nbt.data.level_name,
        last_played_ms: nbt.data.last_played,
        version: nbt.data.version.and_then(|v| v.name),
    })
}

pub fn read_level_dat(path: &Path) -> Option<LevelDat> {
    let meta = fs::metadata(path).ok()?;
    if meta.len() > 64 * 1024 * 1024 {
        return None;
    }
    parse_level_dat(&fs::read(path).ok()?)
}

// ---------- ワールドの検出 ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldInfo {
    /// サーバーディレクトリ内のフォルダ名。
    pub dir_name: String,
    /// `level-name` と一致するか。
    pub main: bool,
    pub level: Option<LevelDat>,
    pub has_level_dat: bool,
    pub modified: Option<SystemTime>,
}

/// `level-name` のフォルダ、`_nether` / `_the_end`、`level.dat` を持つ他のフォルダ。
pub fn find_worlds(dir: &Path, level: &str) -> Vec<WorldInfo> {
    let mut names: Vec<String> = Vec::new();
    for n in [
        level.to_string(),
        format!("{level}_nether"),
        format!("{level}_the_end"),
    ] {
        if dir.join(&n).is_dir() {
            names.push(n);
        }
    }
    let mut others = BTreeSet::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let Ok(n) = e.file_name().into_string() else {
                continue;
            };
            if names.contains(&n) || n.starts_with('.') {
                continue;
            }
            if e.path().is_dir() && e.path().join("level.dat").is_file() {
                others.insert(n);
            }
        }
    }
    names.extend(others);
    names
        .into_iter()
        .map(|n| {
            let p = dir.join(&n);
            let dat = p.join("level.dat");
            WorldInfo {
                main: n == level,
                has_level_dat: dat.is_file(),
                level: read_level_dat(&dat),
                modified: fs::metadata(&p).and_then(|m| m.modified()).ok(),
                dir_name: n,
            }
        })
        .collect()
}

/// 1 つのフォルダの合計サイズ。
pub fn world_size(dir: &Path, name: &str) -> u64 {
    super::overview::dir_size(&dir.join(name))
}

// ---------- バックアップ ----------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub files: u64,
    pub total_files: u64,
    pub bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug)]
pub enum OpError {
    Cancelled,
    Failed(String),
}

impl std::fmt::Display for OpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpError::Cancelled => write!(f, "{}", crate::t!("wfile.cancelled")),
            OpError::Failed(s) => write!(f, "{s}"),
        }
    }
}

fn fail<E: std::fmt::Display>(ctx: &str) -> impl FnOnce(E) -> OpError + '_ {
    move |e| OpError::Failed(format!("{ctx}: {e}"))
}

/// バックアップ対象のフォルダ名 (存在するものだけ)。
pub fn backup_targets(dir: &Path, level: &str) -> Vec<String> {
    [
        level.to_string(),
        format!("{level}_nether"),
        format!("{level}_the_end"),
    ]
    .into_iter()
    .filter(|n| dir.join(n).is_dir())
    .collect()
}

/// (ファイルの絶対パス, zip 内のパス, サイズ) を集める。シンボリックリンクは辿らず、
/// `session.lock` は含めない。
fn collect_files(dir: &Path, targets: &[String]) -> (Vec<(PathBuf, String, u64)>, Vec<String>) {
    let mut out = Vec::new();
    let mut dirs = Vec::new();
    for t in targets {
        let mut stack = vec![(dir.join(t), t.clone())];
        while let Some((p, rel)) = stack.pop() {
            let Ok(rd) = fs::read_dir(&p) else { continue };
            let mut items: Vec<_> = rd.flatten().collect();
            items.sort_by_key(|e| e.file_name());
            for e in items {
                let Ok(ft) = e.file_type() else { continue };
                let name = e.file_name().to_string_lossy().into_owned();
                let rel_child = format!("{rel}/{name}");
                if ft.is_dir() {
                    dirs.push(rel_child.clone());
                    stack.push((e.path(), rel_child));
                } else if ft.is_file() && name != "session.lock" {
                    let len = e.metadata().map(|m| m.len()).unwrap_or(0);
                    out.push((e.path(), rel_child, len));
                }
            }
        }
    }
    (out, dirs)
}

pub fn backups_dir(dir: &Path) -> PathBuf {
    dir.join("backups")
}

/// `<server>/backups/<level>-<YYYYMMDD-HHMMSS>.zip` (UTC) を作る。
/// `.zip.part` に書き、成功したら名前を変える。失敗・中止では `.part` を消す。
pub fn create_backup(
    dir: &Path,
    level: &str,
    stamp: &str,
    cancel: &AtomicBool,
    progress: &dyn Fn(Progress),
) -> Result<PathBuf, OpError> {
    let targets = backup_targets(dir, level);
    if targets.is_empty() {
        return Err(OpError::Failed(crate::i18n::tr_args(
            "wfile.world_folder_does_not",
            &[("level", (level).to_string())],
        )));
    }
    let (files, dirs) = collect_files(dir, &targets);
    let mut prog = Progress {
        total_files: files.len() as u64,
        total_bytes: files.iter().map(|f| f.2).sum(),
        ..Default::default()
    };
    let out_dir = backups_dir(dir);
    fs::create_dir_all(&out_dir).map_err(fail(&crate::t!("wfile.cannot_create_the_backups")))?;
    let final_path = unique_file(&out_dir, &format!("{level}-{stamp}"), "zip");
    let part = final_path.with_extension("zip.part");
    let result = write_zip(&part, &files, &targets, &dirs, cancel, progress, &mut prog);
    match result {
        Ok(()) => fs::rename(&part, &final_path)
            .map(|_| final_path.clone())
            .map_err(|e| {
                let _ = fs::remove_file(&part);
                OpError::Failed(crate::i18n::tr_args(
                    "wfile.cannot_rename",
                    &[("e", (e).to_string())],
                ))
            }),
        Err(e) => {
            let _ = fs::remove_file(&part);
            Err(e)
        }
    }
}

fn write_zip(
    part: &Path,
    files: &[(PathBuf, String, u64)],
    targets: &[String],
    dirs: &[String],
    cancel: &AtomicBool,
    progress: &dyn Fn(Progress),
    prog: &mut Progress,
) -> Result<(), OpError> {
    use zip::write::SimpleFileOptions;
    let f = fs::File::create(part).map_err(fail(&crate::t!("wfile.cannot_create_the_zip")))?;
    let mut zw = zip::ZipWriter::new(std::io::BufWriter::new(f));
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    // 空のフォルダも残すため、対象フォルダ自体を先に書く
    for t in targets.iter().chain(dirs) {
        zw.add_directory(format!("{t}/"), opts)
            .map_err(fail(&crate::t!("wfile.cannot_write_to_the")))?;
    }
    let mut buf = vec![0u8; 256 * 1024];
    progress(*prog);
    for (path, rel, len) in files {
        if cancel.load(Ordering::Relaxed) {
            return Err(OpError::Cancelled);
        }
        let mut src = match fs::File::open(path) {
            Ok(f) => f,
            // 起動中のサーバーが消したファイルは飛ばす
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                return Err(OpError::Failed(crate::i18n::tr_args(
                    "wfile.cannot_read",
                    &[("rel", (rel).to_string()), ("e", (e).to_string())],
                )));
            }
        };
        let o = opts.large_file(*len >= 0xFFFF_FFFF);
        zw.start_file(rel.as_str(), o)
            .map_err(fail(&crate::t!("wfile.cannot_write_to_the")))?;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(OpError::Cancelled);
            }
            let n = src.read(&mut buf).map_err(|e| {
                OpError::Failed(crate::i18n::tr_args(
                    "wfile.cannot_read",
                    &[("rel", (rel).to_string()), ("e", (e).to_string())],
                ))
            })?;
            if n == 0 {
                break;
            }
            zw.write_all(&buf[..n])
                .map_err(fail(&crate::t!("wfile.cannot_write_to_the")))?;
            prog.bytes += n as u64;
        }
        prog.files += 1;
        progress(*prog);
    }
    let w = zw
        .finish()
        .map_err(fail(&crate::t!("wfile.cannot_close_the_zip")))?;
    let f = w.into_inner().map_err(|e| OpError::Failed(e.to_string()))?;
    f.sync_all()
        .map_err(fail(&crate::t!("wfile.cannot_save_the_zip")))?;
    Ok(())
}

fn unique_file(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut p = dir.join(format!("{stem}.{ext}"));
    let mut i = 1;
    while p.exists() || p.with_extension(format!("{ext}.part")).exists() {
        p = dir.join(format!("{stem}-{i}.{ext}"));
        i += 1;
    }
    p
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupFile {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// `backups/*.zip` を新しい順に。
pub fn list_backups(dir: &Path) -> Vec<BackupFile> {
    let Ok(rd) = fs::read_dir(backups_dir(dir)) else {
        return Vec::new();
    };
    let mut v: Vec<BackupFile> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let md = e.metadata().ok()?;
            (md.is_file() && name.ends_with(".zip")).then(|| BackupFile {
                path: e.path(),
                name,
                size: md.len(),
                modified: md.modified().ok(),
            })
        })
        .collect();
    v.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| b.name.cmp(&a.name))
    });
    v
}

/// バックアップ 1 つを完全に削除する (`backups/` 内の .zip のみ)。
pub fn delete_backup(dir: &Path, path: &Path) -> Result<(), String> {
    let ok = path.parent() == Some(backups_dir(dir).as_path())
        && path.extension().is_some_and(|e| e == "zip");
    if !ok {
        return Err(crate::t!("wfile.not_a_zip_inside"));
    }
    fs::remove_file(path)
        .map_err(|e| crate::i18n::tr_args("wfile.cannot_delete", &[("e", (e).to_string())]))
}

// ---------- 復元 ----------

/// zip 内のパスが安全か (絶対パス・`..`・ドライブ指定を拒否) を確認し、
/// 正規化した相対パスを返す。
pub fn safe_rel(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.contains('\\') || name.contains('\0') {
        return None;
    }
    let p = Path::new(name);
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(s) if !s.to_string_lossy().contains(':') => out.push(s),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreReport {
    /// 退避した現在のフォルダ (退避先の名前)。
    pub moved_aside: Vec<String>,
    pub restored: Vec<String>,
}

/// `backup` の内容でワールドを置き換える。
///
/// 1. zip を検査 (危険なパスがあれば何もせず中止)
/// 2. サーバーフォルダ内の一時フォルダへ展開し、`<level>/level.dat` を確認
/// 3. 現在のフォルダを `<名前>.before-restore-<stamp>` へ改名 → 展開したフォルダを所定の場所へ改名
///
/// 3 の途中で失敗したら改名を元に戻す。現在のワールドは削除しない。
pub fn restore_backup(
    dir: &Path,
    level: &str,
    backup: &Path,
    stamp: &str,
    cancel: &AtomicBool,
    progress: &dyn Fn(Progress),
) -> Result<RestoreReport, OpError> {
    let allowed: Vec<String> = vec![
        level.to_string(),
        format!("{level}_nether"),
        format!("{level}_the_end"),
    ];
    let file = fs::File::open(backup).map_err(fail(&crate::t!("wfile.cannot_open_the_backup")))?;
    let mut zip =
        zip::ZipArchive::new(file).map_err(fail(&crate::t!("wfile.cannot_read_the_zip")))?;

    // 1. 検査
    let mut plan: Vec<(usize, PathBuf, bool)> = Vec::new();
    let mut tops: BTreeSet<String> = BTreeSet::new();
    let mut total = Progress::default();
    for i in 0..zip.len() {
        let e = zip
            .by_index_raw(i)
            .map_err(fail(&crate::t!("wfile.cannot_read_the_zip")))?;
        let name = e.name().map(|c| c.into_owned()).unwrap_or_default();
        let rel = safe_rel(&name).ok_or_else(|| {
            OpError::Failed(crate::i18n::tr_args(
                "wfile.cannot_restore_unsafe_path",
                &[("name", (name).to_string())],
            ))
        })?;
        let top = rel
            .components()
            .next()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .unwrap_or_default();
        if !allowed.contains(&top) {
            return Err(OpError::Failed(crate::i18n::tr_args(
                "wfile.cannot_restore_unexpected_fold",
                &[("top", (top).to_string())],
            )));
        }
        tops.insert(top);
        if !e.is_dir() {
            total.total_files += 1;
            total.total_bytes += e.size();
        }
        plan.push((i, rel, e.is_dir()));
    }
    if !plan
        .iter()
        .any(|(_, r, d)| !d && *r == Path::new(level).join("level.dat"))
    {
        return Err(OpError::Failed(crate::i18n::tr_args(
            "wfile.the_backup_has_no",
            &[("level", (level).to_string())],
        )));
    }

    // 2. 一時フォルダへ展開
    let tmp = dir.join(format!(".restore-tmp-{stamp}"));
    if tmp.exists() {
        return Err(OpError::Failed(crate::i18n::tr_args(
            "wfile.the_temporary_folder_already",
            &[("0", (tmp.display()).to_string())],
        )));
    }
    let cleanup = |tmp: &Path| {
        let _ = fs::remove_dir_all(tmp);
    };
    fs::create_dir(&tmp).map_err(fail(&crate::t!("wfile.cannot_create_the_temporary")))?;
    let mut extract = || -> Result<(), OpError> {
        let mut prog = total;
        prog.files = 0;
        prog.bytes = 0;
        let mut buf = vec![0u8; 256 * 1024];
        progress(prog);
        for (i, rel, is_dir) in &plan {
            if cancel.load(Ordering::Relaxed) {
                return Err(OpError::Cancelled);
            }
            let target = tmp.join(rel);
            if *is_dir {
                fs::create_dir_all(&target).map_err(fail(&crate::t!("wfile.cannot_extract")))?;
                continue;
            }
            if let Some(p) = target.parent() {
                fs::create_dir_all(p).map_err(fail(&crate::t!("wfile.cannot_extract")))?;
            }
            let mut e = zip
                .by_index(*i)
                .map_err(fail(&crate::t!("wfile.cannot_read_the_zip")))?;
            let mut out =
                fs::File::create(&target).map_err(fail(&crate::t!("wfile.cannot_extract")))?;
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err(OpError::Cancelled);
                }
                let n = e
                    .read(&mut buf)
                    .map_err(fail(&crate::t!("wfile.cannot_read_the_zip")))?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n])
                    .map_err(fail(&crate::t!("wfile.cannot_extract")))?;
                prog.bytes += n as u64;
            }
            prog.files += 1;
            progress(prog);
        }
        Ok(())
    };
    if let Err(e) = extract() {
        cleanup(&tmp);
        return Err(e);
    }
    if !tmp.join(level).join("level.dat").is_file() {
        cleanup(&tmp);
        return Err(OpError::Failed(crate::i18n::tr_args(
            "wfile.the_extracted_data_has",
            &[("level", (level).to_string())],
        )));
    }

    // 3. 入れ替え (ここからは中止しない)
    let report = swap_in(dir, &tmp, &allowed, &tops, stamp);
    cleanup(&tmp);
    report.map_err(OpError::Failed)
}

/// 現在のフォルダを退避して、展開済みのフォルダを所定の場所へ移す。失敗したら元に戻す。
pub fn swap_in(
    dir: &Path,
    tmp: &Path,
    allowed: &[String],
    extracted: &BTreeSet<String>,
    stamp: &str,
) -> Result<RestoreReport, String> {
    // (元の名前, 退避先の名前)
    let mut aside: Vec<(String, String)> = Vec::new();
    // 入れ替えた (名前)
    let mut placed: Vec<String> = Vec::new();

    let rollback = |aside: &[(String, String)], placed: &[String]| {
        for n in placed.iter().rev() {
            let _ = fs::rename(dir.join(n), tmp.join(n));
        }
        for (orig, moved) in aside.iter().rev() {
            let _ = fs::rename(dir.join(moved), dir.join(orig));
        }
    };

    for n in allowed {
        let cur = dir.join(n);
        if !cur.exists() {
            continue;
        }
        let mut moved = format!("{n}.before-restore-{stamp}");
        let mut i = 1;
        while dir.join(&moved).exists() {
            moved = format!("{n}.before-restore-{stamp}-{i}");
            i += 1;
        }
        if let Err(e) = fs::rename(&cur, dir.join(&moved)) {
            rollback(&aside, &placed);
            return Err(crate::i18n::tr_args(
                "wfile.cannot_move_aside_rolled",
                &[("n", (n).to_string()), ("e", (e).to_string())],
            ));
        }
        aside.push((n.clone(), moved));
    }
    for n in extracted {
        if let Err(e) = fs::rename(tmp.join(n), dir.join(n)) {
            rollback(&aside, &placed);
            return Err(crate::i18n::tr_args(
                "wfile.cannot_place_rolled_back",
                &[("n", (n).to_string()), ("e", (e).to_string())],
            ));
        }
        placed.push(n.clone());
    }
    Ok(RestoreReport {
        moved_aside: aside.into_iter().map(|(_, m)| m).collect(),
        restored: placed,
    })
}

// ---------- データパック ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Datapack {
    pub name: String,
    pub enabled: bool,
    pub is_dir: bool,
    pub description: Option<String>,
}

/// pack.mcmeta の `pack.description` (文字列またはテキストコンポーネント) を文字列にする。
pub fn description_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(a) => a.iter().map(description_text).collect(),
        serde_json::Value::Object(o) => {
            let mut s = o
                .get("text")
                .and_then(|t| t.as_str())
                .unwrap_or_default()
                .to_string();
            if let Some(extra) = o.get("extra") {
                s.push_str(&description_text(extra));
            }
            s
        }
        _ => String::new(),
    }
}

fn mcmeta_description(bytes: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let d = description_text(v.get("pack")?.get("description")?);
    let d = d.trim().to_string();
    (!d.is_empty()).then_some(d)
}

fn read_pack_description(path: &Path, is_dir: bool) -> Option<String> {
    if is_dir {
        let p = path.join("pack.mcmeta");
        if fs::metadata(&p).ok()?.len() > 1 << 20 {
            return None;
        }
        mcmeta_description(&fs::read(p).ok()?)
    } else {
        let f = fs::File::open(path).ok()?;
        let mut z = zip::ZipArchive::new(f).ok()?;
        let mut e = z.by_name("pack.mcmeta").ok()?;
        let mut buf = Vec::new();
        e.by_ref().take(1 << 20).read_to_end(&mut buf).ok()?;
        mcmeta_description(&buf)
    }
}

pub fn datapack_dirs(dir: &Path, level: &str) -> (PathBuf, PathBuf) {
    (
        dir.join(level).join("datapacks"),
        dir.join(level).join("datapacks.disabled"),
    )
}

/// 有効 (`datapacks/`) と無効 (`datapacks.disabled/`) のデータパックを名前順で返す。
pub fn list_datapacks(dir: &Path, level: &str) -> Vec<Datapack> {
    let (on, off) = datapack_dirs(dir, level);
    let mut v = Vec::new();
    for (d, enabled) in [(on, true), (off, false)] {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(name) = e.file_name().into_string() else {
                continue;
            };
            let p = e.path();
            let is_dir = p.is_dir();
            if !is_dir && !name.to_lowercase().ends_with(".zip") {
                continue;
            }
            v.push(Datapack {
                description: read_pack_description(&p, is_dir),
                name,
                enabled,
                is_dir,
            });
        }
    }
    v.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(b.enabled.cmp(&a.enabled))
    });
    v
}

/// データパックの有効/無効を、`datapacks` と `datapacks.disabled` の間の移動で切り替える。
pub fn toggle_datapack(dir: &Path, level: &str, pack: &Datapack) -> Result<(), String> {
    let (on, off) = datapack_dirs(dir, level);
    let (from, to) = if pack.enabled { (on, off) } else { (off, on) };
    let src = from.join(&pack.name);
    let dst = to.join(&pack.name);
    if !src.exists() {
        return Err(crate::i18n::tr_args(
            "wfile.not_found",
            &[("0", (pack.name).to_string())],
        ));
    }
    if dst.exists() {
        return Err(crate::i18n::tr_args(
            "wfile.a_with_the_same",
            &[("0", (pack.name).to_string())],
        ));
    }
    fs::create_dir_all(&to).map_err(|e| {
        crate::i18n::tr_args("wfile.cannot_create_the_folder", &[("e", (e).to_string())])
    })?;
    fs::rename(&src, &dst)
        .map_err(|e| crate::i18n::tr_args("wfile.cannot_move", &[("e", (e).to_string())]))
}
