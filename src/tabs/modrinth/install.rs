//! Modrinth タブからの導入 (確認 → 依存の解決 → ダウンロード → 差し替え)。
//!
//! 実際のファイル操作は `crate::update::run_installs` (更新の適用と同じ .part → SHA1 検証 →
//! バックアップ → 差し替え)。依存は 1 段だけ解決する (依存の依存までは辿らない)。

use std::path::PathBuf;

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use super::{BrowseReq, BrowseRes, ModrinthTab, Out, ProjectVersion, ShellEffect};
use crate::update::{InstallItem, InstallMsg, backup_root_name};

/// 依存の確認に使う世代の目印 (通常の世代と混ざらないようにする)。
pub(super) const PLAN_BIT: u64 = 1 << 62;

/// 導入済みのファイル。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledRef {
    pub path: PathBuf,
    pub enabled: bool,
    pub version: String,
}

#[derive(Debug)]
pub(super) struct Confirm {
    pub prompt: String,
    pub items: Vec<InstallItem>,
}

#[derive(Debug)]
struct Dep {
    id: String,
    title: Option<String>,
    titled: bool,
    versions: Option<Result<Vec<ProjectVersion>, String>>,
}

#[derive(Debug)]
pub(super) struct Plan {
    gen_: u64,
    main: InstallItem,
    incompatible: bool,
    plugin: bool,
    deps: Vec<Dep>,
}

impl ModrinthTab {
    fn refs(&self, id: &str) -> Vec<InstalledRef> {
        self.installed
            .get(id)
            .into_iter()
            .chain(self.recent.get(id))
            .flatten()
            .cloned()
            .collect()
    }

    /// `I`: 一覧では最新の対応版、詳細では選択中のバージョンの導入を確認する。
    pub(super) fn install_key(&mut self, out: &mut Out) {
        if self.offline {
            out.error(crate::t!("modrinth.install.offline"));
            return;
        }
        if self.installing {
            out.error(crate::t!("modrinth.install.busy"));
            return;
        }
        if self.detail.is_none() {
            let Some(hit) = self.hits.get(self.cursor).cloned() else {
                out.error(crate::t!("modrinth.no_selection"));
                return;
            };
            let id = hit.project_id.clone();
            self.start_detail(id, Some(hit), true, out);
            return;
        }
        let idx = self.detail.as_ref().map(|d| d.vsel).unwrap_or(0);
        match self.detail.as_ref().and_then(|d| d.versions.as_ref()) {
            None => out.error(crate::t!("modrinth.install.versions_loading")),
            Some(Err(e)) => out.error(crate::t!("modrinth.err", e = e.clone())),
            Some(Ok(v)) if v.is_empty() => out.error(crate::t!("modrinth.install.no_version")),
            Some(Ok(_)) => self.begin_plan(idx, out),
        }
    }

    /// バージョン一覧が届いた。一覧から `I` で来ていたら最新の対応版を選ぶ。
    pub(super) fn after_versions(&mut self, id: &str, out: &mut Out) {
        let mc = self.mc.clone();
        let loaders = self.loader_names();
        let Some(d) = self
            .detail
            .as_mut()
            .filter(|d| d.id == id && d.want_install)
        else {
            return;
        };
        d.want_install = false;
        let Some(Ok(v)) = d.versions.as_ref() else {
            return;
        };
        match v.iter().position(|x| x.compatible(mc.as_deref(), &loaders)) {
            Some(i) => {
                if let Some(d) = self.detail.as_mut() {
                    d.vsel = i;
                    d.follow_sel = true;
                }
                self.begin_plan(i, out);
            }
            None => out.error(crate::t!("modrinth.install.no_compatible")),
        }
    }

    fn make_item(
        &self,
        project_id: &str,
        title: &str,
        v: &ProjectVersion,
        plugin: bool,
    ) -> Result<InstallItem, String> {
        let file = v
            .primary_file()
            .ok_or_else(|| crate::t!("modrinth.install.no_file"))?;
        let sha1 = file
            .hashes
            .get("sha1")
            .filter(|s| !s.is_empty())
            .cloned()
            .ok_or_else(|| crate::t!("update.cannot_verify_no_sha1"))?;
        let replaces = self
            .refs(project_id)
            .first()
            .map(|r| (r.path.clone(), r.enabled));
        Ok(InstallItem {
            project_id: project_id.to_string(),
            title: title.to_string(),
            version_number: v.version_number.clone(),
            filename: file.filename.clone(),
            url: file.url.clone(),
            sha1,
            replaces,
            dir: if plugin {
                self.plugins_dir.clone()
            } else {
                self.mods_dir.clone()
            },
        })
    }

    fn begin_plan(&mut self, idx: usize, out: &mut Out) {
        let Some(d) = &self.detail else { return };
        let Some(Ok(versions)) = &d.versions else {
            return;
        };
        let Some(v) = versions.get(idx).cloned() else {
            return;
        };
        let project_id = d.id.clone();
        let title = d
            .project
            .as_ref()
            .map(|p| p.title.clone())
            .or_else(|| d.hit.as_ref().map(|h| h.title.clone()))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| project_id.clone());
        let plugin = d
            .project
            .as_ref()
            .map(|p| p.project_type == "plugin")
            .or_else(|| d.hit.as_ref().map(|h| h.project_type == "plugin"))
            .unwrap_or(self.plugin);
        let main = match self.make_item(&project_id, &title, &v, plugin) {
            Ok(i) => i,
            Err(e) => {
                out.error(crate::t!("modrinth.err", e = e));
                return;
            }
        };
        let incompatible = !v.compatible(self.mc.as_deref(), &self.loader_names());
        let dep_ids: Vec<String> = v
            .required_dep_ids()
            .into_iter()
            .filter(|i| *i != project_id && !self.is_installed(i))
            .collect();
        self.plan_n += 1;
        let gen_ = PLAN_BIT | self.plan_n;
        let plan = Plan {
            gen_,
            main,
            incompatible,
            plugin,
            deps: dep_ids
                .iter()
                .map(|id| Dep {
                    id: id.clone(),
                    title: None,
                    titled: false,
                    versions: None,
                })
                .collect(),
        };
        if plan.deps.is_empty() {
            self.finish_plan(plan);
            return;
        }
        let mc: Vec<String> = self.mc.clone().into_iter().collect();
        let loaders = self.loader_names();
        for id in dep_ids {
            self.send(gen_, BrowseReq::Project(id.clone()), out);
            self.send(
                gen_,
                BrowseReq::Versions {
                    id,
                    loaders: loaders.clone(),
                    game_versions: mc.clone(),
                },
                out,
            );
        }
        self.plan = Some(plan);
        out.info(crate::t!("modrinth.install.checking_deps"));
    }

    pub(super) fn apply_plan(&mut self, generation: u64, res: BrowseRes, _out: &mut Out) {
        let Some(plan) = self.plan.as_mut().filter(|p| p.gen_ == generation) else {
            return;
        };
        match res {
            BrowseRes::Project { id, result } => {
                if let Some(d) = plan.deps.iter_mut().find(|d| d.id == id) {
                    d.titled = true;
                    d.title = result.ok().map(|p| p.title).filter(|t| !t.is_empty());
                }
            }
            BrowseRes::Versions { id, result, .. } => {
                if let Some(d) = plan.deps.iter_mut().find(|d| d.id == id) {
                    d.versions = Some(result);
                }
            }
            BrowseRes::Search { .. } => {}
        }
        if plan.deps.iter().all(|d| d.titled && d.versions.is_some())
            && let Some(plan) = self.plan.take()
        {
            self.finish_plan(plan);
        }
    }

    /// 依存が出そろったので、確認の文を作る。
    fn finish_plan(&mut self, plan: Plan) {
        let mc = self.mc.clone();
        let loaders = self.loader_names();
        let mut resolved: Vec<InstallItem> = Vec::new();
        let mut missing: Vec<String> = Vec::new();
        for d in &plan.deps {
            let name = d.title.clone().unwrap_or_else(|| d.id.clone());
            match &d.versions {
                Some(Ok(list)) => {
                    match list
                        .iter()
                        .find(|v| v.compatible(mc.as_deref(), &loaders))
                        .map(|v| self.make_item(&d.id, &name, v, plan.plugin))
                    {
                        Some(Ok(item)) => resolved.push(item),
                        Some(Err(e)) => missing.push(format!("{name} ({e})")),
                        None => missing.push(name),
                    }
                }
                Some(Err(e)) => missing.push(format!("{name} ({e})")),
                None => missing.push(name),
            }
        }
        let main = &plan.main;
        let mut extra = String::new();
        if let Some((old, enabled)) = &main.replaces {
            extra.push_str(&crate::t!(
                "modrinth.install.replace",
                old = old
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                backup = backup_root_name(old.parent().unwrap_or(&main.dir))
            ));
            if !enabled {
                extra.push_str(&crate::t!("modrinth.install.keep_disabled"));
            }
        }
        if plan.incompatible {
            extra.push_str(&crate::t!("modrinth.install.incompatible"));
        }
        if !resolved.is_empty() {
            let list: Vec<String> = resolved
                .iter()
                .map(|i| format!("{} {}", i.title, i.version_number))
                .collect();
            extra.push_str(&crate::t!("modrinth.install.deps", list = list.join(", ")));
        }
        if !missing.is_empty() {
            extra.push_str(&crate::t!(
                "modrinth.install.deps_missing",
                list = missing.join(", ")
            ));
        }
        let dir = main
            .replaces
            .as_ref()
            .and_then(|(p, _)| p.parent().map(PathBuf::from))
            .unwrap_or_else(|| main.dir.clone());
        let prompt = crate::t!(
            "modrinth.install.confirm",
            title = main.title.clone(),
            ver = main.version_number.clone(),
            file = main.filename.clone(),
            dir = dir.display().to_string(),
            extra = extra
        );
        let mut items = resolved;
        items.push(plan.main);
        self.confirm = Some(Confirm { prompt, items });
    }

    pub fn confirm_text(&self) -> Option<String> {
        self.confirm.as_ref().map(|c| c.prompt.clone())
    }

    pub(super) fn confirm_key(&mut self, key: KeyEvent, out: &mut Out) {
        if self.box_scroll.key(key.code) {
            return;
        }
        self.box_scroll = Default::default();
        let Some(c) = self.confirm.take() else { return };
        if matches!(key.code, KeyCode::Char('y' | 'Y')) {
            self.run_install(c.items, out);
        } else {
            out.info(crate::t!("app.cancelled"));
        }
    }

    fn run_install(&mut self, items: Vec<InstallItem>, out: &mut Out) {
        self.installing = true;
        self.install_gen += 1;
        self.install_ok.clear();
        self.install_fail.clear();
        out.info(crate::t!("modrinth.install.started", n = items.len()));
        out.effects.push(ShellEffect::ModrinthInstall {
            generation: self.install_gen,
            items,
        });
    }

    pub(super) fn apply_install(&mut self, generation: u64, msg: InstallMsg, out: &mut Out) {
        if generation != self.install_gen {
            return;
        }
        match msg {
            InstallMsg::Progress(p) => out.info(p),
            InstallMsg::Item {
                project_id,
                title,
                version,
                result,
            } => match result {
                Ok(inst) => {
                    self.install_ok.push(title);
                    let enabled = inst.new_path.extension().is_none_or(|e| e != "disabled");
                    if !self.plugins_dir.as_os_str().is_empty()
                        && inst.new_path.starts_with(&self.plugins_dir)
                    {
                        self.refresh.1 = true;
                    } else {
                        self.refresh.0 = true;
                    }
                    let r = InstalledRef {
                        path: inst.new_path,
                        enabled,
                        version,
                    };
                    let list = self.recent.entry(project_id).or_default();
                    list.retain(|x| x.path != r.path);
                    list.push(r);
                }
                Err(e) => self.install_fail.push(format!("{title}: {e}")),
            },
            InstallMsg::Finished { .. } => {
                self.installing = false;
                let ok = self.install_ok.len();
                if self.install_fail.is_empty() {
                    let key = if out.running {
                        "modrinth.install.done_running"
                    } else {
                        "modrinth.install.done"
                    };
                    out.info(crate::i18n::tr_args(key, &[("n", ok.to_string())]));
                } else {
                    out.error(crate::t!(
                        "modrinth.install.partial",
                        ok = ok,
                        n = self.install_fail.len(),
                        list = self.install_fail.join(" / ")
                    ));
                }
            }
        }
    }

    /// 導入のあとに読み直すべき一覧 (MOD, プラグイン)。
    pub fn take_refresh(&mut self) -> (bool, bool) {
        std::mem::take(&mut self.refresh)
    }

    /// 他のタブから、このプロジェクトの詳細を直接開く。
    pub fn open_project(&mut self, id: &str, plugin: bool, out: &mut Out) {
        if self.has_mods && self.has_plugins {
            self.plugin = plugin;
        }
        self.loaded = true;
        self.start_detail(id.to_string(), None, false, out);
    }

    /// 検索語を指定して検索する (他のタブから)。
    pub fn search_for(&mut self, query: &str, plugin: bool, out: &mut Out) {
        if self.has_mods && self.has_plugins {
            self.plugin = plugin;
        }
        self.detail = None;
        self.query = query.to_string();
        self.begin_search(out);
    }
}
