//! Modrinth タブ (検索と詳細の閲覧。読み取り専用)。
//!
//! 導入 (ダウンロード) は未対応。将来は `Detail` のバージョン行から `ShellEffect` を出す形で足せる。

use std::collections::HashMap;

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use ratatui_image::picker::Picker;
use ratatui_image::protocol::StatefulProtocol;

use super::{DrawCtx, Out, Pane, ShellEffect, nav, scroll_into_view};
use crate::api::browse::{
    BrowseReq, BrowseRes, Hit, ProjectDetail, ProjectVersion, SearchParams, SearchResponse, Sort,
};
use crate::icon::{IconCache, IconOutcome, IconRequest, IconSlot, LRU_CAPACITY};
use crate::mods::Loader;

mod install;
pub use install::InstalledRef;

/// バックグラウンドからの結果。
#[derive(Debug)]
pub enum ModrinthMsg {
    Browse(BrowseRes),
    Install(crate::update::InstallMsg),
    Icon(IconOutcome),
}

/// 小さな数を `1.2k` `3.4M` のように短く書く。
pub fn compact(n: u64) -> String {
    const UNITS: [(u128, &str); 3] = [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "k")];
    let n = n as u128;
    for (i, (unit, suffix)) in UNITS.iter().enumerate() {
        if n >= *unit {
            let tenths = (n * 10 + unit / 2) / unit;
            let whole = (n + unit / 2) / unit;
            if whole >= 1000 && i > 0 {
                // 999.9k → 1M のように、桁が上がる
                return format!("1{}", UNITS[i - 1].1);
            }
            return if tenths < 100 {
                if tenths.is_multiple_of(10) {
                    format!("{}{suffix}", tenths / 10)
                } else {
                    format!("{}.{}{suffix}", tenths / 10, tenths % 10)
                }
            } else {
                format!("{whole}{suffix}")
            };
        }
    }
    n.to_string()
}

/// `2024-05-01T12:34:56Z` → `2024-05-01`。
pub fn ymd(s: &str) -> String {
    s.chars().take(10).collect()
}

fn side_letter(s: &str) -> &'static str {
    match s {
        "required" => "R",
        "optional" => "O",
        "unsupported" => "-",
        _ => "?",
    }
}

fn truncate(s: &str, width: usize) -> String {
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = Span::raw(c.to_string()).width();
        if w + cw > width {
            if width > 0 {
                while w + 1 > width && out.pop().is_some() {
                    w = Span::raw(out.clone()).width();
                }
                out.push('…');
            }
            return out;
        }
        out.push(c);
        w += cw;
    }
    out
}

fn pad(s: &str, width: usize) -> String {
    let t = truncate(s, width);
    let w = Span::raw(t.clone()).width();
    format!("{t}{}", " ".repeat(width.saturating_sub(w)))
}

/// 詳細画面の状態。
#[derive(Debug, Default)]
pub struct Detail {
    pub id: String,
    pub hit: Option<Hit>,
    pub project: Option<ProjectDetail>,
    pub versions: Option<Result<Vec<ProjectVersion>, String>>,
    pub error: Option<String>,
    pub scroll: usize,
    /// 直近の描画での全行数 (スクロールの上限用)。
    total: usize,
    md: Option<(usize, usize, Vec<Line<'static>>)>,
    /// 選択中のバージョン (導入の対象)。
    pub vsel: usize,
    /// 一覧から `I` で開いた: バージョンが届いたら最新の対応版の導入を確認する。
    want_install: bool,
    /// 選択が変わったので、描画で見える位置へスクロールする。
    follow_sel: bool,
}

pub struct ModrinthTab {
    box_scroll: crate::wrap::BoxScroll,
    /// API の基準 URL (テストと Lua から差し替えられる)。
    pub base: String,
    /// 初めて開いたときに人気順を自動で読み込むか (`--offline` では読まない)。
    pub auto_load: bool,
    // ---- Shell が同期する情報 ----
    pub mc: Option<String>,
    pub mod_loader: Option<Loader>,
    pub plugin_loader: Option<Loader>,
    pub has_mods: bool,
    pub has_plugins: bool,
    /// 導入済みのプロジェクト ID → ファイル (MOD / プラグイン一覧から)。
    pub installed: HashMap<String, Vec<InstalledRef>>,
    /// このセッションでここから導入したもの (一覧の再識別が済むまでの間)。
    recent: HashMap<String, Vec<InstalledRef>>,
    pub offline: bool,
    pub mods_dir: std::path::PathBuf,
    pub plugins_dir: std::path::PathBuf,
    confirm: Option<install::Confirm>,
    plan: Option<install::Plan>,
    plan_n: u64,
    install_gen: u64,
    pub installing: bool,
    install_ok: Vec<String>,
    install_fail: Vec<String>,
    refresh: (bool, bool),
    // ---- 検索の状態 ----
    pub plugin: bool,
    pub compat_only: bool,
    pub sort: Sort,
    pub query: String,
    input: Option<String>,
    pub hits: Vec<Hit>,
    pub total: u64,
    pub cursor: usize,
    top: usize,
    rows: usize,
    pub loading: bool,
    pub loaded: bool,
    search_gen: u64,
    project_gen: u64,
    versions_gen: u64,
    list_dirty: bool,
    page_cache: HashMap<String, SearchResponse>,
    project_cache: HashMap<String, ProjectDetail>,
    versions_cache: HashMap<String, Vec<ProjectVersion>>,
    pub detail: Option<Detail>,
    // ---- アイコン ----
    pub picker: Option<Picker>,
    pub cache_dir: Option<std::path::PathBuf>,
    icons: IconCache,
    icon_failed: std::collections::HashSet<String>,
    icon_inflight: Option<String>,
    protocol: Option<(String, StatefulProtocol)>,
}

impl Default for ModrinthTab {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for ModrinthTab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModrinthTab")
            .field("query", &self.query)
            .field("hits", &self.hits.len())
            .finish()
    }
}

impl ModrinthTab {
    pub fn new() -> Self {
        Self {
            box_scroll: Default::default(),
            base: crate::api::modrinth::DEFAULT_BASE.to_string(),
            auto_load: true,
            mc: None,
            mod_loader: None,
            plugin_loader: None,
            has_mods: true,
            has_plugins: false,
            installed: HashMap::new(),
            recent: HashMap::new(),
            offline: false,
            mods_dir: Default::default(),
            plugins_dir: Default::default(),
            confirm: None,
            plan: None,
            plan_n: 0,
            install_gen: 0,
            installing: false,
            install_ok: Vec::new(),
            install_fail: Vec::new(),
            refresh: (false, false),
            plugin: false,
            compat_only: true,
            sort: Sort::Relevance,
            query: String::new(),
            input: None,
            hits: Vec::new(),
            total: 0,
            cursor: 0,
            top: 0,
            rows: 10,
            loading: false,
            loaded: false,
            search_gen: 0,
            project_gen: 0,
            versions_gen: 0,
            list_dirty: false,
            page_cache: HashMap::new(),
            project_cache: HashMap::new(),
            versions_cache: HashMap::new(),
            detail: None,
            picker: None,
            cache_dir: None,
            icons: IconCache::new(LRU_CAPACITY),
            icon_failed: Default::default(),
            icon_inflight: None,
            protocol: None,
        }
    }

    // ---------- 条件 ----------

    fn loader(&self) -> Option<Loader> {
        if self.plugin {
            self.plugin_loader
        } else {
            self.mod_loader
        }
    }

    fn loader_names(&self) -> Vec<String> {
        match self.loader() {
            Some(l) => l
                .compatible(self.mc.as_deref().unwrap_or(""))
                .into_iter()
                .map(|l| l.modrinth_name().to_string())
                .collect(),
            None => Vec::new(),
        }
    }

    /// 「対応のみ」のときの (MC バージョン, ローダー)。
    fn compat(&self) -> (Option<String>, Vec<String>) {
        if self.compat_only {
            (self.mc.clone(), self.loader_names())
        } else {
            (None, Vec::new())
        }
    }

    pub fn params(&self, offset: usize) -> SearchParams {
        let (mc_version, loaders) = self.compat();
        SearchParams {
            query: self.query.clone(),
            project_type: if self.plugin { "plugin" } else { "mod" }.to_string(),
            mc_version,
            loaders,
            sort: self.sort,
            offset,
        }
    }

    /// 初期のプロジェクト種別 (プラグインサーバーなら plugin)。
    pub fn set_defaults(&mut self, plugin_server: bool) {
        self.plugin = if plugin_server {
            self.has_plugins
        } else {
            !self.has_mods && self.has_plugins
        };
    }

    // ---------- 要求 ----------

    fn send(&self, generation: u64, req: BrowseReq, out: &mut Out) {
        out.effects.push(ShellEffect::Modrinth {
            generation,
            base: self.base.clone(),
            req,
        });
    }

    /// 検索を最初から始める (検索語・条件・並び順が変わったとき)。
    pub fn begin_search(&mut self, out: &mut Out) {
        self.search_gen += 1;
        self.hits.clear();
        self.total = 0;
        self.cursor = 0;
        self.top = 0;
        self.loaded = true;
        self.loading = false;
        self.request_page(0, out);
    }

    fn request_page(&mut self, offset: usize, out: &mut Out) {
        let params = self.params(offset);
        if let Some(r) = self.page_cache.get(&params.path_and_query()).cloned() {
            self.take_page(&params, Ok(r), out);
            return;
        }
        self.loading = true;
        let g = self.search_gen;
        self.send(g, BrowseReq::Search(params), out);
    }

    /// カーソルが末尾に来たら次のページを読む。
    fn maybe_next_page(&mut self, out: &mut Out) {
        if self.loading || self.detail.is_some() || self.hits.is_empty() {
            return;
        }
        if self.cursor + 1 >= self.hits.len() && (self.hits.len() as u64) < self.total {
            let off = self.hits.len();
            self.request_page(off, out);
        }
    }

    fn take_page(
        &mut self,
        params: &SearchParams,
        result: Result<SearchResponse, String>,
        out: &mut Out,
    ) {
        self.loading = false;
        match result {
            Err(e) => out.error(crate::t!("modrinth.err", e = e)),
            Ok(r) => {
                if self.page_cache.len() > 64 {
                    self.page_cache.clear();
                }
                self.page_cache.insert(params.path_and_query(), r.clone());
                if params.offset == self.hits.len() {
                    self.total = r.total_hits;
                    self.hits.extend(r.hits);
                }
                self.maybe_next_page(out);
            }
        }
    }

    /// 背景の結果を反映する。古い世代は捨てる。
    pub fn apply(&mut self, generation: u64, msg: ModrinthMsg, out: &mut Out) {
        if generation & install::PLAN_BIT != 0 {
            if let ModrinthMsg::Browse(res) = msg {
                self.apply_plan(generation, res, out);
            }
            return;
        }
        match msg {
            ModrinthMsg::Install(m) => self.apply_install(generation, m, out),
            ModrinthMsg::Browse(BrowseRes::Search { params, result }) => {
                if generation != self.search_gen {
                    return;
                }
                self.take_page(&params, result, out);
            }
            ModrinthMsg::Browse(BrowseRes::Project { id, result }) => {
                if generation != self.project_gen {
                    return;
                }
                match result {
                    Ok(p) => {
                        self.project_cache.insert(id.clone(), (*p).clone());
                        if let Some(d) = self.detail.as_mut().filter(|d| d.id == id) {
                            d.project = Some(*p);
                            d.md = None;
                        }
                        self.icon_request(out);
                    }
                    Err(e) => {
                        if let Some(d) = self.detail.as_mut().filter(|d| d.id == id) {
                            d.error = Some(e.clone());
                        }
                        out.error(crate::t!("modrinth.err", e = e));
                    }
                }
            }
            ModrinthMsg::Browse(BrowseRes::Versions {
                id,
                loaders,
                game_versions,
                result,
            }) => {
                if generation != self.versions_gen {
                    return;
                }
                let key = versions_key(&id, &loaders, &game_versions);
                if let Ok(v) = &result {
                    self.versions_cache.insert(key, v.clone());
                }
                if let Some(d) = self.detail.as_mut().filter(|d| d.id == id) {
                    if let Err(e) = &result {
                        out.error(crate::t!("modrinth.err", e = e.clone()));
                    }
                    d.versions = Some(result);
                }
                self.after_versions(&id, out);
            }
            ModrinthMsg::Icon(o) => {
                if generation != self.project_gen {
                    return;
                }
                if self.icon_inflight.as_deref() == Some(o.sha1.as_str()) {
                    self.icon_inflight = None;
                }
                if let Some(u) = o.failed_url {
                    self.icon_failed.insert(u);
                }
                let slot = match o.image {
                    Some(i) => IconSlot::Ready(i),
                    None => IconSlot::Missing,
                };
                self.icons.insert(o.sha1, slot);
            }
        }
    }

    // ---------- 詳細 ----------

    fn current_hit(&self) -> Option<&Hit> {
        self.hits.get(self.cursor)
    }

    fn open_detail(&mut self, out: &mut Out) {
        let Some(hit) = self.current_hit().cloned() else {
            return;
        };
        let id = hit.project_id.clone();
        self.start_detail(id, Some(hit), false, out);
    }

    /// 詳細を開く (検索結果からでも、他のタブからの ID 指定でも)。
    fn start_detail(&mut self, id: String, hit: Option<Hit>, want_install: bool, out: &mut Out) {
        if id.is_empty() {
            return;
        }
        self.project_gen += 1;
        self.versions_gen += 1;
        self.plan = None;
        self.plan_n += 1;
        let mut d = Detail {
            id: id.clone(),
            hit,
            want_install,
            ..Default::default()
        };
        d.project = self.project_cache.get(&id).cloned();
        self.detail = Some(d);
        if self.detail.as_ref().is_some_and(|d| d.project.is_none()) {
            let g = self.project_gen;
            self.send(g, BrowseReq::Project(id.clone()), out);
        }
        self.request_versions(out);
        self.icon_request(out);
    }

    fn request_versions(&mut self, out: &mut Out) {
        let Some(id) = self.detail.as_ref().map(|d| d.id.clone()) else {
            return;
        };
        let force = self.detail.as_ref().is_some_and(|d| d.want_install);
        let (mc, loaders) = if force {
            (self.mc.clone(), self.loader_names())
        } else {
            self.compat()
        };
        let gv: Vec<String> = mc.into_iter().collect();
        let key = versions_key(&id, &loaders, &gv);
        self.versions_gen += 1;
        if let Some(v) = self.versions_cache.get(&key).cloned() {
            if let Some(d) = self.detail.as_mut() {
                d.versions = Some(Ok(v));
            }
            self.after_versions(&id, out);
            return;
        }
        if let Some(d) = self.detail.as_mut() {
            d.versions = None;
        }
        let g = self.versions_gen;
        self.send(
            g,
            BrowseReq::Versions {
                id,
                loaders,
                game_versions: gv,
            },
            out,
        );
    }

    fn icon_request(&mut self, out: &mut Out) {
        if self.picker.is_none() {
            return;
        }
        let Some(d) = &self.detail else { return };
        let url = d
            .project
            .as_ref()
            .and_then(|p| p.icon_url.clone())
            .or_else(|| d.hit.as_ref().and_then(|h| h.icon_url.clone()))
            .filter(|u| !u.is_empty() && !self.icon_failed.contains(u));
        let Some(url) = url else { return };
        let key = d.id.clone();
        if self.icons.contains(&key) || self.icon_inflight.as_deref() == Some(key.as_str()) {
            return;
        }
        self.icon_inflight = Some(key.clone());
        out.effects.push(ShellEffect::ModrinthIcon {
            generation: self.project_gen,
            req: IconRequest {
                sha1: key,
                jar_path: Default::default(),
                icon_path: None,
                icon_url: Some(url),
                cache_dir: self.cache_dir.clone(),
            },
        });
    }

    fn close_detail(&mut self, out: &mut Out) {
        self.detail = None;
        self.plan = None;
        self.plan_n += 1;
        // 進行中の応答は世代で捨てる
        self.project_gen += 1;
        self.versions_gen += 1;
        // 他のタブから詳細へ直接来たときは、一覧がまだ空
        if self.hits.is_empty() && !self.loading {
            self.begin_search(out);
        }
        if self.list_dirty {
            self.list_dirty = false;
            self.begin_search(out);
        }
    }

    // ---------- URL ----------

    /// プロジェクトページの URL (選択中の検索結果 / 詳細)。
    pub fn page_url(&self) -> Option<String> {
        let (ty, slug, id) = match &self.detail {
            Some(d) => {
                let p = d.project.as_ref();
                let h = d.hit.as_ref();
                (
                    p.map(|p| p.project_type.clone())
                        .or_else(|| h.map(|h| h.project_type.clone())),
                    p.map(|p| p.slug.clone())
                        .or_else(|| h.map(|h| h.slug.clone()))
                        .unwrap_or_default(),
                    d.id.clone(),
                )
            }
            None => {
                let h = self.current_hit()?;
                (
                    Some(h.project_type.clone()),
                    h.slug.clone(),
                    h.project_id.clone(),
                )
            }
        };
        let ty = ty
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| if self.plugin { "plugin" } else { "mod" }.to_string());
        let slug = if slug.is_empty() { id } else { slug };
        (!slug.is_empty()).then(|| format!("https://modrinth.com/{ty}/{slug}"))
    }

    fn is_installed(&self, id: &str) -> bool {
        self.installed.contains_key(id) || self.recent.contains_key(id)
    }

    /// 導入済みのバージョン文字列。
    fn installed_versions(&self, id: &str) -> Vec<String> {
        self.installed
            .get(id)
            .into_iter()
            .chain(self.recent.get(id))
            .flatten()
            .map(|r| r.version.clone())
            .collect()
    }

    // ---------- キー ----------

    fn input_key(&mut self, key: KeyEvent, out: &mut Out) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                self.input = None;
                out.info(crate::t!("app.cancelled"));
            }
            KeyCode::Enter => {
                self.query = self.input.take().unwrap_or_default().trim().to_string();
                self.begin_search(out);
            }
            KeyCode::Backspace => {
                if let Some(b) = &mut self.input {
                    b.pop();
                }
            }
            KeyCode::Char('u') if ctrl => {
                if let Some(b) = &mut self.input {
                    b.clear();
                }
            }
            KeyCode::Char(c) if !ctrl && !c.is_control() => {
                if let Some(b) = &mut self.input {
                    b.push(c);
                }
            }
            _ => {}
        }
    }

    fn toggle_filter(&mut self, out: &mut Out) {
        self.compat_only = !self.compat_only;
        if self.detail.is_some() {
            self.list_dirty = true;
            self.request_versions(out);
        } else {
            self.begin_search(out);
        }
    }
}

fn versions_key(id: &str, loaders: &[String], gv: &[String]) -> String {
    format!("{id}|{}|{}", loaders.join(","), gv.join(","))
}

impl Pane for ModrinthTab {
    fn prompting(&self) -> bool {
        self.input.is_some()
    }

    fn captures_input(&self) -> bool {
        self.input.is_some() || self.confirm.is_some()
    }

    fn on_key(&mut self, key: KeyEvent, count: Option<usize>, out: &mut Out) {
        if self.input.is_some() {
            self.input_key(key, out);
            return;
        }
        if self.confirm.is_some() {
            self.confirm_key(key, out);
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        // 共通
        match key.code {
            KeyCode::Char('F') if !ctrl => return self.toggle_filter(out),
            KeyCode::Char('I') if !ctrl => return self.install_key(out),
            KeyCode::Char('o') if !ctrl => {
                match self.page_url() {
                    Some(u) => {
                        out.info(crate::t!("modrinth.opened", url = u.clone()));
                        out.effects.push(ShellEffect::OpenUrl(u));
                    }
                    None => out.error(crate::t!("modrinth.no_selection")),
                }
                return;
            }
            KeyCode::Char('y') if !ctrl => {
                match self.page_url() {
                    Some(u) => {
                        out.info(crate::t!("modrinth.copied", url = u.clone()));
                        out.effects.push(ShellEffect::Clipboard(u));
                    }
                    None => out.error(crate::t!("modrinth.no_selection")),
                }
                return;
            }
            _ => {}
        }
        if let Some(d) = &mut self.detail {
            match key.code {
                KeyCode::Esc | KeyCode::Char('h') | KeyCode::Left => self.close_detail(out),
                KeyCode::Char(']') => {
                    if let Some(Ok(v)) = &d.versions {
                        d.vsel = (d.vsel + 1).min(v.len().saturating_sub(1));
                        d.follow_sel = true;
                    }
                }
                KeyCode::Char('[') => {
                    d.vsel = d.vsel.saturating_sub(1);
                    d.follow_sel = true;
                }
                _ => {
                    let total = d.total.max(1);
                    if let Some(s) = nav(d.scroll, total, self.rows, &key, count) {
                        d.scroll = s.min(d.total.saturating_sub(self.rows));
                    }
                }
            }
            return;
        }
        if let Some(c) = nav(self.cursor, self.hits.len(), self.rows, &key, count) {
            self.cursor = c;
            self.maybe_next_page(out);
            return;
        }
        match key.code {
            KeyCode::Char('i') if !ctrl => self.input = Some(self.query.clone()),
            KeyCode::Enter => self.open_detail(out),
            KeyCode::Char('s') if !ctrl => {
                self.sort = self.sort.next();
                self.begin_search(out);
            }
            KeyCode::Char('t') if !ctrl => {
                if self.has_mods && self.has_plugins {
                    self.plugin = !self.plugin;
                    self.begin_search(out);
                } else {
                    out.error(crate::t!("modrinth.no_type_toggle"));
                }
            }
            KeyCode::Char('r') if !ctrl => {
                let p = self.params(0).path_and_query();
                // 読み直しはキャッシュを捨てて取り直す
                self.page_cache
                    .retain(|k, _| k.split("&offset=").next() != p.split("&offset=").next());
                self.project_cache.clear();
                self.versions_cache.clear();
                self.begin_search(out);
            }
            _ => {}
        }
    }

    fn goto_line(&mut self, n: usize) {
        if let Some(d) = &mut self.detail {
            d.scroll = n.saturating_sub(1);
        } else if !self.hits.is_empty() {
            self.cursor = n.saturating_sub(1).min(self.hits.len() - 1);
        }
    }

    fn command(&mut self, cmd: &str, out: &mut Out) -> bool {
        match cmd {
            "e" | "reload" | "refresh" => {
                self.begin_search(out);
                true
            }
            _ => false,
        }
    }

    fn on_activate(&mut self, out: &mut Out) {
        if !self.loaded && self.auto_load {
            self.begin_search(out);
        }
    }

    fn hint(&self) -> String {
        if let Some(b) = &self.input {
            return format!(
                "{}{b}_  {}",
                crate::t!("modrinth.search_prompt"),
                crate::t!("modrinth.hint_input")
            );
        }
        if self.confirm.is_some() {
            crate::t!("modrinth.install.hint_confirm")
        } else if self.detail.is_some() {
            crate::t!("modrinth.hint_detail")
        } else {
            crate::t!("modrinth.hint")
        }
    }

    fn ruler(&self) -> String {
        match &self.detail {
            Some(d) => format!("{}", d.scroll + 1),
            None if self.hits.is_empty() => "0/0".into(),
            None => format!(
                "{}/{}",
                self.cursor + 1,
                self.total.max(self.hits.len() as u64)
            ),
        }
    }

    fn help_lines(&self) -> Vec<String> {
        vec![
            crate::t!("modrinth.help_title"),
            crate::t!("modrinth.help_1"),
            crate::t!("modrinth.help_2"),
        ]
    }

    fn draw(&mut self, f: &mut Frame, area: Rect, _ctx: &DrawCtx) {
        if area.width < 4 || area.height < 3 {
            return;
        }
        if self.detail.is_some() {
            self.draw_detail(f, area);
        } else {
            self.draw_list(f, area);
        }
        if let Some(t) = self.confirm_text() {
            crate::ui::draw_box(f, area, &t, None, &mut self.box_scroll);
        }
    }
}

impl ModrinthTab {
    fn title(&self) -> String {
        let q = if self.query.is_empty() {
            String::new()
        } else {
            format!(" \"{}\"", self.query)
        };
        let kind = if self.plugin {
            crate::t!("modrinth.kind_plugin")
        } else {
            crate::t!("modrinth.kind_mod")
        };
        let filter = if self.compat_only {
            let loaders = self
                .loader()
                .map(|l| l.label().to_string())
                .unwrap_or_default();
            crate::t!(
                "modrinth.filter_compat",
                mc = self.mc.clone().unwrap_or_else(|| "?".into()),
                loader = loaders
            )
        } else {
            crate::t!("modrinth.filter_all")
        };
        let sort = crate::t!(match self.sort {
            Sort::Relevance => "modrinth.sort.relevance",
            Sort::Downloads => "modrinth.sort.downloads",
            Sort::Follows => "modrinth.sort.follows",
            Sort::Newest => "modrinth.sort.newest",
            Sort::Updated => "modrinth.sort.updated",
        });
        let state = if self.loading {
            crate::t!("modrinth.loading")
        } else {
            crate::t!("modrinth.total", n = self.total)
        };
        format!(" Modrinth{q} | {kind} | {filter} | {sort} | {state} ")
    }

    fn draw_list(&mut self, f: &mut Frame, area: Rect) {
        let room = usize::from(area.width.saturating_sub(2));
        let mut title = self.title();
        // 入らないときは件数 (読み込み中) を残して、間の項目を落とす
        let mut parts: Vec<&str> = title.trim().split(" | ").collect();
        while parts.len() > 2 && parts.join(" | ").len() + 2 > room {
            parts.remove(parts.len() - 2);
        }
        title = crate::wrap::truncate(&format!(" {} ", parts.join(" | ")), room);
        let block = Block::bordered().title(title);
        let inner = block.inner(area);
        f.render_widget(block, area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let desc_h: u16 = if inner.height >= 8 { 2 } else { 0 };
        let list_h = inner.height - desc_h;
        let list = Rect::new(inner.x, inner.y, inner.width, list_h);
        self.rows = list_h.max(1) as usize;
        self.top = scroll_into_view(self.top, self.cursor, self.rows, self.hits.len());
        let w = inner.width as usize;
        if self.hits.is_empty() {
            let text = if self.loading {
                crate::t!("modrinth.loading")
            } else if self.loaded {
                crate::t!("modrinth.empty")
            } else {
                crate::t!("modrinth.not_loaded")
            };
            f.render_widget(
                Paragraph::new(text)
                    .style(Style::new().fg(Color::DarkGray))
                    .wrap(ratatui::widgets::Wrap { trim: true }),
                list,
            );
        }
        let mut lines: Vec<Line> = Vec::new();
        for (i, h) in self.hits.iter().enumerate().skip(self.top).take(self.rows) {
            let sel = i == self.cursor;
            lines.push(self.row(h, w, sel));
        }
        f.render_widget(Paragraph::new(lines), list);
        if desc_h > 0 {
            let r = Rect::new(inner.x, inner.y + list_h, inner.width, desc_h);
            let text = self
                .current_hit()
                .map(|h| h.description.clone())
                .unwrap_or_default();
            f.render_widget(
                Paragraph::new(text)
                    .style(Style::new().fg(Color::DarkGray))
                    .wrap(ratatui::widgets::Wrap { trim: true }),
                r,
            );
        }
    }

    fn row(&self, h: &Hit, w: usize, sel: bool) -> Line<'static> {
        let installed = self.is_installed(&h.project_id);
        let mark = if installed {
            crate::t!("modrinth.installed")
        } else {
            String::new()
        };
        let sides = format!(
            "S:{} C:{}",
            side_letter(&h.server_side),
            side_letter(&h.client_side)
        );
        let stats = format!("↓{:>6} ♥{:>6}", compact(h.downloads), compact(h.follows));
        let date = ymd(&h.date_modified);
        let mut right = Vec::new();
        if w >= 44 {
            right.push(stats);
        }
        if w >= 62 {
            right.push(sides);
        }
        if w >= 78 {
            right.push(date);
        }
        let right = right.join(" ");
        let author_w = if w >= 70 { 14 } else { 0 };
        let right_w = Span::raw(right.clone()).width();
        let mark_w = if mark.is_empty() {
            0
        } else {
            Span::raw(mark.clone()).width() + 1
        };
        let flag_w = 2;
        let fixed = flag_w + right_w + mark_w + if author_w > 0 { author_w + 1 } else { 0 } + 2;
        let title_w = w.saturating_sub(fixed).max(1);
        let mut spans = Vec::new();
        let flag = if h.client_only() { "C " } else { "  " };
        spans.push(Span::styled(flag, Style::new().fg(Color::Cyan)));
        spans.push(Span::styled(
            pad(&h.title, title_w),
            Style::new().add_modifier(Modifier::BOLD),
        ));
        if !mark.is_empty() {
            spans.push(Span::styled(
                format!(" {mark}"),
                Style::new().fg(Color::Green),
            ));
        }
        if author_w > 0 {
            spans.push(Span::styled(
                format!(" {}", pad(&h.author, author_w)),
                Style::new().fg(Color::DarkGray),
            ));
        }
        spans.push(Span::raw(format!("  {right}")));
        let mut line = Line::from(spans);
        if sel {
            line = line.style(Style::new().add_modifier(Modifier::REVERSED));
        }
        line
    }

    fn draw_detail(&mut self, f: &mut Frame, area: Rect) {
        let installed_versions = self
            .detail
            .as_ref()
            .map(|d| self.installed_versions(&d.id))
            .unwrap_or_default();
        let compat = self.compat_only;
        let title = {
            let d = self.detail.as_ref();
            let t = d
                .and_then(|d| d.project.as_ref().map(|p| p.title.clone()))
                .or_else(|| d.and_then(|d| d.hit.as_ref().map(|h| h.title.clone())))
                .unwrap_or_default();
            format!(" {t} ")
        };
        let block = Block::bordered().title(title);
        let inner = block.inner(area);
        f.render_widget(block, area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        self.rows = inner.height.max(1) as usize;
        let width = inner.width as usize;
        let has_icon_url = self.detail.as_ref().is_some_and(|d| {
            d.project
                .as_ref()
                .and_then(|p| p.icon_url.as_ref())
                .is_some()
                || d.hit.as_ref().and_then(|h| h.icon_url.as_ref()).is_some()
        });
        let want_icon =
            self.picker.is_some() && has_icon_url && inner.width >= 50 && inner.height >= 10;
        let indent = if want_icon { 18 } else { 0 };
        let tw = width.saturating_sub(indent).max(8);

        let Some(d) = self.detail.as_mut() else {
            return;
        };
        let mut head: Vec<Line> = Vec::new();
        let lab = |k: String, v: String| {
            Line::from(vec![
                Span::styled(format!("{k}: "), Style::new().fg(Color::DarkGray)),
                Span::raw(v),
            ])
        };
        match (&d.project, &d.hit) {
            (Some(p), _) => {
                head.push(Line::from(Span::styled(
                    p.title.clone(),
                    Style::new().add_modifier(Modifier::BOLD),
                )));
                head.push(Line::from(p.description.clone()));
                head.push(lab(
                    crate::t!("modrinth.d.downloads"),
                    format!("{}  ♥ {}", compact(p.downloads), compact(p.followers)),
                ));
                head.push(lab(
                    crate::t!("modrinth.d.sides"),
                    crate::t!(
                        "modrinth.sides",
                        s = crate::t!(side_key(&p.server_side)),
                        c = crate::t!(side_key(&p.client_side))
                    ),
                ));
                if let Some(l) = &p.license {
                    head.push(lab(
                        crate::t!("modrinth.d.license"),
                        if l.name.is_empty() {
                            l.id.clone()
                        } else {
                            l.name.clone()
                        },
                    ));
                }
                if !p.categories.is_empty() {
                    head.push(lab(
                        crate::t!("modrinth.d.categories"),
                        p.categories.join(", "),
                    ));
                }
                head.push(lab(
                    crate::t!("modrinth.d.dates"),
                    format!("{} / {}", ymd(&p.published), ymd(&p.updated)),
                ));
                for (k, v) in [
                    ("source", &p.source_url),
                    ("issues", &p.issues_url),
                    ("wiki", &p.wiki_url),
                    ("discord", &p.discord_url),
                ] {
                    if let Some(u) = v.as_ref().filter(|u| !u.is_empty()) {
                        head.push(lab(k.to_string(), u.clone()));
                    }
                }
            }
            (None, Some(h)) => {
                head.push(Line::from(Span::styled(
                    h.title.clone(),
                    Style::new().add_modifier(Modifier::BOLD),
                )));
                head.push(Line::from(h.description.clone()));
                head.push(Line::from(Span::styled(
                    if let Some(e) = &d.error {
                        e.clone()
                    } else {
                        crate::t!("modrinth.loading")
                    },
                    Style::new().fg(Color::DarkGray),
                )));
            }
            _ => {}
        }
        if self.installed.contains_key(&d.id) || self.recent.contains_key(&d.id) {
            head.push(Line::from(Span::styled(
                crate::t!("modrinth.installed"),
                Style::new().fg(Color::Green),
            )));
        }
        // 見出しの説明などは幅に合わせて折り返す
        let mut head_wrapped: Vec<Line<'static>> = Vec::new();
        for l in head {
            let text: String = l.spans.iter().map(|s| s.content.as_ref()).collect();
            if Span::raw(text.clone()).width() <= tw {
                head_wrapped.push(l);
            } else {
                let style = l.spans.first().map(|s| s.style).unwrap_or_default();
                head_wrapped.extend(crate::markdown::render(&text, tw).into_iter().map(|mut x| {
                    for s in &mut x.spans {
                        if s.style == Style::default() {
                            s.style = style;
                        }
                    }
                    x
                }));
            }
        }
        let min_head = if want_icon { 8 } else { 0 };
        while head_wrapped.len() < min_head {
            head_wrapped.push(Line::from(""));
        }
        let mut lines: Vec<Line<'static>> = Vec::new();
        for l in head_wrapped {
            if indent > 0 {
                let mut spans = vec![Span::raw(" ".repeat(indent))];
                spans.extend(l.spans);
                lines.push(Line::from(spans));
            } else {
                lines.push(l);
            }
        }
        // 本文 (幅が変わったときだけ作り直す)
        if let Some(p) = &d.project {
            lines.push(Line::from(""));
            let stale =
                d.md.as_ref()
                    .is_none_or(|m| m.0 != width || m.1 != p.body.len());
            if stale {
                d.md = Some((width, p.body.len(), crate::markdown::render(&p.body, width)));
            }
            if let Some(m) = &d.md {
                lines.extend(m.2.iter().cloned());
            }
        }
        // バージョン
        let mut ver_start = 0usize;
        lines.push(Line::from(""));
        let vt = if compat {
            crate::t!("modrinth.d.versions_compat")
        } else {
            crate::t!("modrinth.d.versions_all")
        };
        lines.push(Line::from(Span::styled(
            vt,
            Style::new().add_modifier(Modifier::BOLD).fg(Color::Yellow),
        )));
        match &d.versions {
            None => lines.push(Line::from(Span::styled(
                crate::t!("modrinth.loading"),
                Style::new().fg(Color::DarkGray),
            ))),
            Some(Err(e)) => lines.push(Line::from(Span::styled(
                e.clone(),
                Style::new().fg(Color::Red),
            ))),
            Some(Ok(v)) if v.is_empty() => lines.push(Line::from(Span::styled(
                crate::t!("modrinth.d.versions_none"),
                Style::new().fg(Color::DarkGray),
            ))),
            Some(Ok(v)) => {
                ver_start = lines.len();
                d.vsel = d.vsel.min(v.len().min(60).saturating_sub(1));
                for (vi, pv) in v.iter().take(60).enumerate() {
                    let color = match pv.version_type.as_str() {
                        "release" => Color::Green,
                        "beta" => Color::Yellow,
                        "alpha" => Color::Red,
                        _ => Color::DarkGray,
                    };
                    let is_inst = installed_versions.iter().any(|iv| iv == &pv.version_number);
                    let mut s = if width >= 60 {
                        format!(
                            "  {}  {}  ↓{}",
                            pad(&pv.version_number, 18),
                            ymd(&pv.date_published),
                            compact(pv.downloads)
                        )
                    } else {
                        format!(" {}", pv.version_number)
                    };
                    let deps = pv.required_deps();
                    if deps > 0 {
                        s.push_str(&format!("  {}", crate::t!("modrinth.d.deps", n = deps)));
                    }
                    let mark = if vi == d.vsel { "▶ " } else { "  " };
                    let mut spans = vec![
                        Span::raw(mark),
                        Span::styled(format!("{:<8}", pv.version_type), Style::new().fg(color)),
                        Span::raw(s),
                    ];
                    if is_inst {
                        spans.push(Span::styled(
                            format!("  {}", crate::t!("modrinth.installed")),
                            Style::new().fg(Color::Green),
                        ));
                    }
                    let mut line = Line::from(spans);
                    if vi == d.vsel {
                        line = line.style(Style::new().add_modifier(Modifier::REVERSED));
                    }
                    lines.push(line);
                }
                if v.len() > 60 {
                    lines.push(Line::from(format!("  … (+{})", v.len() - 60)));
                }
            }
        }
        // 長い行 (URL など) は折り返す。版の選択位置は折り返した後の行で数える
        let mut wrapped = Vec::new();
        let mut sel_row = 0;
        for (i, l) in lines.iter().enumerate() {
            if i == ver_start + d.vsel {
                sel_row = wrapped.len();
            }
            wrapped.extend(crate::wrap::wrap_line(l, width, true));
        }
        let lines = wrapped;
        let max_scroll = lines.len().saturating_sub(self.rows);
        if d.follow_sel {
            d.follow_sel = false;
            let row = sel_row;
            if row < d.scroll {
                d.scroll = row;
            } else if row >= d.scroll + self.rows {
                d.scroll = row + 1 - self.rows;
            }
        }
        d.scroll = d.scroll.min(max_scroll);
        let scroll = d.scroll;
        let id = d.id.clone();
        d.total = lines.len();
        f.render_widget(Paragraph::new(lines).scroll((scroll as u16, 0)), inner);
        if want_icon && scroll == 0 {
            let r = Rect::new(inner.x, inner.y, 16.min(inner.width), 8.min(inner.height));
            self.draw_icon(f, &id, r);
        }
    }

    fn draw_icon(&mut self, f: &mut Frame, id: &str, area: Rect) {
        use ratatui_image::{FilterType, Resize, StatefulImage};
        let slot = self.icons.get(id);
        if let (Some(IconSlot::Ready(img)), Some(picker)) = (slot, &self.picker) {
            let stale = self.protocol.as_ref().is_none_or(|(k, _)| k != id);
            if stale {
                self.protocol = Some((id.to_string(), picker.new_resize_protocol((*img).clone())));
            }
            if let Some((_, proto)) = self.protocol.as_mut() {
                f.render_stateful_widget(
                    StatefulImage::default().resize(Resize::Scale(Some(FilterType::Nearest))),
                    area,
                    proto,
                );
            }
        }
    }
}

fn side_key(s: &str) -> &'static str {
    match s {
        "required" => "modrinth.side.required",
        "optional" => "modrinth.side.optional",
        "unsupported" => "modrinth.side.unsupported",
        _ => "modrinth.side.unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_numbers() {
        assert_eq!(compact(0), "0");
        assert_eq!(compact(999), "999");
        assert_eq!(compact(1_000), "1k");
        assert_eq!(compact(1_234), "1.2k");
        assert_eq!(compact(12_345), "12k");
        assert_eq!(compact(999_999), "1M");
        assert_eq!(compact(1_234_567), "1.2M");
        assert_eq!(compact(123_456_789), "123M");
        assert_eq!(compact(2_500_000_000), "2.5B");
        assert!(!compact(u64::MAX / 100).is_empty());
    }

    #[test]
    fn truncate_and_pad_by_width() {
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(truncate("abc", 4), "abc");
        assert_eq!(Span::raw(pad("日本語のタイトル", 7)).width(), 7);
        assert_eq!(truncate("x", 0), "");
    }
}
