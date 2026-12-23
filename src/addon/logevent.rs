//! ログ 1 行から参加・退出・チャットを読む。
//!
//! 行頭の `[時刻] [スレッド/INFO]:` (Paper は `[時刻 INFO]:`) だけを接頭辞として読み、
//! 本文の中は接頭辞として扱わない。プレイヤーが書ける文字列 (チャットや `/say`、`/me`) は
//! `<name> …` `[name] …` `* name …` の形になるので、参加・退出には見えない。

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogEvent {
    Join(String),
    Leave(String),
    Chat { name: String, message: String },
}

/// ANSI のエスケープ列と制御文字を取り除く (タブは空白)。
pub fn sanitize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\u{1b}' => match it.next() {
                // CSI: 終端バイト (0x40..=0x7e) まで
                Some('[') => {
                    for d in it.by_ref() {
                        if ('@'..='~').contains(&d) {
                            break;
                        }
                    }
                }
                // OSC など: BEL か ESC \ まで
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    while let Some(d) = it.next() {
                        if d == '\u{7}' {
                            break;
                        }
                        if d == '\u{1b}' {
                            it.next();
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\t' => out.push(' '),
            c if c.is_control() => {}
            // 表示順を入れ替える制御 (bidi)
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {}
            c => out.push(c),
        }
    }
    out
}

/// INFO の接頭辞を外して本文を返す。
fn body(line: &str) -> Option<&str> {
    let mut rest = line;
    let mut info = false;
    // 接頭辞のまとまりは多くても数個
    for _ in 0..5 {
        let s = rest.strip_prefix('[')?;
        let end = s.find(']')?;
        let group = &s[..end];
        if group.ends_with("/INFO") || group.ends_with(" INFO") {
            // チャット専用スレッドは参加・退出を出さないが、チャットは出す
            info = true;
        }
        rest = s[end + 1..].trim_start();
        // Fabric の一部の形式: `(Minecraft)` のロガー名
        if let Some(p) = rest.strip_prefix('(')
            && let Some(e) = p.find(')')
        {
            rest = p[e + 1..].trim_start();
            if !rest.starts_with(':') && !rest.starts_with('[') {
                return info.then_some(rest);
            }
        }
        if let Some(msg) = rest.strip_prefix(':') {
            return info.then_some(msg.strip_prefix(' ').unwrap_or(msg));
        }
    }
    None
}

fn is_player_name(n: &str) -> bool {
    // Geyser などの接頭辞 (`.` `*`) を 1 文字だけ許す
    let core = n.strip_prefix(['.', '*']).unwrap_or(n);
    (1..=16).contains(&core.len()) && core.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn parse(line: &str) -> Option<LogEvent> {
    let line = sanitize(line);
    let msg = body(&line)?;
    let chat = msg.strip_prefix("[Not Secure] ").unwrap_or(msg);
    if let Some(r) = chat.strip_prefix('<') {
        let (name, message) = r.split_once("> ")?;
        if name.is_empty() {
            return None;
        }
        return Some(LogEvent::Chat {
            name: name.to_string(),
            message: message.to_string(),
        });
    }
    for (suffix, join) in [(" joined the game", true), (" left the game", false)] {
        if let Some(mut who) = msg.strip_suffix(suffix) {
            // `新名 (formerly known as 旧名) joined the game`
            if join
                && let Some((n, old)) = who.split_once(" (formerly known as ")
                && old.strip_suffix(')').is_some_and(is_player_name)
            {
                who = n;
            }
            if is_player_name(who) {
                let w = who.to_string();
                return Some(if join {
                    LogEvent::Join(w)
                } else {
                    LogEvent::Leave(w)
                });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vanilla_paper_forge_and_spoofing() {
        let join = |n: &str| Some(LogEvent::Join(n.into()));
        assert_eq!(
            parse("[12:00:00] [Server thread/INFO]: Steve joined the game"),
            join("Steve")
        );
        assert_eq!(
            parse("[12:00:00 INFO]: Steve joined the game"),
            join("Steve")
        );
        assert_eq!(
            parse("[12:00:00 INFO]: \u{1b}[33;1mSteve joined the game\u{1b}[m"),
            join("Steve")
        );
        assert_eq!(
            parse(
                "[15Mar2024 12:34:56.789] [Server thread/INFO] [minecraft/MinecraftServer]: Alex left the game"
            ),
            Some(LogEvent::Leave("Alex".into()))
        );
        assert_eq!(
            parse("[12:00:00] [Server thread/INFO]: B (formerly known as A) joined the game"),
            join("B")
        );
        let chat = |n: &str, m: &str| {
            Some(LogEvent::Chat {
                name: n.into(),
                message: m.into(),
            })
        };
        assert_eq!(
            parse("[12:00:00] [Async Chat Thread - #1/INFO]: [Not Secure] <Steve> hi"),
            chat("Steve", "hi")
        );
        // チャットで参加・退出は偽装できない
        for fake in [
            "[12:00:00] [Server thread/INFO]: <Eve> Alex joined the game",
            "[12:00:00] [Server thread/INFO]: <Eve> x]: Alex joined the game",
            "[12:00:00 INFO]: <Eve> [12:00:00 INFO]: Alex left the game",
        ] {
            assert!(matches!(parse(fake), Some(LogEvent::Chat { .. })), "{fake}");
        }
        for fake in [
            "[12:00:00] [Server thread/INFO]: [Eve] Alex joined the game",
            "[12:00:00] [Server thread/INFO]: * Eve joined the game",
            "[12:00:00] [Server thread/INFO]: Eve: Alex joined the game",
            "[12:00:00] [Server thread/WARN]: Alex joined the game",
            "Alex joined the game",
        ] {
            assert_eq!(parse(fake), None, "{fake}");
        }
    }
}
