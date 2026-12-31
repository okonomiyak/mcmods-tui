//! アイコンの取得 (jar 内 → リモート) とデコード・キャッシュ。

use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::ValueEnum;
use image::DynamicImage;
use ratatui_image::picker::cap_parser::QueryStdioOptions;
use ratatui_image::picker::{Picker, ProtocolType};

use crate::api::build_client_with_timeout;
use crate::mods::hash::sha1_hex;

/// デコード後に縮小する最大の辺 (px)。
pub const MAX_DIM: u32 = 256;
/// ダウンロード・展開するアイコンの最大バイト数。
const MAX_ICON_BYTES: u64 = 8 * 1024 * 1024;
/// メモリ上に保持するデコード済みアイコンの数。
pub const LRU_CAPACITY: usize = 64;

/// `--image-protocol` の値。
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum ImageProtocol {
    #[default]
    #[value(name = "auto")]
    Auto,
    #[value(name = "halfblocks")]
    Halfblocks,
    #[value(name = "sixel")]
    Sixel,
    #[value(name = "kitty")]
    Kitty,
    #[value(name = "iterm2")]
    Iterm2,
    #[value(name = "none")]
    None,
}

/// 端末に問い合わせて Picker を作る。入力スレッドを起動する前に呼ぶこと。
/// 失敗したら halfblocks にフォールバックする。`None` ならアイコン表示なし。
pub fn detect_picker(mode: ImageProtocol) -> Option<Picker> {
    let forced = match mode {
        ImageProtocol::None => return Option::None,
        ImageProtocol::Halfblocks => return Some(Picker::halfblocks()),
        ImageProtocol::Auto => Option::None,
        ImageProtocol::Sixel => Some(ProtocolType::Sixel),
        ImageProtocol::Kitty => Some(ProtocolType::Kitty),
        ImageProtocol::Iterm2 => Some(ProtocolType::Iterm2),
    };
    let opts = QueryStdioOptions {
        timeout_ms: 1000,
        ..Default::default()
    };
    let mut picker =
        Picker::from_query_stdio_with_options(opts).unwrap_or_else(|_| Picker::halfblocks());
    if let Some(t) = forced {
        picker.set_protocol_type(t);
    }
    Some(picker)
}

/// キャッシュディレクトリ (環境変数から決める部分だけを切り出したもの)。
pub fn cache_dir_with(
    windows: bool,
    xdg_cache_home: Option<&str>,
    home: Option<&str>,
    local_app_data: Option<&str>,
) -> Option<PathBuf> {
    let non_empty = |s: Option<&str>| s.filter(|s| !s.is_empty()).map(PathBuf::from);
    if windows {
        return non_empty(local_app_data).map(|p| p.join("mcsrv-tui").join("icons"));
    }
    let base = non_empty(xdg_cache_home).or_else(|| non_empty(home).map(|h| h.join(".cache")))?;
    Some(base.join("mcsrv-tui").join("icons"))
}

pub fn cache_dir() -> Option<PathBuf> {
    cache_dir_with(
        cfg!(windows),
        std::env::var("XDG_CACHE_HOME").ok().as_deref(),
        std::env::var("HOME")
            .ok()
            .or_else(|| std::env::var("USERPROFILE").ok())
            .as_deref(),
        std::env::var("LOCALAPPDATA").ok().as_deref(),
    )
}

/// キャッシュのファイル名: URL の sha1 + 拡張子。
pub fn cache_file_name(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let last = path.rsplit('/').next().unwrap_or("");
    let ext = last
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .filter(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg"))
        .unwrap_or_else(|| "img".to_string());
    format!("{}.{ext}", sha1_hex(url.as_bytes()))
}

/// 1 つのアイコンの取得依頼。
#[derive(Debug, Clone)]
pub struct IconRequest {
    pub sha1: String,
    pub jar_path: PathBuf,
    pub icon_path: Option<String>,
    pub icon_url: Option<String>,
    pub cache_dir: Option<PathBuf>,
}

/// 取得結果。
#[derive(Debug, Clone)]
pub struct IconOutcome {
    pub sha1: String,
    pub image: Option<Arc<DynamicImage>>,
    /// ダウンロードまたはデコードに失敗した URL (セッション中は再試行しない)。
    pub failed_url: Option<String>,
}

/// jar からアイコンのバイト列を読む。
pub fn read_jar_icon(jar: &Path, inner: &str) -> Option<Vec<u8>> {
    let f = std::fs::File::open(jar).ok()?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(f)).ok()?;
    let entry = zip.by_name(inner).ok()?;
    let mut buf = Vec::new();
    entry.take(MAX_ICON_BYTES).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// PNG / JPEG / WebP / GIF をデコードして縮小する。SVG などは None。
pub fn decode(bytes: &[u8]) -> Option<DynamicImage> {
    let img = image::load_from_memory(bytes).ok()?;
    if img.width() == 0 || img.height() == 0 {
        return None;
    }
    Some(if img.width() > MAX_DIM || img.height() > MAX_DIM {
        img.thumbnail(MAX_DIM, MAX_DIM)
    } else {
        img
    })
}

/// リモートから取得してデコードする (ディスクキャッシュ優先)。API キーは送らない。
/// キャッシュへはデコードに成功したバイト列だけを書く。壊れたキャッシュは削除して再取得する。
pub async fn fetch_remote(url: &str, cache_dir: Option<&Path>) -> Result<DynamicImage, String> {
    let cached = cache_dir.map(|d| d.join(cache_file_name(url)));
    if let Some(p) = &cached
        && let Ok(b) = std::fs::read(p)
    {
        let img = tokio::task::spawn_blocking(move || decode(&b))
            .await
            .ok()
            .flatten();
        if let Some(img) = img {
            return Ok(img);
        }
        // 壊れたキャッシュ: 削除してキャッシュミス扱い
        let _ = std::fs::remove_file(p);
    }
    let client = build_client_with_timeout(url, 15).map_err(|e| e.to_string())?;
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| crate::t!("icon.network", e = e))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?.to_vec();
    if bytes.len() as u64 > MAX_ICON_BYTES {
        return Err(crate::t!("icon.too_large"));
    }
    let raw = bytes.clone();
    let img = tokio::task::spawn_blocking(move || decode(&raw))
        .await
        .ok()
        .flatten()
        .ok_or_else(|| crate::t!("icon.bad_image"))?;
    if let Some(p) = cached {
        // 書き込みに失敗してもキャッシュされないだけ
        if let Some(dir) = p.parent()
            && std::fs::create_dir_all(dir).is_ok()
        {
            let tmp = p.with_extension("tmp");
            if std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, &p).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
    Ok(img)
}

/// jar 内 → リモート の順に探してデコードする。
pub async fn load_icon(req: IconRequest) -> IconOutcome {
    let mut out = IconOutcome {
        sha1: req.sha1.clone(),
        image: None,
        failed_url: None,
    };
    if let Some(inner) = req.icon_path.clone() {
        let jar = req.jar_path.clone();
        let img = tokio::task::spawn_blocking(move || {
            read_jar_icon(&jar, &inner).and_then(|b| decode(&b))
        })
        .await
        .ok()
        .flatten();
        if let Some(img) = img {
            out.image = Some(Arc::new(img));
            return out;
        }
    }
    if let Some(url) = req.icon_url.clone() {
        let cache = req.cache_dir.clone();
        let img = fetch_remote(&url, cache.as_deref()).await.ok();
        match img {
            Some(img) => out.image = Some(Arc::new(img)),
            None => out.failed_url = Some(url),
        }
    }
    out
}

/// 取得済み (または無いと分かった) アイコン。
#[derive(Debug, Clone)]
pub enum IconSlot {
    Ready(Arc<DynamicImage>),
    Missing,
}

/// 上限付きの LRU (キーは sha1)。
#[derive(Debug, Default)]
pub struct IconCache {
    map: HashMap<String, IconSlot>,
    order: VecDeque<String>,
    capacity: usize,
}

impl IconCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn contains(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    fn touch(&mut self, key: &str) {
        if let Some(p) = self.order.iter().position(|k| k == key) {
            let k = self.order.remove(p);
            if let Some(k) = k {
                self.order.push_back(k);
            }
        }
    }

    /// 参照すると新しい扱いになる。
    pub fn get(&mut self, key: &str) -> Option<IconSlot> {
        let v = self.map.get(key).cloned();
        if v.is_some() {
            self.touch(key);
        }
        v
    }

    pub fn insert(&mut self, key: String, slot: IconSlot) {
        if self.map.insert(key.clone(), slot).is_some() {
            self.touch(&key);
            return;
        }
        self.order.push_back(key);
        while self.order.len() > self.capacity {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
    }

    pub fn remove(&mut self, key: &str) {
        if self.map.remove(key).is_some() {
            self.order.retain(|k| k != key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_dir_rules() {
        assert_eq!(
            cache_dir_with(false, Some("/x/cache"), Some("/home/u"), None),
            Some(PathBuf::from("/x/cache/mcsrv-tui/icons"))
        );
        assert_eq!(
            cache_dir_with(false, None, Some("/home/u"), None),
            Some(PathBuf::from("/home/u/.cache/mcsrv-tui/icons"))
        );
        assert_eq!(
            cache_dir_with(false, Some(""), Some("/home/u"), None),
            Some(PathBuf::from("/home/u/.cache/mcsrv-tui/icons"))
        );
        assert_eq!(cache_dir_with(false, None, None, None), None);
        assert_eq!(
            cache_dir_with(true, Some("/ignored"), Some("/ignored"), Some("C:\\L")),
            Some(PathBuf::from("C:\\L").join("mcsrv-tui").join("icons"))
        );
        assert_eq!(cache_dir_with(true, None, None, None), None);
    }

    #[test]
    fn cache_file_names() {
        let a = cache_file_name("https://cdn.modrinth.com/data/AANobbMI/icon.png");
        assert_eq!(
            a,
            format!(
                "{}.png",
                sha1_hex(b"https://cdn.modrinth.com/data/AANobbMI/icon.png")
            )
        );
        assert!(cache_file_name("https://x/y/logo.JPG?v=3").ends_with(".jpg"));
        assert!(cache_file_name("https://x/y/noext").ends_with(".img"));
        assert!(cache_file_name("https://x/a.png").ne(&cache_file_name("https://x/b.png")));
        assert_eq!(
            cache_file_name("https://x/a.png"),
            cache_file_name("https://x/a.png")
        );
    }

    #[test]
    fn lru_evicts_oldest_and_get_refreshes() {
        let mut c = IconCache::new(3);
        for k in ["a", "b", "c"] {
            c.insert(k.into(), IconSlot::Missing);
        }
        assert!(c.get("a").is_some()); // a becomes newest
        c.insert("d".into(), IconSlot::Missing); // evicts b
        assert!(!c.contains("b"));
        assert!(c.contains("a") && c.contains("c") && c.contains("d"));
        assert_eq!(c.len(), 3);
        c.remove("a");
        assert_eq!(c.len(), 2);
        c.insert("c".into(), IconSlot::Missing);
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn lru_holds_at_most_capacity() {
        let mut c = IconCache::new(LRU_CAPACITY);
        for i in 0..200 {
            c.insert(format!("k{i}"), IconSlot::Missing);
        }
        assert_eq!(c.len(), 64);
        assert!(c.contains("k199") && !c.contains("k0"));
    }

    #[test]
    fn decode_handles_png_and_rejects_svg_and_garbage() {
        let mut png = Vec::new();
        let img = image::RgbaImage::from_pixel(600, 300, image::Rgba([10, 20, 30, 255]));
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let d = decode(&png).unwrap();
        assert_eq!(
            (d.width(), d.height()),
            (256, 128),
            "downscaled with aspect preserved"
        );
        assert!(decode(b"<svg xmlns='http://www.w3.org/2000/svg'/>").is_none());
        assert!(decode(b"garbage").is_none());
        assert!(decode(b"").is_none());
    }
}
