//! `.jar` と `.jar.disabled` の相互リネーム。

use std::path::PathBuf;

use anyhow::{Result, bail};

use super::ModEntry;

const SUFFIX: &str = ".disabled";

/// 切り替え後のファイル名。
pub fn toggled_name(file_name: &str, enabled: bool) -> String {
    if enabled {
        format!("{file_name}{SUFFIX}")
    } else {
        file_name
            .strip_suffix(SUFFIX)
            .unwrap_or(file_name)
            .to_string()
    }
}

/// エントリの有効/無効を切り替える (ファイルをリネームしてエントリも更新)。
pub fn toggle_entry(entry: &mut ModEntry) -> Result<()> {
    let new_name = toggled_name(&entry.file_name, entry.enabled);
    let new_path: PathBuf = entry.path.with_file_name(&new_name);
    if new_path.symlink_metadata().is_ok() {
        bail!(
            "{}",
            crate::i18n::tr_args(
                "mods.cannot_toggle_because_already",
                &[("new_name", (new_name).to_string())]
            )
        );
    }
    std::fs::rename(&entry.path, &new_path).map_err(|e| {
        anyhow::anyhow!(
            "{}",
            crate::i18n::tr_args(
                "mods.failed_to_toggle",
                &[("0", (entry.file_name).to_string()), ("e", (e).to_string())]
            )
        )
    })?;
    entry.path = new_path;
    entry.file_name = new_name;
    entry.enabled = !entry.enabled;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggles_both_ways() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("foo.jar");
        std::fs::write(&p, b"x").unwrap();
        let mut e = super::super::load_entry(&p, true);
        toggle_entry(&mut e).unwrap();
        assert!(!e.enabled);
        assert_eq!(e.file_name, "foo.jar.disabled");
        assert!(dir.path().join("foo.jar.disabled").exists());
        assert!(!p.exists());
        toggle_entry(&mut e).unwrap();
        assert!(e.enabled);
        assert!(p.exists());
    }

    #[test]
    fn refuses_on_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("foo.jar");
        std::fs::write(&p, b"one").unwrap();
        std::fs::write(dir.path().join("foo.jar.disabled"), b"two").unwrap();
        let mut e = super::super::load_entry(&p, true);
        let err = toggle_entry(&mut e).unwrap_err();
        assert!(err.to_string().contains("既に存在"));
        assert!(e.enabled);
        assert_eq!(std::fs::read(&p).unwrap(), b"one");
        assert_eq!(
            std::fs::read(dir.path().join("foo.jar.disabled")).unwrap(),
            b"two"
        );
    }
}
