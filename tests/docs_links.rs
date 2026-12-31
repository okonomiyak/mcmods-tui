//! README と docs の相対リンクと見出しアンカーが切れていないこと。

use std::path::{Path, PathBuf};

/// GitHub と同じ作り方の見出しアンカー。
fn anchor(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            c if c.is_alphanumeric() => Some(c),
            _ => None,
        })
        .collect()
}

/// コードブロックの外の行。
fn prose(text: &str) -> impl Iterator<Item = &str> {
    let mut fence = false;
    text.lines().filter(move |l| {
        if l.trim_start().starts_with("```") {
            fence = !fence;
            return false;
        }
        !fence
    })
}

fn markdown_files(root: &Path) -> Vec<PathBuf> {
    let mut v = vec![root.join("README.md"), root.join("README.en.md")];
    for dir in ["docs", "examples"] {
        let mut stack = vec![root.join(dir)];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "md") {
                    v.push(p);
                }
            }
        }
    }
    v
}

#[test]
fn relative_links_and_anchors_resolve() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut bad = Vec::new();
    let mut checked = 0;
    for file in markdown_files(root) {
        let text = std::fs::read_to_string(&file).unwrap();
        for line in prose(&text) {
            for part in line.split("](").skip(1) {
                let Some(link) = part.split(')').next() else {
                    continue;
                };
                if link.contains("://") {
                    continue;
                }
                checked += 1;
                let (path, frag) = link.split_once('#').unwrap_or((link, ""));
                let target = if path.is_empty() {
                    file.clone()
                } else {
                    file.parent().unwrap().join(path)
                };
                let ok = target.exists()
                    && (frag.is_empty()
                        || prose(&std::fs::read_to_string(&target).unwrap_or_default())
                            .filter(|l| l.starts_with('#'))
                            .any(|l| anchor(l.trim_start_matches('#')) == frag));
                if !ok {
                    bad.push(format!("{}: {link}", file.display()));
                }
            }
        }
    }
    assert!(checked > 20, "{checked}");
    assert!(bad.is_empty(), "broken links:\n{}", bad.join("\n"));
}
