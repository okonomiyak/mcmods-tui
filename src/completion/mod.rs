//! サーバータブの入力の予測変換。候補は組み込みの構文表、jar の ID、プレイヤー、`help` の出力から。
//!
//! 候補は入力欄の上に出すだけで、`Enter` は入力欄の文字列をそのまま送る。
//! `Tab` を押したときだけ、いまの語を候補に置き換える。

mod console;
pub mod grammar;
pub mod ids;

use std::collections::BTreeSet;
use std::path::Path;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

pub use console::help_reply;
use console::{Presence, player_name};
use grammar::{Kind, Position};
pub use ids::Ids;

/// 黙って送る `help` の RCON の番号 (応答をコンソールに出さない)。
pub const HELP_OP: u64 = u64::MAX;

const MAX_ROWS: usize = 8;
const MAX_CANDIDATES: usize = 500;
const MAX_EXTRA: usize = 500;
const MAX_ONLINE: usize = 500;
const MAX_KNOWN: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub text: String,
    pub desc: String,
}

#[derive(Debug)]
struct Cycle {
    /// 置き換える語より前の部分。
    base: String,
    items: Vec<Candidate>,
    at: usize,
}

#[derive(Debug, Default)]
struct Known {
    cached: Vec<String>,
    whitelist: Vec<String>,
    ops: Vec<String>,
    banned: Vec<String>,
    banned_ips: Vec<String>,
}

#[derive(Debug)]
pub struct Completer {
    /// `mcsrv.set_option("completion", false)` で false。
    pub enabled: bool,
    mc: Option<String>,
    /// jar の読み込みを始めたか。
    pub ids_requested: bool,
    pub help_requested: bool,
    ids: Ids,
    online: BTreeSet<String>,
    known: Known,
    /// `help` で見つけたコマンド (名前, 使い方)。
    extra: Vec<(String, String)>,
    /// このセッションで使ったコマンド (新しい順)。
    used: Vec<String>,
    cycle: Option<Cycle>,
    /// 履歴を呼び出した直後は、次に入力するまで出さない。
    hidden: bool,
    /// 同じ入力の候補を作り直さない。
    cache: Option<(String, Position, Vec<Candidate>)>,
}

impl Default for Completer {
    fn default() -> Self {
        Completer {
            enabled: true,
            mc: None,
            ids_requested: false,
            help_requested: false,
            ids: Ids::default(),
            online: BTreeSet::new(),
            known: Known::default(),
            extra: Vec::new(),
            used: Vec::new(),
            cycle: None,
            hidden: false,
            cache: None,
        }
    }
}

/// 括弧や引用符の中の空白では区切らない。戻り値は (終わった語, いまの語の開始位置)。
fn split(input: &str) -> (Vec<&str>, usize) {
    let (mut words, mut start) = (Vec::new(), 0);
    let (mut depth, mut quote, mut esc) = (0usize, None::<char>, false);
    for (i, c) in input.char_indices() {
        if esc {
            esc = false;
            continue;
        }
        match (quote, c) {
            (Some(_), '\\') => esc = true,
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"') => quote = Some(c),
            (None, '{' | '[') => depth += 1,
            (None, '}' | ']') => depth = depth.saturating_sub(1),
            (None, ' ') if depth == 0 => {
                if i > start {
                    words.push(&input[start..i]);
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    (words, start)
}

/// 0: 先頭一致、1: `_` のあとの語の先頭一致、2: 部分一致。
fn tier(name: &str, typed: &str) -> Option<u8> {
    if name.starts_with(typed) {
        Some(0)
    } else if name
        .match_indices(['_', '/'])
        .any(|(i, _)| name[i + 1..].starts_with(typed))
    {
        Some(1)
    } else {
        name.contains(typed).then_some(2)
    }
}

/// ID の候補。`minecraft:` は省いて入力してもよい。
fn id_candidates(sets: &[&BTreeSet<String>], typed: &str, desc: &str) -> Vec<(u8, Candidate)> {
    let mut v = Vec::new();
    let all: BTreeSet<&String> = sets.iter().flat_map(|s| s.iter()).collect();
    for id in all {
        let (ns, path) = id.split_once(':').unwrap_or(("minecraft", id));
        let (t, text) = if typed.contains(':') {
            (tier(id, typed), id.clone())
        } else {
            let t = [tier(path, typed), id.starts_with(typed).then_some(0)]
                .into_iter()
                .flatten()
                .min();
            let text = if ns == "minecraft" {
                path.to_string()
            } else {
                id.clone()
            };
            (t, text)
        };
        if let Some(t) = t {
            v.push((
                t,
                Candidate {
                    text,
                    desc: desc.to_string(),
                },
            ));
        }
    }
    v
}

fn names(l: &[String]) -> Vec<&str> {
    l.iter().map(String::as_str).collect()
}

fn read_names(path: &Path, key: &str) -> Vec<String> {
    if std::fs::metadata(path).is_ok_and(|m| !m.is_file() || m.len() > 4 << 20) {
        return Vec::new();
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let v: serde_json::Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default();
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e.get(key)?.as_str())
        .filter(|n| {
            if key == "ip" {
                n.parse::<std::net::IpAddr>().is_ok()
            } else {
                player_name(n)
            }
        })
        .take(MAX_KNOWN)
        .map(String::from)
        .collect()
}

impl Completer {
    /// 入力モードに入ったとき: プレイヤーのファイルを読み直す。
    pub fn open(&mut self, dir: &Path, mc: Option<&str>) {
        self.mc = mc.map(String::from);
        self.known = Known {
            cached: read_names(&dir.join("usercache.json"), "name"),
            whitelist: read_names(&dir.join("whitelist.json"), "name"),
            ops: read_names(&dir.join("ops.json"), "name"),
            banned: read_names(&dir.join("banned-players.json"), "name"),
            banned_ips: read_names(&dir.join("banned-ips.json"), "ip"),
        };
        self.reset();
    }

    pub fn set_ids(&mut self, ids: Ids) {
        self.ids = ids;
        self.cache = None;
    }

    /// サーバーの起動・終了で参加者を忘れる。
    pub fn clear_online(&mut self) {
        self.online.clear();
        self.cache = None;
    }

    pub fn online(&self) -> impl Iterator<Item = &str> {
        self.online.iter().map(String::as_str)
    }

    pub fn add_commands(&mut self, list: Vec<(String, String)>) {
        for (name, usage) in list {
            if let Some(c) = self.extra.iter_mut().find(|c| c.0 == name) {
                c.1 = usage;
            } else if self.extra.len() < MAX_EXTRA {
                self.extra.push((name, usage));
            }
        }
        self.cache = None;
    }

    /// コンソールの 1 行 (色などを除いたもの)。
    pub fn observe(&mut self, line: &str) {
        let Some(msg) = console::body(line) else {
            return;
        };
        match console::presence(msg) {
            Some(Presence::Join(n)) if self.online.len() < MAX_ONLINE => {
                self.online.insert(n.to_string());
            }
            Some(Presence::Leave(n)) => {
                self.online.remove(n);
            }
            Some(Presence::List(v)) => {
                self.online = v.into_iter().take(MAX_ONLINE).map(String::from).collect();
            }
            _ => {
                if let Some(c) = console::help_line(msg) {
                    self.add_commands(vec![c]);
                }
                return;
            }
        }
        self.cache = None;
    }

    /// 送ったコマンドを覚える。
    pub fn sent(&mut self, line: &str) {
        if let Some(name) = line.trim_start_matches('/').split_whitespace().next() {
            let name = name.to_string();
            self.used.retain(|n| *n != name);
            self.used.insert(0, name);
            self.used.truncate(100);
        }
        self.reset();
    }

    /// 文字を入力したなど: 選んでいた候補は確定する。
    pub fn reset(&mut self) {
        self.cycle = None;
        self.hidden = false;
        self.cache = None;
    }

    pub fn hide(&mut self) {
        self.reset();
        self.hidden = true;
    }

    fn command_candidates(&self, typed: &str) -> Vec<(u8, Candidate)> {
        let mut all = grammar::commands(self.mc.as_deref());
        for (n, u) in &self.extra {
            if !all.iter().any(|c| &c.0 == n) {
                all.push((n.clone(), u.clone()));
            }
        }
        all.into_iter()
            .filter_map(|(text, desc)| Some((tier(&text, typed)?, Candidate { text, desc })))
            .collect()
    }

    /// `typed` は小文字にした、いまの語。
    fn candidates(&self, pos: &Position, typed: &str) -> Vec<Candidate> {
        // (グループ, 一致の段階, 候補)
        let mut v: Vec<(usize, u8, Candidate)> = Vec::new();
        let plain = |g: usize, list: &[&str], desc: &str, v: &mut Vec<(usize, u8, Candidate)>| {
            for n in list {
                if let Some(t) = tier(&n.to_lowercase(), typed)
                    && !v.iter().any(|c| c.2.text == *n)
                {
                    v.push((
                        g,
                        t,
                        Candidate {
                            text: n.to_string(),
                            desc: desc.to_string(),
                        },
                    ));
                }
            }
        };
        if pos.command {
            v.extend(self.command_candidates(typed).into_iter().map(|(t, c)| {
                let recent = self.used.iter().position(|u| *u == c.text);
                (recent.unwrap_or(usize::MAX), t, c)
            }));
        }
        let literals: Vec<&str> = pos.literals.iter().map(String::as_str).collect();
        plain(0, &literals, "", &mut v);
        for kind in &pos.kinds {
            let ids = &self.ids;
            let by_id = |sets: &[&BTreeSet<String>], desc: &str| {
                id_candidates(sets, typed, desc)
                    .into_iter()
                    .map(|(t, c)| (0usize, t, c))
                    .collect::<Vec<_>>()
            };
            match kind {
                Kind::Player | Kind::Target => {
                    let online: Vec<&str> = self.online().collect();
                    plain(1, &online, &crate::t!("completion.online"), &mut v);
                    for list in [&self.known.cached, &self.known.whitelist, &self.known.ops] {
                        plain(2, &names(list), "", &mut v);
                    }
                    plain(
                        3,
                        &["@a", "@p", "@r", "@s", "@e"],
                        &crate::t!("completion.selector"),
                        &mut v,
                    );
                }
                Kind::Whitelisted => plain(2, &names(&self.known.whitelist), "", &mut v),
                Kind::Op => plain(2, &names(&self.known.ops), "", &mut v),
                Kind::Banned => plain(2, &names(&self.known.banned), "", &mut v),
                Kind::BannedIp => plain(2, &names(&self.known.banned_ips), "", &mut v),
                Kind::Item => v.extend(by_id(&[&ids.items, &ids.blocks], "item")),
                Kind::Block => v.extend(by_id(&[&ids.blocks], "block")),
                Kind::Entity => v.extend(by_id(&[&ids.entities], "entity")),
                Kind::Effect => v.extend(by_id(&[&ids.effects], "effect")),
                Kind::Enchantment => v.extend(by_id(&[&ids.enchantments], "enchantment")),
                Kind::Biome => v.extend(by_id(&[&ids.biomes], "biome")),
                Kind::Gamemode => plain(
                    0,
                    &["survival", "creative", "adventure", "spectator"],
                    "",
                    &mut v,
                ),
                Kind::Difficulty => plain(0, &["peaceful", "easy", "normal", "hard"], "", &mut v),
                Kind::Dimension => plain(
                    0,
                    &[
                        "minecraft:overworld",
                        "minecraft:the_nether",
                        "minecraft:the_end",
                    ],
                    "",
                    &mut v,
                ),
                Kind::Bool => plain(0, &["true", "false"], "", &mut v),
                Kind::Pos => plain(0, &["~ ~ ~"], "", &mut v),
                Kind::Pos2 => plain(0, &["~ ~"], "", &mut v),
                Kind::Command => v.extend(
                    self.command_candidates(typed)
                        .into_iter()
                        .map(|(t, c)| (0, t, c)),
                ),
                Kind::Gamerule => {
                    let list: Vec<&str> = if !ids.gamerules.is_empty() {
                        ids.gamerules.iter().map(String::as_str).collect()
                    } else if self.old_gamerules() {
                        GAMERULES.to_vec()
                    } else {
                        Vec::new()
                    };
                    plain(0, &list, "", &mut v);
                }
                Kind::Word | Kind::Text => {}
            }
        }
        v.sort_by(|a, b| (a.0, a.1, &a.2.text).cmp(&(b.0, b.1, &b.2.text)));
        v.into_iter().map(|c| c.2).take(MAX_CANDIDATES).collect()
    }

    /// 組み込みの名前は改名 (1.21.11) より前のもの。
    fn old_gamerules(&self) -> bool {
        self.mc
            .as_deref()
            .is_none_or(|v| grammar::version_parts(v).as_slice() < [1, 21, 11].as_slice())
    }

    /// いまの入力の (置き換える位置, 位置の情報, 候補)。
    pub fn analyze(&self, input: &str) -> (usize, Position, Vec<Candidate>) {
        let (mut words, start) = split(input);
        if let Some(first) = words.first_mut() {
            *first = first.strip_prefix('/').unwrap_or(first);
        }
        let mut word = &input[start..];
        let mut start = start;
        if words.is_empty()
            && let Some(w) = word.strip_prefix('/')
        {
            word = w;
            start += 1;
        }
        let mut pos = grammar::position(&words, self.mc.as_deref());
        if pos.usage.is_none()
            && let Some(c) = words
                .first()
                .and_then(|n| self.extra.iter().find(|c| c.0 == *n))
        {
            pos.usage = Some((c.1.clone(), None));
        }
        let items = self.candidates(&pos, &word.to_lowercase());
        (start, pos, items)
    }

    /// `Tab` / `Shift-Tab`: いまの語を次の候補に置き換える。
    pub fn cycle(&mut self, input: &mut String, forward: bool) {
        if !self.enabled {
            return;
        }
        self.hidden = false;
        match &mut self.cycle {
            Some(c) => {
                let n = c.items.len();
                c.at = (c.at + if forward { 1 } else { n - 1 }) % n;
            }
            None => {
                let (start, _, items) = self.analyze(input);
                if items.is_empty() {
                    return;
                }
                self.cycle = Some(Cycle {
                    base: input[..start].to_string(),
                    at: if forward { 0 } else { items.len() - 1 },
                    items,
                });
            }
        }
        if let Some(c) = &self.cycle {
            *input = format!("{}{}", c.base, c.items[c.at].text);
        }
    }

    /// `area` (入力欄のすぐ上の領域) の下端に、使い方と候補を出す。
    /// `cursor` は入力欄のカーソル (入力の末尾) の桁。
    pub fn draw(&mut self, f: &mut Frame, area: Rect, input: &str, cursor: u16) {
        if !self.enabled || self.hidden || area.width < 20 || area.height < 2 {
            return;
        }
        if input.is_empty() && self.cycle.is_none() {
            return;
        }
        // 候補を選んでいる間は、選ぶ前の一覧のまま
        let key = match &self.cycle {
            Some(c) => c.base.clone(),
            None => input.to_string(),
        };
        if self.cycle.is_none() && self.cache.as_ref().is_none_or(|c| c.0 != key) {
            let (_, pos, items) = self.analyze(input);
            self.cache = Some((key.clone(), pos, items));
        }
        let (start, pos, items, at) = match (&self.cycle, &self.cache) {
            (Some(c), _) => {
                let (_, pos, _) = self.analyze(&c.base);
                (c.base.len(), pos, c.items.clone(), Some(c.at))
            }
            (None, Some((_, pos, items))) => {
                let (_, mut start) = split(input);
                if input[start..].starts_with('/') && start == 0 {
                    start = 1;
                }
                let mut items = items.clone();
                // 打ち終えた語だけが残っているときは出さない
                if items.len() == 1 && items[0].text == input[start..] {
                    items.clear();
                }
                (start, pos.clone(), items, None)
            }
            _ => return,
        };
        let usage_rows = u16::from(pos.usage.is_some());
        let rows = items
            .len()
            .min(MAX_ROWS)
            .min((area.height - usage_rows) as usize);
        if rows > 0 {
            let top = at.map_or(0, |a| (a + 1).saturating_sub(rows));
            let shown = &items[top..top + rows];
            let width = |s: &str| Span::raw(s).width();
            let name_w = shown.iter().map(|c| width(&c.text)).max().unwrap_or(0);
            let desc_w = shown.iter().map(|c| width(&c.desc)).max().unwrap_or(0);
            let w = (name_w + desc_w + 4).min(area.width as usize) as u16;
            let word_w = width(&input[start.min(input.len())..]) as u16;
            let word_x = cursor.saturating_sub(word_w);
            let left = word_x
                .saturating_sub(1)
                .min(area.right().saturating_sub(w))
                .max(area.x);
            let rect = Rect::new(
                left,
                area.bottom() - usage_rows - rows as u16,
                w,
                rows as u16,
            );
            let lines: Vec<Line> = shown
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let base = Style::new().bg(Color::DarkGray).fg(Color::White);
                    let sel = at == Some(top + i);
                    let (st, dim) = if sel {
                        let s = Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD);
                        (s, s)
                    } else {
                        (base, base.fg(Color::Gray).add_modifier(Modifier::DIM))
                    };
                    let pad = " ".repeat(name_w - width(&c.text));
                    let used = name_w + 3;
                    let mut desc = c.desc.clone();
                    while used + width(&desc) > w as usize && desc.pop().is_some() {}
                    let tail = " ".repeat((w as usize).saturating_sub(used + width(&desc)));
                    Line::from(vec![
                        Span::styled(format!(" {}{pad}  ", c.text), st),
                        Span::styled(format!("{desc}{tail}"), dim),
                    ])
                })
                .collect();
            f.render_widget(Clear, rect);
            f.render_widget(Paragraph::new(lines), rect);
        }
        if let Some((usage, hl)) = &pos.usage {
            let chars: Vec<char> = usage.chars().collect();
            let (a, b) = hl.unwrap_or((0, 0));
            let part = |r: std::ops::Range<usize>| chars[r].iter().collect::<String>();
            let dim = Style::new().fg(Color::Gray);
            let line = Line::from(vec![
                Span::styled(part(0..a), dim),
                Span::styled(
                    part(a..b),
                    Style::new()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                ),
                Span::styled(part(b..chars.len()), dim),
            ]);
            // 狭いときは強調している引数が見えるようにずらす
            let skip = b.saturating_sub(area.width as usize) as u16;
            let rect = Rect::new(area.x, area.bottom() - 1, area.width, 1);
            f.render_widget(Clear, rect);
            f.render_widget(Paragraph::new(line).scroll((0, skip)), rect);
        }
    }
}

const GAMERULES: &[&str] = &[
    "announceAdvancements",
    "commandBlockOutput",
    "disableElytraMovementCheck",
    "disableRaids",
    "doDaylightCycle",
    "doEntityDrops",
    "doFireTick",
    "doImmediateRespawn",
    "doInsomnia",
    "doLimitedCrafting",
    "doMobLoot",
    "doMobSpawning",
    "doPatrolSpawning",
    "doTileDrops",
    "doTraderSpawning",
    "doWeatherCycle",
    "drowningDamage",
    "fallDamage",
    "fireDamage",
    "forgiveDeadPlayers",
    "freezeDamage",
    "keepInventory",
    "logAdminCommands",
    "maxCommandChainLength",
    "maxEntityCramming",
    "mobGriefing",
    "naturalRegeneration",
    "playersSleepingPercentage",
    "randomTickSpeed",
    "reducedDebugInfo",
    "sendCommandFeedback",
    "showDeathMessages",
    "spawnRadius",
    "spectatorsGenerateChunks",
    "universalAnger",
];
