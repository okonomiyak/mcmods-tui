//! 一覧の書き出し (Markdown / CSV / JSON)。

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use serde_json::{Value, json};

use crate::api::{CheckConfig, CheckItem, CheckMsg, UpdateStatus, run_check};
use crate::app::{App, Options};
use crate::mods::ModEntry;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ExportFormat {
    #[value(name = "md")]
    Md,
    #[value(name = "csv")]
    Csv,
    #[value(name = "json")]
    Json,
}

impl ExportFormat {
    pub fn ext(self) -> &'static str {
        match self {
            ExportFormat::Md => "md",
            ExportFormat::Csv => "csv",
            ExportFormat::Json => "json",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "md" => Some(Self::Md),
            "csv" => Some(Self::Csv),
            "json" => Some(Self::Json),
            _ => None,
        }
    }

    /// 既定の出力先 (カレントディレクトリ)。
    pub fn default_path(self) -> String {
        format!("./mods-list.{}", self.ext())
    }
}

const HEADERS: [&str; 11] = [
    "enabled",
    "name",
    "mod_ids",
    "version",
    "latest",
    "status",
    "source",
    "client_only",
    "missing_deps",
    "file_name",
    "sha1",
];

fn latest_of(e: &ModEntry) -> String {
    match &e.update {
        UpdateStatus::Available { latest, .. } => latest.clone(),
        _ => String::new(),
    }
}

/// 1 行ぶんのセル (リストは `;` 区切り)。
fn cells(e: &ModEntry) -> Vec<String> {
    vec![
        e.enabled.to_string(),
        e.name.clone(),
        e.mod_ids.join(";"),
        e.version.clone(),
        latest_of(e),
        e.update.label(),
        e.update.source_label().to_string(),
        e.client_only.to_string(),
        e.missing_deps.join(";"),
        e.file_name.clone(),
        e.sha1.clone(),
    ]
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn md_field(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace(['\n', '\r'], " ")
}

/// 指定の形式に変換する。
pub fn render(entries: &[&ModEntry], fmt: ExportFormat) -> String {
    match fmt {
        ExportFormat::Csv => {
            let mut out = HEADERS.join(",");
            out.push_str("\r\n");
            for e in entries {
                let line: Vec<String> = cells(e).iter().map(|c| csv_field(c)).collect();
                out.push_str(&line.join(","));
                out.push_str("\r\n");
            }
            out
        }
        ExportFormat::Md => {
            let mut out = format!("| {} |\n", HEADERS.join(" | "));
            out.push_str(&format!("|{}\n", " --- |".repeat(HEADERS.len())));
            for e in entries {
                let line: Vec<String> = cells(e).iter().map(|c| md_field(c)).collect();
                out.push_str(&format!("| {} |\n", line.join(" | ")));
            }
            out
        }
        ExportFormat::Json => {
            let rows: Vec<Value> = entries
                .iter()
                .map(|e| {
                    json!({
                        "enabled": e.enabled,
                        "name": e.name,
                        "mod_ids": e.mod_ids,
                        "version": e.version,
                        "latest": latest_of(e),
                        "status": e.update.label(),
                        "source": e.update.source_label(),
                        "client_only": e.client_only,
                        "missing_deps": e.missing_deps,
                        "file_name": e.file_name,
                        "sha1": e.sha1,
                    })
                })
                .collect();
            let mut s = serde_json::to_string_pretty(&rows).unwrap_or_else(|_| "[]".into());
            s.push('\n');
            s
        }
    }
}

/// 先頭の `~` をホームディレクトリに展開する。
pub fn expand_tilde_with(path: &str, home: Option<&str>) -> PathBuf {
    if let Some(home) = home {
        if path == "~" {
            return PathBuf::from(home);
        }
        if let Some(rest) = path.strip_prefix("~/") {
            return Path::new(home).join(rest);
        }
    }
    PathBuf::from(path)
}

pub fn expand_tilde(path: &str) -> PathBuf {
    let home = std::env::var("HOME")
        .ok()
        .or_else(|| std::env::var("USERPROFILE").ok());
    expand_tilde_with(path, home.as_deref())
}

/// 書き出す。`path_arg` が無ければ既定のパス。(件数, 表示用パス) を返す。
pub fn write_export(
    entries: &[&ModEntry],
    fmt: ExportFormat,
    path_arg: Option<&str>,
) -> Result<(usize, String)> {
    let shown = path_arg
        .map(String::from)
        .unwrap_or_else(|| fmt.default_path());
    let path = expand_tilde(&shown);
    std::fs::write(&path, render(entries, fmt)).with_context(|| {
        crate::i18n::tr_args(
            "export.cannot_write_to",
            &[("0", (path.display()).to_string())],
        )
    })?;
    Ok((entries.len(), shown))
}

/// `--export` の実行 (TUI なし)。
pub async fn run_cli(
    dir: &Path,
    cfg: &CheckConfig,
    offline: bool,
    fmt: ExportFormat,
    output: Option<&Path>,
) -> Result<()> {
    if !dir.is_dir() {
        bail!(
            "{}",
            crate::i18n::tr_args(
                "export.is_not_a_folder",
                &[("0", (dir.display()).to_string())]
            )
        );
    }
    let d = dir.to_path_buf();
    let entries = tokio::task::spawn_blocking(move || crate::mods::scan_dir(&d))
        .await
        .context(crate::t!("export.the_scan_task_failed"))??;
    let mut app = App::new(
        dir.to_path_buf(),
        cfg.mc_version.clone(),
        cfg.loader,
        Options { offline },
    );
    app.set_entries(entries);
    if !offline {
        let items: Vec<CheckItem> = app
            .entries
            .iter()
            .filter(|e| e.update == UpdateStatus::Pending)
            .map(|e| CheckItem {
                sha1: e.sha1.clone(),
                fingerprint: e.cf_fingerprint,
                loader: e.loader,
            })
            .collect();
        let msgs = std::sync::Mutex::new(Vec::<CheckMsg>::new());
        run_check(cfg, items, &|m| {
            if let Ok(mut v) = msgs.lock() {
                v.push(m);
            }
        })
        .await;
        for m in msgs.into_inner().unwrap_or_default() {
            app.apply_check(m);
        }
        app.refresh();
    }
    let visible = app.visible_entries();
    let text = render(&visible, fmt);
    match output {
        Some(p) => std::fs::write(p, text).with_context(|| {
            crate::i18n::tr_args(
                "export.cannot_write_to",
                &[("0", (p.display()).to_string())],
            )
        })?,
        None => {
            use std::io::Write;
            std::io::stdout()
                .write_all(text.as_bytes())
                .context(crate::t!("export.cannot_write_to_stdout"))?;
        }
    }
    Ok(())
}
