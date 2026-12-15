#![allow(dead_code)]

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use mcmods_tui::app::{App, Effect, Options};
use mcmods_tui::mods::{Loader, scan_dir, testutil};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

// ---------- files / app ----------

pub fn write_jar(dir: &Path, file_name: &str, bytes: &[u8]) {
    std::fs::write(dir.join(file_name), bytes).unwrap();
}

pub fn write_fabric(dir: &Path, file_name: &str, name: &str, version: &str) {
    write_jar(dir, file_name, &testutil::fabric_jar(name, name, version));
}

/// Folder with mods `name00.jar`..; every third one is disabled.
pub fn numbered_dir(n: usize) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for i in 0..n {
        write_fabric(
            d.path(),
            &format!("name{i:02}.jar"),
            &format!("name{i:02}"),
            "1.0",
        );
    }
    d
}

pub fn app_for(dir: &Path) -> App {
    let mut app = App::new(dir.to_path_buf(), None, None, Options { offline: true });
    app.set_entries(scan_dir(dir).unwrap());
    app.view_rows = 10;
    app
}

pub fn numbered_app(n: usize) -> (tempfile::TempDir, App) {
    let d = numbered_dir(n);
    let app = app_for(d.path());
    (d, app)
}

pub fn names_on_disk(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

pub fn enabled_flags(app: &App) -> Vec<bool> {
    app.entries.iter().map(|e| e.enabled).collect()
}

// ---------- key parsing ----------

fn k(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// Send keys in vim notation: `5j`, `<C-d>`, `<Esc>`, `<CR>`, `<BS>`, `<Space>`,
/// `<PageDown>`, `<PageUp>`, `<Home>`, `<End>`, `<Down>`, `<Up>`, `<F1>`.
pub fn keys(app: &mut App, s: &str) -> Vec<Effect> {
    let mut effects = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ev = if chars[i] == '<' {
            let end = chars[i..].iter().position(|&c| c == '>').map(|p| i + p);
            match end {
                Some(end) => {
                    let tag: String = chars[i + 1..end].iter().collect();
                    i = end + 1;
                    tag_event(&tag)
                }
                None => {
                    i += 1;
                    k(KeyCode::Char('<'))
                }
            }
        } else {
            let c = chars[i];
            i += 1;
            if c.is_ascii_uppercase() {
                KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT)
            } else {
                k(KeyCode::Char(c))
            }
        };
        if let Some(e) = app.handle_key(ev) {
            effects.push(e);
        }
    }
    effects
}

fn tag_event(tag: &str) -> KeyEvent {
    match tag {
        "Esc" => k(KeyCode::Esc),
        "CR" => k(KeyCode::Enter),
        "BS" => k(KeyCode::Backspace),
        "Space" => k(KeyCode::Char(' ')),
        "PageDown" => k(KeyCode::PageDown),
        "PageUp" => k(KeyCode::PageUp),
        "Home" => k(KeyCode::Home),
        "End" => k(KeyCode::End),
        "Down" => k(KeyCode::Down),
        "Up" => k(KeyCode::Up),
        "F1" => k(KeyCode::F(1)),
        t if t.starts_with("C-") => {
            let c = t.chars().nth(2).unwrap();
            KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
        }
        other => panic!("unknown key tag {other}"),
    }
}

pub fn msg(app: &App) -> String {
    app.message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

pub fn jar_with(files: &[(&str, &str)]) -> Vec<u8> {
    testutil::build_jar(files)
}

pub fn loader_name(l: Loader) -> &'static str {
    l.modrinth_name()
}

// ---------- tiny HTTP mock ----------

#[derive(Debug, Clone)]
pub struct Recorded {
    pub method: String,
    pub path: String,
    pub headers: HashMap<String, String>,
    pub body: String,
}

pub struct Mock {
    pub base: String,
    pub requests: Arc<Mutex<Vec<Recorded>>>,
}

impl Mock {
    pub fn find(&self, path: &str) -> Vec<Recorded> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path == path)
            .cloned()
            .collect()
    }
    pub fn all(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }
}

/// Handler returns (status, body).
pub async fn spawn_mock<F>(handler: F) -> Mock
where
    F: Fn(&Recorded) -> (u16, String) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let handler = Arc::new(handler);
    let reqs = requests.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let handler = handler.clone();
            let reqs = reqs.clone();
            tokio::spawn(async move {
                let mut buf: Vec<u8> = Vec::new();
                let mut tmp = [0u8; 8192];
                let (head_end, content_len) = loop {
                    let n = sock.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(p) = find(&buf, b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..p]).to_lowercase();
                        let cl = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        break (p + 4, cl);
                    }
                };
                while buf.len() < head_end + content_len {
                    let n = sock.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let mut lines = head.lines();
                let first = lines.next().unwrap_or("");
                let mut parts = first.split_whitespace();
                let method = parts.next().unwrap_or("").to_string();
                let path = parts.next().unwrap_or("").to_string();
                let mut headers = HashMap::new();
                for l in lines {
                    if let Some((a, b)) = l.split_once(':') {
                        headers.insert(a.trim().to_lowercase(), b.trim().to_string());
                    }
                }
                let body = String::from_utf8_lossy(&buf[head_end..]).to_string();
                let rec = Recorded {
                    method,
                    path,
                    headers,
                    body,
                };
                reqs.lock().unwrap().push(rec.clone());
                let (status, body) = handler(&rec);
                let resp = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    Mock {
        base: format!("http://127.0.0.1:{port}"),
        requests,
    }
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}
