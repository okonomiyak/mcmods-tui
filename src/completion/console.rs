//! コンソールの行から、参加中のプレイヤーと `help` のコマンドを読む。

/// INFO の接頭辞 (`[時刻] [スレッド/INFO]:` / `[時刻 INFO]:`) か `[RCON]` を外した本文。
/// 本文の中は接頭辞として扱わないので、チャットで偽装できない。
pub fn body(line: &str) -> Option<&str> {
    if let Some(r) = line.strip_prefix("[RCON] ") {
        return Some(r);
    }
    let mut rest = line;
    let mut info = false;
    for _ in 0..5 {
        let s = rest.strip_prefix('[')?;
        let end = s.find(']')?;
        info |= s[..end].ends_with("/INFO") || s[..end].ends_with(" INFO");
        rest = s[end + 1..].trim_start();
        if let Some(m) = rest.strip_prefix(':') {
            return info.then_some(m.strip_prefix(' ').unwrap_or(m));
        }
    }
    None
}

pub fn player_name(n: &str) -> bool {
    let core = n.strip_prefix(['.', '*']).unwrap_or(n);
    (1..=16).contains(&core.len()) && core.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[derive(Debug, PartialEq, Eq)]
pub enum Presence<'a> {
    Join(&'a str),
    Leave(&'a str),
    /// `list` の結果 (いまの全員)。
    List(Vec<&'a str>),
}

pub fn presence(msg: &str) -> Option<Presence<'_>> {
    if let Some(n) = msg.strip_suffix(" joined the game") {
        let n = n.split_once(" (formerly known as ").map_or(n, |x| x.0);
        return player_name(n).then_some(Presence::Join(n));
    }
    if let Some(n) = msg.strip_suffix(" left the game") {
        return player_name(n).then_some(Presence::Leave(n));
    }
    let rest = msg.strip_prefix("There are ")?;
    let (_, names) = rest.split_once("players online:")?;
    Some(Presence::List(
        names
            .split(',')
            // Paper などの `[グループ] 名前` は最後の語
            .filter_map(|n| n.split_whitespace().last())
            .filter(|n| player_name(n))
            .collect(),
    ))
}

/// `help` の 1 行 (`/name <args>` または `/name: 説明`) を (名前, 使い方) にする。
pub fn help_line(msg: &str) -> Option<(String, String)> {
    let r = msg.strip_prefix('/')?;
    let end = r.find([' ', ':']).unwrap_or(r.len());
    let name = &r[..end];
    let ok = !name.is_empty()
        && name.len() <= 40
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-?".contains(c));
    if !ok {
        return None;
    }
    let rest = &r[end..];
    let usage = match rest.strip_prefix(':') {
        // `/minecraft:give …` のような名前空間つきは読まない
        Some(d) if !d.starts_with(' ') && !d.is_empty() => return None,
        Some(d) => d.trim().to_string(),
        None => format!("/{name}{rest}"),
    };
    let usage = crate::server::config::sanitize(&usage)
        .chars()
        .take(160)
        .collect();
    Some((name.to_string(), usage))
}

/// RCON の `help` の応答 (バニラは改行なしでつながっている)。
pub fn help_reply(reply: &str) -> Vec<(String, String)> {
    let t = reply.trim();
    if let Some(t) = t.strip_prefix('/')
        && !t.contains('\n')
    {
        t.split('/')
            .filter_map(|c| help_line(&format!("/{}", c.trim_end())))
            .collect()
    } else {
        t.lines().filter_map(|l| help_line(l.trim())).collect()
    }
}
