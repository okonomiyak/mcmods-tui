//! `mcsrv.fs` (アドオン向けのフォルダ一覧と作成)。

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use mlua::{Lua, Table, Value};

/// 一覧に入れる件数の上限。
pub const MAX_ENTRIES: usize = 5000;
/// たどる深さの上限。
pub const MAX_DEPTH: usize = 16;

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    /// 指定したフォルダからの相対パス (区切りは `/`)。
    pub path: String,
    pub dir: bool,
    pub link: bool,
    pub size: u64,
    /// UNIX 時刻 (秒)。
    pub mtime: f64,
}

/// フォルダの中身。シンボリックリンクはたどらない。2 つ目は打ち切ったかどうか。
pub fn list(root: &Path, recursive: bool) -> std::io::Result<(Vec<Entry>, bool)> {
    let mut out = Vec::new();
    let mut truncated = false;
    let mut todo: Vec<(PathBuf, String, usize)> = vec![(root.to_path_buf(), String::new(), 1)];
    while let Some((dir, prefix, depth)) = todo.pop() {
        let read = match std::fs::read_dir(&dir) {
            Ok(r) => r,
            // 中のフォルダが読めないだけなら飛ばす
            Err(e) if prefix.is_empty() => return Err(e),
            Err(_) => continue,
        };
        let mut names: Vec<_> = read.flatten().map(|e| e.file_name()).collect();
        names.sort();
        for name in names {
            if out.len() >= MAX_ENTRIES {
                truncated = true;
                todo.clear();
                break;
            }
            let full = dir.join(&name);
            let Ok(meta) = std::fs::symlink_metadata(&full) else {
                continue;
            };
            let name = name.to_string_lossy().into_owned();
            let path = format!("{prefix}{name}");
            if recursive && meta.is_dir() {
                if depth < MAX_DEPTH {
                    todo.push((full, format!("{path}/"), depth + 1));
                } else {
                    truncated = true;
                }
            }
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0.0, |d| d.as_secs_f64());
            out.push(Entry {
                name,
                path,
                dir: meta.is_dir(),
                link: meta.file_type().is_symlink(),
                size: meta.len(),
                mtime,
            });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok((out, truncated))
}

fn absolute(path: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(path);
    if p.is_absolute() {
        Ok(p)
    } else {
        Err(crate::t!("addon.err.abs_path"))
    }
}

pub(crate) fn register(lua: &Lua, api: &Table) -> mlua::Result<()> {
    let fs = lua.create_table()?;
    fs.set(
        "list",
        lua.create_function(|lua, (path, opts): (String, Option<Table>)| {
            let recursive = opts
                .and_then(|o| o.get::<Option<bool>>("recursive").ok().flatten())
                .unwrap_or(false);
            let res = absolute(&path).and_then(|p| list(&p, recursive).map_err(|e| e.to_string()));
            let (entries, truncated) = match res {
                Ok(r) => r,
                Err(e) => return Ok((Value::Nil, Value::String(lua.create_string(e)?))),
            };
            let out = lua.create_table()?;
            for (i, e) in entries.into_iter().enumerate() {
                let t = lua.create_table()?;
                t.set("name", e.name)?;
                t.set("path", e.path)?;
                t.set("dir", e.dir)?;
                t.set("link", e.link)?;
                t.set("size", e.size)?;
                t.set("mtime", e.mtime)?;
                out.raw_set(i + 1, t)?;
            }
            out.set("truncated", truncated)?;
            Ok((Value::Table(out), Value::Boolean(truncated)))
        })?,
    )?;
    fs.set(
        "mkdir",
        lua.create_function(|lua, path: String| {
            let res =
                absolute(&path).and_then(|p| std::fs::create_dir_all(p).map_err(|e| e.to_string()));
            Ok(match res {
                Ok(()) => (true, Value::Nil),
                Err(e) => (false, Value::String(lua.create_string(e)?)),
            })
        })?,
    )?;
    api.set("fs", fs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_is_sorted_capped_and_does_not_follow_links() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("b/c")).unwrap();
        std::fs::write(t.path().join("b/c/x.js"), "12").unwrap();
        std::fs::write(t.path().join("a.js"), "").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(t.path(), t.path().join("loop")).unwrap();
        let (v, truncated) = list(t.path(), true).unwrap();
        let paths: Vec<&str> = v.iter().map(|e| e.path.as_str()).collect();
        #[cfg(unix)]
        assert_eq!(paths, ["a.js", "b", "b/c", "b/c/x.js", "loop"]);
        assert!(!truncated);
        assert_eq!(
            (v[3].name.as_str(), v[3].size, v[3].dir),
            ("x.js", 2, false)
        );
        assert_eq!(
            list(t.path(), false)
                .unwrap()
                .0
                .iter()
                .filter(|e| e.path.contains('/'))
                .count(),
            0
        );
        assert!(list(&t.path().join("none"), true).is_err());

        let mut deep = t.path().to_path_buf();
        for _ in 0..MAX_DEPTH + 2 {
            deep.push("d");
        }
        std::fs::create_dir_all(&deep).unwrap();
        assert!(list(t.path(), true).unwrap().1, "depth cap");

        let many = t.path().join("many");
        std::fs::create_dir(&many).unwrap();
        for i in 0..MAX_ENTRIES + 1 {
            std::fs::write(many.join(i.to_string()), "").unwrap();
        }
        let (v, truncated) = list(&many, false).unwrap();
        assert_eq!((v.len(), truncated), (MAX_ENTRIES, true));
    }
}
