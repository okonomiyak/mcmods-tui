//! Black-box helpers for the v2 tests (jar builders, a byte-serving mock, rendering).
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use mcmods_tui::app::App;
use mcmods_tui::mods::testutil::build_jar_bytes;
use mcmods_tui::ui::draw;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::common::Recorded;

// ---------- jar builders ----------

pub struct Fab<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub version: &'a str,
    pub depends: &'a [&'a str],
    pub provides: &'a [&'a str],
    pub jars: &'a [&'a str],
    pub env: Option<&'a str>,
}

impl<'a> Fab<'a> {
    pub fn new(id: &'a str) -> Self {
        Fab {
            id,
            name: id,
            version: "1.0",
            depends: &[],
            provides: &[],
            jars: &[],
            env: None,
        }
    }
    pub fn json(&self) -> String {
        let mut deps = serde_json::Map::new();
        for d in self.depends {
            deps.insert((*d).to_string(), json!("*"));
        }
        let mut v = json!({
            "schemaVersion": 1, "id": self.id, "name": self.name, "version": self.version,
            "depends": deps, "provides": self.provides,
            "jars": self.jars.iter().map(|j| json!({"file": j})).collect::<Vec<_>>(),
        });
        if let Some(e) = self.env {
            v["environment"] = json!(e);
        }
        v.to_string()
    }
    pub fn jar(&self, extra: &[(&str, &[u8])]) -> Vec<u8> {
        let j = self.json();
        let mut files: Vec<(&str, &[u8])> = vec![("fabric.mod.json", j.as_bytes())];
        files.extend_from_slice(extra);
        build_jar_bytes(&files)
    }
    pub fn write(&self, dir: &Path, file: &str) {
        std::fs::write(dir.join(file), self.jar(&[])).unwrap();
    }
}

pub fn fab(dir: &Path, file: &str, id: &str, depends: &[&str]) {
    Fab {
        depends,
        ..Fab::new(id)
    }
    .write(dir, file);
}

pub fn forge_jar(toml: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
    let mut files: Vec<(&str, &[u8])> = vec![("META-INF/mods.toml", toml.as_bytes())];
    files.extend_from_slice(extra);
    build_jar_bytes(&files)
}

pub fn neoforge_jar(toml: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
    let mut files: Vec<(&str, &[u8])> = vec![("META-INF/neoforge.mods.toml", toml.as_bytes())];
    files.extend_from_slice(extra);
    build_jar_bytes(&files)
}

pub fn quilt_jar(json: &Value) -> Vec<u8> {
    let s = json.to_string();
    build_jar_bytes(&[("quilt.mod.json", s.as_bytes())])
}

pub fn msg_text(app: &App) -> String {
    app.message
        .as_ref()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

pub fn prompt(app: &App) -> Option<String> {
    app.confirm.as_ref().map(|c| c.prompt.clone())
}

pub fn render(app: &mut App, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| draw(f, app)).unwrap();
    let buf = term.backend().buffer().clone();
    let mut s = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            s.push_str(buf[(x, y)].symbol());
        }
        s.push('\n');
    }
    s
}

pub fn names(app: &App) -> Vec<String> {
    app.entries.iter().map(|e| e.name.clone()).collect()
}

/// Names of the visible rows, in display order.
pub fn visible_names(app: &App) -> Vec<String> {
    app.visible_entries()
        .iter()
        .map(|e| e.name.clone())
        .collect()
}

pub fn entry<'a>(app: &'a App, name: &str) -> &'a mcmods_tui::mods::ModEntry {
    app.entries
        .iter()
        .find(|e| e.name == name)
        .unwrap_or_else(|| panic!("no entry {name}"))
}

// ---------- byte-serving mock ----------

pub struct BMock {
    pub base: String,
    pub requests: Arc<Mutex<Vec<Recorded>>>,
}

impl BMock {
    pub fn find(&self, path: &str) -> Vec<Recorded> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path == path || r.path.split('?').next() == Some(path))
            .cloned()
            .collect()
    }
    pub fn all(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

pub async fn spawn_bytes<F>(handler: F) -> BMock
where
    F: Fn(&Recorded) -> (u16, Vec<u8>) + Send + Sync + 'static,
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
                let mut resp = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .into_bytes();
                resp.extend_from_slice(&body);
                let _ = sock.write_all(&resp).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    BMock {
        base: format!("http://127.0.0.1:{port}"),
        requests,
    }
}

/// App with update checking enabled (non-offline), so `CheckMsg` events are applied.
pub fn online_app(dir: &Path) -> App {
    let mut app = App::new(
        dir.to_path_buf(),
        None,
        None,
        mcmods_tui::app::Options { offline: false },
    );
    app.set_entries(mcmods_tui::mods::scan_dir(dir).unwrap());
    app.view_rows = 10;
    app
}
