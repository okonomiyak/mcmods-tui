//! サーバーの起動コマンドの決定 (`mcsrv-tui.toml` または自動判定) と Java の確認。

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{ServerInfo, ServerKind};

pub const CONFIG_FILE: &str = "mcsrv-tui.toml";
pub const DEFAULT_STOP_TIMEOUT: u64 = 60;
pub const DEFAULT_STOP_COMMAND: &str = "stop";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
enum StrOrVec {
    One(String),
    Many(Vec<String>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct LaunchConfig {
    start_command: Option<StrOrVec>,
    pub java: Option<String>,
    #[serde(default)]
    pub jvm_args: Vec<String>,
    pub stop_timeout_secs: Option<u64>,
    pub stop_command: Option<String>,
    /// systemd で動かしているときのユニット名 (例: `minecraft.service`)。
    pub systemd_unit: Option<String>,
    /// `system` (既定) か `user` (`systemctl --user`)。
    pub systemd_scope: Option<String>,
    /// true なら `sudo -n systemctl ...` で実行する (パスワードは聞かない)。
    #[serde(default)]
    pub systemd_sudo: bool,
    /// コンソールの表示元: `log` (既定) か `journal`。
    pub console: Option<String>,
    /// コマンドの送り先の FIFO (`StandardInput=file:` など)。
    pub stdin_fifo: Option<String>,
    pub systemctl_path: Option<String>,
    pub journalctl_path: Option<String>,
    /// 外部から見たサーバーのアドレス (`host` または `host:port`)。
    pub public_address: Option<String>,
    /// `mcstatus` (既定) か `mcsrvstat`。
    pub status_api: Option<String>,
    /// 状態確認 API のベース URL (テスト・自前ミラー用)。
    pub status_api_base: Option<String>,
    /// 公開 IP の問い合わせ先 (既定 https://api.ipify.org)。
    pub ip_api: Option<String>,
}

impl LaunchConfig {
    pub fn stop_timeout(&self) -> u64 {
        self.stop_timeout_secs
            .unwrap_or(DEFAULT_STOP_TIMEOUT)
            .max(1)
    }

    pub fn stop_command(&self) -> String {
        self.stop_command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_STOP_COMMAND)
            .to_string()
    }

    fn start_command(&self) -> Result<Option<Vec<String>>, String> {
        Ok(match &self.start_command {
            None => None,
            Some(StrOrVec::One(s)) => {
                let v = super::config::split_command(s);
                if v.is_empty() {
                    return Err(crate::i18n::tr_args(
                        "launch.start_command_is_empty",
                        &[("CONFIG_FILE", (CONFIG_FILE).to_string())],
                    ));
                }
                Some(v)
            }
            Some(StrOrVec::Many(v)) => {
                if v.is_empty() || v[0].trim().is_empty() {
                    return Err(crate::i18n::tr_args(
                        "launch.start_command_is_empty",
                        &[("CONFIG_FILE", (CONFIG_FILE).to_string())],
                    ));
                }
                Some(v.clone())
            }
        })
    }
}

/// `mcsrv-tui.toml` を読む。無ければ既定値。壊れていればエラー (内容を勝手に無視しない)。
pub fn load_config(dir: &Path) -> Result<LaunchConfig, String> {
    let p = dir.join(CONFIG_FILE);
    let text = match fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(LaunchConfig::default()),
        Err(e) => {
            return Err(crate::i18n::tr_args(
                "launch.cannot_read",
                &[
                    ("CONFIG_FILE", (CONFIG_FILE).to_string()),
                    ("e", (e).to_string()),
                ],
            ));
        }
    };
    toml::from_str(&text).map_err(|e| {
        let first = e.to_string();
        let first = first.lines().next().unwrap_or("").to_string();
        crate::i18n::tr_args(
            "launch.invalid_format_in",
            &[
                ("CONFIG_FILE", (CONFIG_FILE).to_string()),
                ("first", (first).to_string()),
            ],
        )
    })
}

/// 起動の仕様。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub dir: PathBuf,
    /// 表示用のコマンド。
    pub display: String,
    /// どこから決まったか (`:startcmd`)。
    pub source: String,
    /// Java を使う起動のとき、その実行ファイル (バージョン確認用)。
    pub java: Option<String>,
    pub stop_command: String,
    pub stop_timeout_secs: u64,
}

fn quote(s: &str) -> String {
    if s.is_empty() || s.contains(char::is_whitespace) {
        format!("\"{s}\"")
    } else {
        s.to_string()
    }
}

fn join_display(parts: &[String]) -> String {
    parts.iter().map(|s| quote(s)).collect::<Vec<_>>().join(" ")
}

/// java の実行ファイル: 設定 > `$JAVA_HOME/bin/java` > PATH 上の `java`。
pub fn resolve_java(cfg: &LaunchConfig, env: &dyn Fn(&str) -> Option<String>) -> String {
    if let Some(j) = cfg.java.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return j.to_string();
    }
    if let Some(h) = env("JAVA_HOME").filter(|h| !h.trim().is_empty()) {
        let exe = if cfg!(windows) { "java.exe" } else { "java" };
        let p = Path::new(h.trim()).join("bin").join(exe);
        if p.is_file() {
            return p.to_string_lossy().into_owned();
        }
    }
    "java".to_string()
}

fn newest_matching(dir: &Path, pred: &dyn Fn(&str) -> bool) -> Option<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .filter(|n| pred(&n.to_lowercase()))
        .collect();
    v.sort_by_key(|n| (super::version_key(n), n.clone()));
    v.pop()
}

/// 種別ごとのサーバー jar。
fn find_jar(dir: &Path, kind: ServerKind) -> Option<String> {
    let jar = |l: &str| l.ends_with(".jar");
    let prefixed = |p: &'static str| move |l: &str| jar(l) && l.starts_with(p);
    let exact = |n: &'static str| move |l: &str| l == n;
    let fixed: Option<&str> = match kind {
        ServerKind::Fabric => Some("fabric-server-launch.jar"),
        ServerKind::Quilt => Some("quilt-server-launch.jar"),
        _ => None,
    };
    if let Some(n) = fixed {
        return newest_matching(dir, &exact(n));
    }
    let prefix: &[&'static str] = match kind {
        ServerKind::Paper => &["paper-"],
        ServerKind::Purpur => &["purpur-"],
        ServerKind::Folia => &["folia-"],
        ServerKind::Spigot => &["spigot-"],
        ServerKind::Bukkit => &["craftbukkit-"],
        ServerKind::Forge => &["forge-"],
        ServerKind::NeoForge => &["neoforge-"],
        _ => &[],
    };
    for p in prefix {
        if let Some(n) = newest_matching(dir, &prefixed(p)) {
            return Some(n);
        }
    }
    newest_matching(dir, &exact("server.jar"))
        .or_else(|| newest_matching(dir, &prefixed("minecraft_server")))
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(p).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

/// 起動コマンドを決める。
pub fn resolve(
    dir: &Path,
    server: &ServerInfo,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Launch, String> {
    let cfg = load_config(dir)?;
    let stop_command = cfg.stop_command();
    let stop_timeout_secs = cfg.stop_timeout();
    let mk = |argv: Vec<String>, source: String, java: Option<String>| {
        let display = join_display(&argv);
        let mut it = argv.into_iter();
        let program = it.next().unwrap_or_default();
        Launch {
            program,
            args: it.collect(),
            dir: dir.to_path_buf(),
            display,
            source,
            java,
            stop_command: stop_command.clone(),
            stop_timeout_secs,
        }
    };
    let java = resolve_java(&cfg, env);

    if let Some(argv) = cfg.start_command()? {
        // 先頭が java のときだけバージョン確認の対象にする
        let is_java = Path::new(&argv[0])
            .file_stem()
            .is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case("java"));
        let j = is_java.then(|| argv[0].clone());
        return Ok(mk(
            argv,
            crate::i18n::tr_args(
                "launch.start_command_in",
                &[("CONFIG_FILE", (CONFIG_FILE).to_string())],
            ),
            j,
        ));
    }

    // Forge / NeoForge (1.17 以降) の起動スクリプト
    if matches!(server.kind, ServerKind::Forge | ServerKind::NeoForge) {
        if cfg!(windows) {
            if dir.join("run.bat").is_file() {
                let argv = ["cmd", "/C", "run.bat", "nogui"].map(String::from).to_vec();
                return Ok(mk(argv, crate::t!("launch.auto_run_bat_forge"), Some(java)));
            }
        } else {
            let sh = dir.join("run.sh");
            if sh.is_file() {
                #[cfg(unix)]
                let exec = is_executable(&sh);
                #[cfg(not(unix))]
                let exec = false;
                let argv = if exec {
                    let abs = std::path::absolute(&sh).unwrap_or(sh);
                    vec![abs.to_string_lossy().into_owned(), "nogui".to_string()]
                } else {
                    ["sh", "run.sh", "nogui"].map(String::from).to_vec()
                };
                return Ok(mk(argv, crate::t!("launch.auto_run_sh_forge"), Some(java)));
            }
        }
    }

    match find_jar(dir, server.kind) {
        Some(jar) => {
            let mut argv = vec![java.clone()];
            argv.extend(cfg.jvm_args.iter().cloned());
            argv.extend(["-jar".to_string(), jar.clone(), "nogui".to_string()]);
            Ok(mk(
                argv,
                crate::i18n::tr_args(
                    "launch.auto",
                    &[
                        ("jar", (jar).to_string()),
                        ("0", (server.kind.label()).to_string()),
                    ],
                ),
                Some(java),
            ))
        }
        None => Err(crate::i18n::tr_args(
            "launch.cannot_determine_the_start",
            &[("CONFIG_FILE", (CONFIG_FILE).to_string())],
        )),
    }
}

// ---------- Java のバージョン ----------

/// `java -version` の出力からメジャーバージョンを取り出す。
/// `openjdk version "21.0.2"` / `java version "1.8.0_392"` / `openjdk 17.0.9 2023-10-17`
pub fn parse_java_major(output: &str) -> Option<u32> {
    let major_of = |v: &str| -> Option<u32> {
        let mut it = v.split(|c: char| !c.is_ascii_digit());
        let first: u32 = it.next()?.parse().ok()?;
        if first == 1 {
            it.next()?.parse().ok()
        } else {
            Some(first)
        }
    };
    for line in output.lines() {
        if let Some(i) = line.find("version \"") {
            let rest = &line[i + 9..];
            if let Some(v) = rest.split('"').next()
                && let Some(m) = major_of(v)
            {
                return Some(m);
            }
        }
    }
    // 引用符なし (`openjdk 21.0.2 2024-01-16`)
    output.lines().find_map(|l| {
        let mut w = l.split_whitespace();
        let first = w.next()?;
        if first.eq_ignore_ascii_case("openjdk") || first.eq_ignore_ascii_case("java") {
            major_of(w.next()?)
        } else {
            None
        }
    })
}

/// その MC バージョンに必要な Java の最低バージョン。
/// 1.20.5 以降 (26.x など新しい表記を含む) は 21、1.18〜1.20.4 は 17、1.17 は 16、それ以前は 8。
pub fn java_required(mc: &str) -> Option<u32> {
    let nums: Vec<u32> = mc
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .map_while(|s| s.parse().ok())
        .collect();
    let first = *nums.first()?;
    if first >= 2 {
        // 26.1 のような年ベースの新表記
        return Some(21);
    }
    if first != 1 {
        return None;
    }
    let minor = *nums.get(1)?;
    let patch = nums.get(2).copied().unwrap_or(0);
    Some(match minor {
        m if m >= 21 => 21,
        20 if patch >= 5 => 21,
        18..=20 => 17,
        17 => 16,
        _ => 8,
    })
}

/// 不一致なら警告文を返す。
pub fn java_warning(major: u32, mc: Option<&str>) -> Option<String> {
    let need = java_required(mc?)?;
    (major < need).then(|| {
        crate::i18n::tr_args(
            "launch.java_cannot_run_minecraft",
            &[
                ("major", (major).to_string()),
                ("0", (mc.unwrap_or("")).to_string()),
                ("need", (need).to_string()),
            ],
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_output_parsing() {
        assert_eq!(
            parse_java_major("openjdk version \"21.0.2\" 2024-01-16\nOpenJDK Runtime"),
            Some(21)
        );
        assert_eq!(
            parse_java_major("java version \"1.8.0_392\"\nJava(TM) SE"),
            Some(8)
        );
        assert_eq!(parse_java_major("openjdk version \"17.0.9\""), Some(17));
        assert_eq!(parse_java_major("openjdk 21.0.2 2024-01-16"), Some(21));
        assert_eq!(parse_java_major("garbage"), None);
    }

    #[test]
    fn java_requirements_by_mc_version() {
        let r = |v| java_required(v);
        assert_eq!(r("1.21.4"), Some(21));
        assert_eq!(r("1.20.5"), Some(21));
        assert_eq!(r("1.20.4"), Some(17));
        assert_eq!(r("1.18"), Some(17));
        assert_eq!(r("1.17.1"), Some(16));
        assert_eq!(r("1.16.5"), Some(8));
        assert_eq!(r("26.1"), Some(21));
        assert_eq!(r("abc"), None);
        assert!(java_warning(17, Some("1.21")).unwrap().contains("Java 21"));
        assert!(java_warning(21, Some("1.21")).is_none());
        assert!(java_warning(8, None).is_none());
    }
}
