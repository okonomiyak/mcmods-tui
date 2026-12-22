//! Lua による設定 (キー割り当てと表示言語)。
//!
//! 設定ファイルは信頼できるコードとして実行する (標準ライブラリも使える)。
//! サーバーのフォルダからは読み込まない。UI スレッドで動かし、1 回の実行に約 200ms の
//! 時間制限をかける (フックで打ち切る)。
//!
//! 方針:
//! - 実行時エラー (構文エラー含む) があっても起動する。エラーより前に適用された設定は
//!   そのまま残る (途中まで適用)。エラーは `file:line` つきでメッセージ行と `:messages` に出る。
//! - API の引数が不正 (未知のコンテキスト・アクション・キー表記) のときは、その 1 呼び出しを
//!   エラーとして記録して、スクリプトは続行する。

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Function, HookTriggers, Lua, RegistryKey, Value, VmState};

use crate::i18n::Lang;
use crate::keymap::{Keymap, Target, action_def, is_context, parse_seq};

/// 1 回の Lua 実行に与える時間。
pub const BUDGET: Duration = Duration::from_millis(200);

/// ハンドラから Shell へ頼む操作 (Lua の実行が終わってから順に実行する)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Send(String),
    Notify(String, bool),
    Action(String, Option<usize>),
    Tab(usize),
}

pub struct Shared {
    pub km: Keymap,
    pub lang: Lang,
    pub handlers: Vec<RegistryKey>,
    pub errors: Vec<String>,
    pub queue: Vec<Cmd>,
    pub sender_ok: bool,
    pub tabs: Vec<&'static str>,
    /// `mcsrv.set_option` の値。
    pub options: std::collections::HashMap<String, String>,
}

impl Shared {
    fn fresh() -> Self {
        Shared {
            km: Keymap::defaults(),
            lang: Lang::default(),
            handlers: Vec::new(),
            errors: Vec::new(),
            queue: Vec::new(),
            sender_ok: false,
            tabs: Vec::new(),
            options: Default::default(),
        }
    }
}

type Built = (Lua, Rc<RefCell<Shared>>, Rc<Cell<Option<Instant>>>);

pub struct LuaHost {
    lua: Lua,
    pub shared: Rc<RefCell<Shared>>,
    deadline: Rc<Cell<Option<Instant>>>,
    pub path: Option<PathBuf>,
    /// `--config` で明示されたか (無ければ警告する)。
    pub explicit: bool,
}

impl std::fmt::Debug for LuaHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LuaHost").field("path", &self.path).finish()
    }
}

/// 設定ファイルの既定の場所。サーバーのフォルダは見ない。
pub fn default_config_path(env: &dyn Fn(&str) -> Option<String>, windows: bool) -> Option<PathBuf> {
    let non_empty = |k: &str| env(k).filter(|v| !v.is_empty());
    let base = if windows {
        non_empty("APPDATA").map(PathBuf::from)
    } else {
        non_empty("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| non_empty("HOME").map(|h| PathBuf::from(h).join(".config")))
    }?;
    Some(base.join("mcsrv-tui").join("init.lua"))
}

pub fn system_config_path() -> Option<PathBuf> {
    default_config_path(&|k| std::env::var(k).ok(), cfg!(windows))
}

fn here(lua: &Lua) -> String {
    lua.inspect_stack(1, |d| {
        let src = d.source();
        let name = src.short_src.map(|s| s.to_string()).unwrap_or_default();
        match d.current_line() {
            Some(l) if !name.is_empty() => format!("{name}:{l}"),
            _ => name,
        }
    })
    .unwrap_or_default()
}

fn record(lua: &Lua, shared: &Rc<RefCell<Shared>>, msg: impl std::fmt::Display) {
    let h = here(lua);
    let text = if h.is_empty() {
        msg.to_string()
    } else {
        format!("{h}: {msg}")
    };
    shared.borrow_mut().errors.push(text);
}

/// mlua のエラーを `file:line: message` の 1 行にする。
pub fn short_error(e: &mlua::Error) -> String {
    let s = e.to_string();
    let first = s.lines().next().unwrap_or("").to_string();
    first
        .trim_start_matches("runtime error: ")
        .trim_start_matches("syntax error: ")
        .to_string()
}

impl LuaHost {
    pub fn new(path: Option<PathBuf>, explicit: bool) -> Self {
        let (lua, shared, deadline) = Self::build();
        LuaHost {
            lua,
            shared,
            deadline,
            path,
            explicit,
        }
    }

    fn build() -> Built {
        let lua = Lua::new();
        let shared = Rc::new(RefCell::new(Shared::fresh()));
        let deadline: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
        {
            let d = deadline.clone();
            let _ = lua.set_hook(
                HookTriggers::new().every_nth_instruction(1000),
                move |_, _| match d.get() {
                    Some(t) if Instant::now() > t => Err(mlua::Error::runtime(crate::t!(
                        "lua.err.budget",
                        ms = BUDGET.as_millis()
                    ))),
                    _ => Ok(VmState::Continue),
                },
            );
        }
        if let Err(e) = Self::register(&lua, &shared) {
            shared.borrow_mut().errors.push(format!("API: {e}"));
        }
        (lua, shared, deadline)
    }

    fn register(lua: &Lua, shared: &Rc<RefCell<Shared>>) -> mlua::Result<()> {
        let api = lua.create_table()?;

        // mcsrv.lang("en")
        let s = shared.clone();
        api.set(
            "lang",
            lua.create_function(move |lua, name: String| {
                let known = s.borrow().lang.is_known_lang(&name);
                if known {
                    s.borrow_mut().lang.name = name;
                    // 以降のエラー文も新しい言語で出す
                    crate::i18n::install(s.borrow().lang.clone());
                } else {
                    record(lua, &s, crate::t!("lua.err.lang", name = name));
                }
                Ok(())
            })?,
        )?;

        // mcsrv.strings({id = "text"})
        let s = shared.clone();
        api.set(
            "strings",
            lua.create_function(move |lua, t: mlua::Table| {
                for pair in t.pairs::<String, String>() {
                    match pair {
                        Ok((k, v)) => {
                            s.borrow_mut().lang.overrides.insert(k, v);
                        }
                        Err(e) => record(lua, &s, format!("strings: {e}")),
                    }
                }
                crate::i18n::install(s.borrow().lang.clone());
                Ok(())
            })?,
        )?;

        // mcsrv.define_lang("xx", {id = "text"})
        let s = shared.clone();
        api.set(
            "define_lang",
            lua.create_function(move |lua, (name, t): (String, mlua::Table)| {
                if name.is_empty() || matches!(name.as_str(), "ja" | "en") {
                    record(lua, &s, crate::t!("lua.err.define_lang", name = name));
                    return Ok(());
                }
                let mut m = std::collections::HashMap::new();
                for pair in t.pairs::<String, String>() {
                    match pair {
                        Ok((k, v)) => {
                            m.insert(k, v);
                        }
                        Err(e) => record(lua, &s, format!("define_lang: {e}")),
                    }
                }
                s.borrow_mut().lang.custom.insert(name, m);
                Ok(())
            })?,
        )?;

        // mcsrv.leader("<Space>")
        let s = shared.clone();
        api.set(
            "leader",
            lua.create_function(move |lua, k: String| {
                let cur = s.borrow().km.leader;
                match parse_seq(&k, cur) {
                    Ok(v) if v.len() == 1 => s.borrow_mut().km.set_leader(v[0]),
                    Ok(_) => record(lua, &s, crate::t!("lua.err.leader")),
                    Err(e) => record(lua, &s, e),
                }
                Ok(())
            })?,
        )?;

        // mcsrv.set_option("mclogs_api", "https://api.example.org")
        let s = shared.clone();
        api.set(
            "set_option",
            lua.create_function(move |lua, (name, value): (String, Value)| {
                let value = match (name.as_str(), value) {
                    // 真偽値の設定は "true" / "false" にして持つ
                    ("completion", Value::Boolean(b)) => b.to_string(),
                    (
                        "mclogs_api" | "modrinth_api" | "mcstatus_api" | "mcsrvstat_api" | "ip_api",
                        Value::String(v),
                    ) => v.to_string_lossy().to_string(),
                    _ => {
                        record(lua, &s, crate::t!("lua.err.option", name = name));
                        return Ok(());
                    }
                };
                s.borrow_mut().options.insert(name, value);
                Ok(())
            })?,
        )?;

        // mcsrv.keymap.{set,del,list}
        let km = lua.create_table()?;
        let s = shared.clone();
        km.set(
            "set",
            lua.create_function(move |lua, (ctx, lhs, rhs): (String, String, Value)| {
                let target = match rhs {
                    Value::String(a) => Target::Action(a.to_string_lossy().to_string()),
                    Value::Function(f) => {
                        // 先に書式を検査する (不正なら関数を登録しない)
                        if !is_context(&ctx) {
                            record(lua, &s, crate::t!("keymap.err.context", ctx = ctx));
                            return Ok(());
                        }
                        let leader = s.borrow().km.leader;
                        if let Err(e) = parse_seq(&lhs, leader) {
                            record(lua, &s, e);
                            return Ok(());
                        }
                        let key = lua.create_registry_value(f)?;
                        let mut sh = s.borrow_mut();
                        sh.handlers.push(key);
                        Target::Lua(sh.handlers.len() - 1)
                    }
                    other => {
                        record(
                            lua,
                            &s,
                            crate::t!("lua.err.set_rhs", got = other.type_name()),
                        );
                        return Ok(());
                    }
                };
                let r = s.borrow_mut().km.set(&ctx, &lhs, target);
                if let Err(e) = r {
                    record(lua, &s, e);
                }
                Ok(())
            })?,
        )?;
        let s = shared.clone();
        km.set(
            "del",
            lua.create_function(move |lua, (ctx, lhs): (String, String)| {
                let r = s.borrow_mut().km.del(&ctx, &lhs);
                match r {
                    Ok(b) => Ok(b),
                    Err(e) => {
                        record(lua, &s, e);
                        Ok(false)
                    }
                }
            })?,
        )?;
        let s = shared.clone();
        km.set(
            "list",
            lua.create_function(move |lua, ctx: String| {
                let out = lua.create_table()?;
                if !is_context(&ctx) {
                    record(lua, &s, crate::t!("keymap.err.context", ctx = ctx));
                    return Ok(out);
                }
                for (i, (seq, t)) in s.borrow().km.list(&ctx).into_iter().enumerate() {
                    let row = lua.create_table()?;
                    row.set("lhs", crate::keymap::notation_seq(&seq))?;
                    match t {
                        Target::Action(a) => row.set("action", a)?,
                        Target::Lua(_) => row.set("lua", true)?,
                    }
                    out.set(i + 1, row)?;
                }
                Ok(out)
            })?,
        )?;
        api.set("keymap", km)?;

        // 実行時 API (ハンドラの中で使う)
        let s = shared.clone();
        api.set(
            "send",
            lua.create_function(move |_, cmd: String| {
                let ok = s.borrow().sender_ok;
                if ok {
                    s.borrow_mut().queue.push(Cmd::Send(cmd));
                    Ok((true, None))
                } else {
                    let msg = crate::t!("server.no_way_to_send");
                    s.borrow_mut().queue.push(Cmd::Notify(msg.clone(), true));
                    Ok((false, Some(msg)))
                }
            })?,
        )?;
        let s = shared.clone();
        api.set(
            "notify",
            lua.create_function(move |_, (msg, level): (String, Option<String>)| {
                let err = level.as_deref() == Some("error");
                s.borrow_mut().queue.push(Cmd::Notify(msg, err));
                Ok(())
            })?,
        )?;
        let s = shared.clone();
        api.set(
            "action",
            lua.create_function(move |lua, (name, count): (String, Option<usize>)| {
                if action_def(&name).is_none() {
                    record(lua, &s, crate::t!("keymap.err.action", name = name));
                    return Ok(());
                }
                s.borrow_mut().queue.push(Cmd::Action(name, count));
                Ok(())
            })?,
        )?;
        let s = shared.clone();
        api.set(
            "tab",
            lua.create_function(move |lua, v: Value| {
                let tabs = s.borrow().tabs.clone();
                let idx = match &v {
                    Value::Integer(n) if *n >= 1 && (*n as usize) <= tabs.len() => {
                        Some(*n as usize - 1)
                    }
                    Value::Number(n) if *n >= 1.0 && (*n as usize) <= tabs.len() => {
                        Some(*n as usize - 1)
                    }
                    Value::String(n) => {
                        let n = n.to_string_lossy();
                        tabs.iter().position(|t| *t == n)
                    }
                    _ => None,
                };
                match idx {
                    Some(i) => s.borrow_mut().queue.push(Cmd::Tab(i)),
                    None => record(lua, &s, crate::t!("lua.err.tab")),
                }
                Ok(())
            })?,
        )?;

        lua.globals().set("mcsrv", api)?;
        Ok(())
    }

    fn arm(&self) {
        self.deadline.set(Some(Instant::now() + BUDGET));
    }

    fn disarm(&self) {
        self.deadline.set(None);
    }

    /// 設定ファイルを読んで実行する。エラーは `shared.errors` に溜まる。
    pub fn load_file(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        match std::fs::read_to_string(&path) {
            Ok(src) => self.run_source(&src, &chunk_name(&path)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if self.explicit {
                    self.shared
                        .borrow_mut()
                        .errors
                        .push(crate::t!("lua.err.not_found", path = path.display()));
                }
            }
            Err(e) => self
                .shared
                .borrow_mut()
                .errors
                .push(format!("{}: {e}", path.display())),
        }
    }

    pub fn run_source(&mut self, src: &str, name: &str) {
        self.arm();
        let r = self.lua.load(src).set_name(format!("@{name}")).exec();
        self.disarm();
        if let Err(e) = r {
            self.shared.borrow_mut().errors.push(short_error(&e));
        }
    }

    /// 登録済みの関数を呼ぶ。
    pub fn call(&mut self, id: usize, count: Option<usize>, tab: &str, selection: &[String]) {
        let f: Option<Function> = {
            let sh = self.shared.borrow();
            sh.handlers
                .get(id)
                .and_then(|k| self.lua.registry_value(k).ok())
        };
        let Some(f) = f else {
            return;
        };
        let ctx = match self.lua.create_table() {
            Ok(t) => t,
            Err(_) => return,
        };
        if let Some(c) = count {
            let _ = ctx.set("count", c);
        }
        let _ = ctx.set("tab", tab);
        if let Ok(sel) = self.lua.create_table() {
            for (i, s) in selection.iter().enumerate() {
                let _ = sel.set(i + 1, s.as_str());
            }
            let _ = ctx.set("selection", sel);
        }
        self.arm();
        let r = f.call::<()>(ctx);
        self.disarm();
        if let Err(e) = r {
            self.shared.borrow_mut().errors.push(short_error(&e));
        }
    }
}

fn chunk_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "init.lua".into())
}
