//! An in-process fake SMTP server: plain TCP, enough of RFC 5321 to capture
//! messages (EHLO, AUTH PLAIN, MAIL, RCPT, DATA, RSET, QUIT), and the mailer
//! settings that point at it.
#![allow(dead_code, clippy::missing_panics_doc)]

use std::sync::{Arc, Mutex};

use parla_server::auth::smtp::{MailConfig, MailEncryption};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

#[derive(Clone, Debug, Default)]
pub struct Captured {
    pub from: String,
    pub to: Vec<String>,
    /// Header section as sent, CRLF separated.
    pub headers: String,
    /// The body after transfer decoding (base64 is decoded).
    pub body: String,
    pub auth: Option<(String, String)>,
}

impl Captured {
    pub fn header(&self, name: &str) -> Option<String> {
        let want = format!("{}:", name.to_ascii_lowercase());
        let mut out: Option<String> = None;
        for line in self.headers.split("\r\n") {
            if line.starts_with(' ') || line.starts_with('\t') {
                if let Some(o) = out.as_mut() {
                    o.push_str(line.trim_start());
                }
                continue;
            }
            if out.is_some() {
                break;
            }
            if line.to_ascii_lowercase().starts_with(&want) {
                out = Some(line[want.len()..].trim().to_owned());
            }
        }
        out
    }
}

#[derive(Default)]
struct Shared {
    messages: Vec<Captured>,
    sessions: usize,
    /// Sessions that still answer `451` at the greeting.
    fail_sessions: usize,
    require_auth: Option<(String, String)>,
}

#[derive(Clone)]
pub struct FakeSmtp {
    pub port: u16,
    shared: Arc<Mutex<Shared>>,
}

impl FakeSmtp {
    pub async fn start() -> Self {
        Self::start_with(0, None).await
    }

    /// `fail_sessions` first connections are refused with 451; `auth`
    /// demands AUTH PLAIN with that user and password.
    pub async fn start_with(fail_sessions: usize, auth: Option<(&str, &str)>) -> Self {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let shared = Arc::new(Mutex::new(Shared {
            fail_sessions,
            require_auth: auth.map(|(u, p)| (u.to_owned(), p.to_owned())),
            ..Shared::default()
        }));
        let sh = shared.clone();
        tokio::spawn(async move {
            loop {
                let Ok((sock, _)) = l.accept().await else {
                    return;
                };
                let sh = sh.clone();
                tokio::spawn(async move {
                    let _ = session(sock, sh).await;
                });
            }
        });
        Self { port, shared }
    }

    pub fn messages(&self) -> Vec<Captured> {
        self.shared.lock().unwrap().messages.clone()
    }

    pub fn sessions(&self) -> usize {
        self.shared.lock().unwrap().sessions
    }

    /// Waits until `n` messages arrived (or five seconds passed).
    pub async fn wait_for(&self, n: usize) -> Vec<Captured> {
        for _ in 0..100 {
            let m = self.messages();
            if m.len() >= n {
                return m;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        self.messages()
    }
}

fn b64(s: &str) -> Vec<u8> {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = vec![];
    let (mut acc, mut bits) = (0u32, 0);
    for ch in s.bytes().filter(|c| *c != b'=') {
        let Some(v) = A.iter().position(|a| *a == ch) else {
            continue;
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

async fn session(sock: tokio::net::TcpStream, sh: Arc<Mutex<Shared>>) -> std::io::Result<()> {
    let (r, mut w) = sock.into_split();
    let mut r = BufReader::new(r);
    let refuse = {
        let mut g = sh.lock().unwrap();
        g.sessions += 1;
        if g.fail_sessions > 0 {
            g.fail_sessions -= 1;
            true
        } else {
            false
        }
    };
    if refuse {
        w.write_all(b"451 try again later\r\n").await?;
        return Ok(());
    }
    w.write_all(b"220 fake ESMTP ready\r\n").await?;
    let mut cur = Captured::default();
    let mut line = String::new();
    loop {
        line.clear();
        if r.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let cmd = line.trim_end().to_owned();
        let up = cmd.to_ascii_uppercase();
        if up.starts_with("EHLO") || up.starts_with("HELO") {
            w.write_all(b"250-fake\r\n250-AUTH PLAIN\r\n250 8BITMIME\r\n")
                .await?;
        } else if up.starts_with("AUTH PLAIN") {
            let blob = b64(cmd[10..].trim());
            let parts: Vec<String> = blob
                .split(|b| *b == 0)
                .map(|p| String::from_utf8_lossy(p).into_owned())
                .collect();
            let (u, p) = (
                parts.get(1).cloned().unwrap_or_default(),
                parts.get(2).cloned().unwrap_or_default(),
            );
            let want = sh.lock().unwrap().require_auth.clone();
            if want.is_none_or(|(wu, wp)| wu == u && wp == p) {
                cur.auth = Some((u, p));
                w.write_all(b"235 ok\r\n").await?;
            } else {
                w.write_all(b"535 bad credentials\r\n").await?;
            }
        } else if up.starts_with("MAIL FROM:") {
            if sh.lock().unwrap().require_auth.is_some() && cur.auth.is_none() {
                w.write_all(b"530 authentication required\r\n").await?;
                continue;
            }
            cur.from = cmd[10..].trim().trim_matches(['<', '>']).to_owned();
            w.write_all(b"250 ok\r\n").await?;
        } else if up.starts_with("RCPT TO:") {
            cur.to
                .push(cmd[8..].trim().trim_matches(['<', '>']).to_owned());
            w.write_all(b"250 ok\r\n").await?;
        } else if up == "DATA" {
            w.write_all(b"354 go ahead\r\n").await?;
            let mut data = String::new();
            loop {
                line.clear();
                if r.read_line(&mut line).await? == 0 {
                    return Ok(());
                }
                if line == ".\r\n" {
                    break;
                }
                data.push_str(
                    line.strip_prefix('.')
                        .filter(|_| line.starts_with(".."))
                        .unwrap_or(&line),
                );
            }
            let (h, b) = data.split_once("\r\n\r\n").unwrap_or((&data, ""));
            cur.headers = h.to_owned();
            let encoded = cur
                .header("content-transfer-encoding")
                .is_some_and(|v| v.eq_ignore_ascii_case("base64"));
            cur.body = if encoded {
                String::from_utf8_lossy(&b64(b)).into_owned()
            } else {
                b.to_owned()
            };
            let auth = cur.auth.clone();
            sh.lock().unwrap().messages.push(cur);
            cur = Captured {
                auth,
                ..Captured::default()
            };
            w.write_all(b"250 queued\r\n").await?;
        } else if up == "RSET" || up == "NOOP" {
            w.write_all(b"250 ok\r\n").await?;
        } else if up == "QUIT" {
            w.write_all(b"221 bye\r\n").await?;
            return Ok(());
        } else {
            w.write_all(b"502 not implemented\r\n").await?;
        }
    }
}

pub fn mail_cfg(port: u16) -> MailConfig {
    MailConfig {
        host: "127.0.0.1".into(),
        port,
        encryption: MailEncryption::None,
        username: None,
        password: None,
        from: "Parla <parla@example.org>".into(),
        reply_to: None,
        per_recipient_per_hour: 50,
        allow_plain_credentials: false,
    }
}
