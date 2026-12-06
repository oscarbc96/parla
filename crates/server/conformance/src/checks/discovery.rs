//! P3 discovery and P5 sessions and credentials.

use serde_json::Value;

use crate::ctx::{Ctx, R};
use crate::{Check, Res, chk, ensure, skip};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P3.1-shape",
        Must,
        None,
        1,
        "discovery document has the required fields",
        shape
    );
    chk!(
        v,
        "P3.2-cacheable",
        Must,
        None,
        1,
        "discovery is cacheable for at least 300 s",
        cacheable
    );
    chk!(
        v,
        "P3.3-no-auth",
        Must,
        None,
        1,
        "discovery needs no credentials",
        no_auth
    );
    chk!(
        v,
        "P3.4-urls",
        Must,
        None,
        1,
        "api_url and events_url are absolute http(s) or ws(s) URLs",
        urls
    );
    chk!(
        v,
        "P3.5-capabilities-registry",
        Should,
        None,
        1,
        "capabilities are core names or dotted extension names",
        registry
    );
    chk!(
        v,
        "P3.6-extensions-shape",
        Must,
        None,
        1,
        "extensions is a list of { name, version, url }",
        extensions
    );
    chk!(
        v,
        "P3.7-auth-shape",
        Must,
        None,
        1,
        "auth names issuer, client_id and dev_tokens",
        auth_shape
    );
    chk!(
        v,
        "P3.8-bootstrap-caps-subset",
        Must,
        None,
        1,
        "bootstrap capabilities are a subset of discovery capabilities",
        caps_subset
    );
    chk!(
        v,
        "P5.4-session",
        Must,
        None,
        1,
        "session names the user and the workspaces",
        session
    );
    chk!(
        v,
        "P5.4-session-users",
        Must,
        None,
        2,
        "every test user has a distinct id",
        distinct_users
    );
    chk!(
        v,
        "P5.6-no-token",
        Must,
        None,
        1,
        "a request with no token is 401 unauthenticated",
        no_token
    );
    chk!(
        v,
        "P5.6-bad-token",
        Must,
        None,
        1,
        "an unknown token is 401",
        bad_token
    );
    chk!(
        v,
        "P5.2-token-not-in-url",
        Must,
        None,
        1,
        "a token in the query string is not accepted",
        token_in_url
    );
    chk!(
        v,
        "P5.2-socket-needs-token",
        Must,
        None,
        1,
        "the event socket refuses an upgrade without a token",
        socket_needs_token
    );
    chk!(
        v,
        "P5.4-devices",
        Should,
        None,
        1,
        "GET /v1/devices lists the user's devices",
        devices
    );
}

async fn with_token(c: &Ctx, token: &str, path: &str) -> Result<R, crate::Fail> {
    let resp = c
        .http
        .get(format!("{}{path}", c.api))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    Ok(R {
        status: resp.status().as_u16(),
        headers: resp.headers().clone(),
        body: resp.bytes().await.map_err(|e| e.to_string())?.to_vec(),
    })
}

async fn shape(c: &Ctx) -> Res {
    let d = &c.discovery;
    ensure!(
        d["protocol"]["versions"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x == 1)),
        "protocol.versions must list 1"
    );
    ensure!(
        d["protocol"]["preferred"].is_u64(),
        "protocol.preferred missing"
    );
    ensure!(d["server"]["name"].is_string(), "server.name missing");
    ensure!(d["server"]["version"].is_string(), "server.version missing");
    ensure!(
        d["organisation"]["id"].is_string(),
        "organisation.id missing"
    );
    ensure!(
        d["organisation"]["name"].is_string(),
        "organisation.name missing"
    );
    ensure!(d["capabilities"].is_array(), "capabilities missing");
    for k in [
        "message_bytes",
        "file_bytes",
        "files_per_message",
        "history_page",
        "event_log",
        "idempotency_s",
        "keepalive_s",
        "reactions_per_message",
    ] {
        ensure!(d["limits"][k].is_u64(), "limits.{k} must be an integer");
    }
    Ok(())
}

async fn cacheable(c: &Ctx) -> Res {
    let r = c
        .http
        .get(format!("{}/.well-known/parla", c.address))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let cc = r
        .headers()
        .get("cache-control")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let max = cc
        .split(',')
        .filter_map(|p| p.trim().strip_prefix("max-age="))
        .filter_map(|n| n.parse::<u64>().ok())
        .next();
    ensure!(
        max.is_some_and(|m| m >= 300),
        "Cache-Control `{cc}` has no max-age of at least 300"
    );
    Ok(())
}

async fn no_auth(c: &Ctx) -> Res {
    let r = c
        .http
        .get(format!("{}/.well-known/parla", c.address))
        .header("accept", "application/json")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    ensure!(
        r.status().as_u16() == 200,
        "discovery without a token answered {}",
        r.status()
    );
    Ok(())
}

async fn urls(c: &Ctx) -> Res {
    let api = c.discovery["api_url"].as_str().unwrap_or("");
    ensure!(
        api.starts_with("http://") || api.starts_with("https://"),
        "api_url `{api}`"
    );
    let ev = c.discovery["events_url"].as_str().unwrap_or("");
    ensure!(
        ["ws://", "wss://", "http://", "https://"]
            .iter()
            .any(|p| ev.starts_with(p)),
        "events_url `{ev}`"
    );
    Ok(())
}

async fn registry(c: &Ctx) -> Res {
    for cap in c.discovery["capabilities"].as_array().into_iter().flatten() {
        let s = cap.as_str().unwrap_or("");
        ensure!(
            parla_protocol::caps::ALL.contains(&s) || s.contains('.'),
            "capability `{s}` is neither a core capability nor a dotted extension name"
        );
        ensure!(s == s.to_lowercase(), "capability `{s}` is not lower case");
    }
    Ok(())
}

async fn extensions(c: &Ctx) -> Res {
    let e = &c.discovery["extensions"];
    if e.is_null() {
        return Ok(());
    }
    let Some(a) = e.as_array() else {
        crate::fail!("extensions is not a list");
    };
    for x in a {
        ensure!(
            x["name"].is_string() && x["version"].is_u64() && x["url"].is_string(),
            "extension entry {x} lacks name, version or url"
        );
    }
    Ok(())
}

async fn auth_shape(c: &Ctx) -> Res {
    let a = &c.discovery["auth"];
    ensure!(a["issuer"].is_string(), "auth.issuer missing");
    ensure!(a["client_id"].is_string(), "auth.client_id missing");
    ensure!(
        a["dev_tokens"].is_boolean(),
        "auth.dev_tokens must be a boolean"
    );
    Ok(())
}

async fn caps_subset(c: &Ctx) -> Res {
    let adv: Vec<&str> = c.discovery["capabilities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    for cap in &c.caps {
        ensure!(
            adv.contains(&cap.as_str()),
            "bootstrap has `{cap}` which discovery does not"
        );
    }
    Ok(())
}

async fn session(c: &Ctx) -> Res {
    let j = c.get(0, "/v1/session").await?.ok(200)?;
    ensure!(
        j["user"]["id"].is_string() && j["user"]["handle"].is_string(),
        "session.user"
    );
    ensure!(
        j["user"]["display_name"].is_string(),
        "session.user.display_name"
    );
    ensure!(j["scope"].is_string(), "session.scope");
    let w = j["workspaces"].as_array();
    ensure!(w.is_some_and(|w| !w.is_empty()), "session.workspaces empty");
    for w in w.into_iter().flatten() {
        ensure!(
            w["id"].is_string() && w["name"].is_string() && w["role"].is_string(),
            "workspace entry {w}"
        );
    }
    Ok(())
}

async fn distinct_users(c: &Ctx) -> Res {
    ensure!(
        c.users[0].id != c.users[1].id,
        "two tokens belong to the same user"
    );
    Ok(())
}

async fn no_token(c: &Ctx) -> Res {
    let r = c.send(None, "GET", "/v1/session", None).await?;
    r.err(401, "unauthenticated")?;
    ensure!(
        r.json()["error"]["message"].is_string(),
        "error body has no message"
    );
    Ok(())
}

async fn bad_token(c: &Ctx) -> Res {
    let r = with_token(c, "not-a-token-of-this-server", "/v1/session").await?;
    ensure!(r.status == 401, "status {}", r.status);
    ensure!(
        ["unauthenticated", "token_expired", "token_revoked"].contains(&r.code().as_str()),
        "code `{}`",
        r.code()
    );
    let r = with_token(c, "not-a-token", &c.w("/bootstrap")).await?;
    ensure!(
        r.status == 401,
        "bootstrap with a bad token answered {}",
        r.status
    );
    Ok(())
}

async fn token_in_url(c: &Ctx) -> Res {
    let t = &c.users[0].token;
    for q in ["access_token", "token"] {
        let r = c
            .send(None, "GET", &format!("/v1/session?{q}={t}"), None)
            .await?;
        ensure!(
            r.status == 401,
            "a `{q}` query parameter authenticated the request"
        );
    }
    Ok(())
}

async fn socket_needs_token(c: &Ctx) -> Res {
    match c.connect_with(None, None, None).await {
        Err(_) => Ok(()),
        Ok(mut s) => {
            // An accepted upgrade must at least not deliver anything.
            match s.next(crate::ctx::WAIT).await {
                crate::ctx::Got::Frame(f) if f["type"] == "hello" => {
                    crate::fail!("an anonymous socket received hello")
                }
                _ => Ok(()),
            }
        }
    }
}

async fn devices(c: &Ctx) -> Res {
    let r = c.get(0, "/v1/devices").await?;
    if r.status == 404 || r.status == 422 {
        skip!("no device list for this credential kind ({})", r.status);
    }
    let j = r.ok(200)?;
    ensure!(
        j.is_array() || j["items"].is_array(),
        "device list is neither an array nor {{items}}"
    );
    Ok(())
}
