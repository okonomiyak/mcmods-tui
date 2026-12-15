mod shellkit;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};

use mcsrv_tui::shell::Shell;
use shellkit::*;

#[derive(Clone, Debug)]
struct Req {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Req {
    fn header(&self, k: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.as_str())
    }
}

/// A thread-based mock mclo.gs: answers every request with `(status, body)` and records it.
fn mock_api(status: u16, body: String) -> (String, Arc<Mutex<Vec<Req>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { break };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let (head_end, len) = loop {
                let n = s.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break (0, 0);
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..p]).to_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    break (p + 4, len);
                }
            };
            while buf.len() < head_end + len {
                let n = s.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let head = String::from_utf8_lossy(&buf[..head_end.min(buf.len())]).to_string();
            let mut lines = head.lines();
            let first = lines.next().unwrap_or("").to_string();
            let mut it = first.split(' ');
            let req = Req {
                method: it.next().unwrap_or("").into(),
                path: it.next().unwrap_or("").into(),
                headers: lines
                    .filter_map(|l| l.split_once(':'))
                    .map(|(k, v)| (k.trim().into(), v.trim().into()))
                    .collect(),
                body: String::from_utf8_lossy(&buf[head_end.min(buf.len())..]).to_string(),
            };
            log.lock().unwrap().push(req);
            let resp = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = s.write_all(resp.as_bytes());
        }
    });
    (format!("http://127.0.0.1:{port}"), seen)
}

fn ok_body(id: &str) -> String {
    format!(
        r#"{{"success":true,"id":"{id}","source":"mcsrv-tui","created":1700000000,"expires":4100000000,"size":10,"lines":2,"errors":0,"url":"https://mclo.gs/{id}","raw":"https://api.mclo.gs/1/raw/{id}","token":"{}","metadata":[]}}"#,
        "ab".repeat(32)
    )
}

struct Env {
    d: tempfile::TempDir,
    state: tempfile::TempDir,
    sh: Shell,
}

fn env(log: &str, api: &str) -> Env {
    let d = fake_server();
    write(d.path(), "logs/latest.log", log);
    let state = tempfile::tempdir().unwrap();
    let mut sh = server_shell(d.path());
    sh.mclogs_api = api.to_string();
    sh.history_path = Some(state.path().join("uploads.json"));
    sk(&mut sh, "4gt");
    Env { d, state, sh }
}

fn hist_at(p: &Path) -> Vec<mcsrv_tui::mclogs::HistoryEntry> {
    mcsrv_tui::mclogs::load_history(&p.join("uploads.json"))
}

fn history(e: &Env) -> Vec<mcsrv_tui::mclogs::HistoryEntry> {
    mcsrv_tui::mclogs::load_history(&e.state.path().join("uploads.json"))
}

const LOG: &str = "[10:00:00] [main/INFO]: a\n[10:00:01] [main/INFO]: b\n";

#[test]
fn upload_sends_json_and_records_history() {
    let (api, seen) = mock_api(200, ok_body("WnMMikq"));
    let mut e = env(LOG, &api);
    sk(&mut e.sh, "U");
    let m = msg(&e.sh);
    assert!(
        m.contains("latest.log") && m.contains("公開アップロード") && m.contains("(y/n)"),
        "{m}"
    );
    assert!(
        seen.lock().unwrap().is_empty(),
        "nothing is sent before confirming"
    );
    sk(&mut e.sh, "y");
    assert!(pump(&mut e.sh, 3000, |s| msg(s).contains("WnMMikq")));
    let reqs = seen.lock().unwrap().clone();
    assert!(!reqs.is_empty());
    let r = &reqs[0];
    assert_eq!(r.method, "POST");
    assert_eq!(r.path, "/1/log");
    assert_eq!(r.header("content-type"), Some("application/json"));
    assert!(r.header("user-agent").unwrap_or("").contains("mcsrv-tui"));
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["source"], "mcsrv-tui");
    assert_eq!(v["content"], LOG.trim_end());
    let keys: Vec<_> = v["metadata"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["key"].as_str().unwrap().to_string(),
                m["visible"].as_bool().unwrap(),
            )
        })
        .collect();
    assert!(
        keys.iter().any(|(k, vis)| k == "mcsrv_tui" && *vis),
        "{keys:?}"
    );
}

#[test]
fn success_is_recorded_privately_and_token_is_not_shown() {
    let (api, _seen) = mock_api(200, ok_body("AbCdEfG"));
    let mut e = env(LOG, &api);
    sk(&mut e.sh, "U");
    sk(&mut e.sh, "y");
    assert!(
        pump(&mut e.sh, 3000, |s| msg(s)
            .contains("https://mclo.gs/AbCdEfG")),
        "{}",
        msg(&e.sh)
    );
    let h = history(&e);
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].id, "AbCdEfG");
    assert_eq!(h[0].token, "ab".repeat(32));
    assert!(h[0].file.contains("latest.log"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(e.state.path().join("uploads.json")).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o600);
    }
    assert!(!e.state.path().join("uploads.json.tmp").exists());
    CLIPBOARD.with(|c| assert_eq!(c.borrow().last().unwrap(), "https://mclo.gs/AbCdEfG"));
    // the token never reaches the screen, the message line or the popup
    sk(&mut e.sh, ":uploads<CR>");
    let all = render(&mut e.sh, 140, 30)
        + &e.sh
            .messages
            .iter()
            .map(|m| format!("{m:?}"))
            .collect::<String>();
    assert!(all.contains("AbCdEfG"), "{all}");
    assert!(!all.contains(&"ab".repeat(32)), "token leaked");
}

#[test]
fn cancel_sends_nothing() {
    let (api, seen) = mock_api(200, ok_body("x"));
    let mut e = env(LOG, &api);
    sk(&mut e.sh, "U");
    sk(&mut e.sh, "n");
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(seen.lock().unwrap().is_empty());
    assert!(history(&e).is_empty());
}

#[test]
fn error_responses_record_nothing_and_show_server_text() {
    let (api, _s) = mock_api(
        400,
        r#"{"success":false,"error":"Content is too weird"}"#.into(),
    );
    let mut e = env(LOG, &api);
    sk(&mut e.sh, "U");
    sk(&mut e.sh, "y");
    assert!(
        pump(&mut e.sh, 3000, |s| msg(s).contains("Content is too weird")),
        "{}",
        msg(&e.sh)
    );
    assert!(history(&e).is_empty());

    // 200 with success:false, and a plain 429
    let (api, _s) = mock_api(200, r#"{"success":false,"error":"nope"}"#.into());
    e.sh.mclogs_api = api;
    sk(&mut e.sh, "U");
    sk(&mut e.sh, "y");
    assert!(
        pump(&mut e.sh, 3000, |s| msg(s).contains("nope")),
        "{}",
        msg(&e.sh)
    );
    let (api, _s) = mock_api(429, "slow down".into());
    e.sh.mclogs_api = api;
    sk(&mut e.sh, "U");
    sk(&mut e.sh, "y");
    assert!(
        pump(&mut e.sh, 3000, |s| msg(s).contains("429")),
        "{}",
        msg(&e.sh)
    );
    assert!(history(&e).is_empty());
}

#[test]
fn network_error_is_reported() {
    // nothing listens on this port
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let mut e = env(LOG, &format!("http://127.0.0.1:{port}"));
    sk(&mut e.sh, "U");
    sk(&mut e.sh, "y");
    assert!(
        pump(&mut e.sh, 3000, |s| msg(s).contains("失敗")),
        "{}",
        msg(&e.sh)
    );
    assert!(history(&e).is_empty());
}

#[test]
fn long_logs_keep_the_last_lines_with_a_marker() {
    let (api, seen) = mock_api(200, ok_body("Trunc01"));
    let log: String = (0..30_000).map(|i| format!("line {i}\n")).collect();
    let mut e = env(&log, &api);
    sk(&mut e.sh, "U");
    assert!(
        msg(&e.sh).contains("最後"),
        "truncation is announced: {}",
        msg(&e.sh)
    );
    sk(&mut e.sh, "y");
    assert!(pump(&mut e.sh, 5000, |s| msg(s).contains("Trunc01")));
    let v: serde_json::Value = serde_json::from_str(&seen.lock().unwrap()[0].body).unwrap();
    let c = v["content"].as_str().unwrap();
    assert!(c.lines().count() <= 25_000);
    assert!(
        c.starts_with("[mcsrv-tui] truncated: showing last "),
        "{}",
        &c[..80]
    );
    assert!(c.contains("of 30000 lines"));
    assert!(c.trim_end().ends_with("line 29999"));
    assert!(!c.contains("\nline 0\n"));
}

#[test]
fn gz_sources_are_decompressed() {
    use flate2::{Compression, write::GzEncoder};
    let (api, seen) = mock_api(200, ok_body("GzGzGz1"));
    let mut e = env(LOG, &api);
    let p = e.d.path().join("logs/2024-01-01-1.log.gz");
    let mut enc = GzEncoder::new(std::fs::File::create(&p).unwrap(), Compression::default());
    enc.write_all(b"[09:00:00] [main/INFO]: from gz\n").unwrap();
    enc.finish().unwrap();
    // pick the .gz file in the source picker (o, then move down)
    sk(&mut e.sh, "o");
    assert!(e.sh.logs.picker_names().iter().any(|n| n.ends_with(".gz")));
    let idx =
        e.sh.logs
            .picker_names()
            .iter()
            .position(|n| n.ends_with(".gz"))
            .unwrap();
    for _ in 0..idx {
        sk(&mut e.sh, "j");
    }
    sk(&mut e.sh, "<CR>");
    assert!(pump(&mut e.sh, 2000, |s| s
        .logs
        .lines
        .iter()
        .any(|l| l.text.contains("from gz"))));
    sk(&mut e.sh, "U");
    assert!(msg(&e.sh).contains(".log.gz"), "{}", msg(&e.sh));
    sk(&mut e.sh, "y");
    assert!(pump(&mut e.sh, 3000, |s| msg(s).contains("GzGzGz1")));
    let v: serde_json::Value = serde_json::from_str(&seen.lock().unwrap()[0].body).unwrap();
    assert!(v["content"].as_str().unwrap().contains("from gz"));
}

#[test]
fn console_upload_strips_ansi() {
    let (api, seen) = mock_api(200, ok_body("Console1"));
    let mut e = env(LOG, &api);
    sk(&mut e.sh, "8gt");
    e.sh.srv.push_output("\x1b[31mred text\x1b[0m here");
    e.sh.srv.push_output("plain");
    sk(&mut e.sh, ":upload<CR>");
    assert!(msg(&e.sh).contains("(y/n)"), "{}", msg(&e.sh));
    sk(&mut e.sh, "y");
    assert!(pump(&mut e.sh, 3000, |s| msg(s).contains("Console1")));
    let v: serde_json::Value = serde_json::from_str(&seen.lock().unwrap()[0].body).unwrap();
    let c = v["content"].as_str().unwrap();
    assert!(c.contains("red text here") && c.contains("plain"), "{c:?}");
    assert!(!c.contains('\x1b'));
}

#[test]
fn delete_uses_the_bearer_token_and_404_removes_the_entry() {
    let (api, seen) = mock_api(200, ok_body("Del0001"));
    let mut e = env(LOG, &api);
    let sp = e.state.path().to_path_buf();
    sk(&mut e.sh, "U");
    sk(&mut e.sh, "y");
    assert!(pump(&mut e.sh, 3000, |s| msg(s).contains("Del0001")));
    seen.lock().unwrap().clear();

    // delete (server answers success)
    let (api2, seen2) = mock_api(200, r#"{"success":true}"#.into());
    e.sh.mclogs_api = api2;
    sk(&mut e.sh, ":uploads<CR>");
    sk(&mut e.sh, "dd");
    assert!(msg(&e.sh).contains("削除します"), "{}", msg(&e.sh));
    sk(&mut e.sh, "y");
    assert!(pump(&mut e.sh, 3000, |_| !seen2.lock().unwrap().is_empty()));
    let r = seen2.lock().unwrap()[0].clone();
    assert_eq!(r.method, "DELETE");
    assert_eq!(r.path, "/1/log/Del0001");
    assert_eq!(
        r.header("authorization"),
        Some(format!("Bearer {}", "ab".repeat(32)).as_str())
    );
    assert!(pump(&mut e.sh, 3000, |_| hist_at(&sp).is_empty()));

    // 404: the entry still disappears locally
    let (api, _s) = mock_api(200, ok_body("Del0002"));
    e.sh.mclogs_api = api;
    sk(&mut e.sh, "<Esc>U");
    sk(&mut e.sh, "y");
    assert!(pump(&mut e.sh, 3000, |_| hist_at(&sp).len() == 1));
    let (api, _s) = mock_api(404, r#"{"success":false,"error":"Log not found"}"#.into());
    e.sh.mclogs_api = api;
    sk(&mut e.sh, ":uploads<CR>");
    sk(&mut e.sh, "dd");
    sk(&mut e.sh, "y");
    assert!(pump(&mut e.sh, 3000, |_| hist_at(&sp).is_empty()));
}

#[test]
fn delete_cancel_keeps_everything() {
    let (api, _s) = mock_api(200, ok_body("Keep001"));
    let mut e = env(LOG, &api);
    sk(&mut e.sh, "U");
    sk(&mut e.sh, "y");
    assert!(pump(&mut e.sh, 3000, |s| msg(s).contains("Keep001")));
    let (api2, seen2) = mock_api(200, "{}".into());
    e.sh.mclogs_api = api2;
    sk(&mut e.sh, ":uploads<CR>");
    sk(&mut e.sh, "dd");
    sk(&mut e.sh, "n");
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(seen2.lock().unwrap().is_empty());
    assert_eq!(history(&e).len(), 1);
}

#[test]
fn popup_copy_and_open() {
    let (api, _s) = mock_api(200, ok_body("Pop0001"));
    let mut e = env(LOG, &api);
    sk(&mut e.sh, "U");
    sk(&mut e.sh, "y");
    assert!(pump(&mut e.sh, 3000, |s| msg(s).contains("Pop0001")));
    CLIPBOARD.with(|c| c.borrow_mut().clear());
    sk(&mut e.sh, ":uploads<CR>");
    sk(&mut e.sh, "y");
    CLIPBOARD.with(|c| assert_eq!(c.borrow().as_slice(), ["https://mclo.gs/Pop0001"]));
    sk(&mut e.sh, "o");
    OPENED.with(|c| assert_eq!(c.borrow().as_slice(), ["https://mclo.gs/Pop0001"]));
}

#[test]
fn lua_option_overrides_the_api_base() {
    let d = fake_server();
    let conf = d.path().join("init.lua");
    std::fs::write(
        &conf,
        "mcsrv.set_option(\"mclogs_api\", \"http://127.0.0.1:9\")\n",
    )
    .unwrap();
    let mut sh = server_shell(d.path());
    assert_eq!(sh.mclogs_api, mcsrv_tui::mclogs::DEFAULT_API);
    sh.load_config(Some(conf.clone()), true);
    assert_eq!(sh.mclogs_api, "http://127.0.0.1:9");
    // :source with the option removed resets it
    std::fs::write(&conf, "-- nothing\n").unwrap();
    sh.load_config(Some(conf), true);
    assert_eq!(sh.mclogs_api, mcsrv_tui::mclogs::DEFAULT_API);
}

#[test]
fn nothing_to_upload_on_other_tabs() {
    let mut e = env(LOG, "http://127.0.0.1:9");
    sk(&mut e.sh, "1gt");
    sk(&mut e.sh, ":upload<CR>");
    assert!(!msg(&e.sh).contains("(y/n)"), "{}", msg(&e.sh));
    let _: &Path = e.d.path();
}

#[test]
fn logs_footer_hint_shows_the_upload_key_and_follows_remaps() {
    let mut e = env(LOG, "http://127.0.0.1:9");
    let s = render(&mut e.sh, 200, 24);
    assert!(s.contains("U:mclo.gs"), "{s}");
    e.sh.km
        .set(
            "logs",
            "X",
            mcsrv_tui::keymap::Target::Action("logs.upload".into()),
        )
        .unwrap();
    e.sh.km.del("logs", "U").unwrap();
    let s = render(&mut e.sh, 200, 24);
    assert!(s.contains("X:mclo.gs"), "{s}");
    // narrow: the tab hint keeps priority
    let s = render(&mut e.sh, 60, 24);
    assert!(s.contains("次のタブ"), "{s}");
}
