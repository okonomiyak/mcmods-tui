//! サーバー jar と MOD の jar の `lang/en_us.json` から ID を集める。
//!
//! jar の中身は信用しない: 使える文字と長さと数を制限し、読む大きさにも上限を置く。

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Cursor, Read, Seek};
use std::path::{Path, PathBuf};

use zip::ZipArchive;

const MAX_LANG: u64 = 8 * 1024 * 1024;
const MAX_NESTED: u64 = 128 * 1024 * 1024;
const MAX_IDS: usize = 40_000;
const MAX_ID_LEN: usize = 100;
const MAX_JARS: usize = 600;

/// `名前空間:パス` の集まり。
#[derive(Debug, Default, Clone)]
pub struct Ids {
    pub items: BTreeSet<String>,
    pub blocks: BTreeSet<String>,
    pub entities: BTreeSet<String>,
    pub effects: BTreeSet<String>,
    pub enchantments: BTreeSet<String>,
    pub biomes: BTreeSet<String>,
    pub gamerules: BTreeSet<String>,
}

fn valid(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_ID_LEN
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-/".contains(c))
}

fn add(set: &mut BTreeSet<String>, v: String) {
    if set.len() < MAX_IDS {
        set.insert(v);
    }
}

impl Ids {
    fn lang(&mut self, json: &str) {
        let Ok(serde_json::Value::Object(m)) =
            serde_json::from_str(json.trim_start_matches('\u{feff}'))
        else {
            return;
        };
        for key in m.keys() {
            let p: Vec<&str> = key.split('.').collect();
            match p.as_slice() {
                ["gamerule", name] | ["gamerule", "minecraft", name] if valid(name) => {
                    add(&mut self.gamerules, name.to_string())
                }
                [kind, ns, id] if valid(ns) && valid(id) => {
                    let set = match *kind {
                        "item" => &mut self.items,
                        "block" => &mut self.blocks,
                        "entity" => &mut self.entities,
                        "effect" => &mut self.effects,
                        // `enchantment.level.1` は ID ではない
                        "enchantment" if *ns != "level" => &mut self.enchantments,
                        "biome" => &mut self.biomes,
                        _ => continue,
                    };
                    add(set, format!("{ns}:{id}"));
                }
                _ => {}
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.blocks.is_empty() && self.entities.is_empty()
    }
}

fn read_capped(r: impl Read, cap: u64) -> Option<Vec<u8>> {
    let mut v = Vec::new();
    r.take(cap + 1).read_to_end(&mut v).ok()?;
    (v.len() as u64 <= cap).then_some(v)
}

/// lang ファイルを読む。`nested` なら bundler の中の jar も開く。読めたら true。
fn scan<R: Read + Seek>(zip: &mut ZipArchive<R>, ids: &mut Ids, nested: bool) -> bool {
    let names: Vec<String> = zip
        .file_names()
        .filter_map(|n| n.ok())
        .map(|n| n.into_owned())
        .collect();
    let mut found = false;
    for n in &names {
        let is_lang = n
            .strip_prefix("assets/")
            .and_then(|r| r.strip_suffix("/lang/en_us.json"))
            .is_some_and(|ns| !ns.contains('/'));
        if is_lang
            && let Ok(f) = zip.by_name(n)
            && let Some(b) = read_capped(f, MAX_LANG)
        {
            ids.lang(&String::from_utf8_lossy(&b));
            found = true;
        }
    }
    if nested && !found {
        for n in &names {
            if n.starts_with("META-INF/versions/")
                && n.ends_with(".jar")
                && let Ok(f) = zip.by_name(n)
                && let Some(b) = read_capped(f, MAX_NESTED)
                && let Ok(mut inner) = ZipArchive::new(Cursor::new(b))
            {
                found |= scan(&mut inner, ids, false);
            }
        }
    }
    found
}

fn scan_file(path: &Path, ids: &mut Ids) -> bool {
    // FIFO などを開いて止まらないように
    if !path.is_file() {
        return false;
    }
    File::open(path)
        .ok()
        .and_then(|f| ZipArchive::new(f).ok())
        .is_some_and(|mut z| scan(&mut z, ids, true))
}

fn jars_in(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if out.len() >= MAX_JARS {
            return;
        }
        if p.is_dir() {
            if depth > 0 {
                jars_in(&p, depth - 1, out);
            }
        } else if p.extension().is_some_and(|e| e == "jar") {
            out.push(p);
        }
    }
}

/// サーバー本体の jar の候補 (可能性の高い順)。
fn server_jars(dir: &Path, mc: Option<&str>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    jars_in(&dir.join("versions"), 1, &mut v);
    jars_in(&dir.join(".fabric").join("server"), 0, &mut v);
    let mut cache = Vec::new();
    jars_in(&dir.join("cache"), 0, &mut cache);
    cache.retain(|p| {
        p.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("mojang_"))
    });
    v.extend(cache);
    jars_in(&dir.join("libraries/net/minecraft/server"), 2, &mut v);
    jars_in(dir, 0, &mut v);
    if let Some(mc) = mc {
        // いまのバージョンの jar を先に (古い展開物が残っていることがある)
        v.sort_by_key(|p| {
            let s = p.to_string_lossy();
            !s.split(['/', '\\', '_', '-'])
                .any(|x| x == mc || x.strip_suffix(".jar") == Some(mc))
        });
    }
    v
}

pub fn load(dir: &Path, mc: Option<&str>) -> Ids {
    let mut ids = Ids::default();
    for jar in server_jars(dir, mc).iter().take(40) {
        if scan_file(jar, &mut ids) && !ids.is_empty() {
            break;
        }
    }
    // サーバー jar が無ければ ID の候補は出さない
    if ids.is_empty() {
        return Ids::default();
    }
    let mut mods = Vec::new();
    jars_in(&dir.join("mods"), 0, &mut mods);
    for m in mods {
        scan_file(&m, &mut ids);
    }
    ids
}
