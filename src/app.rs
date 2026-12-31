//! アプリケーション状態とキー処理 (端末に依存しないのでテストできる)。

use std::path::{Path, PathBuf};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::TableState;
use ratatui_image::picker::Picker;
use ratatui_image::protocol::StatefulProtocol;

use crate::api::{CheckItem, CheckMsg, UpdateStatus};
use crate::event::AppEvent;
use crate::export::{ExportFormat, write_export};
use crate::icon::{IconCache, IconOutcome, IconRequest, IconSlot, LRU_CAPACITY};
use crate::mods::deps;
use crate::mods::toggle::toggle_entry;
use crate::mods::{Loader, ModEntry, load_entry, sort_entries};
use crate::update::{Backup, UpdateJob, UpdateMsg, move_file, unique_path};
use crate::view::{Filter, SortKey, build_view};

/// App が自分では実行できない処理 (main が実行する)。
#[derive(Debug)]
pub enum Effect {
    /// フォルダの再走査 (世代番号は `App::generation`)。
    Reload,
    /// 更新チェックの開始。
    StartCheck {
        generation: u64,
        items: Vec<CheckItem>,
    },
    /// アイコンの取得を開始する (前の取得は中止してよい)。
    LoadIcon(IconRequest),
    /// 更新の適用を開始する。
    StartUpdate {
        generation: u64,
        dir: PathBuf,
        jobs: Vec<UpdateJob>,
        known_projects: std::collections::HashSet<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Visual { anchor: usize },
    Command,
    Search { forward: bool, origin: usize },
}

#[derive(Debug, Clone)]
pub struct Message {
    pub text: String,
    pub error: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Options {
    pub offline: bool,
}

pub struct App {
    pub dir: PathBuf,
    pub entries: Vec<ModEntry>,
    pub cursor: usize,
    pub table: TableState,
    /// 直近の描画での表示行数 (UI が設定する)。
    pub view_rows: usize,
    pub mode: Mode,
    /// コマンドライン / 検索の入力中テキスト。
    pub input: String,
    pub count: Option<usize>,
    pub prefix: Option<char>,
    pub message: Option<Message>,
    pub progress: String,
    pub cli_mc: Option<String>,
    pub cli_loader: Option<Loader>,
    pub detected_mc: Option<String>,
    pub detected_loader: Option<Loader>,
    /// サーバーディレクトリから検出した値 (CLI > これ > MOD からの推定)。
    pub hint_mc: Option<String>,
    pub hint_loader: Option<Loader>,
    /// プラグイン一覧か (`plugins/`)。表示・確認文言と退避先が変わる。
    pub plugin: bool,
    /// 下部にタブ切り替えのヒントを固定表示するか (サーバーモードのみ)。
    pub tab_hint: bool,
    /// Shell が設定する表示用の上書き (キーマップを反映した文字列)。
    pub hint_override: Option<String>,
    pub tab_hint_text: String,
    pub help_text: Option<Vec<String>>,
    pub showcmd_override: Option<String>,
    pub offline: bool,
    pub generation: u64,
    pub show_help: bool,
    pub help_scroll: crate::wrap::BoxScroll,
    /// 確認の枠のスクロール。
    pub box_scroll: crate::wrap::BoxScroll,
    pub should_quit: bool,
    pub last_search: Option<String>,
    pub last_forward: bool,
    pub hlsearch: bool,
    /// 表示するエントリの添字 (絞込・並べ替え後)。`cursor` はこの中の位置。
    pub view: Vec<usize>,
    pub filter: Filter,
    pub sort: SortKey,
    /// y/n の確認待ち。
    pub confirm: Option<Confirm>,
    /// 更新を適用中か。
    pub updating: bool,
    /// プレビューペインを開くか (端末が狭いと自動で隠れる)。
    pub pane: bool,
    /// 直近の描画での端末の幅。
    pub term_width: u16,
    /// 画像プロトコル。`None` ならアイコンを表示しない。
    pub picker: Option<Picker>,
    /// デコード済みアイコンの LRU。
    pub icons: IconCache,
    /// 取得中のアイコンの sha1。
    pub icon_inflight: Option<String>,
    icon_failed: std::collections::HashSet<String>,
    /// アイコンのディスクキャッシュ先 (main が設定する)。
    pub cache_dir: Option<PathBuf>,
    /// 表示中アイコンのプロトコル状態 (sha1 付き)。
    pub protocol: Option<(String, StatefulProtocol)>,
    update_batch: Vec<UpdateItem>,
    update_failures: Vec<String>,
    undo: Vec<UndoOp>,
    redo: Vec<UndoOp>,
}

/// 確認待ちの操作。
#[derive(Debug, Clone)]
pub struct Confirm {
    pub prompt: String,
    pub action: ConfirmAction,
}

#[derive(Debug, Clone)]
pub enum ConfirmAction {
    /// 依存されている MOD を含む切り替え (対象のキーと、範囲選択時のカーソル位置)。
    Toggle {
        keys: Vec<PathBuf>,
        cursor: Option<usize>,
    },
    /// 更新の適用。
    Update(Vec<UpdateJob>),
    /// 削除 (mods_backup へ移動)。対象のキー。
    Delete(Vec<PathBuf>),
}

#[derive(Debug, Clone)]
enum UndoOp {
    Toggle(Vec<PathBuf>),
    Update(UpdateRecord),
    Delete(DeleteRecord),
}

/// 1 回の削除操作の記録。
#[derive(Debug, Clone)]
struct DeleteRecord {
    backup_dir: PathBuf,
    items: Vec<DeleteItem>,
}

#[derive(Debug, Clone)]
struct DeleteItem {
    /// 削除時のエントリ (path は元の場所)。
    entry: ModEntry,
    /// 退避先。
    backup_path: PathBuf,
}

/// 1 回の更新操作の記録 (undo/redo 用)。
#[derive(Debug, Clone)]
struct UpdateRecord {
    backup_dir: PathBuf,
    items: Vec<UpdateItem>,
}

#[derive(Debug, Clone)]
struct UpdateItem {
    /// 更新前のエントリ (path は元の場所)。
    old_entry: ModEntry,
    /// 更新後のエントリ。
    new_entry: ModEntry,
    /// 旧ファイルの退避先。
    backup_path: PathBuf,
    /// undo で退避した新ファイルの場所。
    undone_path: Option<PathBuf>,
}

/// 有効/無効どちらでも同じになるキー (`.disabled` を除いたパス)。
pub fn base_key(path: &Path) -> PathBuf {
    match path.file_name().and_then(|n| n.to_str()) {
        Some(n) if n.ends_with(".disabled") => {
            path.with_file_name(&n[..n.len() - ".disabled".len()])
        }
        _ => path.to_path_buf(),
    }
}

fn matches_pattern(e: &ModEntry, pat_lower: &str) -> bool {
    e.name.to_lowercase().contains(pat_lower) || e.file_name.to_lowercase().contains(pat_lower)
}

impl App {
    pub fn new(
        dir: PathBuf,
        cli_mc: Option<String>,
        cli_loader: Option<Loader>,
        opts: Options,
    ) -> Self {
        Self {
            dir,
            entries: Vec::new(),
            cursor: 0,
            table: TableState::default(),
            view_rows: 10,
            mode: Mode::Normal,
            input: String::new(),
            count: None,
            prefix: None,
            message: None,
            progress: crate::t!("app.loading").to_string(),
            cli_mc,
            cli_loader,
            detected_mc: None,
            detected_loader: None,
            hint_mc: None,
            hint_loader: None,
            plugin: false,
            tab_hint: false,
            hint_override: None,
            tab_hint_text: crate::ui::TAB_HINT.to_string(),
            help_text: None,
            showcmd_override: None,
            offline: opts.offline,
            generation: 1,
            show_help: false,
            help_scroll: Default::default(),
            box_scroll: Default::default(),
            should_quit: false,
            last_search: None,
            last_forward: true,
            hlsearch: false,
            view: Vec::new(),
            filter: Filter::All,
            sort: SortKey::Name,
            confirm: None,
            updating: false,
            pane: false,
            term_width: 0,
            picker: Some(Picker::halfblocks()),
            icons: IconCache::new(LRU_CAPACITY),
            icon_inflight: None,
            icon_failed: std::collections::HashSet::new(),
            cache_dir: None,
            protocol: None,
            update_batch: Vec::new(),
            update_failures: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    // ---------- 表示用 ----------

    pub fn mc_display(&self) -> Option<&str> {
        self.cli_mc
            .as_deref()
            .or(self.hint_mc.as_deref())
            .or(self.detected_mc.as_deref())
    }

    pub fn loader_display(&self) -> Option<Loader> {
        self.cli_loader
            .or(self.hint_loader)
            .or(self.detected_loader)
    }

    pub fn is_auto_detected(&self) -> bool {
        (self.cli_mc.is_none() && (self.hint_mc.is_some() || self.detected_mc.is_some()))
            || (self.cli_loader.is_none()
                && (self.hint_loader.is_some() || self.detected_loader.is_some()))
    }

    /// 右上タイトル用の文字列。
    pub fn target_title(&self) -> String {
        format!(
            " MC {} / {}{} ",
            self.mc_display().unwrap_or("?"),
            self.loader_display().map(Loader::label).unwrap_or("?"),
            if self.is_auto_detected() {
                crate::t!("app.auto_detected")
            } else {
                String::new()
            }
        )
    }

    /// (総数, 有効, 無効, 更新あり)
    pub fn counts(&self) -> (usize, usize, usize, usize) {
        let enabled = self.entries.iter().filter(|e| e.enabled).count();
        let updates = self
            .entries
            .iter()
            .filter(|e| e.update.is_available())
            .count();
        (
            self.entries.len(),
            enabled,
            self.entries.len() - enabled,
            updates,
        )
    }

    pub fn counts_title(&self) -> String {
        let (t, e, d, u) = self.counts();
        crate::i18n::tr_args(
            "app.total_enabled_disabled_updates",
            &[
                ("t", (t).to_string()),
                ("e", (e).to_string()),
                ("d", (d).to_string()),
                ("u", (u).to_string()),
            ],
        )
    }

    pub fn ruler(&self) -> String {
        if self.view.is_empty() {
            "0/0".to_string()
        } else {
            format!("{}/{}", self.cursor + 1, self.view.len())
        }
    }

    /// 入力途中のカウント・プレフィックス (showcmd)。
    pub fn showcmd(&self) -> String {
        if let Some(s) = &self.showcmd_override {
            return s.clone();
        }
        let mut s = self.count.map(|c| c.to_string()).unwrap_or_default();
        if let Some(p) = self.prefix {
            s.push(p);
        }
        s
    }

    pub fn visual_range(&self) -> Option<(usize, usize)> {
        match self.mode {
            Mode::Visual { anchor } => Some((anchor.min(self.cursor), anchor.max(self.cursor))),
            _ => None,
        }
    }

    pub fn search_pattern_active(&self) -> Option<String> {
        if self.hlsearch {
            self.last_search.as_ref().map(|p| p.to_lowercase())
        } else {
            None
        }
    }

    pub fn entry_matches_search(&self, e: &ModEntry) -> Option<(bool, bool)> {
        let pat = self.search_pattern_active()?;
        Some((
            e.name.to_lowercase().contains(&pat),
            e.file_name.to_lowercase().contains(&pat),
        ))
    }

    pub fn set_message(&mut self, text: impl Into<String>, error: bool) {
        self.message = Some(Message {
            text: text.into(),
            error,
        });
    }

    // ---------- エントリ ----------

    /// カーソル位置のエントリの添字。
    pub fn current_idx(&self) -> Option<usize> {
        self.view.get(self.cursor).copied()
    }

    /// カーソル位置のエントリ。
    pub fn current_entry(&self) -> Option<&ModEntry> {
        self.current_idx().and_then(|i| self.entries.get(i))
    }

    /// 表示中の行のエントリ。
    pub fn visible_entries(&self) -> Vec<&ModEntry> {
        self.view.iter().map(|&i| &self.entries[i]).collect()
    }

    /// 絞込・並べ替えを再計算する。カーソルは同じエントリに追従し、消えたら近くの行に寄せる。
    pub fn rebuild_view(&mut self) {
        let key = self.current_entry().map(|e| base_key(&e.path));
        self.view = build_view(&self.entries, self.filter, self.sort);
        if let Some(k) = key
            && let Some(p) = self
                .view
                .iter()
                .position(|&i| base_key(&self.entries[i].path) == k)
        {
            self.cursor = p;
        }
        self.clamp_cursor();
        if let Mode::Visual { anchor } = self.mode {
            self.mode = Mode::Visual {
                anchor: anchor.min(self.last_index()),
            };
        }
    }

    /// 依存関係を再計算してビューも更新する。
    pub fn refresh(&mut self) {
        deps::recompute(&mut self.entries);
        self.rebuild_view();
    }

    /// 走査結果を反映する (カーソル位置は可能な限り維持)。
    pub fn set_entries(&mut self, entries: Vec<ModEntry>) {
        let key = self.current_entry().map(|e| base_key(&e.path));
        self.entries = entries;
        if self.offline {
            for e in &mut self.entries {
                if e.update == UpdateStatus::Pending {
                    e.update = UpdateStatus::Skipped("-".into());
                }
            }
        }
        deps::recompute(&mut self.entries);
        self.view = build_view(&self.entries, self.filter, self.sort);
        if let Some(k) = key
            && let Some(p) = self
                .view
                .iter()
                .position(|&i| base_key(&self.entries[i].path) == k)
        {
            self.cursor = p;
        }
        self.clamp_cursor();
        if let Mode::Visual { anchor } = self.mode {
            self.mode = Mode::Visual {
                anchor: anchor.min(self.last_index()),
            };
        }
    }

    fn clamp_cursor(&mut self) {
        self.cursor = self.cursor.min(self.last_index());
    }

    fn last_index(&self) -> usize {
        self.view.len().saturating_sub(1)
    }

    fn goto(&mut self, idx: usize) {
        self.cursor = idx.min(self.last_index());
    }

    /// エントリの添字へカーソルを移す (表示されていなければ動かさない)。
    fn goto_entry(&mut self, entry_idx: usize) {
        if let Some(p) = self.view.iter().position(|&i| i == entry_idx) {
            self.cursor = p;
        }
    }

    fn goto_line(&mut self, line: usize) {
        self.goto(line.saturating_sub(1));
    }

    fn move_by(&mut self, delta: isize) {
        let n = self.cursor as isize + delta;
        self.goto(n.max(0) as usize);
    }

    // ---------- イベント ----------

    pub fn handle_event(&mut self, ev: AppEvent) -> Option<Effect> {
        match ev {
            AppEvent::Key(k) => self.handle_key(k),
            AppEvent::Plugins(_)
            | AppEvent::Resize
            | AppEvent::Overview { .. }
            | AppEvent::Log { .. }
            | AppEvent::Worlds { .. }
            | AppEvent::Players { .. }
            | AppEvent::Config(_)
            | AppEvent::Mclogs(_)
            | AppEvent::Modrinth { .. }
            | AppEvent::Server(_)
            | AppEvent::Tick => None,
            AppEvent::Scanned { generation, result } => {
                if generation != self.generation {
                    return None;
                }
                match result {
                    Err(e) => {
                        self.progress = String::new();
                        self.set_message(
                            crate::i18n::tr_args("app.failed_to_load", &[("e", (e).to_string())]),
                            true,
                        );
                        None
                    }
                    Ok(entries) => {
                        self.set_entries(entries);
                        if self.offline {
                            self.progress = crate::t!("app.offline_not_checking");
                            None
                        } else {
                            let items: Vec<CheckItem> = self
                                .entries
                                .iter()
                                .filter(|e| e.update == UpdateStatus::Pending)
                                .map(|e| CheckItem {
                                    sha1: e.sha1.clone(),
                                    fingerprint: e.cf_fingerprint,
                                    loader: e.loader,
                                })
                                .collect();
                            if items.is_empty() {
                                self.progress = crate::t!("app.check_complete");
                                None
                            } else {
                                self.progress = crate::t!("app.starting_the_check");
                                Some(Effect::StartCheck { generation, items })
                            }
                        }
                    }
                }
            }
            AppEvent::Icon(out) => {
                self.apply_icon(out);
                None
            }
            AppEvent::Update { generation, msg } => {
                if generation != self.generation {
                    return None;
                }
                self.apply_update_msg(msg);
                None
            }
            AppEvent::Check { generation, msg } => {
                if generation != self.generation {
                    return None;
                }
                self.apply_check(msg);
                None
            }
        }
    }

    pub fn apply_check(&mut self, msg: CheckMsg) {
        match msg {
            CheckMsg::Progress(p) => self.progress = p,
            CheckMsg::Detected { mc, loader } => {
                if mc.is_some() {
                    self.detected_mc = mc;
                }
                if loader.is_some() {
                    self.detected_loader = loader;
                }
            }
            CheckMsg::Status(sha1, st) => {
                for e in &mut self.entries {
                    if e.sha1 == sha1 && e.update == UpdateStatus::Pending {
                        e.update = st.clone();
                    }
                }
                self.rebuild_view();
            }
            CheckMsg::Project {
                sha1,
                info,
                client_only,
            } => {
                for e in &mut self.entries {
                    if e.sha1 == sha1 {
                        e.project = Some(info.clone());
                        e.client_only |= client_only;
                    }
                }
                self.rebuild_view();
            }
            CheckMsg::Remote {
                sha1,
                icon_url,
                page_url,
            } => {
                for e in &mut self.entries {
                    if e.sha1 == sha1 {
                        if icon_url.is_some() {
                            e.icon_url = icon_url.clone();
                        }
                        if page_url.is_some() {
                            e.page_url = page_url.clone();
                        }
                    }
                }
                // 以前は見つからなかったアイコンも、URL が分かったので再挑戦する
                if matches!(self.icons.get(&sha1), Some(IconSlot::Missing)) {
                    self.icons.remove(&sha1);
                }
            }
            CheckMsg::Update(sha1, info) => {
                for e in &mut self.entries {
                    if e.sha1 == sha1 && e.update.is_available() {
                        e.update_info = Some(info.clone());
                    }
                }
            }
            CheckMsg::Done => {}
        }
    }

    /// プレビューペインが実際に表示されるか (狭い端末では隠れる)。
    pub fn pane_visible(&self) -> bool {
        self.pane && self.term_width >= 80
    }

    /// カーソル行のアイコン取得が必要なら依頼を返す。
    pub fn icon_request(&mut self) -> Option<Effect> {
        if !self.pane_visible() || self.picker.is_none() {
            return None;
        }
        let e = self.current_entry()?;
        if e.sha1.is_empty() {
            return None;
        }
        let sha1 = e.sha1.clone();
        if self.icons.contains(&sha1) {
            self.icons.get(&sha1);
            return None;
        }
        if self.icon_inflight.as_deref() == Some(sha1.as_str()) {
            return None;
        }
        let e = self.current_entry()?;
        let req = IconRequest {
            sha1: sha1.clone(),
            jar_path: e.path.clone(),
            icon_path: e.icon_path.clone(),
            icon_url: e.icon_url.clone().filter(|u| !self.icon_failed.contains(u)),
            cache_dir: self.cache_dir.clone(),
        };
        self.icon_inflight = Some(sha1);
        Some(Effect::LoadIcon(req))
    }

    fn apply_icon(&mut self, out: IconOutcome) {
        if self.icon_inflight.as_deref() == Some(out.sha1.as_str()) {
            self.icon_inflight = None;
        }
        if let Some(u) = out.failed_url {
            self.icon_failed.insert(u);
        }
        let slot = match out.image {
            Some(img) => IconSlot::Ready(img),
            None => IconSlot::Missing,
        };
        self.icons.insert(out.sha1, slot);
    }

    /// 更新の適用中は他の操作を受け付けない。
    fn busy(&mut self) -> bool {
        if self.updating {
            self.set_message(crate::t!("app.an_update_is_running"), true);
        }
        self.updating
    }

    fn jobs_for(&self, idxs: &[usize]) -> Vec<UpdateJob> {
        idxs.iter()
            .filter_map(|&i| {
                let e = &self.entries[i];
                let UpdateStatus::Available { source, .. } = &e.update else {
                    return None;
                };
                Some(UpdateJob {
                    key: base_key(&e.path),
                    path: e.path.clone(),
                    enabled: e.enabled,
                    name: e.name.clone(),
                    source: *source,
                    info: e.update_info.clone()?,
                })
            })
            .collect()
    }

    fn update_selected(&mut self) {
        if self.busy() {
            return;
        }
        let (lo, hi) = self.visual_range().unwrap_or((self.cursor, self.cursor));
        if matches!(self.mode, Mode::Visual { .. }) {
            self.mode = Mode::Normal;
            self.cursor = lo;
        }
        let idxs: Vec<usize> = if self.view.is_empty() {
            Vec::new()
        } else {
            (lo..=hi).map(|p| self.view[p]).collect()
        };
        self.ask_update(idxs);
    }

    fn update_all(&mut self) {
        if self.busy() {
            return;
        }
        let idxs: Vec<usize> = (0..self.entries.len()).collect();
        self.ask_update(idxs);
    }

    fn ask_update(&mut self, idxs: Vec<usize>) {
        let jobs = self.jobs_for(&idxs);
        if jobs.is_empty() {
            self.set_message(crate::t!("app.no_mods_can_be"), false);
            return;
        }
        self.confirm = Some(Confirm {
            prompt: crate::i18n::tr_args("app.update_item_s_y", &[("0", (jobs.len()).to_string())]),
            action: ConfirmAction::Update(jobs),
        });
    }

    fn begin_update(&mut self, jobs: Vec<UpdateJob>) -> Option<Effect> {
        self.updating = true;
        self.update_batch.clear();
        self.update_failures.clear();
        self.progress = crate::i18n::tr_args("app.updating_0", &[("0", (jobs.len()).to_string())]);
        let known_projects = self
            .entries
            .iter()
            .filter_map(|e| e.project.as_ref().map(|p| p.id.clone()))
            .collect();
        Some(Effect::StartUpdate {
            generation: self.generation,
            dir: self.dir.clone(),
            jobs,
            known_projects,
        })
    }

    fn apply_update_msg(&mut self, msg: UpdateMsg) {
        match msg {
            UpdateMsg::Progress(p) => self.progress = p,
            UpdateMsg::Item { key, result } => {
                let Some(idx) = self.entries.iter().position(|e| base_key(&e.path) == key) else {
                    return;
                };
                match result {
                    Err(e) => {
                        let name = self.entries[idx].name.clone();
                        self.update_failures.push(format!("{name}: {e}"));
                    }
                    Ok(inst) => {
                        let old = self.entries[idx].clone();
                        let mut new = load_entry(&inst.new_path, old.enabled);
                        if let UpdateStatus::Available { source, .. } = &old.update
                            && new.update == UpdateStatus::Pending
                        {
                            new.update = UpdateStatus::UpToDate(*source);
                        }
                        new.project = old.project.clone();
                        new.icon_url = old.icon_url.clone();
                        new.page_url = old.page_url.clone();
                        new.client_only |= old.client_only;
                        self.update_batch.push(UpdateItem {
                            old_entry: old,
                            new_entry: new.clone(),
                            backup_path: inst.backup_path,
                            undone_path: None,
                        });
                        self.entries[idx] = new;
                        sort_entries(&mut self.entries);
                        self.refresh();
                    }
                }
            }
            UpdateMsg::Finished {
                backup_dir,
                warnings,
            } => {
                self.updating = false;
                self.progress = crate::t!("app.update_finished");
                let ok = self.update_batch.len();
                let failures = std::mem::take(&mut self.update_failures);
                let items = std::mem::take(&mut self.update_batch);
                if let Some(dir) = &backup_dir
                    && !items.is_empty()
                {
                    self.undo.push(UndoOp::Update(UpdateRecord {
                        backup_dir: dir.clone(),
                        items,
                    }));
                    self.redo.clear();
                }
                let mut text = if failures.is_empty() {
                    match &backup_dir {
                        Some(d) => crate::i18n::tr_args(
                            "app.updated_item_s_backup",
                            &[("ok", (ok).to_string()), ("0", (d.display()).to_string())],
                        ),
                        None => {
                            crate::i18n::tr_args("app.updated_item_s", &[("ok", (ok).to_string())])
                        }
                    }
                } else {
                    crate::i18n::tr_args(
                        "app.updated_failed",
                        &[
                            ("ok", (ok).to_string()),
                            ("0", (failures.len()).to_string()),
                            ("1", (failures.join(" / ")).to_string()),
                        ],
                    )
                };
                if !warnings.is_empty() {
                    text.push_str(&crate::i18n::tr_args(
                        "app.warning",
                        &[("0", (warnings.join(" / ")).to_string())],
                    ));
                }
                self.set_message(text, !failures.is_empty());
            }
        }
    }

    pub fn request_reload(&mut self) -> Option<Effect> {
        self.generation += 1;
        self.progress = crate::t!("app.loading");
        self.detected_mc = None;
        self.detected_loader = None;
        Some(Effect::Reload)
    }

    // ---------- キー処理 ----------

    pub fn handle_key(&mut self, key: KeyEvent) -> Option<Effect> {
        if self.show_help {
            if !self.help_scroll.key(key.code) {
                self.show_help = false;
                self.help_scroll = Default::default();
            }
            return None;
        }
        if self.confirm.is_some() {
            if self.box_scroll.key(key.code) {
                return None;
            }
            self.box_scroll = Default::default();
            return self.handle_confirm_key(key);
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            if matches!(self.mode, Mode::Command | Mode::Search { .. }) {
                self.cancel_input();
                return None;
            }
            self.should_quit = true;
            return None;
        }
        match self.mode {
            Mode::Command => self.handle_command_key(key),
            Mode::Search { .. } => {
                self.handle_search_key(key);
                None
            }
            Mode::Normal | Mode::Visual { .. } => self.handle_normal_key(key),
        }
    }

    fn handle_confirm_key(&mut self, key: KeyEvent) -> Option<Effect> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') if !ctrl => {
                let c = self.confirm.take()?;
                match c.action {
                    ConfirmAction::Toggle { keys, .. } => {
                        let idxs: Vec<usize> = keys
                            .iter()
                            .filter_map(|k| {
                                self.entries.iter().position(|e| &base_key(&e.path) == k)
                            })
                            .collect();
                        self.perform_toggle(&idxs);
                    }
                    ConfirmAction::Update(jobs) => return self.begin_update(jobs),
                    ConfirmAction::Delete(keys) => self.perform_delete(&keys),
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                self.confirm = None;
                self.set_message(crate::t!("app.cancelled"), false);
            }
            KeyCode::Char('c') if ctrl => {
                self.confirm = None;
                self.set_message(crate::t!("app.cancelled"), false);
            }
            _ => {}
        }
        None
    }

    fn take_count(&mut self) -> Option<usize> {
        self.count.take()
    }

    fn handle_normal_key(&mut self, key: KeyEvent) -> Option<Effect> {
        self.message = None;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        // プレフィックス (g / Z) の 2 文字目
        if let Some(p) = self.prefix.take() {
            let count = self.take_count();
            match (p, key.code) {
                ('g', KeyCode::Char('g')) => self.goto_line(count.unwrap_or(1)),
                ('Z', KeyCode::Char('Z')) | ('Z', KeyCode::Char('Q')) => self.should_quit = true,
                ('d', KeyCode::Char('d')) => {
                    let n = count.unwrap_or(1).max(1);
                    let lo = self.cursor;
                    self.ask_delete(lo, lo.saturating_add(n - 1));
                }
                _ => {}
            }
            return None;
        }

        if ctrl {
            let half = (self.view_rows / 2).max(1) as isize;
            let page = self.view_rows.saturating_sub(2).max(1) as isize;
            self.count = None;
            match key.code {
                KeyCode::Char('d') => self.move_by(half),
                KeyCode::Char('u') => self.move_by(-half),
                KeyCode::Char('f') => self.move_by(page),
                KeyCode::Char('b') => self.move_by(-page),
                KeyCode::Char('r') => self.redo(),
                _ => {}
            }
            return None;
        }

        // カウント入力
        if let KeyCode::Char(c @ '0'..='9') = key.code
            && (c != '0' || self.count.is_some())
        {
            let d = c.to_digit(10).unwrap_or(0) as usize;
            self.count = Some(
                self.count
                    .unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(d)
                    .min(99_999_999),
            );
            return None;
        }

        match key.code {
            KeyCode::Esc => {
                self.count = None;
                if matches!(self.mode, Mode::Visual { .. }) {
                    self.mode = Mode::Normal;
                }
            }
            KeyCode::Char('j') | KeyCode::Down => {
                let n = self.take_count().unwrap_or(1);
                self.move_by(n.min(isize::MAX as usize) as isize);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                let n = self.take_count().unwrap_or(1);
                self.move_by(-(n.min(isize::MAX as usize) as isize));
            }
            KeyCode::Char('g') => self.prefix = Some('g'),
            KeyCode::Char('Z') => self.prefix = Some('Z'),
            KeyCode::Char('G') => match self.take_count() {
                Some(n) => self.goto_line(n),
                None => self.goto(self.last_index()),
            },
            KeyCode::Home => {
                self.count = None;
                self.goto(0);
            }
            KeyCode::End => {
                self.count = None;
                self.goto(self.last_index());
            }
            KeyCode::PageDown => {
                self.count = None;
                self.move_by(self.view_rows.saturating_sub(2).max(1) as isize);
            }
            KeyCode::PageUp => {
                self.count = None;
                self.move_by(-(self.view_rows.saturating_sub(2).max(1) as isize));
            }
            KeyCode::Char('H') => {
                let n = self.take_count().unwrap_or(1).saturating_sub(1);
                let top = self.table.offset();
                let bottom = self.visible_bottom();
                self.goto((top + n).min(bottom));
            }
            KeyCode::Char('L') => {
                let n = self.take_count().unwrap_or(1).saturating_sub(1);
                let top = self.table.offset();
                let bottom = self.visible_bottom();
                self.goto(bottom.saturating_sub(n).max(top));
            }
            KeyCode::Char('M') => {
                self.count = None;
                let top = self.table.offset();
                let bottom = self.visible_bottom();
                self.goto(top + (bottom.saturating_sub(top)) / 2);
            }
            KeyCode::Char('d') => {
                if matches!(self.mode, Mode::Visual { .. }) {
                    self.count = None;
                    self.delete_selected();
                } else {
                    self.prefix = Some('d');
                }
            }
            KeyCode::Char('i') => {
                self.count = None;
                self.pane = !self.pane;
            }
            KeyCode::Char('U') => {
                self.count = None;
                self.update_selected();
            }
            KeyCode::Char(' ') | KeyCode::Enter => {
                self.count = None;
                if !self.busy() {
                    self.toggle_current_or_range();
                }
            }
            KeyCode::Char('v') | KeyCode::Char('V') => {
                self.count = None;
                self.mode = match self.mode {
                    Mode::Visual { .. } => Mode::Normal,
                    _ if self.view.is_empty() => Mode::Normal,
                    _ => Mode::Visual {
                        anchor: self.cursor,
                    },
                };
            }
            KeyCode::Char('u') => {
                let n = self.take_count().unwrap_or(1);
                for _ in 0..n {
                    if !self.undo() {
                        break;
                    }
                }
            }
            KeyCode::Char('/') => self.start_search(true),
            KeyCode::Char('?') => self.start_search(false),
            KeyCode::Char('n') => {
                let n = self.take_count().unwrap_or(1);
                self.repeat_search(false, n);
            }
            KeyCode::Char('N') => {
                let n = self.take_count().unwrap_or(1);
                self.repeat_search(true, n);
            }
            KeyCode::Char(':') => {
                self.count = None;
                self.mode = Mode::Command;
                self.input.clear();
            }
            KeyCode::Char('F') => {
                self.count = None;
                self.set_filter(self.filter.next());
            }
            KeyCode::Char('s') => {
                self.count = None;
                self.set_sort(self.sort.next());
            }
            KeyCode::Char('r') => {
                self.count = None;
                if self.busy() {
                    return None;
                }
                return self.request_reload();
            }
            KeyCode::F(1) => {
                self.count = None;
                self.show_help = true;
            }
            KeyCode::Char('q') => self.should_quit = true,
            _ => self.count = None,
        }
        None
    }

    /// 表示中の最終行 (総数と表示行数から)。
    fn visible_bottom(&self) -> usize {
        let top = self.table.offset().min(self.last_index());
        (top + self.view_rows.max(1) - 1).min(self.last_index())
    }

    // ---------- 切り替え / undo / redo ----------

    fn toggle_current_or_range(&mut self) {
        if self.view.is_empty() {
            return;
        }
        let (lo, hi) = self.visual_range().unwrap_or((self.cursor, self.cursor));
        let was_visual = self.visual_range().is_some();
        let idxs: Vec<usize> = (lo..=hi).map(|p| self.view[p]).collect();
        if was_visual {
            self.mode = Mode::Normal;
            self.cursor = lo;
        }
        if let Some(prompt) = self.disable_guard_prompt(&idxs) {
            let keys = idxs
                .iter()
                .map(|&i| base_key(&self.entries[i].path))
                .collect();
            self.confirm = Some(Confirm {
                prompt,
                action: ConfirmAction::Toggle { keys, cursor: None },
            });
            return;
        }
        self.perform_toggle(&idxs);
    }

    /// `idxs` を無効化/削除したときに困る依存関係の説明 (`X が Y に依存しています。`)。
    fn dependency_warning(&self, idxs: &[usize]) -> Option<String> {
        let disabling: std::collections::HashSet<usize> = idxs
            .iter()
            .copied()
            .filter(|&i| self.entries[i].enabled)
            .collect();
        if disabling.is_empty() {
            return None;
        }
        let deps = deps::dependents_of(&self.entries, &disabling);
        if deps.is_empty() {
            return None;
        }
        let join = |names: Vec<&str>| {
            let n = names.len();
            let mut s = names.iter().take(3).copied().collect::<Vec<_>>().join(", ");
            if n > 3 {
                s.push_str(&crate::i18n::tr_args(
                    "app.and_more",
                    &[("0", (n - 3).to_string())],
                ));
            }
            s
        };
        let dependents = join(
            deps.iter()
                .map(|(i, _)| self.entries[*i].name.as_str())
                .collect(),
        );
        let mut causes: Vec<usize> = deps.iter().flat_map(|(_, c)| c.iter().copied()).collect();
        causes.sort_unstable();
        causes.dedup();
        let providers = join(
            causes
                .iter()
                .map(|&i| self.entries[i].name.as_str())
                .collect(),
        );
        Some(crate::i18n::tr_args(
            "app.depend_s_on",
            &[
                ("dependents", (dependents).to_string()),
                ("providers", (providers).to_string()),
            ],
        ))
    }

    /// 無効にする MOD に他の有効な MOD が依存している場合の確認文。
    fn disable_guard_prompt(&self, idxs: &[usize]) -> Option<String> {
        self.dependency_warning(idxs)
            .map(|w| crate::i18n::tr_args("app.disable_it_y_n", &[("w", (w).to_string())]))
    }

    // ---------- 削除 (mods_backup へ移動) ----------

    /// 表示中の行 (位置 `lo..=hi`) の削除を確認する。
    fn ask_delete(&mut self, lo: usize, hi: usize) {
        if self.busy() {
            return;
        }
        if self.view.is_empty() {
            return;
        }
        let hi = hi.min(self.last_index());
        let idxs: Vec<usize> = (lo..=hi).map(|p| self.view[p]).collect();
        let note = if self.plugin {
            crate::t!("app.the_plugin_data_folder")
        } else {
            String::new()
        };
        let mut prompt = if idxs.len() == 1 {
            crate::i18n::tr_args(
                "app.delete_are_you_sure",
                &[
                    ("0", (self.entries[idxs[0]].name).to_string()),
                    ("note", (note).to_string()),
                ],
            )
        } else {
            crate::i18n::tr_args(
                "app.delete_item_s_are",
                &[
                    ("0", (idxs.len()).to_string()),
                    ("note", (note).to_string()),
                ],
            )
        };
        if let Some(w) = self.dependency_warning(&idxs) {
            prompt.push(' ');
            prompt.push_str(&w);
        }
        let keys = idxs
            .iter()
            .map(|&i| base_key(&self.entries[i].path))
            .collect();
        self.confirm = Some(Confirm {
            prompt,
            action: ConfirmAction::Delete(keys),
        });
    }

    fn delete_selected(&mut self) {
        let (lo, hi) = self.visual_range().unwrap_or((self.cursor, self.cursor));
        if matches!(self.mode, Mode::Visual { .. }) {
            self.mode = Mode::Normal;
            self.cursor = lo;
        }
        self.ask_delete(lo, hi);
    }

    fn perform_delete(&mut self, keys: &[PathBuf]) {
        let mut backup = Backup::new(&self.dir);
        let mut items = Vec::new();
        let mut errors = Vec::new();
        for k in keys {
            let Some(idx) = self.entries.iter().position(|e| &base_key(&e.path) == k) else {
                continue;
            };
            let entry = self.entries[idx].clone();
            let result = backup
                .ensure()
                .map_err(|e| {
                    crate::i18n::tr_args("app.cannot_create_the_backup", &[("e", (e).to_string())])
                })
                .and_then(|dir| {
                    let dest = unique_path(&dir, &entry.file_name);
                    move_file(&entry.path, &dest).map(|_| dest).map_err(|e| {
                        crate::i18n::tr_args(
                            "app.cannot_move",
                            &[("0", (entry.file_name).to_string()), ("e", (e).to_string())],
                        )
                    })
                });
            match result {
                Ok(dest) => {
                    self.entries.remove(idx);
                    items.push(DeleteItem {
                        entry,
                        backup_path: dest,
                    });
                }
                Err(e) => errors.push(e),
            }
        }
        backup.cleanup_if_empty();
        let dir = backup.dir.clone();
        self.refresh();
        let n = items.len();
        if let (Some(dir), false) = (dir, items.is_empty()) {
            let stamp = dir
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.undo.push(UndoOp::Delete(DeleteRecord {
                backup_dir: dir,
                items,
            }));
            self.redo.clear();
            if errors.is_empty() {
                self.set_message(
                    crate::i18n::tr_args(
                        "app.deleted_item_s_moved",
                        &[
                            ("n", (n).to_string()),
                            (
                                "0",
                                (crate::update::backup_root_name(&self.dir)).to_string(),
                            ),
                            ("stamp", (stamp).to_string()),
                        ],
                    ),
                    false,
                );
                return;
            }
        }
        if !errors.is_empty() {
            self.set_message(
                crate::i18n::tr_args(
                    "app.deleted_failed",
                    &[
                        ("n", (n).to_string()),
                        ("0", (errors.len()).to_string()),
                        ("1", (errors.join(" / ")).to_string()),
                    ],
                ),
                true,
            );
        }
    }

    /// 削除の取り消し (`undo = true`) ややり直し。
    fn swap_delete(&mut self, rec: DeleteRecord, undo: bool) {
        let mut kept = Vec::new();
        let mut errors = Vec::new();
        for item in rec.items {
            let name = item.entry.name.clone();
            if undo {
                let dest = &item.entry.path;
                if dest.symlink_metadata().is_ok() {
                    errors.push(crate::i18n::tr_args(
                        "app.already_exists",
                        &[
                            ("name", (name).to_string()),
                            ("0", (dest.display()).to_string()),
                        ],
                    ));
                    continue;
                }
                if !item.backup_path.exists() {
                    errors.push(crate::i18n::tr_args(
                        "app.backup_not_found",
                        &[
                            ("name", (name).to_string()),
                            ("0", (item.backup_path.display()).to_string()),
                        ],
                    ));
                    continue;
                }
                if let Err(e) = move_file(&item.backup_path, dest) {
                    errors.push(format!("{name}: {e}"));
                    continue;
                }
                self.entries.push(item.entry.clone());
                kept.push(item);
            } else {
                let key = base_key(&item.entry.path);
                let Some(idx) = self.entries.iter().position(|e| base_key(&e.path) == key) else {
                    errors.push(crate::i18n::tr_args(
                        "app.the_mod_was_not",
                        &[("name", (name).to_string())],
                    ));
                    continue;
                };
                let cur = self.entries[idx].clone();
                let dest = unique_path(&rec.backup_dir, &cur.file_name);
                if let Err(e) = std::fs::create_dir_all(&rec.backup_dir)
                    .and_then(|_| move_file(&cur.path, &dest))
                {
                    errors.push(format!("{name}: {e}"));
                    continue;
                }
                self.entries.remove(idx);
                kept.push(DeleteItem {
                    entry: cur,
                    backup_path: dest,
                });
            }
        }
        let n = kept.len();
        if !kept.is_empty() {
            let new_rec = DeleteRecord {
                backup_dir: rec.backup_dir.clone(),
                items: kept,
            };
            if undo {
                self.redo.push(UndoOp::Delete(new_rec));
            } else {
                self.undo.push(UndoOp::Delete(new_rec));
            }
        }
        sort_entries(&mut self.entries);
        self.refresh();
        let verb = if undo {
            crate::t!("app.undone")
        } else {
            crate::t!("app.deleted_again")
        };
        if errors.is_empty() {
            self.set_message(
                crate::i18n::tr_args(
                    "app.deletion_s",
                    &[("n", (n).to_string()), ("verb", (verb).to_string())],
                ),
                false,
            );
        } else {
            self.set_message(
                crate::i18n::tr_args(
                    "app.deletion_s_failed",
                    &[
                        ("n", (n).to_string()),
                        ("verb", (verb).to_string()),
                        ("0", (errors.join(" / ")).to_string()),
                    ],
                ),
                true,
            );
        }
    }

    fn perform_toggle(&mut self, idxs: &[usize]) {
        let (done, errors) = self.toggle_indices(idxs);
        if !done.is_empty() {
            self.undo.push(UndoOp::Toggle(
                done.iter()
                    .map(|&i| base_key(&self.entries[i].path))
                    .collect(),
            ));
            self.redo.clear();
        }
        self.refresh();
        self.report_toggle(&done, &errors);
    }

    /// 指定インデックスを切り替える。(成功したインデックス, エラー文) を返す。
    fn toggle_indices(&mut self, idxs: &[usize]) -> (Vec<usize>, Vec<String>) {
        let mut done = Vec::new();
        let mut errors = Vec::new();
        for &i in idxs {
            match toggle_entry(&mut self.entries[i]) {
                Ok(()) => done.push(i),
                Err(e) => errors.push(e.to_string()),
            }
        }
        (done, errors)
    }

    fn report_toggle(&mut self, done: &[usize], errors: &[String]) {
        if let Some(first) = errors.first() {
            let extra = if done.is_empty() {
                String::new()
            } else {
                crate::i18n::tr_args("app.succeeded", &[("0", (done.len()).to_string())])
            };
            self.set_message(format!("{first}{extra}"), true);
        } else if done.len() == 1 {
            let e = &self.entries[done[0]];
            let s = if e.enabled {
                crate::t!("app.enabled")
            } else {
                crate::t!("app.disabled")
            };
            let text = crate::i18n::tr_args(
                "app.text",
                &[("0", (e.name).to_string()), ("s", (s).to_string())],
            );
            self.set_message(text, false);
        } else if done.len() > 1 {
            self.set_message(
                crate::i18n::tr_args("app.toggled_item_s", &[("0", (done.len()).to_string())]),
                false,
            );
        }
    }

    fn apply_group(&mut self, keys: &[PathBuf]) -> (Vec<PathBuf>, Vec<usize>, Vec<String>) {
        let idxs: Vec<usize> = keys
            .iter()
            .filter_map(|k| self.entries.iter().position(|e| &base_key(&e.path) == k))
            .collect();
        let (done, errors) = self.toggle_indices(&idxs);
        let done_keys = done
            .iter()
            .map(|&i| base_key(&self.entries[i].path))
            .collect();
        (done_keys, done, errors)
    }

    /// 直前の操作 (切り替え / 更新) を元に戻す。実行できたら true。
    pub fn undo(&mut self) -> bool {
        if self.busy() {
            return false;
        }
        let Some(op) = self.undo.pop() else {
            self.set_message(crate::t!("app.nothing_more_to_undo"), false);
            return false;
        };
        match op {
            UndoOp::Toggle(group) => {
                let (keys, done, errors) = self.apply_group(&group);
                self.refresh();
                if let Some(&first) = done.first() {
                    self.goto_entry(first);
                }
                if !keys.is_empty() {
                    self.redo.push(UndoOp::Toggle(keys));
                }
                if errors.is_empty() {
                    self.set_message(
                        crate::i18n::tr_args(
                            "app.undid_item_s",
                            &[("0", (done.len()).to_string())],
                        ),
                        false,
                    );
                } else {
                    self.report_toggle(&done, &errors);
                }
            }
            UndoOp::Update(rec) => self.swap_update(rec, true),
            UndoOp::Delete(rec) => self.swap_delete(rec, true),
        }
        true
    }

    pub fn redo(&mut self) {
        if self.busy() {
            return;
        }
        let Some(op) = self.redo.pop() else {
            self.set_message(crate::t!("app.nothing_more_to_redo"), false);
            return;
        };
        match op {
            UndoOp::Toggle(group) => {
                let (keys, done, errors) = self.apply_group(&group);
                self.refresh();
                if let Some(&first) = done.first() {
                    self.goto_entry(first);
                }
                if !keys.is_empty() {
                    self.undo.push(UndoOp::Toggle(keys));
                }
                if errors.is_empty() {
                    self.set_message(
                        crate::i18n::tr_args(
                            "app.redid_item_s",
                            &[("0", (done.len()).to_string())],
                        ),
                        false,
                    );
                } else {
                    self.report_toggle(&done, &errors);
                }
            }
            UndoOp::Update(rec) => self.swap_update(rec, false),
            UndoOp::Delete(rec) => self.swap_delete(rec, false),
        }
    }

    /// 更新の取り消し (`undo = true`) ややり直し。ファイルのリネームだけで行い、再ダウンロードしない。
    fn swap_update(&mut self, rec: UpdateRecord, undo: bool) {
        let mut kept = Vec::new();
        let mut errors = Vec::new();
        for item in &rec.items {
            match self.swap_update_item(&rec.backup_dir, item, undo) {
                Ok(new_item) => kept.push(new_item),
                Err(e) => errors.push(e),
            }
        }
        let n = kept.len();
        if !kept.is_empty() {
            let new_rec = UpdateRecord {
                backup_dir: rec.backup_dir.clone(),
                items: kept,
            };
            if undo {
                self.redo.push(UndoOp::Update(new_rec));
            } else {
                self.undo.push(UndoOp::Update(new_rec));
            }
        }
        sort_entries(&mut self.entries);
        self.refresh();
        let verb = if undo {
            crate::t!("app.undone")
        } else {
            crate::t!("app.redone")
        };
        if errors.is_empty() {
            self.set_message(
                crate::i18n::tr_args(
                    "app.update_s",
                    &[("n", (n).to_string()), ("verb", (verb).to_string())],
                ),
                false,
            );
        } else {
            self.set_message(
                crate::i18n::tr_args(
                    "app.update_s_failed",
                    &[
                        ("n", (n).to_string()),
                        ("verb", (verb).to_string()),
                        ("0", (errors.join(" / ")).to_string()),
                    ],
                ),
                true,
            );
        }
    }

    fn swap_update_item(
        &mut self,
        backup_dir: &Path,
        item: &UpdateItem,
        undo: bool,
    ) -> Result<UpdateItem, String> {
        let name = item.old_entry.name.clone();
        // 現在そのファイルが居るエントリ (有効/無効が切り替えられていても追従する)
        let (present, restored) = if undo {
            (&item.new_entry, &item.old_entry)
        } else {
            (&item.old_entry, &item.new_entry)
        };
        let key = base_key(&present.path);
        let idx = self
            .entries
            .iter()
            .position(|e| base_key(&e.path) == key)
            .ok_or_else(|| {
                crate::i18n::tr_args("app.the_mod_was_not", &[("name", (name).to_string())])
            })?;
        let cur_path = self.entries[idx].path.clone();
        if !cur_path.exists() {
            return Err(crate::i18n::tr_args(
                "app.not_found",
                &[
                    ("name", (name).to_string()),
                    ("0", (cur_path.display()).to_string()),
                ],
            ));
        }
        let mut new_item = item.clone();
        if undo {
            if !item.backup_path.exists() {
                return Err(crate::i18n::tr_args(
                    "app.backup_not_found",
                    &[
                        ("name", (name).to_string()),
                        ("0", (item.backup_path.display()).to_string()),
                    ],
                ));
            }
            let undone_dir = backup_dir.join("undone");
            std::fs::create_dir_all(&undone_dir).map_err(|e| format!("{name}: {e}"))?;
            let file = cur_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let dest = unique_path(&undone_dir, &file);
            move_file(&cur_path, &dest).map_err(|e| format!("{name}: {e}"))?;
            if restored.path.symlink_metadata().is_ok() {
                let _ = move_file(&dest, &cur_path);
                return Err(crate::i18n::tr_args(
                    "app.already_exists",
                    &[
                        ("name", (name).to_string()),
                        ("0", (restored.path.display()).to_string()),
                    ],
                ));
            }
            if let Err(e) = move_file(&item.backup_path, &restored.path) {
                let _ = move_file(&dest, &cur_path);
                return Err(format!("{name}: {e}"));
            }
            new_item.undone_path = Some(dest);
        } else {
            let undone = item
                .undone_path
                .clone()
                .filter(|p| p.exists())
                .ok_or_else(|| {
                    crate::i18n::tr_args(
                        "app.the_reverted_new_file",
                        &[("name", (name).to_string())],
                    )
                })?;
            if item.backup_path.symlink_metadata().is_ok() {
                return Err(crate::i18n::tr_args(
                    "app.already_exists",
                    &[
                        ("name", (name).to_string()),
                        ("0", (item.backup_path.display()).to_string()),
                    ],
                ));
            }
            move_file(&cur_path, &item.backup_path).map_err(|e| format!("{name}: {e}"))?;
            if restored.path.symlink_metadata().is_ok() {
                let _ = move_file(&item.backup_path, &cur_path);
                return Err(crate::i18n::tr_args(
                    "app.already_exists",
                    &[
                        ("name", (name).to_string()),
                        ("0", (restored.path.display()).to_string()),
                    ],
                ));
            }
            if let Err(e) = move_file(&undone, &restored.path) {
                let _ = move_file(&item.backup_path, &cur_path);
                return Err(format!("{name}: {e}"));
            }
            new_item.undone_path = None;
        }
        self.entries[idx] = restored.clone();
        Ok(new_item)
    }

    // ---------- 検索 ----------

    fn start_search(&mut self, forward: bool) {
        self.count = None;
        self.input.clear();
        self.mode = Mode::Search {
            forward,
            origin: self.cursor,
        };
    }

    fn cancel_input(&mut self) {
        if let Mode::Search { origin, .. } = self.mode {
            self.goto(origin);
        }
        self.mode = Mode::Normal;
        self.input.clear();
    }

    /// `from` の次の行から探す。見つかった (行, 折り返したか) を返す。
    fn find(&self, from: usize, forward: bool, pat: &str) -> Option<(usize, bool)> {
        let n = self.view.len();
        if n == 0 || pat.is_empty() {
            return None;
        }
        let pat = pat.to_lowercase();
        for step in 1..=n {
            let (idx, wrapped) = if forward {
                let raw = from + step;
                (raw % n, raw >= n)
            } else {
                let raw = from as isize - step as isize;
                (raw.rem_euclid(n as isize) as usize, raw < 0)
            };
            if matches_pattern(&self.entries[self.view[idx]], &pat) {
                return Some((idx, wrapped));
            }
        }
        None
    }

    fn handle_search_key(&mut self, key: KeyEvent) {
        let Mode::Search { forward, origin } = self.mode else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.cancel_input(),
            KeyCode::Backspace => {
                if self.input.pop().is_none() {
                    self.cancel_input();
                } else {
                    self.incremental(forward, origin);
                }
            }
            KeyCode::Enter => {
                let pat = if self.input.is_empty() {
                    self.last_search.clone()
                } else {
                    Some(self.input.clone())
                };
                self.mode = Mode::Normal;
                self.input.clear();
                self.cursor = origin;
                match pat {
                    None => self.set_message(crate::t!("app.e35_no_previous_search"), true),
                    Some(p) => {
                        self.last_search = Some(p);
                        self.last_forward = forward;
                        self.hlsearch = true;
                        self.search_from_cursor(forward, 1);
                    }
                }
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.input.push(c);
                self.incremental(forward, origin);
            }
            _ => {}
        }
    }

    fn incremental(&mut self, forward: bool, origin: usize) {
        match self.find(origin, forward, &self.input) {
            Some((i, _)) => self.goto(i),
            None => self.goto(origin),
        }
    }

    /// 最後の検索パターンで `times` 回移動する。
    fn search_from_cursor(&mut self, forward: bool, times: usize) {
        let Some(pat) = self.last_search.clone() else {
            self.set_message(crate::t!("app.e35_no_previous_search"), true);
            return;
        };
        let mut wrapped_any = false;
        for _ in 0..times.max(1) {
            match self.find(self.cursor, forward, &pat) {
                Some((i, w)) => {
                    self.cursor = i;
                    wrapped_any |= w;
                }
                None => {
                    self.set_message(
                        crate::i18n::tr_args(
                            "app.e486_pattern_not_found",
                            &[("pat", (pat).to_string())],
                        ),
                        true,
                    );
                    return;
                }
            }
        }
        if wrapped_any {
            let m = if forward {
                crate::t!("app.search_hit_bottom_continuing")
            } else {
                crate::t!("app.search_hit_top_continuing")
            };
            self.set_message(m, false);
        } else {
            let dir = if forward { '/' } else { '?' };
            self.set_message(format!("{dir}{pat}"), false);
        }
    }

    fn repeat_search(&mut self, reverse: bool, times: usize) {
        self.hlsearch = self.last_search.is_some();
        let forward = self.last_forward != reverse;
        self.search_from_cursor(forward, times);
    }

    // ---------- コマンドライン ----------

    fn handle_command_key(&mut self, key: KeyEvent) -> Option<Effect> {
        match key.code {
            KeyCode::Esc => self.cancel_input(),
            KeyCode::Backspace => {
                if self.input.pop().is_none() {
                    self.cancel_input();
                }
            }
            KeyCode::Enter => {
                let cmd = std::mem::take(&mut self.input);
                self.mode = Mode::Normal;
                return self.run_command(cmd.trim());
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.input.push(c);
            }
            _ => {}
        }
        None
    }

    fn run_export(&mut self, args: &str) {
        let mut it = args.splitn(2, char::is_whitespace);
        let fmt = it.next().unwrap_or("");
        let path = it.next().map(str::trim).filter(|p| !p.is_empty());
        let Some(fmt) = ExportFormat::parse(fmt) else {
            self.set_message(crate::t!("app.e474_specify_a_format"), true);
            return;
        };
        match write_export(&self.visible_entries(), fmt, path) {
            Ok((n, shown)) => self.set_message(
                crate::i18n::tr_args(
                    "app.exported_item_s_to",
                    &[("n", (n).to_string()), ("shown", (shown).to_string())],
                ),
                false,
            ),
            Err(e) => self.set_message(
                crate::i18n::tr_args("app.export_failed", &[("e", format!("{:#}", e))]),
                true,
            ),
        }
    }

    pub fn set_filter(&mut self, f: Filter) {
        self.filter = f;
        self.rebuild_view();
        self.set_message(
            crate::i18n::tr_args(
                "app.filter",
                &[
                    ("0", (f.label()).to_string()),
                    ("1", (self.view.len()).to_string()),
                ],
            ),
            false,
        );
    }

    pub fn set_sort(&mut self, k: SortKey) {
        self.sort = k;
        self.rebuild_view();
        self.set_message(
            crate::i18n::tr_args("app.sort", &[("0", (k.label()).to_string())]),
            false,
        );
    }

    pub fn run_command(&mut self, cmd: &str) -> Option<Effect> {
        match cmd {
            "" => {}
            "q" | "q!" | "qa" | "qa!" | "quit" | "wq" | "x" | "xa" | "wqa" => {
                self.should_quit = true;
            }
            "$" => self.goto(self.last_index()),
            "e" | "e!" | "reload" | "edit" => {
                if self.busy() {
                    return None;
                }
                return self.request_reload();
            }
            "d" | "delete" => self.delete_selected(),
            "update" => self.update_selected(),
            "update all" => self.update_all(),
            "h" | "help" => self.show_help = true,
            "noh" | "nohlsearch" => self.hlsearch = false,
            c if c == "export" || c.starts_with("export ") => {
                self.run_export(c["export".len()..].trim());
            }
            c if c == "filter" || c.starts_with("filter ") => {
                match Filter::parse(c["filter".len()..].trim()) {
                    Some(f) => self.set_filter(f),
                    None => self.set_message(crate::t!("app.e474_invalid_argument_all"), true),
                }
            }
            c if c == "sort" || c.starts_with("sort ") => {
                match SortKey::parse(c["sort".len()..].trim()) {
                    Some(k) => self.set_sort(k),
                    None => self.set_message(crate::t!("app.e474_invalid_argument_name"), true),
                }
            }
            _ => {
                if let Ok(n) = cmd.parse::<usize>() {
                    self.goto_line(n);
                } else {
                    self.set_message(
                        crate::i18n::tr_args(
                            "app.e492_not_an_editor",
                            &[("cmd", (cmd).to_string())],
                        ),
                        true,
                    );
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mods::scan_dir;
    use crate::mods::testutil::fabric_jar;
    use ratatui::crossterm::event::KeyEventKind;
    use ratatui::crossterm::event::KeyEventState;

    fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent {
            code,
            modifiers: mods,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    /// vim 風の記法 (`5j`, `<C-d>`, `<Esc>`, `<CR>`, `<BS>`, `<Space>`) でキーを送る。
    fn press(app: &mut App, keys: &str) -> Vec<Effect> {
        let mut effects = Vec::new();
        let chars: Vec<char> = keys.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let k = if chars[i] == '<' {
                let end = chars[i..].iter().position(|&c| c == '>').unwrap() + i;
                let tok: String = chars[i + 1..end].iter().collect();
                i = end;
                match tok.as_str() {
                    "Esc" => key(KeyCode::Esc, KeyModifiers::NONE),
                    "CR" => key(KeyCode::Enter, KeyModifiers::NONE),
                    "BS" => key(KeyCode::Backspace, KeyModifiers::NONE),
                    "Space" => key(KeyCode::Char(' '), KeyModifiers::NONE),
                    "Down" => key(KeyCode::Down, KeyModifiers::NONE),
                    "F1" => key(KeyCode::F(1), KeyModifiers::NONE),
                    t if t.starts_with("C-") => key(
                        KeyCode::Char(t.chars().nth(2).unwrap()),
                        KeyModifiers::CONTROL,
                    ),
                    t => panic!("unknown token {t}"),
                }
            } else {
                key(KeyCode::Char(chars[i]), KeyModifiers::NONE)
            };
            i += 1;
            effects.extend(app.handle_key(k));
        }
        effects
    }

    /// name00..name{n-1} を持つフォルダと App を作る。
    fn setup(names: &[&str]) -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        for n in names {
            let file = format!("{n}.jar");
            std::fs::write(dir.path().join(&file), fabric_jar(n, n, "1.0")).unwrap();
        }
        let mut app = App::new(dir.path().to_path_buf(), None, None, Options::default());
        app.set_entries(scan_dir(dir.path()).unwrap());
        (dir, app)
    }

    fn numbered(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("mod{i:02}")).collect()
    }

    fn setup_n(n: usize) -> (tempfile::TempDir, App) {
        let names = numbered(n);
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        setup(&refs)
    }

    fn enabled_states(app: &App) -> Vec<bool> {
        app.entries.iter().map(|e| e.enabled).collect()
    }

    #[test]
    fn count_motions() {
        let (_d, mut app) = setup_n(30);
        press(&mut app, "5j");
        assert_eq!(app.cursor, 5);
        press(&mut app, "2k");
        assert_eq!(app.cursor, 3);
        press(&mut app, "100j");
        assert_eq!(app.cursor, 29);
        press(&mut app, "100k");
        assert_eq!(app.cursor, 0);
        press(&mut app, "12G");
        assert_eq!(app.cursor, 11);
        press(&mut app, "G");
        assert_eq!(app.cursor, 29);
        press(&mut app, "gg");
        assert_eq!(app.cursor, 0);
        press(&mut app, "3gg");
        assert_eq!(app.cursor, 2);
        press(&mut app, "999G");
        assert_eq!(app.cursor, 29);
        press(&mut app, "<Down><Down>");
        assert_eq!(app.cursor, 29);
    }

    #[test]
    fn zero_without_count_is_ignored_and_esc_clears() {
        let (_d, mut app) = setup_n(30);
        press(&mut app, "0");
        assert_eq!(app.showcmd(), "");
        press(&mut app, "1");
        press(&mut app, "0");
        assert_eq!(app.showcmd(), "10");
        press(&mut app, "<Esc>j");
        assert_eq!(app.cursor, 1);
        press(&mut app, "g");
        assert_eq!(app.showcmd(), "g");
        press(&mut app, "<Esc>");
        assert_eq!(app.showcmd(), "");
        assert!(!app.should_quit);
    }

    #[test]
    fn paging_and_hml() {
        let (_d, mut app) = setup_n(50);
        app.view_rows = 10;
        press(&mut app, "<C-d>");
        assert_eq!(app.cursor, 5);
        press(&mut app, "<C-u>");
        assert_eq!(app.cursor, 0);
        press(&mut app, "<C-f>");
        assert_eq!(app.cursor, 8);
        press(&mut app, "<C-b>");
        assert_eq!(app.cursor, 0);
        *app.table.offset_mut() = 20;
        press(&mut app, "H");
        assert_eq!(app.cursor, 20);
        press(&mut app, "L");
        assert_eq!(app.cursor, 29);
        press(&mut app, "M");
        assert_eq!(app.cursor, 24);
        press(&mut app, "3H");
        assert_eq!(app.cursor, 22);
        press(&mut app, "2L");
        assert_eq!(app.cursor, 28);
    }

    #[test]
    fn empty_list_is_safe() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::new(dir.path().into(), None, None, Options::default());
        app.set_entries(scan_dir(dir.path()).unwrap());
        press(
            &mut app,
            "jkGgg5j<C-d><C-u><C-f><C-b>HML<Space><CR>vV<Esc>u<C-r>/foo<CR>n:5<CR>:$<CR>",
        );
        assert_eq!(app.cursor, 0);
        assert_eq!(app.ruler(), "0/0");
    }

    #[test]
    fn toggle_with_space_and_undo_redo() {
        let (d, mut app) = setup(&["aaa", "bbb", "ccc"]);
        press(&mut app, "j<Space>");
        assert_eq!(enabled_states(&app), [true, false, true]);
        assert!(d.path().join("bbb.jar.disabled").exists());
        press(&mut app, "<CR>");
        assert_eq!(enabled_states(&app), [true, true, true]);
        press(&mut app, "u");
        assert_eq!(enabled_states(&app), [true, false, true]);
        press(&mut app, "u");
        assert_eq!(enabled_states(&app), [true, true, true]);
        press(&mut app, "u");
        assert!(app.message.as_ref().unwrap().text.contains("戻せません"));
        press(&mut app, "<C-r>");
        assert_eq!(enabled_states(&app), [true, false, true]);
        press(&mut app, "<C-r>");
        assert_eq!(enabled_states(&app), [true, true, true]);
        press(&mut app, "<C-r>");
        assert!(
            app.message
                .as_ref()
                .unwrap()
                .text
                .contains("やり直せません")
        );
        // 新しい切り替えで redo は消える
        press(&mut app, "u<Space>");
        press(&mut app, "<C-r>");
        assert!(
            app.message
                .as_ref()
                .unwrap()
                .text
                .contains("やり直せません")
        );
    }

    #[test]
    fn visual_range_toggle_is_one_undo_group() {
        let (d, mut app) = setup(&["a", "b", "c", "d"]);
        press(&mut app, "jvj");
        assert_eq!(app.visual_range(), Some((1, 2)));
        press(&mut app, "<Space>");
        assert_eq!(app.mode, Mode::Normal);
        assert_eq!(enabled_states(&app), [true, false, false, true]);
        assert!(d.path().join("c.jar.disabled").exists());
        press(&mut app, "u");
        assert_eq!(enabled_states(&app), [true, true, true, true]);
        press(&mut app, "<C-r>");
        assert_eq!(enabled_states(&app), [true, false, false, true]);
        // 逆方向の範囲と Esc での解除
        press(&mut app, "G<Esc>Vkk");
        assert_eq!(app.visual_range(), Some((1, 3)));
        press(&mut app, "<Esc>");
        assert_eq!(app.mode, Mode::Normal);
        assert_eq!(enabled_states(&app), [true, false, false, true]);
        press(&mut app, "vv");
        assert_eq!(app.mode, Mode::Normal);
    }

    #[test]
    fn toggle_conflict_shows_error_and_no_undo_entry() {
        let (d, mut app) = setup(&["a", "b"]);
        std::fs::write(d.path().join("a.jar.disabled"), b"other").unwrap();
        press(&mut app, "<Space>");
        let m = app.message.clone().unwrap();
        assert!(m.error);
        assert!(m.text.contains("既に存在"));
        assert!(app.entries[0].enabled);
        press(&mut app, "u");
        assert!(app.message.as_ref().unwrap().text.contains("戻せません"));
    }

    #[test]
    fn search_incremental_enter_and_repeat() {
        // ソート後: alpha(0) alphabet(1) beta(2) delta(3) gamma(4)
        let (_d, mut app) = setup(&["alpha", "beta", "gamma", "alphabet", "delta"]);
        press(&mut app, "/alp");
        assert!(matches!(app.mode, Mode::Search { .. }));
        assert_eq!(app.cursor, 1);
        press(&mut app, "<BS><BS><BS>");
        assert_eq!(app.cursor, 0);
        press(&mut app, "<BS>");
        assert_eq!(app.mode, Mode::Normal);
        // Esc は元の位置へ戻す
        press(&mut app, "/gam");
        assert_eq!(app.cursor, 4);
        press(&mut app, "<Esc>");
        assert_eq!(app.cursor, 0);
        assert!(!app.hlsearch);
        // Enter で確定 (大文字小文字は無視)
        press(&mut app, "/ALPHA<CR>");
        assert_eq!(app.cursor, 1);
        assert!(app.hlsearch);
        // n は折り返す
        press(&mut app, "n");
        assert_eq!(app.cursor, 0);
        assert!(
            app.message
                .as_ref()
                .unwrap()
                .text
                .contains("先頭から続けます")
        );
        press(&mut app, "N");
        assert_eq!(app.cursor, 1);
        assert!(
            app.message
                .as_ref()
                .unwrap()
                .text
                .contains("末尾から続けます")
        );
        // ファイル名にもマッチする
        press(&mut app, "gg/beta.jar<CR>");
        assert_eq!(app.cursor, 2);
        // 空 Enter で直前のパターンを繰り返す
        press(&mut app, "gg/<CR>");
        assert_eq!(app.cursor, 2);
        // 後方検索
        press(&mut app, "G?alp<CR>");
        assert_eq!(app.cursor, 1);
        press(&mut app, "n");
        assert_eq!(app.cursor, 0);
        press(&mut app, "n");
        assert_eq!(app.cursor, 1);
        assert!(
            app.message
                .as_ref()
                .unwrap()
                .text
                .contains("末尾から続けます")
        );
        press(&mut app, "N");
        assert_eq!(app.cursor, 0);
        assert!(
            app.message
                .as_ref()
                .unwrap()
                .text
                .contains("先頭から続けます")
        );
        press(&mut app, ":noh<CR>");
        assert!(!app.hlsearch);
    }

    #[test]
    fn search_not_found_and_no_previous() {
        let (_d, mut app) = setup(&["alpha", "beta"]);
        press(&mut app, "n");
        assert!(app.message.as_ref().unwrap().text.starts_with("E35"));
        press(&mut app, "/zzz<CR>");
        let m = app.message.clone().unwrap();
        assert!(m.error);
        assert_eq!(m.text, "E486: パターンが見つかりません: zzz");
        assert_eq!(app.cursor, 0);
        press(&mut app, "/<CR>");
        assert!(app.message.as_ref().unwrap().text.starts_with("E486"));
    }

    #[test]
    fn search_count_repeat() {
        let (_d, mut app) = setup(&["x1", "x2", "x3", "x4"]);
        press(&mut app, "/x<CR>");
        assert_eq!(app.cursor, 1);
        press(&mut app, "2n");
        assert_eq!(app.cursor, 3);
    }

    #[test]
    fn commands() {
        let (_d, mut app) = setup_n(20);
        press(&mut app, ":5<CR>");
        assert_eq!(app.cursor, 4);
        press(&mut app, ":$<CR>");
        assert_eq!(app.cursor, 19);
        press(&mut app, ":foo<CR>");
        let m = app.message.clone().unwrap();
        assert!(m.error);
        assert_eq!(m.text, "E492: 不明なコマンド: foo");
        press(&mut app, ":h<CR>");
        assert!(app.show_help);
        press(&mut app, "x");
        assert!(!app.show_help);
        assert!(!app.should_quit);
        press(&mut app, ":help<CR>");
        assert!(app.show_help);
        press(&mut app, "<Esc>");
        press(&mut app, "<F1>");
        assert!(app.show_help);
        press(&mut app, "q");
        assert!(!app.should_quit, "ヘルプ中のキーはヘルプを閉じるだけ");
        for cmd in ["q", "q!", "qa", "wq", "x"] {
            app.should_quit = false;
            press(&mut app, &format!(":{cmd}<CR>"));
            assert!(app.should_quit, "{cmd}");
        }
        // Esc / 空 BS でコマンドライン取り消し
        press(&mut app, ":abc<Esc>");
        assert_eq!(app.mode, Mode::Normal);
        press(&mut app, ":<BS>");
        assert_eq!(app.mode, Mode::Normal);
    }

    #[test]
    fn reload_commands_emit_effect_and_bump_generation() {
        let (_d, mut app) = setup_n(3);
        let g = app.generation;
        let eff = press(&mut app, "r");
        assert!(matches!(eff.as_slice(), [Effect::Reload]));
        assert_eq!(app.generation, g + 1);
        for cmd in [":e<CR>", ":e!<CR>", ":reload<CR>"] {
            let eff = press(&mut app, cmd);
            assert!(matches!(eff.as_slice(), [Effect::Reload]), "{cmd}");
        }
    }

    #[test]
    fn quit_keys() {
        for keys in ["q", "ZZ", "ZQ", "<C-c>"] {
            let (_d, mut app) = setup_n(2);
            press(&mut app, keys);
            assert!(app.should_quit, "{keys}");
        }
        let (_d, mut app) = setup_n(2);
        press(&mut app, "Z<Esc>Z");
        assert!(!app.should_quit);
    }

    #[test]
    fn stale_generation_events_are_dropped() {
        let (_d, mut app) = setup_n(2);
        let sha = app.entries[0].sha1.clone();
        app.entries[0].update = UpdateStatus::Pending;
        app.generation = 5;
        app.handle_event(AppEvent::Check {
            generation: 4,
            msg: CheckMsg::Status(sha.clone(), UpdateStatus::NotFound),
        });
        assert_eq!(app.entries[0].update, UpdateStatus::Pending);
        app.handle_event(AppEvent::Check {
            generation: 5,
            msg: CheckMsg::Status(sha, UpdateStatus::NotFound),
        });
        assert_eq!(app.entries[0].update, UpdateStatus::NotFound);
        // 古い走査結果も無視される
        let before = app.entries.len();
        app.handle_event(AppEvent::Scanned {
            generation: 4,
            result: Ok(Vec::new()),
        });
        assert_eq!(app.entries.len(), before);
    }

    #[test]
    fn scan_result_starts_check_and_header_reflects_detection() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.jar"), fabric_jar("a", "A", "1")).unwrap();
        let mut app = App::new(dir.path().into(), None, None, Options::default());
        let entries = scan_dir(dir.path()).unwrap();
        let eff = app.handle_event(AppEvent::Scanned {
            generation: 1,
            result: Ok(entries),
        });
        match eff {
            Some(Effect::StartCheck { generation, items }) => {
                assert_eq!(generation, 1);
                assert_eq!(items.len(), 1);
                assert_eq!(items[0].loader, Some(Loader::Fabric));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(app.target_title(), " MC ? / ? ");
        app.handle_event(AppEvent::Check {
            generation: 1,
            msg: CheckMsg::Detected {
                mc: Some("1.20.1".into()),
                loader: Some(Loader::Fabric),
            },
        });
        assert_eq!(app.target_title(), " MC 1.20.1 / Fabric (自動推定) ");
        let mut app2 = App::new(
            dir.path().into(),
            Some("1.21.1".into()),
            Some(Loader::Quilt),
            Options::default(),
        );
        assert_eq!(app2.target_title(), " MC 1.21.1 / Quilt ");
        app2.apply_check(CheckMsg::Detected {
            mc: Some("9.9".into()),
            loader: None,
        });
        assert_eq!(app2.target_title(), " MC 1.21.1 / Quilt ");
    }

    #[test]
    fn offline_marks_skipped_and_no_check() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.jar"), fabric_jar("a", "A", "1")).unwrap();
        let mut app = App::new(dir.path().into(), None, None, Options { offline: true });
        let entries = scan_dir(dir.path()).unwrap();
        let eff = app.handle_event(AppEvent::Scanned {
            generation: 1,
            result: Ok(entries),
        });
        assert!(eff.is_none());
        assert_eq!(app.entries[0].update, UpdateStatus::Skipped("-".into()));
    }

    #[test]
    fn counts_title() {
        let (_d, mut app) = setup(&["a", "b", "c"]);
        press(&mut app, "<Space>");
        app.entries[2].update = UpdateStatus::Available {
            source: crate::api::Source::Modrinth,
            latest: "2".into(),
        };
        assert_eq!(app.counts_title(), " 3件 | 有効 2 | 無効 1 | 更新 1 ");
    }

    #[test]
    fn reload_keeps_cursor_on_same_mod() {
        let (d, mut app) = setup(&["a", "b", "c"]);
        press(&mut app, "j<Space>");
        std::fs::write(d.path().join("0.jar"), fabric_jar("0", "0", "1")).unwrap();
        app.set_entries(scan_dir(d.path()).unwrap());
        assert_eq!(app.entries[app.cursor].name, "b");
    }
}
