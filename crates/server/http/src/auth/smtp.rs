//! The SMTP [`Mailer`]: a small client over Tokio and rustls (no extra
//! dependency). `send` only validates, applies the per-recipient limit and
//! queues a `mail_send` job; the scheduler delivers it (with retries) off the
//! request path. Secrets never reach a log: errors name the step, not the
//! message or the credentials.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use parla_server_ext::BoxFuture;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use super::{Mail, Mailer};
use crate::state::AppState;
use crate::store::Clock;

/// The scheduler job that delivers one queued message.
pub const KIND_MAIL: &str = "mail_send";
const SEAL_PURPOSE: &str = "mail.queue";
const SEAL_ROW: &str = "mail";

/// The message of a queued `mail_send` job: sealed payloads are opened.
pub fn queued_mail(st: &AppState, org: &str, payload: &serde_json::Value) -> Option<Mail> {
    let v = match payload["sealed"].as_str() {
        Some(sealed) => {
            let plain = st
                .auth
                .sealer(org)?
                .open(SEAL_PURPOSE, SEAL_ROW, sealed)
                .ok()?;
            serde_json::from_str(&plain).ok()?
        }
        None => payload.clone(),
    };
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
    Some(Mail {
        to: text("to"),
        subject: text("subject"),
        body: text("body"),
    })
}

const HOUR_US: u64 = 3_600_000_000;
/// Recipients remembered by the limiter for one organisation; a full table
/// refuses new recipients of that organisation only.
const LIMITER_CAP: usize = 10_000;
/// Organisations the limiter keeps a table for; the least recently used one
/// is dropped (its counters start again) when another appears.
const LIMITER_ORGS: usize = 256;
const MAX_BODY: usize = 256 * 1024;
const MAX_REPLY_LINE: usize = 4096;
const STEP_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MailEncryption {
    /// Plain text (a trusted local relay, or tests).
    None,
    /// Plain connection upgraded with `STARTTLS`.
    StartTls,
    /// TLS from the first byte.
    Tls,
}

impl MailEncryption {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "none" => Some(Self::None),
            "starttls" => Some(Self::StartTls),
            "tls" => Some(Self::Tls),
            _ => None,
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Self::None => 25,
            Self::StartTls => 587,
            Self::Tls => 465,
        }
    }
}

#[derive(Clone)]
pub struct MailConfig {
    pub host: String,
    pub port: u16,
    pub encryption: MailEncryption,
    pub username: Option<String>,
    pub password: Option<String>,
    /// `address` or `Name <address>`.
    pub from: String,
    pub reply_to: Option<String>,
    /// Messages one recipient may be sent per hour.
    pub per_recipient_per_hour: u32,
    /// Send credentials without TLS or STARTTLS. Refused by default; a seam
    /// for tests that talk to a local fake server.
    pub allow_plain_credentials: bool,
}

impl std::fmt::Debug for MailConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MailConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("encryption", &self.encryption)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("from", &self.from)
            .finish_non_exhaustive()
    }
}

fn has_control(s: &str) -> bool {
    s.chars().any(|c| c.is_control() && c != '\t')
}

/// A bare address: one `@`, no spaces, controls, angle brackets, quotes,
/// commas or semicolons.
pub fn valid_address(a: &str) -> bool {
    if a.is_empty() || a.len() > 254 || !a.is_ascii() {
        return false;
    }
    if a.chars()
        .any(|c| c.is_control() || c.is_whitespace() || "<>,;:\"\\()[]".contains(c))
    {
        return false;
    }
    let mut it = a.split('@');
    let (Some(l), Some(d), None) = (it.next(), it.next(), it.next()) else {
        return false;
    };
    !l.is_empty() && l.len() <= 64 && d.contains('.') && !d.starts_with('.') && !d.ends_with('.')
}

/// Splits `Name <addr>` or `addr` into the display name and the address.
pub fn split_mailbox(s: &str) -> Result<(Option<String>, String), String> {
    if has_control(s) {
        return Err("contains a control character".into());
    }
    let s = s.trim();
    if let Some(open) = s.rfind('<') {
        let Some(inner) = s[open + 1..].strip_suffix('>') else {
            return Err("is not `address` or `Name <address>`".into());
        };
        let name = s[..open].trim().trim_matches('"').trim();
        if !valid_address(inner) || name.contains(['<', '>', '"']) {
            return Err("is not a valid address".into());
        }
        return Ok((
            (!name.is_empty()).then(|| name.to_owned()),
            inner.to_owned(),
        ));
    }
    if valid_address(s) {
        Ok((None, s.to_owned()))
    } else {
        Err("is not a valid address".into())
    }
}

impl MailConfig {
    /// Shape check (no network): the addresses, host and limit.
    pub fn validate(&self) -> Result<(), String> {
        if self.host.trim().is_empty() || has_control(&self.host) || self.host.contains(' ') {
            return Err("mail.host: not a host name".into());
        }
        if self.port == 0 {
            return Err("mail.port: must be between 1 and 65535".into());
        }
        split_mailbox(&self.from).map_err(|e| format!("mail.from: {e}"))?;
        if let Some(r) = &self.reply_to {
            split_mailbox(r).map_err(|e| format!("mail.reply_to: {e}"))?;
        }
        if self.username.is_some() != self.password.is_some() {
            return Err("mail.username and mail.password go together".into());
        }
        for (k, v) in [("username", &self.username), ("password", &self.password)] {
            if v.as_deref().is_some_and(|v| v.contains(['\r', '\n', '\0'])) {
                return Err(format!("mail.{k}: contains a control character"));
            }
        }
        if self.per_recipient_per_hour == 0 {
            return Err("mail.per_recipient_per_hour: must be at least 1".into());
        }
        if self.username.is_some()
            && self.encryption == MailEncryption::None
            && !self.allow_plain_credentials
        {
            return Err(
                "mail.username: credentials are not sent without TLS; set mail.encryption to starttls or tls"
                    .into(),
            );
        }
        Ok(())
    }
}

/// recipient -> (window start, count)
type Recipients = HashMap<String, (u64, u32)>;

/// The recipient counters, one table per organisation.
struct Limiter {
    per_org: usize,
    orgs_max: usize,
    tick: u64,
    /// organisation -> (last use, recipient -> (window start, count))
    orgs: HashMap<String, (u64, Recipients)>,
}

pub struct SmtpMailer {
    cfg: MailConfig,
    clock: Arc<dyn Clock>,
    /// organisation -> its recipients' windows
    sent: Mutex<Limiter>,
    state: OnceLock<Weak<AppState>>,
}

impl SmtpMailer {
    pub fn new(cfg: MailConfig, clock: Arc<dyn Clock>) -> Self {
        Self {
            cfg,
            clock,
            sent: Mutex::new(Limiter {
                per_org: LIMITER_CAP,
                orgs_max: LIMITER_ORGS,
                tick: 0,
                orgs: HashMap::new(),
            }),
            state: OnceLock::new(),
        }
    }

    /// Gives the mailer the server whose scheduler delivers its queue.
    pub fn attach(&self, st: Weak<AppState>) {
        let _ = self.state.set(st);
    }

    pub fn config(&self) -> &MailConfig {
        &self.cfg
    }

    /// Refuses anything that could break a header or the envelope.
    pub fn check(&self, mail: &Mail) -> Result<(), String> {
        if !valid_address(&mail.to) {
            return Err("mail: the recipient is not a plain address".into());
        }
        if has_control(&mail.subject) || mail.subject.len() > 300 || mail.subject.is_empty() {
            return Err("mail: the subject must be one line of at most 300 bytes".into());
        }
        if mail.body.len() > MAX_BODY || mail.body.contains('\0') {
            return Err("mail: the body is too large or has a NUL".into());
        }
        Ok(())
    }

    /// Counts a message to `to` in organisation `org` (the same address in
    /// two organisations counts separately, and a full table of one
    /// organisation never blocks another).
    fn limit(&self, org: Option<&str>, to: &str) -> Result<(), String> {
        let now = self.clock.now_us();
        let mut g = self.sent.lock().unwrap_or_else(|p| p.into_inner());
        let g = &mut *g;
        g.tick += 1;
        let key = org.unwrap_or("").to_owned();
        if !g.orgs.contains_key(&key)
            && g.orgs.len() >= g.orgs_max
            && let Some(old) = g
                .orgs
                .iter()
                .min_by_key(|(_, (used, _))| *used)
                .map(|(k, _)| k.clone())
        {
            g.orgs.remove(&old);
        }
        let (used, table) = g.orgs.entry(key).or_insert_with(|| (0, HashMap::new()));
        *used = g.tick;
        let to = to.to_ascii_lowercase();
        if !table.contains_key(&to) && table.len() >= g.per_org {
            table.retain(|_, (start, _)| now < start.saturating_add(HOUR_US));
            if table.len() >= g.per_org {
                return Err("mail: too many recipients in the last hour".into());
            }
        }
        let e = table.entry(to).or_insert((now, 0));
        if now >= e.0.saturating_add(HOUR_US) {
            *e = (now, 0);
        }
        if e.1 >= self.cfg.per_recipient_per_hour {
            return Err("mail: too many messages to this recipient in the last hour".into());
        }
        e.1 += 1;
        Ok(())
    }

    /// Test hook: the limiter's sizes (recipients per organisation,
    /// organisations kept).
    #[doc(hidden)]
    pub fn set_limiter_sizes(&self, per_org: usize, orgs_max: usize) {
        let mut g = self.sent.lock().unwrap_or_else(|p| p.into_inner());
        g.per_org = per_org;
        g.orgs_max = orgs_max;
    }

    /// Test hook: counts one message like a send would.
    #[doc(hidden)]
    pub fn count_message(&self, org: Option<&str>, to: &str) -> Result<(), String> {
        self.limit(org, to)
    }

    /// The message as it goes on the wire (headers, blank line, body), with
    /// CRLF line ends and no dot stuffing.
    pub fn render(&self, mail: &Mail, now_us: u64, id: &str) -> Result<String, String> {
        self.check(mail)?;
        let (from_name, from_addr) = split_mailbox(&self.cfg.from)?;
        let domain = from_addr.rsplit('@').next().unwrap_or("localhost");
        let from = match from_name {
            Some(n) => format!("{} <{from_addr}>", encode_phrase(&n)),
            None => from_addr.clone(),
        };
        let date = jiff::Timestamp::from_microsecond(i64::try_from(now_us).unwrap_or(0))
            .map_err(|e| e.to_string())?
            .to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .strftime("%a, %d %b %Y %H:%M:%S +0000")
            .to_string();
        let mut out = String::new();
        out.push_str(&format!("From: {from}\r\n"));
        out.push_str(&format!("To: {}\r\n", mail.to));
        if let Some(r) = &self.cfg.reply_to {
            let (_, a) = split_mailbox(r)?;
            out.push_str(&format!("Reply-To: {a}\r\n"));
        }
        out.push_str(&format!("Subject: {}\r\n", encode_subject(&mail.subject)));
        out.push_str(&format!("Date: {date}\r\n"));
        out.push_str(&format!("Message-ID: <{id}@{domain}>\r\n"));
        out.push_str("MIME-Version: 1.0\r\n");
        out.push_str("Content-Type: text/plain; charset=utf-8\r\n");
        out.push_str("Content-Transfer-Encoding: base64\r\n");
        out.push_str("Auto-Submitted: auto-generated\r\n\r\n");
        let norm = mail.body.replace("\r\n", "\n").replace('\n', "\r\n");
        let enc = STANDARD.encode(norm.as_bytes());
        for chunk in enc.as_bytes().chunks(76) {
            out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
            out.push_str("\r\n");
        }
        Ok(out)
    }

    /// Connects and sends one message now.
    pub async fn send_now(&self, mail: &Mail) -> Result<(), String> {
        let id = crate::store::new_id("m_");
        let wire = self.render(mail, self.clock.now_us(), &id)?;
        let (_, from_addr) = split_mailbox(&self.cfg.from)?;
        tokio::time::timeout(
            STEP_TIMEOUT * 2,
            self.session(&from_addr, &mail.to, Some(&wire)),
        )
        .await
        .map_err(|_| "mail: the server did not answer in time".to_owned())?
    }

    async fn session(&self, from: &str, to: &str, wire: Option<&str>) -> Result<(), String> {
        let c = &self.cfg;
        if c.username.is_some()
            && c.encryption == MailEncryption::None
            && !c.allow_plain_credentials
        {
            return Err("mail: permanent: credentials are not sent without TLS".into());
        }
        let tcp = tokio::time::timeout(STEP_TIMEOUT, TcpStream::connect((c.host.as_str(), c.port)))
            .await
            .map_err(|_| "mail: connecting timed out".to_owned())?
            .map_err(|e| {
                format!(
                    "mail: cannot connect to {}:{}: {}",
                    c.host,
                    c.port,
                    e.kind()
                )
            })?;
        let _ = tcp.set_nodelay(true);
        let mut conn = match c.encryption {
            MailEncryption::Tls => Conn::new(Box::new(tls(&c.host, tcp).await?)),
            _ => Conn::new(Box::new(tcp)),
        };
        expect(conn.reply().await?, 220, "greeting")?;
        let mut caps = conn.ehlo().await?;
        if c.encryption == MailEncryption::StartTls {
            expect(conn.cmd("STARTTLS").await?, 220, "STARTTLS")?;
            let inner = conn.into_inner();
            conn = Conn::new(Box::new(tls(&c.host, inner).await?));
            caps = conn.ehlo().await?;
        }
        if let (Some(u), Some(p)) = (&c.username, &c.password) {
            if !caps.to_ascii_uppercase().contains("AUTH") {
                return Err("mail: permanent: the server offers no authentication".into());
            }
            let blob = STANDARD.encode(format!("\0{u}\0{p}"));
            expect(
                conn.cmd(&format!("AUTH PLAIN {blob}")).await?,
                235,
                "authentication",
            )?;
        }
        if let Some(wire) = wire {
            expect(
                conn.cmd(&format!("MAIL FROM:<{from}>")).await?,
                250,
                "MAIL FROM",
            )?;
            expect(conn.cmd(&format!("RCPT TO:<{to}>")).await?, 250, "RCPT TO")?;
            expect(conn.cmd("DATA").await?, 354, "DATA")?;
            let mut data = String::with_capacity(wire.len() + 16);
            for line in wire.split("\r\n") {
                if line.starts_with('.') {
                    data.push('.');
                }
                data.push_str(line);
                data.push_str("\r\n");
            }
            // `wire` ends with CRLF, so the split left one empty last line.
            data.truncate(data.len() - 2);
            data.push_str(".\r\n");
            conn.write(data.as_bytes()).await?;
            expect(conn.reply().await?, 250, "message")?;
        }
        let _ = conn.cmd("QUIT").await;
        Ok(())
    }
}

fn expect((code, _): (u16, String), want: u16, step: &str) -> Result<(), String> {
    if code == want {
        return Ok(());
    }
    let kind = if (500..600).contains(&code) {
        "permanent: "
    } else {
        ""
    };
    Err(format!("mail: {kind}{step} was answered with {code}"))
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

struct Conn {
    io: BufReader<Box<dyn Io>>,
}

impl Conn {
    fn new(io: Box<dyn Io>) -> Self {
        Self {
            io: BufReader::new(io),
        }
    }

    fn into_inner(self) -> Box<dyn Io> {
        self.io.into_inner()
    }

    async fn write(&mut self, b: &[u8]) -> Result<(), String> {
        let w = self.io.get_mut();
        tokio::time::timeout(STEP_TIMEOUT, async {
            w.write_all(b).await?;
            w.flush().await
        })
        .await
        .map_err(|_| "mail: writing timed out".to_owned())?
        .map_err(|e| format!("mail: write failed: {}", e.kind()))
    }

    async fn line(&mut self) -> Result<String, String> {
        let mut buf = Vec::new();
        let n = tokio::time::timeout(
            STEP_TIMEOUT,
            (&mut self.io)
                .take(MAX_REPLY_LINE as u64)
                .read_until(b'\n', &mut buf),
        )
        .await
        .map_err(|_| "mail: the server did not answer in time".to_owned())?
        .map_err(|e| format!("mail: read failed: {}", e.kind()))?;
        if n == 0 || !buf.ends_with(b"\n") {
            return Err("mail: the connection closed or the reply was too long".into());
        }
        Ok(String::from_utf8_lossy(&buf).trim_end().to_owned())
    }

    /// One (possibly multi-line) reply: the code and the lines joined.
    async fn reply(&mut self) -> Result<(u16, String), String> {
        let mut text = String::new();
        for _ in 0..64 {
            let l = self.line().await?;
            let code: u16 = l
                .get(..3)
                .and_then(|c| c.parse().ok())
                .ok_or_else(|| "mail: the server sent something that is not SMTP".to_owned())?;
            text.push_str(l.get(4..).unwrap_or_default());
            text.push('\n');
            if l.as_bytes().get(3) != Some(&b'-') {
                return Ok((code, text));
            }
        }
        Err("mail: the reply was too long".into())
    }

    async fn cmd(&mut self, c: &str) -> Result<(u16, String), String> {
        self.write(format!("{c}\r\n").as_bytes()).await?;
        self.reply().await
    }

    async fn ehlo(&mut self) -> Result<String, String> {
        let (code, text) = self.cmd("EHLO parla").await?;
        expect((code, text.clone()), 250, "EHLO")?;
        Ok(text)
    }
}

// rustls 0.23.48 deprecates the ring provider (no post-quantum groups); the server stays on ring.
#[allow(deprecated)]
async fn tls(
    host: &str,
    io: impl Io + 'static,
) -> Result<tokio_rustls::client::TlsStream<Box<dyn Io>>, String> {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| "mail: no TLS version available".to_owned())?
    .with_root_certificates(roots)
    .with_no_client_auth();
    let name = rustls::pki_types::ServerName::try_from(host.to_owned())
        .map_err(|_| "mail.host: not a valid TLS server name".to_owned())?;
    let boxed: Box<dyn Io> = Box::new(io);
    tokio::time::timeout(
        STEP_TIMEOUT,
        tokio_rustls::TlsConnector::from(Arc::new(cfg)).connect(name, boxed),
    )
    .await
    .map_err(|_| "mail: the TLS handshake timed out".to_owned())?
    .map_err(|e| format!("mail: the TLS handshake failed: {}", e.kind()))
}

/// RFC 2047 words for non-ASCII text; ASCII passes through.
fn encode_subject(s: &str) -> String {
    if s.is_ascii() {
        return s.to_owned();
    }
    let mut words: Vec<String> = vec![];
    let mut cur = String::new();
    for ch in s.chars() {
        if cur.len() + ch.len_utf8() > 42 {
            words.push(std::mem::take(&mut cur));
        }
        cur.push(ch);
    }
    words.push(cur);
    words
        .iter()
        .map(|w| format!("=?UTF-8?B?{}?=", STANDARD.encode(w.as_bytes())))
        .collect::<Vec<_>>()
        .join("\r\n ")
}

fn encode_phrase(s: &str) -> String {
    if s.is_ascii()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '.' || c == '-')
    {
        s.to_owned()
    } else {
        format!("=?UTF-8?B?{}?=", STANDARD.encode(s.as_bytes()))
    }
}

impl Mailer for SmtpMailer {
    fn enabled(&self) -> bool {
        true
    }

    fn send(&self, mail: Mail) -> Result<(), String> {
        self.queue(None, mail)
    }

    fn send_in(&self, org: &str, mail: Mail) -> Result<(), String> {
        self.queue(Some(org), mail)
    }

    fn queue_payload(&self, org: &str, mail: &Mail) -> Result<Option<serde_json::Value>, String> {
        self.check(mail)?;
        let st = self
            .state
            .get()
            .and_then(Weak::upgrade)
            .ok_or("mail: the mailer is not attached to a running server")?;
        self.limit(Some(org), &mail.to)?;
        let payload = serde_json::json!({
            "to": mail.to, "subject": mail.subject, "body": mail.body,
        });
        // With encryption on, the queued message is not readable in the jobs table.
        if let Some(sealer) = st.auth.sealer(org)
            && let Ok(sealed) = sealer.seal(SEAL_PURPOSE, SEAL_ROW, &payload.to_string())
        {
            return Ok(Some(serde_json::json!({ "sealed": sealed })));
        }
        Ok(Some(payload))
    }

    fn deliver<'a>(&'a self, mail: &'a Mail) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(self.send_now(mail))
    }
}

impl SmtpMailer {
    /// Validates, counts and queues `mail` as a job of organisation `org`
    /// (the process's default organisation when none is named).
    fn queue(&self, org: Option<&str>, mail: Mail) -> Result<(), String> {
        self.check(&mail)?;
        let st = self
            .state
            .get()
            .and_then(Weak::upgrade)
            .ok_or("mail: the mailer is not attached to a running server")?;
        let handle = tokio::runtime::Handle::try_current()
            .map_err(|_| "mail: no runtime to queue the message on".to_owned())?;
        self.limit(org, &mail.to)?;
        let org = org.map(str::to_owned);
        handle.spawn(async move {
            // The organisation the message belongs to, found by id. A message
            // with none belongs to the process's default organisation.
            let org = match org {
                Some(id) => st.org_by_id(&id),
                None => st.resolver.resolve(None, "/"),
            };
            let Some(org) = org else {
                return;
            };
            let now = st.clock.now_us();
            let mut payload = serde_json::json!({
                "to": mail.to, "subject": mail.subject, "body": mail.body,
            });
            // With encryption on, the queued message (it may hold a sign-in
            // or invitation link) is not readable in the jobs table.
            if let Some(sealer) = st.auth.sealer(&org.org_id)
                && let Ok(sealed) = sealer.seal(SEAL_PURPOSE, SEAL_ROW, &payload.to_string())
            {
                payload = serde_json::json!({ "sealed": sealed });
            }
            let queued = crate::store::blocking(&org.storage, move |s| {
                crate::store::sql(s).enqueue_job(KIND_MAIL, now, &payload, None)
            })
            .await;
            if queued.is_ok() {
                st.jobs.wake_kind(&org.org_id, KIND_MAIL);
            }
        });
        Ok(())
    }
}
