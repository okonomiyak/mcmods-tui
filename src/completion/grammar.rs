//! バニラのサーバーコマンドの構文表と、入力位置の解析。
//!
//! 1 行が 1 つの構文: `名前 リテラル|リテラル <引数:種類> [<省略可:種類>]`。
//! `[…]` は使い方の表示だけに影響する (省略できる引数は末尾にだけ置く)。

/// 引数の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// プレイヤー名とセレクタ。
    Player,
    /// ホワイトリストの人。
    Whitelisted,
    /// OP の人。
    Op,
    /// BAN されている人。
    Banned,
    BannedIp,
    /// 対象 (プレイヤー・セレクタ)。
    Target,
    Item,
    Block,
    Entity,
    Effect,
    Enchantment,
    Biome,
    Gamemode,
    Difficulty,
    Gamerule,
    Dimension,
    Bool,
    /// 座標 (3 語)。
    Pos,
    /// 水平の座標や向き (2 語)。
    Pos2,
    /// コマンド名 (`help`)。
    Command,
    /// 候補の無い 1 語。
    Word,
    /// 残り全部。
    Text,
}

impl Kind {
    fn from_name(s: &str) -> Kind {
        match s {
            "player" => Kind::Player,
            "whitelisted" => Kind::Whitelisted,
            "op" => Kind::Op,
            "banned" => Kind::Banned,
            "bannedip" => Kind::BannedIp,
            "target" => Kind::Target,
            "item" => Kind::Item,
            "block" => Kind::Block,
            "entity" => Kind::Entity,
            "effect" => Kind::Effect,
            "enchantment" => Kind::Enchantment,
            "biome" => Kind::Biome,
            "gamemode" => Kind::Gamemode,
            "difficulty" => Kind::Difficulty,
            "gamerule" => Kind::Gamerule,
            "dimension" => Kind::Dimension,
            "bool" => Kind::Bool,
            "pos" => Kind::Pos,
            "pos2" => Kind::Pos2,
            "command" => Kind::Command,
            "text" => Kind::Text,
            _ => Kind::Word,
        }
    }

    fn words(self) -> usize {
        match self {
            Kind::Pos => 3,
            Kind::Pos2 => 2,
            _ => 1,
        }
    }
}

const SYNTAX: &str = "\
advancement grant|revoke <targets:target> everything
advancement grant|revoke <targets:target> only|from|through|until <advancement:word>
attribute <target:target> <attribute:word> get|base [<value:word>]
ban <targets:player> [<reason:text>]
ban-ip <target:player> [<reason:text>]
banlist [ips|players]
bossbar add|remove|set|get|list [<args:text>]
clear [<targets:target>]
clear <targets:target> <item:item> [<maxCount:int>]
clone <begin:pos> <end:pos> <destination:pos>
damage <target:target> <amount:int> [<type:word>]
data get|merge|modify|remove block <pos:pos> [<args:text>]
data get|merge|modify|remove entity <target:target> [<args:text>]
data get|merge|modify|remove storage <id:word> [<args:text>]
datapack enable|disable <name:word>
datapack list [available|enabled]
defaultgamemode <mode:gamemode>
deop <targets:op>
difficulty [<difficulty:difficulty>]
effect give <targets:target> <effect:effect> [<seconds:int>] [<amplifier:int>] [<hideParticles:bool>]
effect clear [<targets:target>] [<effect:effect>]
enchant <targets:target> <enchantment:enchantment> [<level:int>]
experience|xp add|set <targets:player> <amount:int> [points|levels]
experience|xp query <target:player> points|levels
fill <from:pos> <to:pos> <block:block> [destroy|hollow|keep|outline|replace]
forceload add|remove <from:pos2> [<to:pos2>]
forceload remove all
forceload query [<pos:pos2>]
function <name:word>
gamemode <mode:gamemode> [<target:target>]
gamerule <rule:gamerule> [<value:bool>]
give <targets:target> <item:item> [<count:int>]
help [<command:command>]
kick <targets:player> [<reason:text>]
kill [<targets:target>]
list [uuids]
locate biome <biome:biome>
locate structure|poi <id:word>
me <action:text>
msg|tell|w <targets:player> <message:text>
op <targets:player>
pardon <targets:banned>
pardon-ip <target:bannedip>
particle <name:word> [<pos:pos>] [<args:text>]
playsound <sound:word> master|music|record|weather|block|hostile|neutral|player|ambient|voice <targets:target> [<pos:pos>]
random value|roll <range:word>
random reset <sequence:word>
recipe give|take <targets:target> <recipe:word>
reload
save-all [flush]
save-off
save-on
say <message:text>
schedule function <name:word> <time:word> [append|replace]
schedule clear <name:word>
scoreboard objectives list
scoreboard objectives add <objective:word> <criteria:word> [<displayName:text>]
scoreboard objectives remove <objective:word>
scoreboard objectives setdisplay <slot:word> [<objective:word>]
scoreboard players list [<target:target>]
scoreboard players set|add|remove <targets:target> <objective:word> <score:int>
scoreboard players get|reset|enable <targets:target> [<objective:word>]
seed
setblock <pos:pos> <block:block> [destroy|keep|replace]
setidletimeout <minutes:int>
setworldspawn [<pos:pos>]
spawnpoint [<targets:player>] [<pos:pos>]
spectate [<target:target>] [<player:player>]
spreadplayers <center:pos2> <spreadDistance:int> <maxRange:int> <respectTeams:bool> <targets:target>
stop
stopsound <targets:target> [<source:word>] [<sound:word>]
summon <entity:entity> [<pos:pos>] [<nbt:text>]
tag <targets:target> add|remove <name:word>
tag <targets:target> list
team list [<team:word>]
team add <team:word> [<displayName:text>]
team remove|empty|leave <team:word>
team join <team:word> [<members:target>]
team modify <team:word> <option:word> <value:text>
teammsg|tm <message:text>
tellraw <targets:player> <message:text>
tick query|freeze|unfreeze
tick rate <rate:int>
tick step|sprint [<time:word>]
time set day|night|noon|midnight
time set <time:word>
time add <time:word>
time query daytime|gametime|day
title <targets:player> clear|reset
title <targets:player> title|subtitle|actionbar <title:text>
title <targets:player> times <fadeIn:int> <stay:int> <fadeOut:int>
tp|teleport <destination:target>
tp|teleport <location:pos>
tp|teleport <targets:target> <destination:target>
tp|teleport <targets:target> <location:pos> [<rotation:pos2>]
trigger <objective:word> [add|set] [<value:int>]
weather clear|rain|thunder [<duration:int>]
whitelist on|off|list|reload
whitelist add <targets:player>
whitelist remove <targets:whitelisted>
worldborder add|set <distance:int> [<time:int>]
worldborder center <pos:pos2>
worldborder damage amount|buffer <value:int>
worldborder warning distance|time <value:int>
worldborder get
";

/// `execute` の 1 区切り (このあとに次の区切りか `run`)。
const EXECUTE: &str = "\
as <targets:target>
at <targets:target>
in <dimension:dimension>
on <relation:word>
align <axes:word>
anchored eyes|feet
positioned <pos:pos>
positioned as <targets:target>
rotated <rot:pos2>
rotated as <targets:target>
facing <pos:pos>
facing entity <targets:target> eyes|feet
summon <entity:entity>
if|unless block <pos:pos> <block:block>
if|unless blocks <begin:pos> <end:pos> <destination:pos> all|masked
if|unless biome <pos:pos> <biome:biome>
if|unless dimension <dimension:dimension>
if|unless entity <entities:target>
if|unless loaded <pos:pos>
if|unless score <target:target> <objective:word> matches <range:word>
if|unless score <target:target> <objective:word> <op:word> <source:target> <sourceObjective:word>
store result|success score <targets:target> <objective:word>
";

/// このバージョンより前には無いコマンド。
const SINCE: &[(&str, &[u32])] = &[
    ("damage", &[1, 19, 4]),
    ("random", &[1, 20, 2]),
    ("tick", &[1, 20, 3]),
];

pub fn version_parts(v: &str) -> Vec<u32> {
    v.split(['.', '-', ' '])
        .map_while(|p| p.parse().ok())
        .collect()
}

fn available(name: &str, mc: Option<&str>) -> bool {
    let Some(have) = mc.map(version_parts).filter(|v| v.len() >= 2) else {
        return true;
    };
    !SINCE
        .iter()
        .any(|(n, min)| *n == name && have.as_slice() < *min)
}

fn lines(table: &str) -> impl Iterator<Item = Vec<&str>> {
    table.lines().map(|l| l.split(' ').collect())
}

/// 組み込みコマンドの (名前, 使い方)。
pub fn commands(mc: Option<&str>) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = Vec::new();
    for l in lines(SYNTAX) {
        for name in l[0].split('|') {
            if available(name, mc) && !v.iter().any(|c| c.0 == name) {
                v.push((name.to_string(), usage(name, &l[1..]).0));
            }
        }
    }
    v.push((
        "execute".into(),
        "/execute <subcommand>… run <command>".into(),
    ));
    v
}

fn arg(tok: &str) -> Option<(&str, Kind, bool)> {
    let (t, opt) = match tok.strip_prefix('[') {
        Some(t) => (t.strip_suffix(']')?, true),
        None => (tok, false),
    };
    let (name, kind) = t.strip_prefix('<')?.strip_suffix('>')?.split_once(':')?;
    Some((name, Kind::from_name(kind), opt))
}

/// 使い方の文字列と、`at` 番目の引数が占める文字の範囲。
fn usage(name: &str, toks: &[&str]) -> (String, Vec<(usize, usize)>) {
    let mut s = format!("/{name}");
    let mut spans = Vec::new();
    for t in toks {
        s.push(' ');
        let from = s.chars().count();
        match arg(t) {
            Some((n, _, true)) => s.push_str(&format!("[<{n}>]")),
            Some((n, _, false)) => s.push_str(&format!("<{n}>")),
            None => s.push_str(t),
        }
        spans.push((from, s.chars().count()));
    }
    (s, spans)
}

/// いまの位置に入るもの。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Position {
    /// コマンド名の位置。
    pub command: bool,
    pub literals: Vec<String>,
    pub kinds: Vec<Kind>,
    /// 使い方と、強調する範囲 (文字数)。
    pub usage: Option<(String, Option<(usize, usize)>)>,
}

impl Position {
    fn add(&mut self, tok: &str) {
        match arg(tok) {
            Some((_, k, _)) => {
                if !self.kinds.contains(&k) {
                    self.kinds.push(k);
                }
            }
            None => {
                let t = tok.trim_start_matches('[').trim_end_matches(']');
                for l in t.split('|') {
                    if !self.literals.iter().any(|x| x == l) {
                        self.literals.push(l.to_string());
                    }
                }
            }
        }
    }
}

enum Walk {
    No,
    /// 次に `toks[i]` を入力中。
    At(usize),
    /// 構文を使い切って、残りの語がある。
    Done(usize),
}

/// 入力し終えた語を構文にあてはめる。
fn walk(toks: &[&str], words: &[&str]) -> Walk {
    let mut w = 0;
    for (i, t) in toks.iter().enumerate() {
        match arg(t) {
            Some((_, Kind::Text, _)) => return Walk::At(i),
            Some((_, k, _)) => {
                let n = k.words();
                if words.len() - w < n {
                    return Walk::At(i);
                }
                // 座標でない語を座標として数えない
                if n > 1
                    && !words[w..w + n]
                        .iter()
                        .all(|x| x.starts_with(['~', '^']) || x.parse::<f64>().is_ok())
                {
                    return Walk::No;
                }
                w += n;
            }
            None => {
                let Some(word) = words.get(w) else {
                    return Walk::At(i);
                };
                let t = t.trim_start_matches('[').trim_end_matches(']');
                if !t.split('|').any(|l| l == *word) {
                    return Walk::No;
                }
                w += 1;
            }
        }
    }
    Walk::Done(w)
}

/// `words` は入力し終えた語 (先頭の `/` は除いてある)。
pub fn position(words: &[&str], mc: Option<&str>) -> Position {
    let mut p = Position::default();
    let Some((&name, rest)) = words.split_first() else {
        p.command = true;
        return p;
    };
    if name == "execute" {
        return execute(rest, mc);
    }
    if !available(name, mc) {
        return p;
    }
    let mut first: Option<(String, Option<(usize, usize)>)> = None;
    for l in lines(SYNTAX).filter(|l| l[0].split('|').any(|n| n == name)) {
        let toks = &l[1..];
        let (u, spans) = usage(name, toks);
        match walk(toks, rest) {
            Walk::At(i) => {
                p.add(toks[i]);
                if p.usage.is_none() {
                    p.usage = Some((u, spans.get(i).copied()));
                }
            }
            Walk::Done(w) if w == rest.len() => {
                first.get_or_insert((u, None));
            }
            _ => {}
        }
    }
    p.usage = p.usage.or(first);
    p
}

fn execute(mut rest: &[&str], mc: Option<&str>) -> Position {
    let usage_text = "/execute <subcommand>… run <command>".to_string();
    loop {
        match rest.first() {
            Some(&"run") => return position(&rest[1..], mc),
            None => break,
            Some(_) => {}
        }
        let mut p = Position::default();
        let mut next: Option<usize> = None;
        for toks in lines(EXECUTE) {
            match walk(&toks, rest) {
                Walk::At(i) if i > 0 => {
                    p.add(toks[i]);
                    let (u, spans) = usage("execute", &toks);
                    if p.usage.is_none() {
                        p.usage = Some((u, spans.get(i).copied()));
                    }
                }
                Walk::Done(w) => next = Some(next.map_or(w, |n| n.min(w))),
                _ => {}
            }
        }
        match next {
            // 途中まで合う長い構文があっても、終えた区切りを優先する
            Some(w) => rest = &rest[w..],
            None => return p,
        }
    }
    let mut p = Position {
        usage: Some((usage_text, None)),
        ..Default::default()
    };
    for toks in lines(EXECUTE) {
        p.add(toks[0]);
    }
    p.add("run");
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> Position {
        let w: Vec<&str> = s.split_whitespace().collect();
        position(&w, None)
    }

    #[test]
    fn positions() {
        assert!(at("").command);
        assert_eq!(at("give").kinds, [Kind::Target]);
        let p = at("give @p");
        assert_eq!(p.kinds, [Kind::Item]);
        let (u, hl) = p.usage.unwrap();
        assert_eq!(u, "/give <targets> <item> [<count>]");
        let (a, b) = hl.unwrap();
        assert_eq!(&u[a..b], "<item>");
        assert_eq!(at("setblock ~ ~1 ~").kinds, [Kind::Block]);
        assert_eq!(at("whitelist remove").kinds, [Kind::Whitelisted]);
        assert!(at("whitelist").literals.contains(&"add".to_string()));
        assert_eq!(at("say hello there").kinds, [Kind::Text]);
        assert!(at("execute").literals.contains(&"run".to_string()));
        assert_eq!(at("execute as @a at @s run give @s").kinds, [Kind::Item]);
        assert!(at("execute if entity @p run").command);
        assert_eq!(at("execute if block 0 0 0").kinds, [Kind::Block]);
        assert!(position(&[], Some("1.19")).command);
        assert!(!commands(Some("1.19")).iter().any(|c| c.0 == "tick"));
    }
}
