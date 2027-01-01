//! Source RCON プロトコルの最小実装 (ブロッキング)。パスワードは表示・記録しない。

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const TYPE_RESPONSE: i32 = 0;
const TYPE_COMMAND: i32 = 2;
const TYPE_AUTH: i32 = 3;
/// 1 パケットの本文の上限 (これを超える長さは壊れているとみなす)。
const MAX_PACKET: i32 = 1 << 20;

/// 表示・ログに出さない文字列。
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(***)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub id: i32,
    pub kind: i32,
    pub body: String,
}

pub fn encode(id: i32, kind: i32, body: &str) -> Vec<u8> {
    let len = 4 + 4 + body.len() as i32 + 2;
    let mut v = Vec::with_capacity(len as usize + 4);
    v.extend_from_slice(&len.to_le_bytes());
    v.extend_from_slice(&id.to_le_bytes());
    v.extend_from_slice(&kind.to_le_bytes());
    v.extend_from_slice(body.as_bytes());
    v.extend_from_slice(&[0, 0]);
    v
}

pub fn read_packet(r: &mut impl Read) -> std::io::Result<Packet> {
    let mut b4 = [0u8; 4];
    r.read_exact(&mut b4)?;
    let len = i32::from_le_bytes(b4);
    if !(10..=MAX_PACKET).contains(&len) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            crate::t!("rcon.bad_length", len = len),
        ));
    }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf)?;
    let id = i32::from_le_bytes(buf[0..4].try_into().unwrap_or_default());
    let kind = i32::from_le_bytes(buf[4..8].try_into().unwrap_or_default());
    let body = &buf[8..buf.len() - 2];
    Ok(Packet {
        id,
        kind,
        body: String::from_utf8_lossy(body).into_owned(),
    })
}

pub struct RconClient {
    stream: TcpStream,
    next_id: i32,
}

fn io_err(what: &str, e: std::io::Error) -> String {
    format!("RCON: {what}: {e}")
}

impl RconClient {
    /// 接続してログインする。
    pub fn connect(addr: SocketAddr, password: &str, timeout: Duration) -> Result<Self, String> {
        let stream = TcpStream::connect_timeout(&addr, timeout)
            .map_err(|e| io_err(&crate::t!("rcon.connect"), e))?;
        stream
            .set_read_timeout(Some(timeout))
            .and_then(|_| stream.set_write_timeout(Some(timeout)))
            .map_err(|e| io_err(&crate::t!("rcon.setup"), e))?;
        let mut c = Self { stream, next_id: 1 };
        c.login(password)?;
        Ok(c)
    }

    fn login(&mut self, password: &str) -> Result<(), String> {
        let id = self.take_id();
        self.stream
            .write_all(&encode(id, TYPE_AUTH, password))
            .map_err(|e| io_err(&crate::t!("rcon.send"), e))?;
        // 空の RESPONSE_VALUE が先に来ることがあるので、AUTH_RESPONSE (type 2) まで読む
        for _ in 0..4 {
            let p = read_packet(&mut self.stream)
                .map_err(|e| io_err(&crate::t!("rcon.no_reply"), e))?;
            if p.kind == TYPE_COMMAND {
                return if p.id == -1 {
                    Err(crate::t!("rcon.auth_failed"))
                } else {
                    Ok(())
                };
            }
        }
        Err(crate::t!("rcon.bad_auth_reply"))
    }

    fn take_id(&mut self) -> i32 {
        let id = self.next_id;
        self.next_id = if self.next_id >= i32::MAX - 2 {
            1
        } else {
            self.next_id + 1
        };
        id
    }

    /// コマンドを送り、複数パケットに分かれた応答もまとめて返す。
    /// 末尾に空の RESPONSE_VALUE を送り、その応答が来たら終わりとする。
    pub fn command(&mut self, cmd: &str) -> Result<String, String> {
        let id = self.take_id();
        let end = self.take_id();
        let mut out = Vec::new();
        out.extend(encode(id, TYPE_COMMAND, cmd));
        out.extend(encode(end, TYPE_RESPONSE, ""));
        self.stream
            .write_all(&out)
            .map_err(|e| io_err(&crate::t!("rcon.send"), e))?;
        let mut reply = String::new();
        let mut got = false;
        loop {
            match read_packet(&mut self.stream) {
                Ok(p) if p.id == end => break,
                Ok(p) if p.id == id => {
                    got = true;
                    reply.push_str(&p.body);
                }
                Ok(_) => {}
                // 終端の応答が来ないサーバー: 何か受け取っていればそこまでを返す
                Err(e)
                    if got
                        && matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                {
                    break;
                }
                Err(e) => return Err(io_err(&crate::t!("rcon.read"), e)),
            }
        }
        Ok(reply)
    }
}

/// 接続して複数のコマンドを順に実行する (1 接続・順序保証)。
pub fn run_commands(
    port: u16,
    password: &str,
    lines: &[String],
    timeout: Duration,
) -> Result<Vec<(String, String)>, String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut c = RconClient::connect(addr, password, timeout)?;
    let mut out = Vec::new();
    for l in lines {
        let r = c.command(l)?;
        out.push((l.clone(), r));
    }
    Ok(out)
}

/// server.properties から RCON の設定を読む。`enable-rcon=true` でパスワードがあるときだけ Some。
pub fn settings(dir: &std::path::Path) -> Option<(u16, Secret)> {
    let bytes = std::fs::read(dir.join("server.properties")).ok()?;
    let p = crate::server::props::Props::parse(&bytes);
    if p.get("enable-rcon")?.trim() != "true" {
        return None;
    }
    let pw = p.get("rcon.password")?;
    if pw.is_empty() {
        return None;
    }
    let port = p
        .get("rcon.port")
        .and_then(|v| v.trim().parse::<u16>().ok())
        .unwrap_or(25575);
    Some((port, Secret(pw)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_roundtrip() {
        let b = encode(7, TYPE_COMMAND, "say hi");
        let p = read_packet(&mut &b[..]).unwrap();
        assert_eq!(
            p,
            Packet {
                id: 7,
                kind: 2,
                body: "say hi".into()
            }
        );
        // 壊れた長さは拒否
        let bad = 3i32.to_le_bytes();
        assert!(read_packet(&mut &bad[..]).is_err());
    }

    #[test]
    fn secret_is_not_printed() {
        assert!(!format!("{:?}", Secret("hunter2".into())).contains("hunter2"));
    }
}
