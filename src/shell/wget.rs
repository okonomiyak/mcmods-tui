//! `:wget` の画面側: 保存先の決定、確認、置き換え、表示。

use std::path::{Path, PathBuf};
use std::time::Instant;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::Shell;
use crate::addon::install::clean;
use crate::addon::sanitize;
use crate::tabs::{ShellEffect, TabId};
use crate::update::{Backup, move_file, unique_path, utc_stamp};
use crate::wget::{self, Cmd, Fetched, Head, Job, Msg};

#[derive(Default)]
pub struct WgetState {
    next_id: u64,
    pub(super) job: Option<Active>,
    /// 引数なしの `:wget` の入力欄。
    pub(super) input: Option<String>,
    /// 下の行に出した接続中・進み具合の文 (終わったら消す)。
    status: Option<String>,
    /// 画面が出すべき副作用 (確認や入力の返事から出る)。
    pub(super) fx: Vec<ShellEffect>,
}

pub(super) struct Active {
    id: u64,
    job: Job,
    url: reqwest::Url,
    dir: Option<PathBuf>,
    name: Option<String>,
    /// 始めたときのタブ (保存先の既定に使う)。
    tab: TabId,
    pub(super) phase: Phase,
}

pub(super) enum Phase {
    Connecting,
    Confirm { plan: Plan, shown: Option<Instant> },
    Loading(Plan),
}

#[derive(Clone)]
pub(super) struct Plan {
    dir: PathBuf,
    name: String,
    replace: bool,
    length: Option<u64>,
    pub(super) text: String,
}

fn mb(n: u64) -> String {
    if n < 100_000 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    }
}

fn real(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

fn has_ext(name: &str, ext: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

impl Shell {
    fn wget_fail(&mut self, msg: String) {
        self.log_message(msg.clone(), true);
        self.set_message(msg, true);
    }

    fn wget_note(&mut self, msg: String) {
        self.log_message(msg.clone(), false);
        self.set_message(msg, false);
    }

    fn wget_status(&mut self, text: String) {
        self.wget_clear_status();
        self.set_message(text.clone(), false);
        self.wget.status = Some(text);
    }

    /// 別のタブに残ったものも含めて、接続中・進み具合の文を消す。
    fn wget_clear_status(&mut self) {
        let Some(old) = self.wget.status.take() else {
            return;
        };
        if self.message.as_ref().is_some_and(|m| m.text == old) {
            self.message = None;
        }
        for app in [&mut self.mods, &mut self.plugins] {
            if app.message.as_ref().is_some_and(|m| m.text == old) {
                app.message = None;
            }
        }
    }

    /// `:wget` なら扱って Some。
    pub(super) fn wget_command(&mut self, cmd: &str) -> Option<Vec<ShellEffect>> {
        let args = match cmd.split_once(char::is_whitespace) {
            Some(("wget", a)) => a.trim(),
            None if cmd == "wget" => "",
            _ => return None,
        };
        match args {
            "cancel" => {
                // 取っ手を手放すと中止して .part を消す
                if self.wget.job.take().is_some() {
                    self.wget_clear_status();
                    self.wget_note(crate::t!("wget.cancelled"));
                } else {
                    self.set_message(crate::t!("wget.nothing"), false);
                }
            }
            _ if self.wget.job.is_some() => self.wget_fail(crate::t!("wget.busy")),
            "" => self.wget.input = Some(String::new()),
            _ => self.wget_start(args),
        }
        Some(std::mem::take(&mut self.wget.fx))
    }

    fn wget_start(&mut self, args: &str) {
        let (url, dest) = match args.split_once(char::is_whitespace) {
            Some((u, d)) => (u, d.trim()),
            None => (args, ""),
        };
        if self.offline {
            return self.wget_fail(crate::t!("wget.err.offline"));
        }
        let url = match wget::validate_url(url) {
            Ok(u) => u,
            Err(e) => return self.wget_fail(e),
        };
        let (dir, name) = match dest {
            "" => (None, None),
            d => match wget::parse_dest(&self.dir, d) {
                Ok((dir, name)) => (Some(dir), name),
                Err(e) => return self.wget_fail(e),
            },
        };
        self.wget.next_id += 1;
        let id = self.wget.next_id;
        let (job, start) = wget::job(id, url.clone());
        self.wget_status(crate::t!(
            "wget.connecting",
            host = clean(&wget::host_of(&url))
        ));
        self.wget.job = Some(Active {
            id,
            job,
            url,
            dir,
            name,
            tab: self.active_tab(),
            phase: Phase::Connecting,
        });
        self.wget.fx.push(ShellEffect::Wget(Box::new(start)));
    }

    fn default_dir(&self, tab: TabId, name: &str) -> PathBuf {
        match tab {
            TabId::Mods => self.mods_dir.clone(),
            TabId::Plugins => self.plugins_dir.clone(),
            _ if has_ext(name, "jar") => {
                if self.server.kind.is_plugin_server() {
                    self.plugins_dir.clone()
                } else {
                    self.mods_dir.clone()
                }
            }
            _ => self.dir.clone(),
        }
    }

    fn in_addon_folders(&self, dir: &Path) -> bool {
        let d = real(dir);
        d.starts_with(real(&self.mods_dir)) || d.starts_with(real(&self.plugins_dir))
    }

    /// サーバーが動いている間は置き換えないファイルか。
    fn protected(&self, dir: &Path, name: &str) -> bool {
        self.in_addon_folders(dir)
            || (real(dir) == real(&self.dir) && name.eq_ignore_ascii_case("server.jar"))
    }

    /// 保存先の状態を調べる。置き換えになるなら true。
    fn check_target(&self, dir: &Path, name: &str) -> Result<bool, String> {
        let target = dir.join(name);
        let refuse = |k: &str| Err(crate::i18n::tr_args(k, &[("name", clean(name))]));
        // サーバーの中を指定した場合は、リンクで外へ出ないことを確かめ直す
        if dir.starts_with(&self.dir) && !wget::inside(&self.dir, dir) {
            let default = dir == self.mods_dir || dir == self.plugins_dir;
            if !default {
                return refuse("wget.err.outside");
            }
        }
        let replace = match std::fs::symlink_metadata(&target) {
            Ok(m) if m.is_file() => true,
            Ok(_) => return refuse("wget.err.not_file"),
            Err(_) => false,
        };
        if replace && self.running() && self.protected(dir, name) {
            return refuse("wget.err.running");
        }
        Ok(replace)
    }

    fn wget_plan(&self, a: &Active, head: &Head) -> Result<Plan, String> {
        let name = match &a.name {
            Some(n) => n.clone(),
            None => wget::file_name(head.disposition.as_deref(), &head.url)
                .ok_or_else(|| crate::t!("wget.err.no_name"))?,
        };
        let dir = a
            .dir
            .clone()
            .unwrap_or_else(|| self.default_dir(a.tab, &name));
        let replace = self.check_target(&dir, &name)?;
        let host = clean(&wget::host_of(&a.url));
        let mut v = vec![
            crate::t!("wget.title"),
            crate::t!("wget.url", v = clean(&wget::show_url(&a.url))),
            crate::t!("wget.host", v = host),
        ];
        let final_host = clean(&wget::host_of(&head.url));
        if final_host != host {
            v.push(crate::t!("wget.redirected", v = final_host));
        }
        if a.url.scheme() == "http" || head.url.scheme() == "http" {
            v.push(crate::t!("wget.plain_http"));
        }
        v.push(crate::t!("wget.file", v = clean(&name)));
        let size = head.length.map_or_else(|| crate::t!("wget.unknown"), mb);
        v.push(crate::t!("wget.size", v = size));
        let full = std::path::absolute(dir.join(&name)).unwrap_or_else(|_| dir.join(&name));
        v.push(crate::t!(
            "wget.to",
            v = sanitize(&full.display().to_string())
        ));
        if replace {
            v.push(crate::t!("wget.replaces"));
        }
        Ok(Plan {
            dir,
            name,
            replace,
            length: head.length,
            text: v.join("\n"),
        })
    }

    pub(super) fn wget_message(&mut self, id: u64, msg: Msg) {
        if self.wget.job.as_ref().is_none_or(|a| a.id != id) {
            return;
        }
        if !matches!(msg, Msg::Progress { .. }) {
            self.wget_clear_status();
        }
        match msg {
            Msg::Head(Ok(head)) => {
                let Some(a) = &self.wget.job else {
                    return;
                };
                match self.wget_plan(a, &head) {
                    Ok(plan) => {
                        if let Some(a) = &mut self.wget.job {
                            a.phase = Phase::Confirm { plan, shown: None };
                        }
                    }
                    Err(e) => {
                        self.wget.job = None;
                        self.wget_fail(e);
                    }
                }
            }
            Msg::Head(Err(e)) | Msg::Done(Err(e)) => {
                self.wget.job = None;
                self.wget_fail(e);
            }
            Msg::Progress { received, speed } => {
                let Some(Active {
                    phase: Phase::Loading(plan),
                    ..
                }) = &self.wget.job
                else {
                    return;
                };
                let amount = match plan.length {
                    Some(l) if l > 0 => format!(
                        "{} / {} ({}%)",
                        mb(received),
                        mb(l),
                        received.saturating_mul(100) / l
                    ),
                    _ => mb(received),
                };
                let text = crate::t!(
                    "wget.progress",
                    name = clean(&plan.name),
                    amount = amount,
                    speed = mb(speed)
                );
                self.wget_status(text);
            }
            Msg::Done(Ok(got)) => {
                // 失敗して取っ手を手放すと、一時ファイルも消える
                let Some(a) = self.wget.job.take() else {
                    return;
                };
                let Phase::Loading(plan) = &a.phase else {
                    return;
                };
                match self.wget_commit(plan, &got) {
                    Ok(backup) => {
                        a.job.keep();
                        self.wget_finished(plan, &got, backup);
                    }
                    Err(e) => self.wget_fail(e),
                }
            }
        }
    }

    /// 一時ファイルを本来の名前にする。古いファイルの退避先を返す。
    fn wget_commit(&mut self, plan: &Plan, got: &Fetched) -> Result<Option<PathBuf>, String> {
        let write = |e: std::io::Error| crate::t!("wget.err.write", e = e);
        // 受け取っている間に状況が変わっていないか
        if self.check_target(&plan.dir, &plan.name)? != plan.replace {
            return Err(crate::t!("wget.err.changed", name = clean(&plan.name)));
        }
        let target = plan.dir.join(&plan.name);
        let mut backup = None;
        if plan.replace {
            let to = if has_ext(&plan.name, "jar")
                && [&self.mods_dir, &self.plugins_dir]
                    .iter()
                    .any(|d| real(d) == real(&plan.dir))
            {
                Backup::new(&plan.dir)
                    .ensure()
                    .map_err(write)?
                    .join(&plan.name)
            } else {
                let secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                unique_path(&plan.dir, &format!("{}.bak-{}", plan.name, utc_stamp(secs)))
            };
            move_file(&target, &to).map_err(write)?;
            backup = Some(to);
        }
        if let Err(e) = std::fs::rename(&got.part, &target) {
            if let Some(b) = &backup {
                let _ = move_file(b, &target);
            }
            return Err(write(e));
        }
        Ok(backup)
    }

    fn wget_finished(&mut self, plan: &Plan, got: &Fetched, backup: Option<PathBuf>) {
        let restart = if self.running() && self.in_addon_folders(&plan.dir) {
            crate::t!("wget.restart")
        } else {
            String::new()
        };
        let msg = crate::t!(
            "wget.done",
            name = clean(&plan.name),
            size = mb(got.size),
            restart = restart,
            sha = got.sha256.chars().take(12).collect::<String>()
        );
        self.log_message(format!("SHA-256: {}", got.sha256), false);
        if let Some(b) = backup {
            self.log_message(
                crate::t!("wget.backup", path = sanitize(&b.display().to_string())),
                false,
            );
        }
        // 一覧を読み直す
        let dir = real(&plan.dir);
        for id in [TabId::Mods, TabId::Plugins] {
            let (mine, missing) = match id {
                TabId::Mods => (&self.mods_dir, &mut self.mods_missing),
                _ => (&self.plugins_dir, &mut self.plugins_missing),
            };
            if real(mine) != dir || !self.tabs.contains(&id) {
                continue;
            }
            *missing = false;
            let app = self.list_app(id);
            if !app.updating
                && let Some(e) = app.request_reload()
            {
                self.wget.fx.push(Self::wrap_effect(id, e));
            }
        }
        self.wget_note(msg);
    }

    /// 確認の返事。`y` 以外は取り消し。
    pub(super) fn wget_answer(&mut self, key: KeyEvent) {
        let yes = matches!(key.code, KeyCode::Char('y' | 'Y'))
            && !key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(Active {
            phase: Phase::Confirm { plan, .. },
            ..
        }) = &self.wget.job
        else {
            return;
        };
        let plan = plan.clone();
        if !yes {
            self.wget.job = None;
            return self.wget_note(crate::t!("wget.cancelled"));
        }
        let ready = self
            .check_target(&plan.dir, &plan.name)
            .and_then(|replace| {
                if replace != plan.replace {
                    return Err(crate::t!("wget.err.changed", name = clean(&plan.name)));
                }
                std::fs::create_dir_all(&plan.dir).map_err(|e| crate::t!("wget.err.write", e = e))
            });
        if let Err(e) = ready {
            self.wget.job = None;
            return self.wget_fail(e);
        }
        if let Some(a) = &mut self.wget.job {
            a.job.send(Cmd::Go {
                dir: plan.dir.clone(),
                name: plan.name.clone(),
                archive: has_ext(&plan.name, "jar") || has_ext(&plan.name, "zip"),
            });
            a.phase = Phase::Loading(plan);
        }
    }

    /// 入力欄のキー。
    pub(super) fn wget_input_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(text) = &mut self.wget.input else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.wget.input = None,
            KeyCode::Char('c') if ctrl => self.wget.input = None,
            KeyCode::Enter => {
                let text = self.wget.input.take().unwrap_or_default();
                if !text.trim().is_empty() {
                    self.wget_start(text.trim());
                }
            }
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Char(c) if !ctrl => text.push(c),
            _ => {}
        }
    }

    /// `:wget …` の Tab 補完の候補 (`cancel` と、サーバー内のフォルダ)。
    pub(super) fn wget_candidates(&self, rest: &str) -> Vec<String> {
        let Some((url, partial)) = rest.split_once(' ') else {
            return "cancel"
                .starts_with(rest)
                .then(|| "wget cancel".to_string())
                .filter(|_| !rest.is_empty())
                .into_iter()
                .collect();
        };
        let (parent, part) = match partial.rsplit_once('/') {
            Some((p, n)) => (format!("{p}/"), n),
            None => (String::new(), partial),
        };
        let dir = match wget::parse_dest(&self.dir, &format!("{parent}.")) {
            Ok((dir, None)) => dir,
            _ => return Vec::new(),
        };
        let mut list: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let ok = name.starts_with(part)
                    && (part.starts_with('.') || !name.starts_with('.'))
                    && crate::fsname::safe_segment(&name)
                    && e.path().is_dir()
                    && wget::inside(&self.dir, &self.dir.join(&parent).join(&name));
                ok.then(|| format!("wget {url} {parent}{name}/"))
            })
            .collect();
        list.sort();
        list
    }
}
