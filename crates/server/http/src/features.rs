//! Server-side wiring of calls and email notifications:
//! the media server seam with its built-in token minter, and the handlers of
//! the scheduler jobs these stages queue.

use std::sync::{Arc, RwLock};

use hmac::{Hmac, KeyInit, Mac};
use parla_server_ext::{BoxFuture, MediaError, MediaJoin, MediaServer, NoMedia, OrgContext};
use serde_json::json;
use sha2::Sha256;

use crate::config::Config;
use crate::realtime::WsKey;
use crate::state::AppState;
use crate::store::{self, Clock, KIND_EMAIL, KIND_IDLE, KIND_RING, Storage, sql};

/// How to reach the media server and what to sign its tokens with.
#[derive(Clone)]
pub struct MediaConfig {
    /// Address clients connect to, for example `wss://media.example.org`.
    pub url: String,
    /// Shared secret of the HS256 tokens (at least 32 bytes is sensible).
    pub key: String,
    /// Life of a join token, seconds (at most 300).
    pub token_ttl_s: u64,
}

impl std::fmt::Debug for MediaConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaConfig")
            .field("url", &self.url)
            .field("key", &"<redacted>")
            .field("token_ttl_s", &self.token_ttl_s)
            .finish()
    }
}

/// Longest life of a join token, seconds.
pub const MAX_TOKEN_TTL_S: u64 = 300;

/// The built-in [`MediaServer`]: mints short-lived HS256 room tokens for a
/// media server that shares the key. Media never passes through this server.
pub struct HsMediaServer {
    url: String,
    key: Vec<u8>,
    ttl_s: u64,
    clock: Arc<dyn Clock>,
}

impl HsMediaServer {
    pub fn new(cfg: &MediaConfig, clock: Arc<dyn Clock>) -> Self {
        Self {
            url: cfg.url.clone(),
            key: cfg.key.as_bytes().to_vec(),
            ttl_s: cfg.token_ttl_s.clamp(1, MAX_TOKEN_TTL_S),
            clock,
        }
    }

    fn token(&self, room: &str, user: &str, can_publish: bool, now_us: u64) -> (String, u64) {
        let iat = now_us / 1_000_000;
        let exp = iat + self.ttl_s;
        let header = b64url(br#"{"alg":"HS256","typ":"JWT"}"#);
        let claims = json!({
            "iss": "parla",
            "sub": user,
            "iat": iat,
            "nbf": iat,
            "exp": exp,
            "room": room,
            "grants": {
                "room_join": true,
                "room": room,
                "can_publish": can_publish,
                "can_subscribe": true,
            },
        });
        let body = b64url(claims.to_string().as_bytes());
        let signing = format!("{header}.{body}");
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key).expect("any key length");
        mac.update(signing.as_bytes());
        let sig = b64url(&mac.finalize().into_bytes());
        (format!("{signing}.{sig}"), exp * 1_000_000)
    }
}

impl MediaServer for HsMediaServer {
    fn enabled(&self) -> bool {
        true
    }

    fn join<'a>(
        &'a self,
        room: &'a str,
        user: &'a str,
        can_publish: bool,
    ) -> BoxFuture<'a, Result<MediaJoin, MediaError>> {
        let (token, expires_us) = self.token(room, user, can_publish, self.clock.now_us());
        let url = self.url.clone();
        Box::pin(async move {
            Ok(MediaJoin {
                url,
                token,
                expires_us,
            })
        })
    }
}

fn b64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        if c.len() > 1 {
            out.push(A[(n >> 6) as usize & 63] as char);
        }
        if c.len() > 2 {
            out.push(A[n as usize & 63] as char);
        }
    }
    out
}

/// The origin a call surface may talk to: scheme, host and port of the URL.
pub fn origin_of(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    let s = u.origin().ascii_serialization();
    (s != "null").then_some(s)
}

/// The seams of calls and mail that are not in [`parla_server_ext`].
pub struct Features {
    media: RwLock<Arc<dyn MediaServer>>,
    /// The built-in relay, when it is on in this process (`Part::Media`).
    relay: Option<Arc<crate::media::Relay>>,
    push: RwLock<Arc<dyn parla_server_ext::PushSender>>,
}

impl Features {
    pub fn new(
        config: &Config,
        clock: Arc<dyn Clock>,
        own: crate::previews::fetch::OwnHosts,
        relay_on: bool,
    ) -> Self {
        let relay = config
            .relay
            .clone()
            .filter(|_| relay_on)
            .map(|c| crate::media::Relay::new(c, clock.clone()));
        let media: Arc<dyn MediaServer> = match (&relay, &config.media) {
            (Some(r), _) => r.clone(),
            (None, Some(m)) => Arc::new(HsMediaServer::new(m, clock.clone())),
            (None, None) => Arc::new(NoMedia),
        };
        let push: Arc<dyn parla_server_ext::PushSender> = match &config.push {
            Some(p) => Arc::new(crate::push::RelaySender::new(
                p,
                crate::push::fetcher(config, own),
                clock,
            )),
            None => Arc::new(parla_server_ext::NoPush),
        };
        Self {
            media: RwLock::new(media),
            relay,
            push: RwLock::new(push),
        }
    }

    pub fn push(&self) -> Arc<dyn parla_server_ext::PushSender> {
        self.push.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// The built-in relay, when it is on.
    pub fn relay(&self) -> Option<Arc<crate::media::Relay>> {
        self.relay.clone()
    }

    pub fn media(&self) -> Arc<dyn MediaServer> {
        self.media.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Another media server for the calls (for tests).
    #[doc(hidden)]
    pub fn use_media(&self, media: Arc<dyn MediaServer>) {
        *self.media.write().unwrap_or_else(|p| p.into_inner()) = media;
    }
}

/// Runs a job of kind `call_ring`, `call_idle` or `email_notify`.
pub async fn run_job(
    st: &Arc<AppState>,
    org: &OrgContext<dyn Storage>,
    kind: &str,
    payload: &serde_json::Value,
) -> store::Result<()> {
    let text = |k: &str| payload[k].as_str().unwrap_or_default().to_owned();
    match kind {
        KIND_RING => {
            let id = text("call");
            st.commit(org, move |s| sql(s).expire_call_ring(&id))
                .await?;
        }
        KIND_IDLE => {
            let id = text("call");
            st.commit(org, move |s| sql(s).end_idle_call(&id)).await?;
        }
        KIND_EMAIL => send_digest(st, org, &text("ws"), &text("user")).await?,
        crate::auth::smtp::KIND_MAIL => {
            let Some(mail) = crate::auth::smtp::queued_mail(st, &org.org_id, payload) else {
                st.ops.log.warn("queued mail could not be read", &[]);
                return Ok(());
            };
            match st.auth.mailer().deliver(&mail).await {
                Ok(()) => {}
                // A refusal that will not change: drop the message.
                Err(e) if e.contains("permanent") => st.ops.log.warn("mail dropped", &[]),
                Err(e) => return Err(store::StoreError::Internal(e)),
            }
        }
        _ => {}
    }
    Ok(())
}

async fn send_digest(
    st: &Arc<AppState>,
    org: &OrgContext<dyn Storage>,
    ws: &str,
    user: &str,
) -> store::Result<()> {
    let active = st.fanout.is_live(
        &WsKey {
            org: org.org_id.clone(),
            ws: ws.to_owned(),
        },
        user,
    );
    let (w, u) = (ws.to_owned(), user.to_owned());
    // The pending rows are taken either way: a user who is active has seen
    // them, and the next notification opens a new window.
    let digest = st
        .commit(org, move |s| sql(s).collect_email(&w, &u))
        .await?
        .value;
    if active || digest.lines.is_empty() {
        return Ok(());
    }
    let mailer = st.auth.mailer();
    let (true, Some(to)) = (mailer.enabled(), digest.to.clone()) else {
        return Ok(());
    };
    let url = st.public_url(&org.org_id);
    let l = crate::lang::for_mail(st, org, Some(user), None).await;
    let _ = mailer.send_in(
        &org.org_id,
        crate::auth::templates::digest(l, &digest, &url).to(to),
    );
    Ok(())
}
