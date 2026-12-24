//! アドオン: 配置・マニフェスト・有効状態・保存領域・テンプレート・ログ追従。
//!
//! アドオンは利用者の設定フォルダ (`…/mcsrv-tui/addons/<name>/`) だけから読む。
//! サーバーのフォルダやカレントディレクトリは見ない。Lua との接続は `api` と `shell::addons`。

pub mod api;
pub mod cli;
pub mod fs;
pub mod install;
pub mod io;
pub mod logevent;

use std::collections::BTreeSet;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub use logevent::sanitize;

pub const MANIFEST: &str = "addon.toml";
pub const ENTRY: &str = "init.lua";

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    pub min_version: Option<String>,
}

/// 名前は `[a-z0-9_-]` のみ (パスの一部は使えない)。
pub fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && n.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn version_parts(v: &str) -> Option<Vec<u64>> {
    let core = v.trim().split(['-', '+']).next()?;
    let mut p = core
        .split('.')
        .map(|s| s.parse().ok())
        .collect::<Option<Vec<u64>>>()?;
    p.resize(p.len().max(3), 0);
    Some(p)
}

/// アドオンのフォルダからマニフェストを読んで検査する。
pub fn read_manifest(dir: &Path) -> Result<Manifest, String> {
    let folder = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !valid_name(&folder) {
        return Err(crate::t!("addon.err.name", name = folder));
    }
    let text = std::fs::read_to_string(dir.join(MANIFEST))
        .map_err(|e| crate::t!("addon.err.manifest", e = e))?;
    let m = parse_manifest(&text)?;
    if m.name != folder {
        return Err(crate::t!(
            "addon.err.name_mismatch",
            name = sanitize(&m.name),
            folder = folder
        ));
    }
    Ok(m)
}

/// `addon.toml` の中身を読む (`min_version` も調べる)。
pub fn parse_manifest(text: &str) -> Result<Manifest, String> {
    let m: Manifest = toml::from_str(text).map_err(|e| {
        let first = e.to_string();
        crate::t!(
            "addon.err.manifest",
            e = sanitize(first.lines().next().unwrap_or(""))
        )
    })?;
    if let Some(min) = &m.min_version {
        let have = env!("CARGO_PKG_VERSION");
        match (version_parts(min), version_parts(have)) {
            (Some(need), Some(cur)) if need > cur => {
                return Err(crate::t!(
                    "addon.err.min_version",
                    need = sanitize(min),
                    have = have
                ));
            }
            (None, _) => return Err(crate::t!("addon.err.bad_min_version", v = sanitize(min))),
            _ => {}
        }
    }
    Ok(m)
}

/// アドオンのフォルダ (名前順)。隠しフォルダとファイルは無視する。
pub fn discover(addons_dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(addons_dir) else {
        return Vec::new();
    };
    let mut v: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .filter(|(n, _)| !n.starts_with('.'))
        .collect();
    v.sort();
    v
}

/// 既定のアドオンの場所 (利用者の設定フォルダの下)。相対パスになる場合は使わない
/// (カレントディレクトリから読み込んでしまうため)。
pub fn default_addons_dir(env: &dyn Fn(&str) -> Option<String>, windows: bool) -> Option<PathBuf> {
    let p = crate::lua::default_config_path(env, windows)?;
    let d = p.parent()?.join("addons");
    d.is_absolute().then_some(d)
}

pub fn default_state_dir(env: &dyn Fn(&str) -> Option<String>, windows: bool) -> Option<PathBuf> {
    let p = crate::mclogs::default_state_path(env, windows)?;
    let d = p.parent()?.to_path_buf();
    d.is_absolute().then_some(d)
}

// ---------- 有効・無効 ----------

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct StateFile {
    #[serde(default)]
    disabled: BTreeSet<String>,
}

pub fn load_disabled(state_dir: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(state_dir.join("addons.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<StateFile>(&s).ok())
        .map(|s| s.disabled)
        .unwrap_or_default()
}

pub fn save_disabled(state_dir: &Path, disabled: &BTreeSet<String>) -> std::io::Result<()> {
    let body = serde_json::to_vec_pretty(&StateFile {
        disabled: disabled.clone(),
    })?;
    write_atomic(&state_dir.join("addons.json"), &body)
}

/// 一時ファイルに書いてから置き換える (Unix では 0600)。
pub fn write_atomic(path: &Path, body: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let r = o.open(&tmp).and_then(|mut f| {
        f.write_all(body)?;
        f.sync_all()
    });
    let r = r.and_then(|_| std::fs::rename(&tmp, path));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

// ---------- テンプレート ----------

const TEMPLATE_LUA: &str = r#"-- @NAME@: mcsrv-tui のアドオン。
-- 信頼できるコードとして実行されます (ファイルやプログラムも自由に扱えます)。
-- API の一覧は docs/addons.md を見てください。

-- コマンド: `:@NAME@ [名前]`
mcsrv.command("@NAME@", function(args)
  local who = args ~= "" and args or "world"
  mcsrv.ui.popup({ "Hello, " .. who .. "!" }, { title = mcsrv.addon.name })
end, { desc = "挨拶を表示する" })

-- イベント: 参加を数える
local joins = mcsrv.store.get("joins") or 0
local tab

mcsrv.on("player_join", function(e)
  joins = joins + 1
  mcsrv.store.set("joins", joins)
  mcsrv.notify(e.name .. " が参加しました")
  tab:refresh()
end)

-- タブ
tab = mcsrv.ui.tab({
  id = "main",
  title = "@NAME@",
  hint = "r: 更新",
  render = function(ctx)
    local info = mcsrv.server.info() or {}
    return {
      { { text = "@NAME@", fg = "yellow", bold = true } },
      "",
      "サーバー: " .. tostring(info.type or "-") .. " " .. tostring(info.mc_version or ""),
      "参加した回数: " .. joins,
    }
  end,
  on_key = function(key)
    if key == "r" then tab:refresh() end
  end,
})
"#;

/// `addons_dir/<name>/` にひな形を作る。既にあれば何もしない。
pub fn create_template(addons_dir: &Path, name: &str) -> Result<PathBuf, String> {
    if !valid_name(name) {
        return Err(crate::t!("addon.err.name", name = sanitize(name)));
    }
    let dir = addons_dir.join(name);
    std::fs::create_dir_all(addons_dir).map_err(|e| crate::t!("addon.err.create", e = e))?;
    std::fs::create_dir(&dir).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            crate::t!("addon.err.exists", path = dir.display())
        } else {
            crate::t!("addon.err.create", e = e)
        }
    })?;
    let manifest = format!(
        "name = \"{name}\"\nversion = \"0.1.0\"\ndescription = \"\"\nauthor = \"\"\n# min_version = \"{}\"\n",
        env!("CARGO_PKG_VERSION")
    );
    std::fs::write(dir.join(MANIFEST), manifest)
        .and_then(|_| std::fs::write(dir.join(ENTRY), TEMPLATE_LUA.replace("@NAME@", name)))
        .map_err(|e| crate::t!("addon.err.create", e = e))?;
    Ok(dir)
}

// ---------- latest.log の追従 ----------

/// 1 回に読む最大バイト数。
const TAIL_CHUNK: u64 = 512 * 1024;
const PARTIAL_CAP: usize = 64 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tail {
    present: bool,
    offset: u64,
    ino: u64,
    /// 先頭の数十バイト (同じ inode で作り直されたことに気づくため)。
    head: Vec<u8>,
    partial: Vec<u8>,
}

fn ino_of(md: &std::fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        md.ino()
    }
    #[cfg(not(unix))]
    {
        let _ = md;
        0
    }
}

fn read_head(f: &mut std::fs::File) -> Vec<u8> {
    let mut h = Vec::new();
    let _ = f.seek(SeekFrom::Start(0));
    let _ = Read::by_ref(f).take(64).read_to_end(&mut h);
    h
}

impl Tail {
    /// いまの末尾から始める (これより前の行は渡さない)。
    pub fn at_end(path: &Path) -> Tail {
        let Ok(mut f) = std::fs::File::open(path) else {
            return Tail::default();
        };
        let Ok(md) = f.metadata() else {
            return Tail::default();
        };
        Tail {
            present: true,
            offset: md.len(),
            ino: ino_of(&md),
            head: read_head(&mut f),
            partial: Vec::new(),
        }
    }

    /// 追記された完成した行を返す。作り直されていたら先頭から読む。
    pub fn poll(mut self, path: &Path) -> (Tail, Vec<String>) {
        let Ok(mut f) = std::fs::File::open(path) else {
            return (self, Vec::new());
        };
        let Ok(md) = f.metadata() else {
            return (self, Vec::new());
        };
        let head = read_head(&mut f);
        let same = self.present
            && self.ino == ino_of(&md)
            && md.len() >= self.offset
            && head.starts_with(&self.head[..self.head.len().min(self.offset as usize)]);
        if !same {
            self.offset = 0;
            self.partial.clear();
        }
        self.present = true;
        self.ino = ino_of(&md);
        self.head = head;
        let mut buf = std::mem::take(&mut self.partial);
        if f.seek(SeekFrom::Start(self.offset)).is_err() {
            self.partial = buf;
            return (self, Vec::new());
        }
        let n = f.take(TAIL_CHUNK).read_to_end(&mut buf).unwrap_or(0);
        self.offset += n as u64;
        let mut lines = Vec::new();
        let mut it = buf.split(|b| *b == b'\n').peekable();
        while let Some(seg) = it.next() {
            if it.peek().is_none() {
                if seg.len() <= PARTIAL_CAP {
                    self.partial = seg.to_vec();
                }
            } else {
                lines.push(
                    String::from_utf8_lossy(seg)
                        .trim_end_matches('\r')
                        .to_string(),
                );
            }
        }
        (self, lines)
    }
}
