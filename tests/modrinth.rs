mod shellkit;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use mcsrv_tui::api::ProjectInfo;
use mcsrv_tui::mods::Loader;
use mcsrv_tui::shell::Shell;
use mcsrv_tui::tabs::TabId;
use shellkit::*;

#[derive(Clone, Debug)]
struct Req {
    path: String,
    ua: String,
}

type Log = Arc<Mutex<Vec<Req>>>;

/// A thread-based mock Modrinth: `route` maps a request path to `(status, body)`.
fn mock(route: impl Fn(&str) -> (u16, String) + Send + Sync + 'static) -> (String, Log) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let log: Log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { break };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = s.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let head = String::from_utf8_lossy(&buf).to_string();
            let path = head
                .lines()
                .next()
                .unwrap_or("")
                .split(' ')
                .nth(1)
                .unwrap_or("")
                .to_string();
            let ua = head
                .lines()
                .find_map(|l| {
                    l.to_lowercase()
                        .strip_prefix("user-agent:")
                        .map(|v| v.trim().to_string())
                })
                .unwrap_or_default();
            seen.lock().unwrap().push(Req {
                path: path.clone(),
                ua,
            });
            let (code, body) = route(&path);
            let resp = format!(
                "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = s.write_all(resp.as_bytes());
        }
    });
    (format!("http://127.0.0.1:{port}"), log)
}

fn query_of(path: &str, key: &str) -> Option<String> {
    let q = path.split_once('?')?.1;
    q.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| decode(v))
    })
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hit(id: &str, title: &str) -> String {
    format!(
        r#"{{"project_id":"{id}","slug":"{id}-slug","title":"{title}","author":"alice","description":"desc of {title}","project_type":"mod","downloads":1234567,"follows":4321,"client_side":"optional","server_side":"required","date_modified":"2024-05-01T12:00:00Z","categories":["fabric"]}}"#
    )
}

fn page(ids: &[usize], total: usize) -> String {
    let hits: Vec<String> = ids
        .iter()
        .map(|i| hit(&format!("P{i}"), &format!("Mod {i}")))
        .collect();
    format!(
        r#"{{"hits":[{}],"offset":0,"limit":20,"total_hits":{total}}}"#,
        hits.join(",")
    )
}

fn shell_for(api: &str, loader: Option<Loader>, mc: &str) -> (tempfile::TempDir, Shell) {
    let d = fake_server();
    let mut sh = server_shell(d.path());
    sh.mods.hint_mc = Some(mc.into());
    sh.mods.hint_loader = loader;
    sh.modrinth.base = api.into();
    (d, sh)
}

/// A server whose single mod (version `ver`) was identified as Modrinth project `pid`.
fn shell_with_jar(api: &str, ver: &str, pid: &str) -> (tempfile::TempDir, Shell) {
    let d = fake_server();
    let jar = mcsrv_tui::mods::testutil::fabric_jar("a", "a", ver);
    std::fs::write(d.path().join("mods/a.jar"), jar).unwrap();
    let mut sh = server_shell(d.path());
    sh.mods.hint_mc = Some("1.20.1".into());
    sh.mods.hint_loader = Some(Loader::Fabric);
    sh.modrinth.base = api.into();
    assert!(!sh.mods.entries.is_empty());
    sh.mods.entries[0].project = Some(ProjectInfo {
        id: pid.into(),
        slug: "s".into(),
        title: "t".into(),
    });
    (d, sh)
}

fn open_tab(sh: &mut Shell) {
    let i = sh.tabs.iter().position(|t| *t == TabId::Modrinth).unwrap();
    sk(sh, &format!("{}gt", i + 1));
    assert_eq!(sh.active_tab(), TabId::Modrinth);
}

fn search(sh: &mut Shell, q: &str) {
    sk(sh, "i");
    sk(sh, q);
    sk(sh, "<CR>");
}

fn facets(r: &Req) -> serde_json::Value {
    serde_json::from_str(&query_of(&r.path, "facets").unwrap()).unwrap()
}

fn searches(log: &Log) -> Vec<Req> {
    log.lock()
        .unwrap()
        .iter()
        .filter(|r| r.path.starts_with("/v2/search"))
        .cloned()
        .collect()
}

#[test]
fn search_request_for_a_mod_server() {
    let (api, log) = mock(|_| (200, page(&[1, 2], 2)));
    let (_d, mut sh) = shell_for(&api, Some(Loader::Fabric), "1.20.1");
    open_tab(&mut sh);
    assert!(
        log.lock().unwrap().is_empty(),
        "offline: nothing is requested on opening"
    );
    search(&mut sh, "sodium lite");
    let r = &searches(&log)[0];
    assert!(r.ua.contains("mcsrv-tui"), "{}", r.ua);
    assert_eq!(query_of(&r.path, "query").as_deref(), Some("sodium lite"));
    assert_eq!(
        facets(r),
        serde_json::json!([
            ["project_type:mod"],
            ["versions:1.20.1"],
            ["categories:fabric"]
        ])
    );
    assert_eq!(query_of(&r.path, "index").as_deref(), Some("relevance"));
    assert_eq!(query_of(&r.path, "limit").as_deref(), Some("20"));
    assert_eq!(query_of(&r.path, "offset").as_deref(), Some("0"));
    assert_eq!(sh.modrinth.hits.len(), 2);
    let s = render(&mut sh, 120, 24);
    assert!(
        s.contains("Mod 1") && s.contains("alice") && s.contains("1.2M") && s.contains("4.3k"),
        "{s}"
    );
    assert!(
        s.contains("2024-05-01") && s.contains("\"sodium lite\""),
        "{s}"
    );
}

#[test]
fn quilt_also_accepts_fabric_and_empty_query_browses_popular() {
    let (api, log) = mock(|_| (200, page(&[1], 1)));
    let (_d, mut sh) = shell_for(&api, Some(Loader::Quilt), "1.20.1");
    open_tab(&mut sh);
    search(&mut sh, "");
    let r = &searches(&log)[0];
    assert_eq!(
        facets(r),
        serde_json::json!([
            ["project_type:mod"],
            ["versions:1.20.1"],
            ["categories:quilt", "categories:fabric"]
        ])
    );
    assert!(query_of(&r.path, "query").is_none());
    assert_eq!(query_of(&r.path, "index").as_deref(), Some("downloads"));
}

#[test]
fn paper_family_searches_plugins_with_the_plugin_loader_list() {
    let (api, log) = mock(|_| (200, page(&[1], 1)));
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "paper-1.21.4-100.jar", "x");
    let mut sh = server_shell(d.path());
    sh.modrinth.base = api;
    open_tab(&mut sh);
    search(&mut sh, "x");
    let r = &searches(&log)[0];
    assert_eq!(
        facets(r),
        serde_json::json!([
            ["project_type:plugin"],
            ["versions:1.21.4"],
            ["categories:paper", "categories:spigot", "categories:bukkit"]
        ])
    );
    // only the plugins tab exists: t does not toggle
    sk(&mut sh, "t");
    assert!(msg(&sh).contains("両方"), "{}", msg(&sh));
}

#[test]
fn t_toggles_mods_and_plugins_when_both_tabs_exist() {
    let (api, log) = mock(|_| (200, page(&[1], 1)));
    let d = fake_server();
    mkdir(d.path(), "plugins");
    let mut sh = server_shell(d.path());
    sh.mods.hint_mc = Some("1.20.1".into());
    sh.mods.hint_loader = Some(Loader::Forge);
    sh.modrinth.base = api;
    open_tab(&mut sh);
    search(&mut sh, "a");
    sk(&mut sh, "t");
    let all = searches(&log);
    assert_eq!(facets(&all[0])[0][0], "project_type:mod");
    assert_eq!(facets(&all[1])[0][0], "project_type:plugin");
    assert_eq!(facets(&all[0])[2][0], "categories:forge");
}

#[test]
fn filter_toggle_and_cache() {
    let (api, log) = mock(|_| (200, page(&[1], 1)));
    let (_d, mut sh) = shell_for(&api, Some(Loader::Fabric), "1.20.1");
    open_tab(&mut sh);
    search(&mut sh, "a");
    sk(&mut sh, "F");
    let all = searches(&log);
    assert_eq!(all.len(), 2);
    assert_eq!(facets(&all[1]), serde_json::json!([["project_type:mod"]]));
    let s = render(&mut sh, 140, 24);
    assert!(s.contains("すべて"), "{s}");
    // back to "compatible only": served from the page cache, no new request
    sk(&mut sh, "F");
    assert_eq!(searches(&log).len(), 2);
    let s = render(&mut sh, 140, 24);
    assert!(s.contains("対応のみ (1.20.1 Fabric)"), "{s}");
}

#[test]
fn s_cycles_the_sort_index() {
    let (api, log) = mock(|_| (200, page(&[1], 1)));
    let (_d, mut sh) = shell_for(&api, Some(Loader::Fabric), "1.20.1");
    open_tab(&mut sh);
    search(&mut sh, "a");
    for _ in 0..5 {
        sk(&mut sh, "s");
    }
    let idx: Vec<_> = searches(&log)
        .iter()
        .map(|r| query_of(&r.path, "index").unwrap())
        .collect();
    assert_eq!(
        idx,
        ["relevance", "downloads", "follows", "newest", "updated",]
    );
    // (the fifth press wraps to the cached "relevance" page: no request)
}

#[test]
fn next_page_loads_at_the_end_with_the_right_offset() {
    let (api, log) = mock(|p| {
        let off: usize = query_of(p, "offset")
            .and_then(|o| o.parse().ok())
            .unwrap_or(0);
        let ids: Vec<usize> = (off..(off + 20).min(45)).collect();
        (200, page(&ids, 45))
    });
    let (_d, mut sh) = shell_for(&api, Some(Loader::Fabric), "1.20.1");
    open_tab(&mut sh);
    search(&mut sh, "a");
    assert_eq!(sh.modrinth.hits.len(), 20);
    sk(&mut sh, "G");
    assert_eq!(sh.modrinth.hits.len(), 40);
    sk(&mut sh, "G");
    assert_eq!(sh.modrinth.hits.len(), 45);
    sk(&mut sh, "G");
    let offs: Vec<_> = searches(&log)
        .iter()
        .map(|r| query_of(&r.path, "offset").unwrap())
        .collect();
    assert_eq!(offs, ["0", "20", "40"], "no request beyond the last page");
    // r reloads from the start
    sk(&mut sh, "r");
    assert_eq!(sh.modrinth.hits.len(), 20);
}

#[test]
fn installed_marker_and_client_only_flag() {
    let body = format!(
        r#"{{"hits":[{},{{"project_id":"CO","title":"Client Thing","server_side":"unsupported","client_side":"required"}}],"total_hits":2}}"#,
        hit("AAA", "Installed Mod")
    );
    let (api, _log) = mock(move |_| (200, body.clone()));
    let (_d, mut sh) = shell_with_jar(&api, "1.0.0", "AAA");
    open_tab(&mut sh);
    search(&mut sh, "a");
    let s = render(&mut sh, 140, 24);
    let installed_line = s.lines().find(|l| l.contains("Installed Mod")).unwrap();
    assert!(installed_line.contains("導入済み"), "{s}");
    let client_line = s.lines().find(|l| l.contains("Client Thing")).unwrap();
    assert!(!client_line.contains("導入済み"), "{s}");
    assert!(client_line.contains("C "), "{client_line}");
}

fn project_json() -> String {
    r##"{"id":"P1","slug":"mod-1-slug","project_type":"mod","title":"Mod 1","description":"A short desc",
        "body":"# Heading\n\nSome **bold** text with a [link](https://x.example) and ![pic](https://i.example/a.png).\n\n- first\n- second\n\n<script>alert(1)</script><img src=\"x.png\">",
        "license":{"id":"MIT","name":"MIT License"},"categories":["optimization"],"client_side":"optional","server_side":"required",
        "downloads":1500,"followers":20,"published":"2023-01-02T00:00:00Z","updated":"2024-03-04T00:00:00Z",
        "source_url":"https://github.com/x/y","issues_url":null}"##
        .to_string()
}

fn versions_json() -> String {
    r#"[{"id":"v2","version_number":"2.0.0","version_type":"beta","date_published":"2024-03-04T00:00:00Z","downloads":10,"game_versions":["1.20.1"],"loaders":["fabric"],"dependencies":[{"project_id":"D","dependency_type":"required"},{"dependency_type":"optional"}]},
        {"id":"v1","version_number":"1.0.0","version_type":"release","date_published":"2023-01-02T00:00:00Z","downloads":2000}]"#
        .to_string()
}

fn detail_mock() -> (String, Log) {
    mock(|p| {
        if p.starts_with("/v2/search") {
            (200, page(&[1], 1))
        } else if p.starts_with("/v2/project/P1/version") {
            (200, versions_json())
        } else if p.starts_with("/v2/project/P1") {
            (200, project_json())
        } else {
            (404, r#"{"error":"not_found"}"#.into())
        }
    })
}

#[test]
fn detail_shows_project_and_versions() {
    let (api, log) = detail_mock();
    let (_d, mut sh) = shell_for(&api, Some(Loader::Fabric), "1.20.1");
    open_tab(&mut sh);
    search(&mut sh, "a");
    sk(&mut sh, "<CR>");
    let reqs: Vec<String> = log.lock().unwrap().iter().map(|r| r.path.clone()).collect();
    assert!(reqs.iter().any(|p| p == "/v2/project/P1"), "{reqs:?}");
    let v = reqs
        .iter()
        .find(|p| p.starts_with("/v2/project/P1/version"))
        .unwrap();
    assert_eq!(query_of(v, "loaders").as_deref(), Some(r#"["fabric"]"#));
    assert_eq!(
        query_of(v, "game_versions").as_deref(),
        Some(r#"["1.20.1"]"#)
    );
    let s = render(&mut sh, 100, 50);
    for want in [
        "Mod 1",
        "A short desc",
        "Heading",
        "Some bold text with a link and [画像]",
        "• first",
        "MIT License",
        "optimization",
        "2.0.0",
        "beta",
        "1.0.0",
        "release",
        "必須依存 1",
        "https://github.com/x/y",
    ] {
        assert!(s.contains(want), "missing {want:?}\n{s}");
    }
    assert!(
        !s.contains("<script") && !s.contains("https://x.example") && !s.contains("**"),
        "{s}"
    );
    // F in the detail refetches the versions without the filters
    sk(&mut sh, "F");
    let last = log.lock().unwrap().last().unwrap().path.clone();
    assert_eq!(last, "/v2/project/P1/version");
    // Esc goes back; the filter change re-runs the search
    sk(&mut sh, "<Esc>");
    assert!(sh.modrinth.detail.is_none());
    assert_eq!(
        facets(searches(&log).last().unwrap()),
        serde_json::json!([["project_type:mod"]])
    );
}

#[test]
fn installed_project_and_version_are_marked_in_the_detail() {
    let (api, _log) = detail_mock();
    let (_d, mut sh) = shell_with_jar(&api, "1.0.0", "P1");
    open_tab(&mut sh);
    search(&mut sh, "a");
    sk(&mut sh, "<CR>");
    let s = render(&mut sh, 100, 50);
    let line = s
        .lines()
        .find(|l| l.contains("1.0.0") && l.contains("release"))
        .unwrap();
    assert!(line.contains("導入済み"), "{s}");
    let beta = s
        .lines()
        .find(|l| l.contains("2.0.0") && l.contains("beta"))
        .unwrap();
    assert!(!beta.contains("導入済み"), "{s}");
}

#[test]
fn o_and_y_use_the_project_page() {
    let (api, _log) = detail_mock();
    let (_d, mut sh) = shell_for(&api, Some(Loader::Fabric), "1.20.1");
    open_tab(&mut sh);
    search(&mut sh, "a");
    sk(&mut sh, "o");
    OPENED.with(|c| {
        assert_eq!(
            c.borrow().last().unwrap(),
            "https://modrinth.com/mod/P1-slug"
        )
    });
    sk(&mut sh, "y");
    CLIPBOARD.with(|c| {
        assert_eq!(
            c.borrow().last().unwrap(),
            "https://modrinth.com/mod/P1-slug"
        )
    });
    sk(&mut sh, "<CR>");
    sk(&mut sh, "o");
    OPENED.with(|c| {
        assert_eq!(
            c.borrow().last().unwrap(),
            "https://modrinth.com/mod/mod-1-slug"
        )
    });
}

#[test]
fn errors_show_in_the_message_line() {
    let (api, _log) = mock(|_| (500, "boom".into()));
    let (_d, mut sh) = shell_for(&api, Some(Loader::Fabric), "1.20.1");
    open_tab(&mut sh);
    search(&mut sh, "a");
    assert!(
        msg(&sh).contains("Modrinth") && msg(&sh).contains("500"),
        "{}",
        msg(&sh)
    );
    assert!(sh.modrinth.hits.is_empty());
}

#[test]
fn stale_generations_are_dropped() {
    use mcsrv_tui::api::browse::{BrowseReq, BrowseRes, SearchResponse};
    use mcsrv_tui::tabs::modrinth::{ModrinthMsg, ModrinthTab};
    use mcsrv_tui::tabs::{Out, ShellEffect};
    let mut t = ModrinthTab::new();
    let mut out = Out::new(std::path::PathBuf::new(), false);
    t.query = "one".into();
    t.begin_search(&mut out);
    t.query = "two".into();
    t.begin_search(&mut out);
    let effects: Vec<(u64, SearchParamsLite)> = out
        .effects
        .iter()
        .filter_map(|e| match e {
            ShellEffect::Modrinth {
                generation,
                req: BrowseReq::Search(p),
                ..
            } => Some((*generation, p.query.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(effects.len(), 2);
    let resp = |title: &str| {
        let r: SearchResponse = serde_json::from_str(&format!(
            r#"{{"hits":[{{"project_id":"X","title":"{title}"}}],"total_hits":1}}"#
        ))
        .unwrap();
        r
    };
    let base = t.params(0);
    let mk = |q: &str, title: &str| {
        let mut p = base.clone();
        p.query = q.into();
        ModrinthMsg::Browse(BrowseRes::Search {
            params: p,
            result: Ok(resp(title)),
        })
    };
    // the first (old) response arrives after the second request was issued
    t.apply(effects[0].0, mk("one", "OLD"), &mut out);
    assert!(t.hits.is_empty(), "stale response must be ignored");
    t.apply(effects[1].0, mk("two", "NEW"), &mut out);
    assert_eq!(t.hits.len(), 1);
    assert_eq!(t.hits[0].title, "NEW");
}

type SearchParamsLite = String;

#[test]
fn mr_command_switches_tab_and_searches() {
    let (api, log) = mock(|_| (200, page(&[1], 1)));
    let (_d, mut sh) = shell_for(&api, Some(Loader::Fabric), "1.20.1");
    sh.modrinth.auto_load = true; // would double-request if :mr did not suppress it
    sk(&mut sh, ":mr create mod<CR>");
    assert_eq!(sh.active_tab(), TabId::Modrinth);
    let all = searches(&log);
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(
        query_of(&all[0].path, "query").as_deref(),
        Some("create mod")
    );
    // mods-only directory: no tab
    let d = tempfile::tempdir().unwrap();
    let mut only = shell_with_mode(d.path(), mcsrv_tui::server::DirMode::ModsOnly);
    sk(&mut only, ":mr x<CR>");
    assert!(log.lock().unwrap().len() == 1);
}

#[test]
fn first_open_browses_popular_when_online() {
    let (api, log) = mock(|_| (200, page(&[1], 1)));
    let (_d, mut sh) = shell_for(&api, Some(Loader::Fabric), "1.20.1");
    sh.modrinth.auto_load = true;
    open_tab(&mut sh);
    assert_eq!(searches(&log).len(), 1);
    sk(&mut sh, "gT");
    open_tab(&mut sh);
    assert_eq!(searches(&log).len(), 1, "only the first activation loads");
}

#[test]
fn lua_option_sets_the_base() {
    let d = fake_server();
    let conf = d.path().join("init.lua");
    std::fs::write(
        &conf,
        "mcsrv.set_option(\"modrinth_api\", \"http://127.0.0.1:9\")\n",
    )
    .unwrap();
    let mut sh = server_shell(d.path());
    assert_eq!(sh.modrinth.base, "https://api.modrinth.com");
    sh.load_config(Some(conf.clone()), true);
    assert_eq!(sh.modrinth.base, "http://127.0.0.1:9");
    std::fs::write(&conf, "-- none\n").unwrap();
    sh.load_config(Some(conf), true);
    assert_eq!(sh.modrinth.base, "https://api.modrinth.com");
}

#[test]
fn keys_can_be_remapped_and_the_hint_follows() {
    let (api, _log) = mock(|_| (200, page(&[1], 1)));
    let (_d, mut sh) = shell_for(&api, Some(Loader::Fabric), "1.20.1");
    open_tab(&mut sh);
    let s = render(&mut sh, 200, 24);
    assert!(s.contains("i:検索") && s.contains("F:対応のみ"), "{s}");
    sh.km
        .set(
            "modrinth",
            "<C-f>",
            mcsrv_tui::keymap::Target::Action("modrinth.search".into()),
        )
        .unwrap();
    sh.km.del("modrinth", "i").unwrap();
    let s = render(&mut sh, 200, 24);
    assert!(s.contains("Ctrl-f:検索"), "{s}");
}

#[test]
fn small_sizes_do_not_panic() {
    let (api, _log) = detail_mock();
    let (_d, mut sh) = shell_for(&api, Some(Loader::Fabric), "1.20.1");
    open_tab(&mut sh);
    for (w, h) in [(1, 1), (5, 3), (20, 5), (30, 8), (40, 10), (60, 12)] {
        let _ = render(&mut sh, w, h);
    }
    search(&mut sh, "a");
    for (w, h) in [
        (1, 1),
        (5, 3),
        (20, 5),
        (30, 8),
        (40, 10),
        (60, 12),
        (200, 60),
    ] {
        let _ = render(&mut sh, w, h);
    }
    sk(&mut sh, "<CR>");
    for (w, h) in [
        (1, 1),
        (5, 3),
        (20, 5),
        (30, 8),
        (40, 10),
        (60, 12),
        (200, 60),
    ] {
        let _ = render(&mut sh, w, h);
    }
    sk(&mut sh, "G");
    sk(&mut sh, "j");
    sk(&mut sh, "<Esc>");
    assert!(sh.modrinth.detail.is_none());
}

#[test]
fn odd_responses_do_not_break_the_list() {
    let body = r#"{"hits":[{"project_id":"A"},{"title":"No id","downloads":"many","follows":-5,"icon_url":null},{}],"total_hits":null}"#.to_string();
    let (api, _log) = mock(move |_| (200, body.clone()));
    let (_d, mut sh) = shell_for(&api, None, "1.20.1");
    open_tab(&mut sh);
    search(&mut sh, "a");
    assert_eq!(sh.modrinth.hits.len(), 3);
    let s = render(&mut sh, 100, 20);
    assert!(s.contains("No id"), "{s}");
    sk(&mut sh, "<CR>"); // a hit without an id: nothing opens
    sk(&mut sh, "G");
}
