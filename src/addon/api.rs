//! Lua のアドオン API (`mcsrv.command` / `on` / `every` / `ui` / `server` / `http` / `exec` /
//! `store`) と、登録内容の管理。
//!
//! 登録には必ず持ち主があり、`owners[0]` は利用者の init.lua。アドオンの読み込みや
//! コールバックの実行中は `current` が持ち主を指すので、API は持ち主を引数に取らない。

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Function, Lua, RegistryKey, Table, Value};

use super::sanitize;
use crate::keymap::{Key, Target, parse_seq};
use crate::lua::{Cmd, Shared};

/// この回数続けて失敗したアドオンは、そのセッションの間は無効にする。
pub const MAX_FAILS: u32 = 5;
/// イベント・タイマーなどから `mcsrv.send` できる数 (`SEND_WINDOW` あたり)。
pub const SEND_LIMIT: usize = 10;
pub const SEND_WINDOW: Duration = Duration::from_secs(10);
/// アドオン 1 つが同時に待てる http / exec の数。
pub const MAX_INFLIGHT: usize = 8;
pub const MAX_BODY: usize = 1 << 20;
const MAX_STORE: usize = 1 << 20;
const MAX_LINES: usize = 5000;
const MAX_LINE_CHARS: usize = 2000;
const MAX_TABS: usize = 32;

pub const EVENTS: &[&str] = &[
    "ready",
    "server_start",
    "server_stop",
    "log_line",
    "player_join",
    "player_leave",
    "chat",
    "tab_change",
    "quit",
];

/// 組み込みのコマンド名 (アドオンは置き換えられない)。
pub const RESERVED: &[&str] = &[
    "q",
    "quit",
    "qa",
    "qall",
    "q!",
    "qa!",
    "quit!",
    "wq",
    "x",
    "xa",
    "wqa",
    "xit",
    "exit",
    "e",
    "e!",
    "edit",
    "reload",
    "refresh",
    "d",
    "delete",
    "update",
    "h",
    "help",
    "noh",
    "nohlsearch",
    "export",
    "filter",
    "sort",
    "tab",
    "tabn",
    "tabnext",
    "tabp",
    "tabprevious",
    "tabn",
    "tabnext",
    "tabfirst",
    "tabfir",
    "tabr",
    "tabrewind",
    "tabl",
    "tablast",
    "source",
    "so",
    "ping",
    "upload",
    "uploads",
    "mr",
    "keymaps",
    "messages",
    "mes",
    "w",
    "write",
    "start",
    "stop",
    "kill",
    "restart",
    "startcmd",
    "clear",
    "eula",
    "backup",
    "addon",
    "addons",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Loaded,
    Disabled,
    Failed,
    /// 失敗が続いたので、このセッションでは無効。
    AutoDisabled,
}

#[derive(Debug, Clone)]
pub struct Owner {
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    pub dir: PathBuf,
    pub state: State,
    pub error: Option<String>,
    fails: u32,
    sends: VecDeque<Instant>,
    send_warned: bool,
}

impl Owner {
    pub fn new(name: impl Into<String>, dir: PathBuf) -> Self {
        Owner {
            name: name.into(),
            version: String::new(),
            description: String::new(),
            author: String::new(),
            dir,
            state: State::Loaded,
            error: None,
            fails: 0,
            sends: VecDeque::new(),
            send_warned: false,
        }
    }
}

pub struct Command {
    pub owner: usize,
    pub name: String,
    pub desc: String,
    key: RegistryKey,
}

pub struct Handler {
    pub owner: usize,
    pub event: String,
    key: RegistryKey,
}

pub struct Timer {
    pub id: u64,
    pub owner: usize,
    pub secs: f64,
    pub repeat: bool,
    pub next: Instant,
    key: RegistryKey,
}

pub struct TabDef {
    pub reg: u64,
    pub owner: usize,
    pub id: String,
    pub title: String,
    pub hint: String,
    render: RegistryKey,
    on_key: Option<RegistryKey>,
}

struct Pending {
    owner: usize,
    key: RegistryKey,
}

#[derive(Debug, Clone, Copy)]
pub enum TabFn {
    Render,
    OnKey,
}

#[derive(Debug, Clone, Default)]
pub struct ItemSnap {
    pub name: String,
    pub version: String,
    pub file: String,
    pub enabled: bool,
    pub update: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ServerSnap {
    pub dir: String,
    pub kind: String,
    pub mc_version: Option<String>,
    pub port: Option<u16>,
    pub running: bool,
}

/// Lua を呼ぶ直前に Shell が更新する、読み取り用の情報。
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub server: Option<ServerSnap>,
    pub mods: Vec<ItemSnap>,
    pub plugins: Vec<ItemSnap>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpReq {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HttpRes {
    pub ok: bool,
    pub status: u16,
    pub body: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecRes {
    pub ok: bool,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct Registry {
    pub owners: Vec<Owner>,
    /// 実行中の Lua の持ち主 (0 = init.lua)。
    pub current: usize,
    /// イベント・タイマー・非同期の結果の中 (送信数を制限する)。
    pub limited: bool,
    pub offline: bool,
    /// init.lua の `exec` の作業フォルダ。
    pub config_dir: PathBuf,
    pub store_dir: Option<PathBuf>,
    pub snapshot: Snapshot,
    pub commands: Vec<Command>,
    pub events: Vec<Handler>,
    pub timers: Vec<Timer>,
    pub tabs: Vec<TabDef>,
    pending: HashMap<u64, Pending>,
    next_id: u64,
    /// 利用者が割り当てたキー。
    pub user_keys: BTreeSet<(String, String)>,
    /// アドオンが割り当てたキー: (持ち主, 文脈, キー列, 元の割り当て)。
    pub keys: Vec<(usize, String, Vec<Key>, Option<Target>)>,
    /// キーに割り当てた関数の持ち主。
    pub handler_owner: HashMap<usize, usize>,
}

impl Registry {
    pub fn new() -> Self {
        Registry {
            owners: vec![Owner::new("init.lua", PathBuf::new())],
            ..Default::default()
        }
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// 持ち主の登録をすべて取り除く (キーは呼び出し側が戻す)。
    fn drop_registrations(&mut self, owner: usize) {
        self.commands.retain(|c| c.owner != owner);
        self.events.retain(|c| c.owner != owner);
        self.timers.retain(|c| c.owner != owner);
        self.tabs.retain(|c| c.owner != owner);
        self.pending.retain(|_, p| p.owner != owner);
    }

    pub fn has_listener(&self, events: &[&str]) -> bool {
        self.events
            .iter()
            .any(|h| events.contains(&h.event.as_str()))
    }

    pub fn pending_owner(&self, id: u64) -> Option<usize> {
        self.pending.get(&id).map(|p| p.owner)
    }
}

/// 送信数の上限を超えていたら (アドオン名, この区間で最初の超過か)。
pub fn over_send_limit(reg: &mut Registry, owner: usize) -> Option<(String, bool)> {
    let o = reg.owners.get_mut(owner)?;
    let now = Instant::now();
    while o
        .sends
        .front()
        .is_some_and(|t| now.duration_since(*t) >= SEND_WINDOW)
    {
        o.sends.pop_front();
    }
    if o.sends.len() >= SEND_LIMIT {
        let first = !std::mem::replace(&mut o.send_warned, true);
        return Some((o.name.clone(), first));
    }
    o.send_warned = false;
    o.sends.push_back(now);
    None
}

/// 持ち主の登録を取り除き、割り当てたキーを元に戻す。
pub fn remove_owner(sh: &mut Shared, owner: usize) {
    let mut kept = Vec::new();
    for k in std::mem::take(&mut sh.reg.keys).into_iter().rev() {
        if k.0 == owner {
            sh.km.restore(&k.1, &k.2, k.3);
        } else {
            kept.push(k);
        }
    }
    kept.reverse();
    sh.reg.keys = kept;
    sh.reg.drop_registrations(owner);
}

/// 失敗を数える。上限に達したら無効にする。
pub fn note_result(sh: &mut Shared, owner: usize, result: Result<(), String>) {
    let Some(o) = sh.reg.owners.get_mut(owner) else {
        return;
    };
    match result {
        Ok(()) => o.fails = 0,
        Err(e) => {
            let e = sanitize(&e);
            let name = o.name.clone();
            o.error = Some(e.clone());
            o.fails += 1;
            let disable = owner != 0 && o.fails >= MAX_FAILS;
            sh.errors.push(format!("{name}: {e}"));
            if disable {
                if let Some(o) = sh.reg.owners.get_mut(owner) {
                    o.state = State::AutoDisabled;
                }
                remove_owner(sh, owner);
                sh.errors
                    .push(crate::t!("addon.auto_disabled", name = name, n = MAX_FAILS));
            }
        }
    }
}

// ---------- Lua ⇔ 値 ----------

fn json_of(v: &Value, depth: usize) -> mlua::Result<serde_json::Value> {
    use serde_json::Value as J;
    if depth > 32 {
        return Err(mlua::Error::runtime(crate::t!("addon.err.store_deep")));
    }
    Ok(match v {
        Value::Nil => J::Null,
        Value::Boolean(b) => J::Bool(*b),
        Value::Integer(n) => J::from(*n),
        Value::Number(n) => serde_json::Number::from_f64(*n).map_or(J::Null, J::Number),
        Value::String(s) => J::String(s.to_str()?.to_string()),
        Value::Table(t) => {
            let len = t.raw_len();
            let mut pairs = Vec::new();
            for p in t.pairs::<Value, Value>() {
                pairs.push(p?);
            }
            if len > 0 && pairs.len() == len {
                let mut a = Vec::with_capacity(len);
                for i in 1..=len {
                    a.push(json_of(&t.raw_get::<Value>(i)?, depth + 1)?);
                }
                J::Array(a)
            } else {
                let mut m = serde_json::Map::new();
                for (k, v) in pairs {
                    let k = match k {
                        Value::String(s) => s.to_str()?.to_string(),
                        Value::Integer(n) => n.to_string(),
                        other => {
                            return Err(mlua::Error::runtime(crate::t!(
                                "addon.err.store_type",
                                got = other.type_name()
                            )));
                        }
                    };
                    m.insert(k, json_of(&v, depth + 1)?);
                }
                J::Object(m)
            }
        }
        other => {
            return Err(mlua::Error::runtime(crate::t!(
                "addon.err.store_type",
                got = other.type_name()
            )));
        }
    })
}

fn lua_of(lua: &Lua, v: &serde_json::Value) -> mlua::Result<Value> {
    use serde_json::Value as J;
    Ok(match v {
        J::Null => Value::Nil,
        J::Bool(b) => Value::Boolean(*b),
        J::Number(n) => match n.as_i64() {
            Some(i) => Value::Integer(i),
            None => Value::Number(n.as_f64().unwrap_or(0.0)),
        },
        J::String(s) => Value::String(lua.create_string(s)?),
        J::Array(a) => {
            let t = lua.create_table()?;
            for (i, v) in a.iter().enumerate() {
                t.raw_set(i + 1, lua_of(lua, v)?)?;
            }
            Value::Table(t)
        }
        J::Object(m) => {
            let t = lua.create_table()?;
            for (k, v) in m {
                t.raw_set(k.as_str(), lua_of(lua, v)?)?;
            }
            Value::Table(t)
        }
    })
}

/// 画面に出す 1 行にする (制御文字を除き、長さを制限する)。
pub fn clean_line(s: &str) -> String {
    sanitize(s).chars().take(MAX_LINE_CHARS).collect()
}

fn clean_lines(t: &Table) -> mlua::Result<Vec<String>> {
    let mut v = Vec::new();
    for i in 1..=t.raw_len().min(MAX_LINES) {
        let s: String = match t.raw_get::<Value>(i)? {
            Value::String(s) => s.to_string_lossy().to_string(),
            Value::Integer(n) => n.to_string(),
            Value::Number(n) => n.to_string(),
            Value::Boolean(b) => b.to_string(),
            _ => String::new(),
        };
        v.extend(s.split('\n').map(clean_line));
    }
    v.truncate(MAX_LINES);
    Ok(v)
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Piece {
    pub text: String,
    pub fg: Option<String>,
    pub bold: bool,
}

pub fn parse_rows(t: &Table) -> mlua::Result<Vec<Vec<Piece>>> {
    let mut rows = Vec::new();
    for i in 1..=t.raw_len().min(MAX_LINES) {
        match t.raw_get::<Value>(i)? {
            Value::Table(spans) => {
                let mut row = Vec::new();
                for j in 1..=spans.raw_len().min(200) {
                    let p: Table = spans.raw_get(j)?;
                    let text: Option<String> = p.get(1).ok();
                    let text = text.or_else(|| p.get("text").ok()).unwrap_or_default();
                    row.push(Piece {
                        text: clean_line(&text),
                        fg: p.get("fg").ok(),
                        bold: p.get("bold").unwrap_or(false),
                    });
                }
                rows.push(row);
            }
            v => {
                let text = match v {
                    Value::String(s) => s.to_string_lossy().to_string(),
                    Value::Integer(n) => n.to_string(),
                    Value::Number(n) => n.to_string(),
                    _ => String::new(),
                };
                for l in text.split('\n') {
                    rows.push(vec![Piece {
                        text: clean_line(l),
                        ..Default::default()
                    }]);
                }
            }
        }
    }
    rows.truncate(MAX_LINES);
    Ok(rows)
}

// ---------- 呼び出し ----------

fn func(lua: &Lua, key: &RegistryKey) -> Option<Function> {
    lua.registry_value(key).ok()
}

/// 呼び出す関数と持ち主。
pub struct Call {
    pub owner: usize,
    pub f: Function,
}

pub fn command_call(lua: &Lua, sh: &Shared, name: &str) -> Option<Call> {
    let c = sh.reg.commands.iter().find(|c| c.name == name)?;
    Some(Call {
        owner: c.owner,
        f: func(lua, &c.key)?,
    })
}

pub fn event_calls(lua: &Lua, sh: &Shared, event: &str) -> Vec<Call> {
    sh.reg
        .events
        .iter()
        .filter(|h| h.event == event)
        .filter_map(|h| {
            Some(Call {
                owner: h.owner,
                f: func(lua, &h.key)?,
            })
        })
        .collect()
}

/// 期限の来たタイマー (繰り返しは次の時刻へ、1 回限りは削除)。
pub fn due_timers(lua: &Lua, sh: &mut Shared, now: Instant) -> Vec<Call> {
    let mut out = Vec::new();
    for t in &mut sh.reg.timers {
        if t.next <= now {
            if let Some(f) = func(lua, &t.key) {
                out.push(Call { owner: t.owner, f });
            }
            if t.repeat {
                t.next = now + Duration::from_secs_f64(t.secs);
            }
        }
    }
    sh.reg.timers.retain(|t| t.repeat || t.next > now);
    out
}

pub fn tab_call(lua: &Lua, sh: &Shared, reg: u64, which: TabFn) -> Option<Call> {
    let t = sh.reg.tabs.iter().find(|t| t.reg == reg)?;
    let key = match which {
        TabFn::Render => &t.render,
        TabFn::OnKey => t.on_key.as_ref()?,
    };
    Some(Call {
        owner: t.owner,
        f: func(lua, key)?,
    })
}

/// 非同期の結果・確認・入力の返り先 (無効になった持ち主の分は残っていない)。
pub fn take_pending(lua: &Lua, sh: &mut Shared, id: u64) -> Option<Call> {
    let p = sh.reg.pending.remove(&id)?;
    Some(Call {
        owner: p.owner,
        f: func(lua, &p.key)?,
    })
}

pub fn http_value(lua: &Lua, r: &HttpRes) -> mlua::Result<Value> {
    let t = lua.create_table()?;
    t.set("ok", r.ok)?;
    t.set("status", r.status)?;
    t.set("body", lua.create_string(&r.body)?)?;
    t.set("error", r.error.clone())?;
    Ok(Value::Table(t))
}

pub fn exec_value(lua: &Lua, r: &ExecRes) -> mlua::Result<Value> {
    let t = lua.create_table()?;
    t.set("ok", r.ok)?;
    t.set("code", r.code)?;
    t.set("stdout", lua.create_string(&r.stdout)?)?;
    t.set("stderr", lua.create_string(&r.stderr)?)?;
    t.set("error", r.error.clone())?;
    Ok(Value::Table(t))
}

fn items_value(lua: &Lua, items: &[ItemSnap]) -> mlua::Result<Table> {
    let out = lua.create_table()?;
    for (i, m) in items.iter().enumerate() {
        let t = lua.create_table()?;
        t.set("name", m.name.as_str())?;
        t.set("version", m.version.as_str())?;
        t.set("file", m.file.as_str())?;
        t.set("enabled", m.enabled)?;
        t.set("update", m.update.clone())?;
        out.set(i + 1, t)?;
    }
    Ok(out)
}

// ---------- 登録 ----------

fn err<T>(msg: String) -> mlua::Result<T> {
    Err(mlua::Error::runtime(msg))
}

fn store_path(sh: &Shared) -> Option<PathBuf> {
    let name = &sh.reg.owners.get(sh.reg.current)?.name;
    Some(
        sh.reg
            .store_dir
            .as_ref()?
            .join("addons-data")
            .join(format!("{name}.json")),
    )
}

fn load_store(p: &std::path::Path) -> mlua::Result<serde_json::Map<String, serde_json::Value>> {
    match std::fs::read(p) {
        Ok(b) => serde_json::from_slice(&b)
            .map_err(|e| mlua::Error::runtime(crate::t!("addon.err.store", e = e))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => err(crate::t!("addon.err.store", e = e)),
    }
}

/// 非同期処理の返り先を登録する。同時に待てる数を超えたら None。
fn pend(sh: &mut Shared, key: RegistryKey) -> Option<u64> {
    let owner = sh.reg.current;
    if sh.reg.pending.values().filter(|p| p.owner == owner).count() >= MAX_INFLIGHT {
        return None;
    }
    let id = sh.reg.id();
    sh.reg.pending.insert(id, Pending { owner, key });
    Some(id)
}

fn start_http(lua: &Lua, s: &Rc<RefCell<Shared>>, req: HttpReq, f: Function) -> mlua::Result<()> {
    let key = lua.create_registry_value(f)?;
    let mut sh = s.borrow_mut();
    let Some(id) = pend(&mut sh, key) else {
        return err(crate::t!("addon.err.inflight", n = MAX_INFLIGHT));
    };
    let lower = req.url.to_ascii_lowercase();
    let refused = if sh.reg.offline {
        Some(crate::t!("addon.err.offline"))
    } else if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        Some(crate::t!("addon.err.scheme"))
    } else {
        None
    };
    sh.queue.push(match refused {
        Some(e) => Cmd::HttpDone(
            id,
            HttpRes {
                error: Some(e),
                ..Default::default()
            },
        ),
        None => Cmd::Http(id, req),
    });
    Ok(())
}

fn timer(
    lua: &Lua,
    s: &Rc<RefCell<Shared>>,
    secs: f64,
    f: Function,
    repeat: bool,
) -> mlua::Result<Table> {
    if !(1.0..=1e7).contains(&secs) {
        return err(crate::t!("addon.err.interval"));
    }
    let key = lua.create_registry_value(f)?;
    let id = {
        let mut sh = s.borrow_mut();
        let id = sh.reg.id();
        let owner = sh.reg.current;
        sh.reg.timers.push(Timer {
            id,
            owner,
            secs,
            repeat,
            next: Instant::now() + Duration::from_secs_f64(secs),
            key,
        });
        id
    };
    let handle = lua.create_table()?;
    let s = s.clone();
    handle.set(
        "cancel",
        lua.create_function(move |_, _: mlua::MultiValue| {
            s.borrow_mut().reg.timers.retain(|t| t.id != id);
            Ok(())
        })?,
    )?;
    Ok(handle)
}

pub(crate) fn register(lua: &Lua, shared: &Rc<RefCell<Shared>>, api: &Table) -> mlua::Result<()> {
    let s = shared.clone();
    api.set(
        "command",
        lua.create_function(
            move |lua, (name, f, opts): (String, Function, Option<Table>)| {
                if !super::valid_name(&name) || name.chars().all(|c| c.is_ascii_digit()) {
                    return err(crate::t!(
                        "addon.err.command_name",
                        name = clean_line(&name)
                    ));
                }
                if RESERVED.contains(&name.as_str()) {
                    return err(crate::t!("addon.err.command_builtin", name = name));
                }
                let desc: String = opts
                    .and_then(|o| o.get::<Option<String>>("desc").ok().flatten())
                    .unwrap_or_default();
                let key = lua.create_registry_value(f)?;
                let mut sh = s.borrow_mut();
                let owner = sh.reg.current;
                if let Some(c) = sh.reg.commands.iter().find(|c| c.name == name)
                    && c.owner != owner
                {
                    let other = sh.reg.owners[c.owner].name.clone();
                    let me = sh.reg.owners[owner].name.clone();
                    sh.errors.push(crate::t!(
                        "addon.warn.command_taken",
                        name = name,
                        addon = me,
                        other = other
                    ));
                    return Ok(());
                }
                sh.reg.commands.retain(|c| c.name != name);
                sh.reg.commands.push(Command {
                    owner,
                    name,
                    desc: clean_line(&desc),
                    key,
                });
                Ok(())
            },
        )?,
    )?;

    let s = shared.clone();
    api.set(
        "on",
        lua.create_function(move |lua, (event, f): (String, Function)| {
            if !EVENTS.contains(&event.as_str()) {
                return err(crate::t!("addon.err.event", event = clean_line(&event)));
            }
            let key = lua.create_registry_value(f)?;
            let mut sh = s.borrow_mut();
            let owner = sh.reg.current;
            sh.reg.events.push(Handler { owner, event, key });
            Ok(())
        })?,
    )?;

    let s = shared.clone();
    api.set(
        "every",
        lua.create_function(move |lua, (secs, f): (f64, Function)| timer(lua, &s, secs, f, true))?,
    )?;
    let s = shared.clone();
    api.set(
        "after",
        lua.create_function(move |lua, (secs, f): (f64, Function)| timer(lua, &s, secs, f, false))?,
    )?;

    // ui
    let ui = lua.create_table()?;
    let s = shared.clone();
    ui.set(
        "tab",
        lua.create_function(move |lua, spec: Table| {
            let id: String = spec.get("id")?;
            if !super::valid_name(&id) {
                return err(crate::t!("addon.err.tab_id", id = clean_line(&id)));
            }
            let title: String = spec.get::<Option<String>>("title")?.unwrap_or(id.clone());
            let hint: String = spec.get::<Option<String>>("hint")?.unwrap_or_default();
            let render: Function = spec.get("render")?;
            let on_key: Option<Function> = spec.get("on_key")?;
            let render = lua.create_registry_value(render)?;
            let on_key = on_key.map(|f| lua.create_registry_value(f)).transpose()?;
            let reg = {
                let mut sh = s.borrow_mut();
                let owner = sh.reg.current;
                sh.reg.tabs.retain(|t| !(t.owner == owner && t.id == id));
                if sh.reg.tabs.len() >= MAX_TABS {
                    return err(crate::t!("addon.err.too_many_tabs"));
                }
                let reg = sh.reg.id();
                sh.reg.tabs.push(TabDef {
                    reg,
                    owner,
                    id,
                    title: clean_line(&title).chars().take(24).collect(),
                    hint: clean_line(&hint),
                    render,
                    on_key,
                });
                reg
            };
            let handle = lua.create_table()?;
            let s = s.clone();
            let s2 = s.clone();
            handle.set(
                "refresh",
                lua.create_function(move |_, _: mlua::MultiValue| {
                    s.borrow_mut().queue.push(Cmd::Refresh(reg));
                    Ok(())
                })?,
            )?;

            handle.set(
                "select",
                lua.create_function(move |_, args: mlua::MultiValue| {
                    // tab:select(n) と tab.select(n) のどちらでもよい
                    let n = args.iter().find_map(|v| match v {
                        Value::Integer(n) => Some(*n),
                        Value::Number(n) => Some(*n as i64),
                        _ => None,
                    });
                    if let Some(n) = n {
                        let row = usize::try_from(n.saturating_sub(1)).unwrap_or(0);
                        s2.borrow_mut().queue.push(Cmd::Select(reg, row));
                    }
                    Ok(())
                })?,
            )?;
            Ok(handle)
        })?,
    )?;
    let s = shared.clone();
    ui.set(
        "edit",
        lua.create_function(
            move |lua, (path, a, b): (String, Value, Option<Function>)| {
                // edit(path, fn) と edit(path, {line=n}, fn)
                let (line, f) = match a {
                    Value::Function(f) => (None, Some(f)),
                    Value::Table(t) => (t.get::<Option<usize>>("line")?, b),
                    _ => (None, b),
                };
                let path = PathBuf::from(path);
                if !path.is_absolute() {
                    return err(crate::t!("addon.err.abs_path"));
                }
                if s.borrow().reg.limited {
                    return err(crate::t!("addon.err.edit_context"));
                }
                let f = match f {
                    Some(f) => f,
                    None => lua.create_function(|_, _: mlua::MultiValue| Ok(()))?,
                };
                let key = lua.create_registry_value(f)?;
                let mut sh = s.borrow_mut();
                let Some(id) = pend(&mut sh, key) else {
                    return err(crate::t!("addon.err.inflight", n = MAX_INFLIGHT));
                };
                sh.queue.push(Cmd::Edit(id, path, line.filter(|n| *n > 0)));
                Ok(())
            },
        )?,
    )?;
    let s = shared.clone();
    ui.set(
        "popup",
        lua.create_function(move |_, (lines, opts): (Table, Option<Table>)| {
            let title = opts
                .and_then(|o| o.get::<Option<String>>("title").ok().flatten())
                .unwrap_or_default();
            let lines = clean_lines(&lines)?;
            s.borrow_mut()
                .queue
                .push(Cmd::Popup(clean_line(&title), lines));
            Ok(())
        })?,
    )?;
    for (name, is_input) in [("confirm", false), ("input", true)] {
        let s = shared.clone();
        ui.set(
            name,
            lua.create_function(move |lua, (msg, f): (String, Function)| {
                let key = lua.create_registry_value(f)?;
                let mut sh = s.borrow_mut();
                let Some(id) = pend(&mut sh, key) else {
                    return err(crate::t!("addon.err.inflight", n = MAX_INFLIGHT));
                };
                let msg = clean_line(&msg);
                sh.queue.push(if is_input {
                    Cmd::Input(id, msg)
                } else {
                    Cmd::Confirm(id, msg)
                });
                Ok(())
            })?,
        )?;
    }
    api.set("ui", ui)?;

    // server (読み取り専用の写し)
    let server = lua.create_table()?;
    let s = shared.clone();
    server.set(
        "info",
        lua.create_function(move |lua, ()| {
            let Some(i) = s.borrow().reg.snapshot.server.clone() else {
                return Ok(Value::Nil);
            };
            let t = lua.create_table()?;
            t.set("dir", i.dir)?;
            t.set("type", i.kind)?;
            t.set("mc_version", i.mc_version)?;
            t.set("port", i.port)?;
            t.set("running", i.running)?;
            Ok(Value::Table(t))
        })?,
    )?;
    let s = shared.clone();
    server.set(
        "mods",
        lua.create_function(move |lua, ()| {
            let v = s.borrow().reg.snapshot.mods.clone();
            items_value(lua, &v)
        })?,
    )?;
    let s = shared.clone();
    server.set(
        "plugins",
        lua.create_function(move |lua, ()| {
            let v = s.borrow().reg.snapshot.plugins.clone();
            items_value(lua, &v)
        })?,
    )?;
    api.set("server", server)?;

    // http
    let http = lua.create_table()?;
    let s = shared.clone();
    http.set(
        "get",
        lua.create_function(move |lua, (url, f): (String, Function)| {
            let req = HttpReq {
                method: "GET".into(),
                url,
                headers: Vec::new(),
                body: None,
            };
            start_http(lua, &s, req, f)
        })?,
    )?;
    let s = shared.clone();
    http.set(
        "request",
        lua.create_function(move |lua, (spec, f): (Table, Function)| {
            let mut headers = Vec::new();
            if let Some(h) = spec.get::<Option<Table>>("headers")? {
                for p in h.pairs::<String, String>() {
                    headers.push(p?);
                }
            }
            let req = HttpReq {
                method: spec
                    .get::<Option<String>>("method")?
                    .unwrap_or_else(|| "GET".into())
                    .to_ascii_uppercase(),
                url: spec.get("url")?,
                headers,
                body: spec.get("body")?,
            };
            start_http(lua, &s, req, f)
        })?,
    )?;
    api.set("http", http)?;

    let s = shared.clone();
    api.set(
        "exec",
        lua.create_function(move |lua, (argv, f): (Table, Function)| {
            let mut v = Vec::new();
            for i in 1..=argv.raw_len() {
                v.push(argv.raw_get::<String>(i)?);
            }
            if v.first().is_none_or(|p| p.is_empty()) {
                return err(crate::t!("addon.err.argv"));
            }
            let key = lua.create_registry_value(f)?;
            let mut sh = s.borrow_mut();
            let Some(id) = pend(&mut sh, key) else {
                return err(crate::t!("addon.err.inflight", n = MAX_INFLIGHT));
            };
            sh.queue.push(Cmd::Exec(id, v));
            Ok(())
        })?,
    )?;

    super::fs::register(lua, api)?;

    // store
    let store = lua.create_table()?;
    let s = shared.clone();
    store.set(
        "get",
        lua.create_function(move |lua, k: String| {
            let Some(p) = store_path(&s.borrow()) else {
                return Ok(Value::Nil);
            };
            match load_store(&p)?.get(&k) {
                Some(v) => lua_of(lua, v),
                None => Ok(Value::Nil),
            }
        })?,
    )?;
    let s = shared.clone();
    store.set(
        "set",
        lua.create_function(move |_, (k, v): (String, Value)| {
            let Some(p) = store_path(&s.borrow()) else {
                return Ok(false);
            };
            let mut m = load_store(&p)?;
            if v.is_nil() {
                m.remove(&k);
            } else {
                m.insert(k, json_of(&v, 0)?);
            }
            let body = serde_json::to_vec(&m)
                .map_err(|e| mlua::Error::runtime(crate::t!("addon.err.store", e = e)))?;
            if body.len() > MAX_STORE {
                return err(crate::t!("addon.err.store_big"));
            }
            super::write_atomic(&p, &body)
                .map_err(|e| mlua::Error::runtime(crate::t!("addon.err.store", e = e)))?;
            Ok(true)
        })?,
    )?;
    api.set("store", store)?;
    Ok(())
}

/// アドオンからのキー割り当てを調べる。割り当ててよければ元の割り当てを返す。
/// 利用者や他のアドオンのキーなら、警告を残して None。
pub fn claim_key(sh: &mut Shared, ctx: &str, lhs: &str) -> Option<Option<Target>> {
    let me = sh.reg.current;
    let Ok(seq) = parse_seq(lhs, sh.km.leader) else {
        // 書式エラーは割り当て側で報告する
        return Some(None);
    };
    let name = sh.reg.owners[me].name.clone();
    let note = crate::keymap::notation_seq(&seq);
    if sh.reg.user_keys.contains(&(ctx.to_string(), note.clone())) {
        sh.errors.push(crate::t!(
            "addon.warn.key_user",
            addon = name,
            key = note,
            ctx = ctx
        ));
        return None;
    }
    if let Some(k) = sh
        .reg
        .keys
        .iter()
        .find(|k| k.0 != me && k.1 == ctx && k.2 == seq)
    {
        let other = sh.reg.owners[k.0].name.clone();
        sh.errors.push(crate::t!(
            "addon.warn.key_taken",
            addon = name,
            key = note,
            ctx = ctx,
            other = other
        ));
        return None;
    }
    Some(sh.km.get_exact(ctx, &seq))
}

/// 割り当て・解除のあとに持ち主を記録する。
pub fn claimed(sh: &mut Shared, ctx: &str, lhs: &str, prev: Option<Target>) {
    let Ok(seq) = parse_seq(lhs, sh.km.leader) else {
        return;
    };
    let me = sh.reg.current;
    if me == 0 {
        sh.reg
            .user_keys
            .insert((ctx.to_string(), crate::keymap::notation_seq(&seq)));
        sh.reg.keys.retain(|k| !(k.1 == ctx && k.2 == seq));
    } else if !sh
        .reg
        .keys
        .iter()
        .any(|k| k.0 == me && k.1 == ctx && k.2 == seq)
    {
        sh.reg.keys.push((me, ctx.to_string(), seq, prev));
    }
}
