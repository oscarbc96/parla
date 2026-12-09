//! Automation: signing of outgoing deliveries and the delivery
//! worker of event subscriptions (protocol 9.9.3).

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::auth::tokens::{ct_eq_str, hex};

/// Where outgoing deliveries may go. Link previews have their own rules and
/// allow list; nothing the operator allows for previews applies here. The
/// defaults allow only public HTTPS addresses.
#[derive(Clone, Debug, Default)]
pub struct DeliveryConfig {
    /// Hosts (names or address literals) that skip the address rules.
    pub allow_hosts: Vec<String>,
    /// Ports allowed besides 443.
    pub allow_ports: Vec<u16>,
    /// Allow plain `http` (a seam for tests; deliveries are HTTPS only).
    pub allow_http: bool,
}

/// Seconds a receiver accepts a timestamp from its own clock.
pub const REPLAY_WINDOW_S: u64 = 300;

fn mac(secret: &str, ts: u64, body: &[u8]) -> String {
    let mut m = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any key length");
    m.update(format!("v1:{ts}:").as_bytes());
    m.update(body);
    hex(&m.finalize().into_bytes())
}

/// The `X-Parla-Signature` value for a delivery made at `ts` (seconds).
pub fn sign_signature(secret: &str, ts: u64, body: &[u8]) -> String {
    format!("v1={}", mac(secret, ts, body))
}

/// What a receiver does: recompute over the raw body, compare in constant
/// time, and refuse a timestamp more than the replay window from `now_s`.
pub fn verify_signature(secret: &str, ts: &str, body: &[u8], signature: &str, now_s: u64) -> bool {
    let Ok(t) = ts.parse::<u64>() else {
        return false;
    };
    if t.abs_diff(now_s) > REPLAY_WINDOW_S {
        return false;
    }
    ct_eq_str(&sign_signature(secret, t, body), signature)
}

pub mod deliver {
    //! The delivery worker of event subscriptions: one queued delivery per
    //! scheduler job. A failed attempt returns an error, so the scheduler
    //! retries it with its growing delay under the same delivery id.

    use std::sync::Arc;
    use std::time::Duration;

    use parla_server_ext::OrgContext;
    use serde_json::{Value, json};

    use super::sign_signature;
    use crate::previews::fetch::FetchError;
    use crate::state::AppState;
    use crate::store::{self, Attempt, EventRow, Storage, StoreError, sql};

    type Org = OrgContext<dyn Storage>;

    /// How long one attempt may take.
    pub const ATTEMPT_LIMIT: Duration = Duration::from_secs(10);
    /// Attempts a delivery gets (the scheduler's limit).
    const LAST_ATTEMPT: u32 = 5;

    /// A short code for a failed exchange; never the URL or the answer.
    pub fn reason_of(e: &FetchError) -> String {
        match e {
            FetchError::Status(s) if (300..400).contains(s) => "redirect".to_owned(),
            FetchError::Status(s) => format!("status_{s}"),
            FetchError::Address
            | FetchError::Scheme
            | FetchError::Credentials
            | FetchError::Port => "blocked".to_owned(),
            FetchError::Timeout => "timeout".to_owned(),
            _ => "unreachable".to_owned(),
        }
    }

    /// The fetcher of deliveries: its own allow list (empty unless the
    /// operator's seam sets it) and HTTPS only unless the seam allows http.
    /// Nothing is shared with link previews.
    pub(crate) fn fetcher(st: &AppState) -> crate::previews::fetch::Fetcher {
        use crate::previews::fetch::{FetchConfig, Fetcher};
        let d = &st.config.deliveries;
        // The same rule as previews and pushes.
        let own_hosts = crate::previews::fetch::own_hosts(&st.config.public_url, &*st.resolver);
        let p = st.previews.fetcher.config();
        Fetcher::new(FetchConfig {
            allow_hosts: d.allow_hosts.clone(),
            allow_ports: d.allow_ports.clone(),
            own_hosts,
            own_addrs: p.own_addrs.clone(),
            max_redirects: 0,
            https_only: !d.allow_http,
            user_agent: format!("ParlaServer/{} (delivery)", env!("CARGO_PKG_VERSION")),
            ..FetchConfig::default()
        })
    }

    /// Sends one signed JSON body. `Ok` for a 2xx answer, else a reason.
    pub async fn send(
        st: &AppState,
        url: &str,
        secret: &str,
        delivery: &str,
        event: &str,
        body: &Value,
    ) -> Result<Vec<u8>, String> {
        send_within(st, url, secret, delivery, event, body, ATTEMPT_LIMIT).await
    }

    /// [`send`] with its own time limit (an exchange the person waits on).
    pub async fn send_within(
        st: &AppState,
        url: &str,
        secret: &str,
        delivery: &str,
        event: &str,
        body: &Value,
        limit: Duration,
    ) -> Result<Vec<u8>, String> {
        let bytes = serde_json::to_vec(body).map_err(|_| "encode".to_owned())?;
        let ts = st.clock.now_us() / 1_000_000;
        let headers = vec![
            ("X-Parla-Delivery".to_owned(), delivery.to_owned()),
            ("X-Parla-Event".to_owned(), event.to_owned()),
            ("X-Parla-Timestamp".to_owned(), ts.to_string()),
            (
                "X-Parla-Signature".to_owned(),
                sign_signature(secret, ts, &bytes),
            ),
        ];
        match fetcher(st).post_json(url, &headers, bytes, limit).await {
            Ok((status, answer)) if (200..300).contains(&status) => Ok(answer),
            Ok((status, _)) => Err(reason_of(&FetchError::Status(status))),
            Err(e) => Err(reason_of(&e)),
        }
    }

    pub async fn run(st: &Arc<AppState>, org: &Org, job: &store::Job) -> store::Result<()> {
        let id = job.payload["id"].as_str().unwrap_or_default().to_owned();
        let id2 = id.clone();
        let Some(d) = store::blocking(&org.storage, move |s| sql(s).pending_delivery(&id2)).await?
        else {
            return Ok(());
        };
        let (event, data) = if d.kind == "event" {
            let p = &d.payload;
            let row = EventRow {
                workspace: p["workspace"].as_str().unwrap_or_default().to_owned(),
                seq: p["seq"].as_u64().unwrap_or(0),
                conversation: p["conversation"].as_str().map(str::to_owned),
                audience: store::Audience::Workspace,
                kind: p["kind"].as_str().unwrap_or_default().to_owned(),
                payload: p["payload"].clone(),
                created: 0,
            };
            let (ws, bot, kind) = (row.workspace.clone(), d.sub.bot.clone(), row.kind.clone());
            let frames =
                store::blocking(&org.storage, move |s| s.frames(&ws, &bot, &[row])).await?;
            match frames.into_iter().next() {
                Some(f) => (kind, serde_json::to_value(&f).unwrap_or(Value::Null)),
                None => {
                    // The thing it was about is gone: nothing to send.
                    let id3 = id.clone();
                    st.commit(org, move |s| sql(s).delivery_attempt(&id3, None, false))
                        .await?;
                    return Ok(());
                }
            }
        } else {
            let data = d.payload["data"].clone();
            (data["type"].as_str().unwrap_or("event").to_owned(), data)
        };
        let ws = d.sub.workspace.clone();
        let body = json!({
            "id": d.id, "type": event, "workspace": ws,
            "time": st.clock.now_us() / 1_000_000, "data": data,
        });
        let sent = send(st, &d.sub.url, &d.sub.secret, &d.id, &event, &body).await;
        let (reason, last) = match &sent {
            Ok(_) => (None, false),
            Err(r) => (Some(r.clone()), job.attempts >= LAST_ATTEMPT),
        };
        let id3 = id.clone();
        let r = st
            .commit(org, move |s| {
                sql(s).delivery_attempt(&id3, reason.as_deref(), last)
            })
            .await?
            .value;
        match (sent, r) {
            (Err(_), Attempt::Retry) => Err(StoreError::Conflict("delivery failed".into())),
            _ => Ok(()),
        }
    }
}
