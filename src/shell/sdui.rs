//! Shell 側の systemd 連携と疎通確認 (`:ping`) の状態・イベント処理。

use crate::server::launch::load_config;
use crate::server::overview::read_props_basics;
use crate::server::props::Props;
use crate::server::status::{self, Api, PingReq, PingState};
use crate::server::systemd::{self, SdConfig, SdSpec, Source, UnitStatus, Verb};
use crate::tabs::server::ServerMsg;
use crate::tabs::{SdOut, SdView, ShellEffect};

use super::Shell;

/// 自動検出を再試行する間隔 (tick。500ms 想定)。
const DETECT_EVERY: u64 = 30;

#[derive(Debug, Default)]
pub struct SdState {
    pub cfg: SdConfig,
    pub public_address: Option<String>,
    pub api: Api,
    pub api_base: Option<String>,
    pub ip_api: Option<String>,
    /// Lua の `mcstatus_api` / `mcsrvstat_api` / `ip_api`。
    pub lua_mcstatus: Option<String>,
    pub lua_mcsrvstat: Option<String>,
    pub lua_ip: Option<String>,
    pub detected: Option<(String, systemd::Scope)>,
    pub status: Option<Result<UnitStatus, String>>,
    pub status_inflight: bool,
    pub detect_inflight: bool,
    pub last_detect: Option<u64>,
    pub op: u64,
    /// 同じエラーを繰り返しメッセージに出さない。
    pub noted_err: Option<String>,
    pub ping: PingState,
    pub ping_op: u64,
}

impl SdState {
    pub fn load(dir: &std::path::Path) -> Self {
        let mut s = SdState::default();
        s.reload(dir);
        s
    }

    /// `mcsrv-tui.toml` を読み直す (壊れていれば前の設定を保つ)。
    pub fn reload(&mut self, dir: &std::path::Path) {
        let Ok(lc) = load_config(dir) else { return };
        let cfg = SdConfig::from_launch(&lc, dir);
        let clean = |o: &Option<String>| {
            o.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        if cfg.unit != self.cfg.unit || cfg.scope != self.cfg.scope {
            self.status = None;
            self.status_inflight = false;
            self.noted_err = None;
        }
        self.cfg = cfg;
        self.public_address = clean(&lc.public_address);
        self.api = Api::parse(lc.status_api.as_deref());
        self.api_base = clean(&lc.status_api_base);
        self.ip_api = clean(&lc.ip_api);
    }

    /// 使うユニット: 設定 > 自動検出。
    pub fn spec(&self) -> Option<(SdSpec, Source)> {
        if let Some(u) = &self.cfg.unit {
            return Some((self.cfg.spec(u, self.cfg.scope), Source::Config));
        }
        self.detected
            .as_ref()
            .map(|(u, sc)| (self.cfg.spec(u, *sc), Source::Detected))
    }

    pub fn out(&self) -> Option<SdOut> {
        let (spec, _) = self.spec()?;
        Some(SdOut {
            spec,
            journal: self.cfg.journal,
            restart: match &self.status {
                Some(Ok(st)) => st.restart.clone(),
                _ => String::new(),
            },
        })
    }

    pub fn view(&self) -> Option<SdView> {
        let (spec, src) = self.spec()?;
        Some(SdView {
            unit: spec.unit,
            scope: spec.scope,
            detected: src == Source::Detected,
            status: self.status.clone(),
        })
    }
}

impl Shell {
    pub(super) fn sd_next_op(&mut self) -> u64 {
        self.sd.op += 1;
        self.sd.op
    }

    /// 約 3 秒ごと: 設定の読み直し、状態の取得、ユニットの検出。
    pub(super) fn sd_tick(&mut self, fx: &mut Vec<ShellEffect>) {
        self.sd.reload(&self.dir);
        if let Some((spec, _)) = self.sd.spec() {
            if !self.sd.status_inflight {
                self.sd.status_inflight = true;
                let op = self.sd_next_op();
                fx.push(ShellEffect::Systemctl {
                    op,
                    spec,
                    verb: Verb::Show,
                });
            }
            return;
        }
        // 設定が無く、別プロセスで動いているときだけ検出する (Linux のみ)
        if cfg!(target_os = "linux")
            && self.overview.running()
            && !self.srv.alive()
            && !self.sd.detect_inflight
            && self
                .sd
                .last_detect
                .is_none_or(|t| self.tick.saturating_sub(t) >= DETECT_EVERY)
        {
            self.sd.detect_inflight = true;
            self.sd.last_detect = Some(self.tick);
            let port = self
                .overview
                .data
                .quick
                .as_ref()
                .map(|q| q.port)
                .unwrap_or_else(|| read_props_basics(&self.dir).1);
            fx.push(ShellEffect::SdDetect {
                dir: self.dir.clone(),
                port,
            });
        }
    }

    /// 今すぐ状態を取り直す (操作のあと)。
    fn sd_refresh_now(&mut self, fx: &mut Vec<ShellEffect>) {
        if let Some((spec, _)) = self.sd.spec() {
            self.sd.status_inflight = true;
            let op = self.sd_next_op();
            fx.push(ShellEffect::Systemctl {
                op,
                spec,
                verb: Verb::Show,
            });
        }
        self.overview.reset_status();
    }

    /// systemd・疎通確認に関するメッセージを処理する。扱ったら Some(副作用)。
    pub(super) fn sd_message(&mut self, msg: &ServerMsg) -> Option<Vec<ShellEffect>> {
        let mut fx = Vec::new();
        match msg {
            ServerMsg::SdStatus { result, .. } => {
                self.sd.status_inflight = false;
                if let Err(e) = result
                    && self.sd.noted_err.as_deref() != Some(e.as_str())
                {
                    self.sd.noted_err = Some(e.clone());
                    self.set_message(e.clone(), true);
                } else if result.is_ok() {
                    self.sd.noted_err = None;
                }
                self.sd.status = Some(result.clone());
            }
            ServerMsg::SdDetected(found) => {
                self.sd.detect_inflight = false;
                if let Some((unit, scope)) = found
                    && self.sd.cfg.unit.is_none()
                    && self.sd.detected.as_ref() != Some(&(unit.clone(), *scope))
                {
                    self.sd.detected = Some((unit.clone(), *scope));
                    self.sd.status = None;
                    self.set_message(
                        crate::t!("sd.detected", unit = unit, scope = scope.label()),
                        false,
                    );
                    self.sd_tick_status(&mut fx);
                }
            }
            ServerMsg::SdDone { .. } => return None,
            ServerMsg::Ping(res) => {
                let (text, bad) = ping_summary(res);
                self.sd.ping = PingState::Done(res.clone());
                self.set_message(text, bad);
            }
            _ => return None,
        }
        Some(fx)
    }

    fn sd_tick_status(&mut self, fx: &mut Vec<ShellEffect>) {
        if !self.sd.status_inflight
            && let Some((spec, _)) = self.sd.spec()
        {
            self.sd.status_inflight = true;
            let op = self.sd_next_op();
            fx.push(ShellEffect::Systemctl {
                op,
                spec,
                verb: Verb::Show,
            });
        }
    }

    /// systemctl の操作が終わったあとの後始末。
    pub(super) fn sd_after_action(&mut self, fx: &mut Vec<ShellEffect>) {
        self.sd_refresh_now(fx);
    }

    // ---------- 疎通確認 ----------

    /// `:ping [addr]` / `P`。
    pub fn start_ping(&mut self, typed: Option<&str>) -> Vec<ShellEffect> {
        if self.offline {
            self.set_message(crate::t!("ping.offline"), true);
            return Vec::new();
        }
        if matches!(self.sd.ping, PingState::Running) {
            self.set_message(crate::t!("ping.running"), false);
            return Vec::new();
        }
        self.sd.reload(&self.dir);
        let (source, address) = match typed.map(str::trim).filter(|t| !t.is_empty()) {
            Some(t) => match status::parse_address(t) {
                Some(a) => (status::AddrSource::Typed, Some(a)),
                None => {
                    self.set_message(crate::t!("ping.bad_address", addr = t), true);
                    return Vec::new();
                }
            },
            None => match self.sd.public_address.clone() {
                Some(c) => match status::parse_address(&c) {
                    Some(a) => (status::AddrSource::Config, Some(a)),
                    None => {
                        self.set_message(crate::t!("ping.bad_address", addr = c), true);
                        return Vec::new();
                    }
                },
                None => (status::AddrSource::Auto, None),
            },
        };
        let (_, port) = read_props_basics(&self.dir);
        let ip = std::fs::read(self.dir.join("server.properties"))
            .ok()
            .and_then(|b| Props::parse(&b).get("server-ip"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let any = ip.is_empty() || ip == "0.0.0.0" || ip == "::";
        let api = self.sd.api;
        let base = self
            .sd
            .api_base
            .clone()
            .or_else(|| match api {
                Api::Mcstatus => self.sd.lua_mcstatus.clone(),
                Api::Mcsrvstat => self.sd.lua_mcsrvstat.clone(),
            })
            .unwrap_or_else(|| api.default_base().to_string());
        let req = PingReq {
            api,
            base,
            ip_base: self
                .sd
                .ip_api
                .clone()
                .or_else(|| self.sd.lua_ip.clone())
                .unwrap_or_else(|| status::IP_BASE.to_string()),
            address,
            source,
            local_host: if any { "127.0.0.1".into() } else { ip.clone() },
            local_port: port,
            bound_loopback: ip.starts_with("127.") || ip == "localhost" || ip == "::1",
        };
        self.sd.ping_op += 1;
        self.sd.ping = PingState::Running;
        self.set_message(crate::t!("ping.checking", api = api.name()), false);
        vec![ShellEffect::Ping {
            op: self.sd.ping_op,
            req: Box::new(req),
        }]
    }
}

/// メッセージ行に出す 1 行の要約: (本文, エラーか)。
pub fn ping_summary(r: &status::PingResult) -> (String, bool) {
    match &r.remote {
        Err(e) => (crate::t!("ping.summary_err", e = e), true),
        Ok(rem) if rem.online => {
            let mut parts = vec![r.target.clone()];
            if let Some(v) = &rem.version {
                parts.push(v.clone());
            }
            if let Some((o, m)) = rem.players {
                parts.push(crate::t!("ping.players_n", o = o, m = m));
            }
            (
                crate::t!("ping.summary_ok", detail = parts.join(" / ")),
                false,
            )
        }
        Ok(_) => (
            crate::t!("ping.summary_ng", target = r.target.as_str()),
            true,
        ),
    }
}
