//! Push delivery (protocol 9.60.3): the built-in relay sender and the job
//! that sends one notification to one device.

use std::sync::Arc;
use std::time::Duration;

use hmac::{Hmac, KeyInit, Mac};
use parla_server_ext::{BoxFuture, OrgContext, PushError, PushOutcome, PushRequest, PushSender};
use serde_json::{Value, json};
use sha2::Sha256;

use crate::auth::tokens::hex;
use crate::previews::fetch::Fetcher;
use crate::state::AppState;
use crate::store::{self, Storage, sql};

/// Where the relay is and the key its requests are signed with.
#[derive(Clone)]
pub struct PushConfig {
    /// HTTPS address of the operator's relay.
    pub relay_url: String,
    pub relay_key: String,
}

impl std::fmt::Debug for PushConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PushConfig")
            .field("relay_url", &self.relay_url)
            .field("relay_key", &"<redacted>")
            .finish()
    }
}

/// How long one request to the relay may take.
const ATTEMPT_LIMIT: Duration = Duration::from_secs(10);

/// The built-in sender: POSTs a signed payload to the operator's relay.
pub struct RelaySender {
    url: String,
    key: String,
    fetcher: Fetcher,
    clock: Arc<dyn store::Clock>,
}

impl RelaySender {
    pub fn new(cfg: &PushConfig, fetcher: Fetcher, clock: Arc<dyn store::Clock>) -> Self {
        Self {
            url: cfg.relay_url.clone(),
            key: cfg.relay_key.clone(),
            fetcher,
            clock,
        }
    }
}

/// The `X-Parla-Signature` value: hex HMAC-SHA-256 of `timestamp "." body`.
pub fn relay_signature(key: &str, ts: u64, body: &[u8]) -> String {
    let mut m = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("any key length");
    m.update(format!("{ts}.").as_bytes());
    m.update(body);
    hex(&m.finalize().into_bytes())
}

impl PushSender for RelaySender {
    fn enabled(&self) -> bool {
        true
    }

    fn send<'a>(&'a self, req: &'a PushRequest) -> BoxFuture<'a, Result<PushOutcome, PushError>> {
        Box::pin(async move {
            let body = json!({
                "platform": req.platform, "app_id": req.app_id, "token": req.token,
                "locale": req.locale,
                "payload": serde_json::from_str::<Value>(&req.payload).unwrap_or(Value::Null),
            });
            let bytes =
                serde_json::to_vec(&body).map_err(|_| PushError::Failed("encode".into()))?;
            let ts = self.clock.now_us() / 1_000_000;
            let headers = vec![
                ("X-Parla-Timestamp".to_owned(), ts.to_string()),
                (
                    "X-Parla-Signature".to_owned(),
                    relay_signature(&self.key, ts, &bytes),
                ),
            ];
            match self
                .fetcher
                .post_json(&self.url, &headers, bytes, ATTEMPT_LIMIT)
                .await
            {
                Ok((410, _)) => Ok(PushOutcome::InvalidToken),
                Ok((s, answer)) if (200..300).contains(&s) => {
                    let invalid = serde_json::from_slice::<Value>(&answer)
                        .map(|v| v["invalid_token"] == true)
                        .unwrap_or(false);
                    Ok(if invalid {
                        PushOutcome::InvalidToken
                    } else {
                        PushOutcome::Sent
                    })
                }
                Ok((s, _)) => Err(PushError::Failed(format!("status_{s}"))),
                Err(e) => Err(PushError::Failed(crate::automation::deliver::reason_of(&e))),
            }
        })
    }
}

/// The fetcher of pushes: the same guarded rules as event deliveries.
pub fn fetcher(config: &crate::config::Config, own: crate::previews::fetch::OwnHosts) -> Fetcher {
    use crate::previews::fetch::FetchConfig;
    let d = &config.deliveries;
    Fetcher::new(FetchConfig {
        allow_hosts: d.allow_hosts.clone(),
        allow_ports: d.allow_ports.clone(),
        own_hosts_live: Some(own),
        max_redirects: 0,
        https_only: !d.allow_http,
        user_agent: format!("ParlaServer/{} (push)", env!("CARGO_PKG_VERSION")),
        ..FetchConfig::default()
    })
}

type Org = OrgContext<dyn Storage>;

/// The job handler. An error makes the scheduler retry with growing delay.
/// A push waits while the person is active on a desktop (see
/// [`store::PushGate`]): the job moves to the time they would have been idle
/// for their chosen minutes, and sends only if they were not active since.
pub async fn run(st: &Arc<AppState>, org: &Org, job: &store::Job) -> store::Result<()> {
    let payload = &job.payload;
    let sender = st.features.push();
    if !sender.enabled() {
        return Ok(());
    }
    let (ws, user) = (
        payload["ws"].as_str().unwrap_or_default().to_owned(),
        payload["user"].as_str().unwrap_or_default().to_owned(),
    );
    let live = st.fanout.live_devices(
        &crate::realtime::WsKey {
            org: org.org_id.clone(),
            ws,
        },
        &user,
    );
    let p = payload.clone();
    match store::blocking(&org.storage, move |s| sql(s).push_gate(&p, &live)).await? {
        store::PushGate::Skip => return Ok(()),
        store::PushGate::Hold { until, since } => {
            let (id, claim) = (job.id.clone(), job.claim.clone());
            // This organisation's sockets report their next `active` whatever
            // their write window.
            store::bump_hold_epoch(&org.org_id);
            return store::blocking(&org.storage, move |s| {
                sql(s).hold_push(&id, &claim, until, since)
            })
            .await
            .map(|_| ());
        }
        store::PushGate::Send => {}
    }
    let p = payload.clone();
    let Some(plan) = store::blocking(&org.storage, move |s| sql(s).push_plan(&p)).await? else {
        return Ok(());
    };
    let req = PushRequest {
        platform: plan.platform.clone(),
        app_id: plan.app_id.clone(),
        token: plan.token.clone(),
        locale: plan.locale.clone(),
        payload: plan.payload.to_string(),
    };
    match sender.send(&req).await {
        Ok(PushOutcome::Sent) => Ok(()),
        Ok(PushOutcome::InvalidToken) => {
            let id = plan.device;
            st.commit(org, move |s| sql(s).drop_push_device(&id))
                .await?;
            Ok(())
        }
        Err(PushError::Unavailable) => Ok(()),
        Err(PushError::Failed(why)) => Err(store::StoreError::Internal(format!("push {why}"))),
    }
}
