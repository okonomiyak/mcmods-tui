//! 依存関係の確認 (ID の有無のみ。バージョン範囲は見ない)。

use std::collections::HashSet;

use super::ModEntry;

/// 常に満たされているとみなす ID。
pub const BUILTIN: &[&str] = &[
    "minecraft",
    "java",
    "fabricloader",
    "fabric-loader",
    "quilt_loader",
    "forge",
    "neoforge",
    "fml",
    "javafml",
    "lowcodefml",
    "mcp",
];

fn provided_by<'a>(entries: &'a [ModEntry], skip: &HashSet<usize>) -> HashSet<&'a str> {
    let mut set: HashSet<&str> = BUILTIN.iter().copied().collect();
    for (i, e) in entries.iter().enumerate() {
        if e.enabled && !skip.contains(&i) {
            set.extend(e.provides.iter().map(String::as_str));
        }
    }
    set
}

/// 全エントリの `missing_deps` を再計算する。有効な MOD だけが提供・検査の対象。
pub fn recompute(entries: &mut [ModEntry]) {
    let missing: Vec<Vec<String>> = {
        let provided = provided_by(entries, &HashSet::new());
        entries
            .iter()
            .map(|e| {
                if !e.enabled {
                    return Vec::new();
                }
                let mut out: Vec<String> = Vec::new();
                for d in &e.depends {
                    if !provided.contains(d.as_str()) && !out.contains(d) {
                        out.push(d.clone());
                    }
                }
                out
            })
            .collect()
    };
    for (e, m) in entries.iter_mut().zip(missing) {
        e.missing_deps = m;
    }
}

/// `disabling` を無効にしたとき、新たに依存を満たせなくなる有効な MOD を返す。
/// 戻り値は (依存している MOD の index, その原因となる無効化対象 MOD の index) の組。
pub fn dependents_of(entries: &[ModEntry], disabling: &HashSet<usize>) -> Vec<(usize, Vec<usize>)> {
    let remaining = provided_by(entries, disabling);
    let mut out = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        if !e.enabled || disabling.contains(&i) {
            continue;
        }
        let mut causes: Vec<usize> = Vec::new();
        for d in &e.depends {
            if remaining.contains(d.as_str()) {
                continue;
            }
            for &j in disabling {
                if entries[j].enabled && entries[j].provides.contains(d) && !causes.contains(&j) {
                    causes.push(j);
                }
            }
        }
        if !causes.is_empty() {
            causes.sort_unstable();
            out.push((i, causes));
        }
    }
    out
}
