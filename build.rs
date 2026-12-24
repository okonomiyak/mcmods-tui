//! `examples/addons/*` をバイナリに埋め込む (`--install-addon <名前>` 用)。

use std::fmt::Write;
use std::path::{Path, PathBuf};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .expect("read examples/addons")
        .map(|e| e.expect("read examples/addons").path())
        .collect();
    entries.sort();
    for p in entries {
        println!("cargo::rerun-if-changed={}", p.display());
        if p.is_dir() {
            files(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"))
        .join("examples/addons");
    println!("cargo::rerun-if-changed={}", root.display());
    let mut all = Vec::new();
    files(&root, &mut all);
    let mut addons: Vec<(String, Vec<(String, PathBuf)>)> = Vec::new();
    for p in all {
        let rel = p.strip_prefix(&root).expect("under the root");
        let parts: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        let Some((name, rest)) = parts.split_first().filter(|(_, r)| !r.is_empty()) else {
            continue;
        };
        if addons.last().is_none_or(|a| &a.0 != name) {
            addons.push((name.clone(), Vec::new()));
        }
        let last = addons.last_mut().expect("just pushed");
        last.1.push((rest.join("/"), p.clone()));
    }
    let mut code = String::from("&[\n");
    for (name, list) in addons {
        let _ = writeln!(code, "({name:?}, &[");
        for (rel, path) in list {
            let _ = writeln!(code, "({rel:?}, include_bytes!({:?}) as &[u8]),", path);
        }
        code.push_str("]),\n");
    }
    code.push_str("]\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("out dir"));
    std::fs::write(out.join("bundled_addons.rs"), code).expect("write bundled_addons.rs");
}
