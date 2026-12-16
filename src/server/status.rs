//! 外部からの疎通確認 (公開 API: mcstatus.io / mcsrvstat.us) とローカルの Server List Ping。
//!
//! 外部 API にはサーバーのアドレス (公開 IP またはホスト名とポート) が送られる。
//! 実行は `:ping` かキー操作のときだけ。自動・定期実行はしない。

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

pub const MCSTATUS_BASE: &str = "https://api.mcstatus.io";
pub const MCSRVSTAT_BASE: &str = "https://api.mcsrvstat.us";
pub const IP_BASE: &str = "https://api.ipify.org";
pub const DEFAULT_PORT: u16 = 25565;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Api {
    #[default]
    Mcstatus,
    Mcsrvstat,
}

impl Api {
    pub fn parse(s: Option<&str>) -> Api {
        match s.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("mcsrvstat" | "mcsrvstat.us") => Api::Mcsrvstat,
            _ => Api::Mcstatus,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Api::Mcstatus => "mcstatus.io",
            Api::Mcsrvstat => "mcsrvstat.us",
        }
    }

    pub fn default_base(self) -> &'static str {
        match self {
            Api::Mcstatus => MCSTATUS_BASE,
            Api::Mcsrvstat => MCSRVSTAT_BASE,
        }
    }

    /// 問い合わせ URL。
    pub fn url(self, base: &str, target: &Target) -> String {
        let base = base.trim_end_matches('/');
        match self {
            Api::Mcstatus => format!("{base}/v2/status/java/{}", target.query()),
            Api::Mcsrvstat => format!("{base}/3/{}", target.query()),
        }
    }
}

/// アドレスの出どころ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddrSource {
    /// `:ping <addr>`
    Typed,
    /// `public_address`
    Config,
    /// 公開 IP + server-port の自動判定
    Auto,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub port: Option<u16>,
}

impl Target {
    /// URL に入れる `host` / `host:port` (IPv6 は角括弧)。
    pub fn query(&self) -> String {
        let h = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        match self.port {
            Some(p) => format!("{h}:{p}"),
            None => h,
        }
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.query())
    }
}

/// `host` / `host:port` / `[v6]:port` / 括弧なしの IPv6 を読む。
pub fn parse_address(s: &str) -> Option<Target> {
    let s = s.trim();
    if s.is_empty() || s.contains(char::is_whitespace) || s.contains('/') {
        return None;
    }
    if let Some(rest) = s.strip_prefix('[') {
        let (h, tail) = rest.split_once(']')?;
        let port = match tail.strip_prefix(':') {
            Some(p) => Some(p.parse::<u16>().ok().filter(|p| *p > 0)?),
            None if tail.is_empty() => None,
            None => return None,
        };
        return (!h.is_empty()).then(|| Target {
            host: h.to_string(),
            port,
        });
    }
    if s.matches(':').count() > 1 {
        // 括弧なしの IPv6 はアドレスだけとみなす
        return s.parse::<std::net::Ipv6Addr>().ok().map(|_| Target {
            host: s.to_string(),
            port: None,
        });
    }
    match s.split_once(':') {
        Some((h, p)) => {
            let port = p.parse::<u16>().ok().filter(|p| *p > 0)?;
            (!h.is_empty()).then(|| Target {
                host: h.to_string(),
                port: Some(port),
            })
        }
        None => Some(Target {
            host: s.to_string(),
            port: None,
        }),
    }
}

// ---------- 外部 API の応答 ----------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Remote {
    pub online: bool,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub ip: Option<String>,
    pub eula_blocked: bool,
    pub version: Option<String>,
    pub protocol: Option<i64>,
    pub players: Option<(u32, u32)>,
    pub motd: Option<String>,
    /// 取得時刻・キャッシュの期限 (UNIX ミリ秒)。
    pub retrieved_ms: Option<u64>,
    pub expires_ms: Option<u64>,
    pub srv: Option<String>,
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_string)
}

fn num(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_f64().map(|f| f.max(0.0) as u64))
}

fn port_of(v: &Value, k: &str) -> Option<u16> {
    v.get(k)
        .and_then(num)
        .and_then(|n| u16::try_from(n).ok())
        .filter(|p| *p > 0)
}

fn players_of(v: &Value) -> Option<(u32, u32)> {
    let p = v.get("players")?;
    let online = p.get("online").and_then(num)? as u32;
    let max = p.get("max").and_then(num).unwrap_or(0) as u32;
    Some((online, max))
}

/// MOTD (`clean`: 文字列または文字列の配列) を 1 行にする。
fn motd_clean(v: &Value) -> Option<String> {
    let m = v.get("motd")?;
    let c = m.get("clean").or_else(|| m.get("raw")).unwrap_or(m);
    let text = match c {
        Value::String(t) => t.clone(),
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(" / "),
        _ => return None,
    };
    let text = text.replace('\n', " / ");
    let t = text.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// mcstatus.io v2 の応答を読む (足りない項目は None)。
pub fn parse_mcstatus(v: &Value) -> Remote {
    let ver = v.get("version");
    Remote {
        online: v.get("online").and_then(Value::as_bool).unwrap_or(false),
        host: s(v, "host"),
        port: port_of(v, "port"),
        ip: s(v, "ip_address"),
        eula_blocked: v
            .get("eula_blocked")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        version: ver.and_then(|x| {
            s(x, "name_clean")
                .or_else(|| s(x, "name_raw"))
                .or_else(|| s(x, "name"))
        }),
        protocol: ver.and_then(|x| x.get("protocol")).and_then(Value::as_i64),
        players: players_of(v),
        motd: motd_clean(v),
        retrieved_ms: v.get("retrieved_at").and_then(num),
        expires_ms: v.get("expires_at").and_then(num),
        srv: v
            .get("srv_record")
            .filter(|x| x.is_object())
            .and_then(|x| Some(format!("{}:{}", s(x, "host")?, port_of(x, "port")?))),
    }
}

/// mcsrvstat.us v3 の応答を読む。
pub fn parse_mcsrvstat(v: &Value) -> Remote {
    let debug = v.get("debug");
    let secs = |k: &str| debug.and_then(|d| d.get(k)).and_then(num);
    Remote {
        online: v.get("online").and_then(Value::as_bool).unwrap_or(false),
        host: s(v, "hostname"),
        port: port_of(v, "port"),
        ip: s(v, "ip"),
        eula_blocked: v
            .get("eula_blocked")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        version: s(v, "version"),
        protocol: v
            .get("protocol")
            .and_then(|p| p.get("version"))
            .and_then(Value::as_i64),
        players: players_of(v),
        motd: motd_clean(v),
        retrieved_ms: secs("cachetime").map(|t| t * 1000),
        expires_ms: secs("cacheexpire").map(|t| t * 1000),
        srv: debug
            .and_then(|d| d.get("srv"))
            .and_then(Value::as_bool)
            .filter(|b| *b)
            .map(|_| "SRV".to_string()),
    }
}

pub fn parse_remote(api: Api, body: &str) -> Result<Remote, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| crate::t!("ping.err.bad_json"))?;
    if !v.is_object() {
        return Err(crate::t!("ping.err.bad_json"));
    }
    Ok(match api {
        Api::Mcstatus => parse_mcstatus(&v),
        Api::Mcsrvstat => parse_mcsrvstat(&v),
    })
}

// ---------- ローカルの Server List Ping ----------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Local {
    pub version: Option<String>,
    pub protocol: Option<i64>,
    pub players: Option<(u32, u32)>,
    pub motd: Option<String>,
    /// ping/pong の往復 (ミリ秒)。
    pub latency_ms: Option<u64>,
}

pub fn write_varint(out: &mut Vec<u8>, v: i32) {
    let mut u = v as u32;
    loop {
        if u & !0x7f == 0 {
            out.push(u as u8);
            return;
        }
        out.push((u & 0x7f) as u8 | 0x80);
        u >>= 7;
    }
}

pub fn read_varint(r: &mut impl Read) -> std::io::Result<i32> {
    let mut v: u32 = 0;
    for i in 0..5 {
        let mut b = [0u8; 1];
        r.read_exact(&mut b)?;
        v |= u32::from(b[0] & 0x7f) << (7 * i);
        if b[0] & 0x80 == 0 {
            return Ok(v as i32);
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "VarInt too long",
    ))
}

fn packet(id: i32, body: &[u8]) -> Vec<u8> {
    let mut inner = Vec::new();
    write_varint(&mut inner, id);
    inner.extend_from_slice(body);
    let mut out = Vec::new();
    write_varint(&mut out, inner.len() as i32);
    out.extend(inner);
    out
}

/// ハンドシェイク (next state = 1) のパケット。
pub fn handshake(host: &str, port: u16) -> Vec<u8> {
    let mut b = Vec::new();
    write_varint(&mut b, -1); // プロトコル番号は未指定 (-1)
    write_varint(&mut b, host.len() as i32);
    b.extend_from_slice(host.as_bytes());
    b.extend_from_slice(&port.to_be_bytes());
    write_varint(&mut b, 1);
    packet(0, &b)
}

/// MOTD (`description`: 文字列または Chat コンポーネント) を平文にする。
pub fn chat_text(v: &Value) -> String {
    match v {
        Value::String(t) => t.clone(),
        Value::Object(_) => {
            let mut out = v
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if let Some(extra) = v.get("extra").and_then(Value::as_array) {
                for e in extra {
                    out.push_str(&chat_text(e));
                }
            }
            out
        }
        Value::Array(a) => a.iter().map(chat_text).collect(),
        _ => String::new(),
    }
}

/// `§x` の書式コードを取り除く。
pub fn strip_formatting(t: &str) -> String {
    let mut out = String::new();
    let mut it = t.chars();
    while let Some(c) = it.next() {
        if c == '§' {
            it.next();
        } else {
            out.push(c);
        }
    }
    out.replace('\n', " / ").trim().to_string()
}

/// ステータス応答の JSON を読む。
pub fn parse_slp_json(body: &str) -> Result<Local, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| crate::t!("ping.err.bad_json"))?;
    let motd = v
        .get("description")
        .map(chat_text)
        .map(|t| strip_formatting(&t))
        .filter(|t| !t.is_empty());
    Ok(Local {
        version: v.get("version").and_then(|x| s(x, "name")),
        protocol: v
            .get("version")
            .and_then(|x| x.get("protocol"))
            .and_then(Value::as_i64),
        players: players_of(&v),
        motd,
        latency_ms: None,
    })
}

/// `host:port` に Server List Ping を行う。
pub fn local_ping(host: &str, port: u16, timeout: Duration) -> Result<Local, String> {
    let fail = |e: std::io::Error| crate::t!("ping.err.local", host = host, port = port, e = e);
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(fail)?
        .next()
        .ok_or_else(|| crate::t!("ping.err.local", host = host, port = port, e = "no address"))?;
    let mut st = TcpStream::connect_timeout(&addr, timeout).map_err(fail)?;
    st.set_read_timeout(Some(timeout)).map_err(fail)?;
    st.set_write_timeout(Some(timeout)).map_err(fail)?;
    st.write_all(&handshake(host, port)).map_err(fail)?;
    st.write_all(&packet(0, &[])).map_err(fail)?;
    let _len = read_varint(&mut st).map_err(fail)?;
    let id = read_varint(&mut st).map_err(fail)?;
    if id != 0 {
        return Err(crate::t!("ping.err.bad_slp"));
    }
    let n = read_varint(&mut st).map_err(fail)?;
    if !(0..=1 << 20).contains(&n) {
        return Err(crate::t!("ping.err.bad_slp"));
    }
    let mut buf = vec![0u8; n as usize];
    st.read_exact(&mut buf).map_err(fail)?;
    let mut local = parse_slp_json(&String::from_utf8_lossy(&buf))?;
    // 往復時間 (応答しないサーバーでも結果は返す)
    let payload: i64 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let t0 = Instant::now();
    if st.write_all(&packet(1, &payload.to_be_bytes())).is_ok()
        && read_varint(&mut st).is_ok()
        && read_varint(&mut st).is_ok_and(|id| id == 1)
    {
        let mut p = [0u8; 8];
        if st.read_exact(&mut p).is_ok() {
            local.latency_ms = Some(t0.elapsed().as_millis() as u64);
        }
    }
    Ok(local)
}

// ---------- 診断 ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    /// 外部 API に届かなかった。
    ApiUnreachable,
    /// Mojang の EULA 違反でブロックされている。
    EulaBlocked,
    /// ローカルでも応答がない。
    LocalDown,
    PortForward,
    Firewall,
    BindLocal,
    Cgnat,
    SrvMismatch,
    /// 外部から見えるがローカルでは応答がない。
    LocalFailed,
}

impl Hint {
    pub fn id(self) -> &'static str {
        match self {
            Hint::ApiUnreachable => "ping.hint.api_unreachable",
            Hint::EulaBlocked => "ping.hint.eula_blocked",
            Hint::LocalDown => "ping.hint.local_down",
            Hint::PortForward => "ping.hint.port_forward",
            Hint::Firewall => "ping.hint.firewall",
            Hint::BindLocal => "ping.hint.bind_local",
            Hint::Cgnat => "ping.hint.cgnat",
            Hint::SrvMismatch => "ping.hint.srv_mismatch",
            Hint::LocalFailed => "ping.hint.local_failed",
        }
    }
}

pub struct DiagIn<'a> {
    pub local_ok: bool,
    pub remote: &'a Result<Remote, String>,
    pub source: AddrSource,
    pub local_port: u16,
    /// 問い合わせにポートを付けたか。
    pub port_given: bool,
    /// `server-ip` が 127.0.0.1 など、ループバックに限られているか。
    pub bound_loopback: bool,
}

/// 結果から、考えられる原因のヒントを選ぶ。
pub fn diagnose(d: &DiagIn) -> Vec<Hint> {
    let r = match d.remote {
        Err(_) => return vec![Hint::ApiUnreachable],
        Ok(r) => r,
    };
    if r.online {
        return if d.local_ok {
            Vec::new()
        } else {
            vec![Hint::LocalFailed]
        };
    }
    let mut v = Vec::new();
    if r.eula_blocked {
        v.push(Hint::EulaBlocked);
    }
    if !d.local_ok {
        v.push(Hint::LocalDown);
        return v;
    }
    v.push(Hint::PortForward);
    v.push(Hint::Firewall);
    if d.bound_loopback {
        v.push(Hint::BindLocal);
    }
    if d.source == AddrSource::Auto {
        v.push(Hint::Cgnat);
    }
    if d.source != AddrSource::Auto && !d.port_given && r.port.is_some_and(|p| p != d.local_port) {
        v.push(Hint::SrvMismatch);
    }
    v
}

// ---------- 実行 ----------

#[derive(Debug, Clone)]
pub struct PingReq {
    pub api: Api,
    pub base: String,
    pub ip_base: String,
    /// None なら公開 IP を調べて `server-port` を付ける。
    pub address: Option<Target>,
    pub source: AddrSource,
    pub local_host: String,
    pub local_port: u16,
    pub bound_loopback: bool,
}

#[derive(Debug, Clone)]
pub struct PingResult {
    pub target: String,
    pub source: AddrSource,
    pub api: Api,
    pub remote: Result<Remote, String>,
    pub local: Result<Local, String>,
    pub public_ip: Option<String>,
    /// この確認を行った時刻 (UNIX ミリ秒)。
    pub checked_ms: u64,
    pub hints: Vec<Hint>,
}

/// 疎通確認の状態 (概要タブに表示する)。
#[derive(Debug, Clone, Default)]
pub enum PingState {
    #[default]
    Idle,
    Running,
    Done(Box<PingResult>),
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

async fn get_text(client: &reqwest::Client, url: &str) -> Result<(u16, String), String> {
    let r = client
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| crate::t!("ping.err.net", e = e))?;
    let code = r.status().as_u16();
    let body = r
        .text()
        .await
        .map_err(|e| crate::t!("ping.err.net", e = e))?;
    Ok((code, body))
}

/// 公開 IP を調べる。
pub async fn public_ip(ip_base: &str) -> Result<String, String> {
    let client = crate::api::build_client_with_timeout(ip_base, 10)
        .map_err(|e| crate::t!("ping.err.net", e = e))?;
    let (code, body) = get_text(&client, ip_base.trim_end_matches('/')).await?;
    let ip = body.trim();
    if !(200..300).contains(&code) || ip.parse::<std::net::IpAddr>().is_err() {
        return Err(crate::t!("ping.err.ip", code = code));
    }
    Ok(ip.to_string())
}

/// 外部 API に問い合わせる。
pub async fn fetch_remote(api: Api, base: &str, target: &Target) -> Result<Remote, String> {
    let client = crate::api::build_client_with_timeout(base, 20)
        .map_err(|e| crate::t!("ping.err.net", e = e))?;
    let (code, body) = get_text(&client, &api.url(base, target)).await?;
    if code == 429 {
        return Err(crate::t!("ping.err.rate"));
    }
    // 4xx でも本文が JSON なら読む (オフライン等を 4xx で返す実装がある)
    match parse_remote(api, &body) {
        Ok(r) if (200..300).contains(&code) || r.online => Ok(r),
        _ if !(200..300).contains(&code) => Err(crate::t!("ping.err.http", code = code)),
        Err(e) => Err(e),
        Ok(r) => Ok(r),
    }
}

/// 疎通確認を行う (ブロッキング。専用スレッドで呼ぶ)。
pub fn run_ping(req: PingReq) -> PingResult {
    let local = local_ping(&req.local_host, req.local_port, Duration::from_secs(3));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let mut public = None;
    let (target, remote) = match rt {
        Err(e) => (
            req.address.clone().unwrap_or(Target {
                host: String::new(),
                port: None,
            }),
            Err(e.to_string()),
        ),
        Ok(rt) => rt.block_on(async {
            let target = match &req.address {
                Some(t) => Ok(t.clone()),
                None => public_ip(&req.ip_base).await.map(|ip| {
                    public = Some(ip.clone());
                    Target {
                        host: ip,
                        port: Some(req.local_port),
                    }
                }),
            };
            match target {
                Err(e) => (
                    Target {
                        host: String::new(),
                        port: None,
                    },
                    Err(e),
                ),
                Ok(t) => {
                    let r = fetch_remote(req.api, &req.base, &t).await;
                    (t, r)
                }
            }
        }),
    };
    let hints = diagnose(&DiagIn {
        local_ok: local.is_ok(),
        remote: &remote,
        source: req.source,
        local_port: req.local_port,
        port_given: target.port.is_some(),
        bound_loopback: req.bound_loopback,
    });
    PingResult {
        target: target.to_string(),
        source: req.source,
        api: req.api,
        remote,
        local,
        public_ip: public,
        checked_ms: now_ms(),
        hints,
    }
}
