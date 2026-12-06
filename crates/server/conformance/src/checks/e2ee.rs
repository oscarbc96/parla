//! The call key distribution of P§9.5.3 (`call_e2ee`): the device identity
//! key, the group and its roster, key packages, commits and welcomes. The
//! suite builds its MLS and SFrame objects by hand with opaque headers: the
//! server parses headers only.

use serde_json::{Value, json};

use crate::ctx::{Ctx, id_of};
use crate::{Fail, Res, chk, ensure};

pub fn reg(v: &mut Vec<crate::Check>) {
    chk!(
        v,
        "P9.5.3-e2ee-identity",
        Must,
        Some("call_e2ee"),
        1,
        "a device sets its call identity key once; the devices list shows it and a change is 409",
        identity
    );
    chk!(
        v,
        "P9.5.3-e2ee-group",
        Must,
        Some("call_e2ee"),
        2,
        "a join returns one group and epoch; the roster names the devices with their keys; a lost creation race is 409 with the epoch",
        group
    );
    chk!(
        v,
        "P9.5.3-e2ee-key-package",
        Must,
        Some("call_e2ee"),
        2,
        "a key package bound to the device reaches the other devices; another credential is 400",
        key_package
    );
    chk!(
        v,
        "P9.5.3-e2ee-commit",
        Must,
        Some("call_e2ee"),
        2,
        "a commit is ordered by epoch with a compare-and-set, reaches the group except its author, and comes back from memory",
        commit
    );
    chk!(
        v,
        "P9.5.3-e2ee-welcome",
        Must,
        Some("call_e2ee"),
        3,
        "a welcome reaches the devices it names and no other",
        welcome
    );
}

// ---------------------------------------------------------------- helpers

fn b64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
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

fn unb64(s: &str) -> Option<Vec<u8>> {
    let mut out = vec![];
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    (bits == 0 || acc == 0).then_some(out)
}

fn varint(n: usize) -> Vec<u8> {
    if n < 64 {
        vec![n as u8]
    } else if n < 16_384 {
        vec![0x40 | (n >> 8) as u8, n as u8]
    } else {
        vec![
            0x80 | (n >> 24) as u8,
            (n >> 16) as u8,
            (n >> 8) as u8,
            n as u8,
        ]
    }
}

fn vector(b: &[u8]) -> Vec<u8> {
    let mut v = varint(b.len());
    v.extend_from_slice(b);
    v
}

/// An MLSMessage with a private commit (RFC 9420 section 6.3).
fn mls_commit(group: &[u8], epoch: u64) -> Vec<u8> {
    let mut v = vec![0, 1, 0, 2];
    v.extend(vector(group));
    v.extend(epoch.to_be_bytes());
    v.push(3);
    v.extend(varint(0));
    v.extend(varint(0));
    v.extend(vector(&[0u8; 16]));
    v
}

/// A KeyPackage in an MLSMessage (RFC 9420 sections 6, 10 and 7.2) with a
/// basic credential, as clients send it. The framing is exact; the keys and
/// signatures are filler, which the server never checks.
fn kp_bytes(identity: &str, signature_key: &[u8]) -> Vec<u8> {
    // MLSMessage version mls10, wire format mls_key_package; KeyPackage
    // version mls10, cipher suite 0x0001.
    let mut v = vec![0, 1, 0, 5, 0, 1, 0, 1];
    v.extend(vector(&[1u8; 32])); // init_key
    v.extend(vector(&[2u8; 32])); // leaf encryption_key
    v.extend(vector(signature_key)); // leaf signature_key
    v.extend(1u16.to_be_bytes()); // CredentialType basic, a uint16
    v.extend(vector(identity.as_bytes()));
    // Capabilities: versions, cipher_suites, extensions, proposals,
    // credentials (uint16 lists).
    v.extend(vector(&[0, 1]));
    v.extend(vector(&[0, 1]));
    v.extend(varint(0));
    v.extend(varint(0));
    v.extend(vector(&[0, 1]));
    v.push(1); // leaf_node_source key_package
    v.extend(0u64.to_be_bytes()); // lifetime.not_before
    v.extend(u64::MAX.to_be_bytes()); // lifetime.not_after
    v.extend(varint(0)); // leaf extensions
    v.extend(vector(&[3u8; 64])); // leaf signature
    v.extend(varint(0)); // key package extensions
    v.extend(vector(&[3u8; 64])); // key package signature
    v
}

/// Ensures the device of `u` has a call identity key and returns it. A
/// second run of the suite finds the key set and uses it unchanged.
async fn identity_of(c: &Ctx, u: usize) -> Result<String, Fail> {
    let current = |page: &Value| {
        page["items"]
            .as_array()
            .and_then(|a| a.iter().find(|d| d["current"] == true))
            .and_then(|d| d["call_identity"].as_str().map(str::to_owned))
    };
    let page = c.get(u, "/v1/devices").await?.ok(200)?;
    if let Some(k) = current(&page) {
        return Ok(k);
    }
    // A development token has no device row until its key is set.
    let key = b64(&[u as u8 + 1; 32]);
    c.put(
        u,
        "/v1/devices/current/call-identity",
        json!({ "public_key": key }),
    )
    .await?
    .ok(204)?;
    Ok(key)
}

fn e2ee_body() -> Value {
    json!({ "suite": "mls1-0x0001+sframe-0x0004", "create": true })
}

/// Starts a call with a group and returns `(call id, join.e2ee, start answer)`.
async fn start(c: &Ctx, conv: &str) -> Result<(String, Value, Value), Fail> {
    let j = c
        .post(
            0,
            &c.w(&format!("/conversations/{conv}/calls")),
            json!({ "e2ee": e2ee_body() }),
        )
        .await?
        .ok(201)?;
    let e = j["join"]["e2ee"].clone();
    ensure!(e["suite"] == "mls1-0x0001+sframe-0x0004", "suite {e}");
    ensure!(
        e["group_id"]
            .as_str()
            .and_then(unb64)
            .is_some_and(|g| g.len() == 16),
        "group id {e}"
    );
    ensure!(e["epoch"].as_u64() == Some(0), "epoch {e}");
    Ok((id_of(&j["call"]), e, j))
}

async fn join(c: &Ctx, u: usize, call: &str) -> Result<Value, Fail> {
    c.post(
        u,
        &c.w(&format!("/calls/{call}/join")),
        json!({ "e2ee": e2ee_body() }),
    )
    .await?
    .ok(200)
}

// ------------------------------------------------------------------ checks

async fn identity(c: &Ctx) -> Res {
    let key = identity_of(c, 0).await?;
    let p = "/v1/devices/current/call-identity";
    c.put(0, p, json!({ "public_key": key.clone() }))
        .await?
        .ok(204)?;
    let page = c.get(0, "/v1/devices").await?.ok(200)?;
    let current = page["items"]
        .as_array()
        .and_then(|a| a.iter().find(|d| d["current"] == true))
        .ok_or_else(|| Fail::Fail("no current device".into()))?;
    ensure!(current["call_identity"] == key.as_str(), "{current}");
    c.put(0, p, json!({ "public_key": b64(&[9u8; 32]) }))
        .await?
        .err(409, "conflict")?;
    for bad in [b64(&[1u8; 31]), b64(&[1u8; 33]), "AAAA".into()] {
        let r = c.put(0, p, json!({ "public_key": bad })).await?;
        ensure!(
            r.status == 400 && r.json()["error"]["detail"]["field"] == "public_key",
            "{bad}: {} {}",
            r.status,
            r.text()
        );
    }
    Ok(())
}

async fn group(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let ka = identity_of(c, 0).await?;
    identity_of(c, 1).await?;
    let (call, e, started) = start(c, &conv).await?;
    let roster = started["call"]["roster"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    ensure!(roster.len() == 1, "roster {roster:?}");
    ensure!(
        roster[0]["user"] == c.uid(0) && roster[0]["identity_key"] == ka.as_str(),
        "roster {roster:?}"
    );
    let joined = join(c, 1, &call).await?;
    ensure!(
        joined["join"]["e2ee"]["group_id"] == e["group_id"],
        "one group per call: {joined}"
    );
    let roster = joined["call"]["roster"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    ensure!(roster.len() == 2, "roster {roster:?}");
    ensure!(
        roster.iter().any(|r| r["user"] == c.uid(1)),
        "roster {roster:?}"
    );

    let p = c.w(&format!("/calls/{call}/e2ee/group"));
    c.post(0, &p, json!({ "group_id": e["group_id"] }))
        .await?
        .ok(204)?;
    let r = c.post(1, &p, json!({ "group_id": e["group_id"] })).await?;
    let j = r.err(409, "conflict")?;
    ensure!(j["error"]["detail"]["epoch"] == 0, "{j}");
    // A suite this server does not take is refused, not downgraded.
    let r = c
        .post(
            1,
            &c.w(&format!("/calls/{call}/join")),
            json!({ "e2ee": { "suite": "mls9-0xffff" } }),
        )
        .await?;
    ensure!(
        r.status == 400 && r.json()["error"]["detail"]["field"] == "suite",
        "unknown suite: {} {}",
        r.status,
        r.text()
    );
    c.post(0, &c.w(&format!("/calls/{call}/leave")), json!({}))
        .await?
        .ok(204)?;
    Ok(())
}

async fn key_package(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    identity_of(c, 0).await?;
    let kb = identity_of(c, 1).await?;
    let (call, _, _) = start(c, &conv).await?;
    join(c, 1, &call).await?;
    let credential = format!("{}/{}", c.uid(1), c.users[1].device_id);
    let kp = kp_bytes(&credential, &unb64(&kb).unwrap_or_default());

    let mut a = c.live(0).await?;
    c.post(
        1,
        &c.w(&format!("/calls/{call}/e2ee/key-packages")),
        json!({ "key_package": b64(&kp) }),
    )
    .await?
    .ok(202)?;
    let f = a
        .wait_ty("call_e2ee_key_package", |f| f["call"] == call.as_str())
        .await?;
    ensure!(
        f["user"] == c.uid(1)
            && f["device"] == c.users[1].device_id.as_str()
            && f["key_package"] == b64(&kp),
        "frame {f}"
    );
    ensure!(f.get("seq").is_none(), "an ephemeral frame has no seq: {f}");
    // The credential must be this device's.
    let wrong = kp_bytes(
        &format!("{}/{}", c.uid(0), c.users[1].device_id),
        &unb64(&kb).unwrap_or_default(),
    );
    let r = c
        .post(
            1,
            &c.w(&format!("/calls/{call}/e2ee/key-packages")),
            json!({ "key_package": b64(&wrong) }),
        )
        .await?;
    ensure!(
        r.status == 400 && r.json()["error"]["detail"]["field"] == "key_package",
        "another credential: {} {}",
        r.status,
        r.text()
    );
    c.post(0, &c.w(&format!("/calls/{call}/leave")), json!({}))
        .await?
        .ok(204)?;
    Ok(())
}

async fn commit(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    identity_of(c, 0).await?;
    identity_of(c, 1).await?;
    let (call, e, _) = start(c, &conv).await?;
    let joined = join(c, 1, &call).await?;
    let group = unb64(e["group_id"].as_str().unwrap_or_default()).unwrap_or_default();
    let path = c.w(&format!("/calls/{call}/e2ee/commits"));
    let first = mls_commit(&group, 0);

    let mut b = c.live(1).await?;
    c.post(0, &path, json!({ "epoch": 0, "commit": b64(&first) }))
        .await?
        .ok(204)?;
    let f = b
        .wait_ty("call_e2ee_commit", |f| f["call"] == call.as_str())
        .await?;
    ensure!(
        f["epoch"] == 0 && f["commit"] == b64(&first) && f.get("seq").is_none(),
        "frame {f}"
    );
    // A second commit for the same epoch loses the compare-and-set.
    let r = c
        .post(0, &path, json!({ "epoch": 0, "commit": b64(&first) }))
        .await?;
    let j = r.err(409, "conflict")?;
    ensure!(j["error"]["detail"]["epoch"] == 1, "{j}");
    // The accepted commit comes back from memory, for the epoch it was made
    // in and later.
    let page = c.get(1, &format!("{path}?after=0")).await?.ok(200)?;
    let entries = page["commits"].as_array().cloned().unwrap_or_default();
    ensure!(
        entries.len() == 1 && entries[0]["epoch"] == 0 && entries[0]["commit"] == b64(&first),
        "page {page}"
    );
    let page = c.get(1, &format!("{path}?after=1")).await?.ok(200)?;
    ensure!(
        page["commits"].as_array().is_some_and(Vec::is_empty),
        "{page}"
    );
    // The header decides what a commit is.
    let mut proposal = mls_commit(&group, 1);
    let content = 4 + vector(&group).len() + 8; // version, wire, group, epoch
    proposal[content] = 2;
    let r = c
        .post(0, &path, json!({ "epoch": 1, "commit": b64(&proposal) }))
        .await?;
    ensure!(
        r.status == 400 && r.json()["error"]["detail"]["field"] == "commit",
        "a proposal is not a commit: {} {}",
        r.status,
        r.text()
    );
    let _ = joined;
    c.post(0, &c.w(&format!("/calls/{call}/leave")), json!({}))
        .await?
        .ok(204)?;
    Ok(())
}

async fn welcome(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1, 2]).await?;
    identity_of(c, 0).await?;
    identity_of(c, 1).await?;
    identity_of(c, 2).await?;
    let (call, e, _) = start(c, &conv).await?;
    join(c, 1, &call).await?;
    join(c, 2, &call).await?;
    let group = unb64(e["group_id"].as_str().unwrap_or_default()).unwrap_or_default();
    let path = c.w(&format!("/calls/{call}/e2ee/commits"));
    let mut b = c.live(1).await?;
    let mut other = c.live(2).await?;
    let welcome = vec![5u8; 64];
    c.post(
        0,
        &path,
        json!({
            "epoch": 0,
            "commit": b64(&mls_commit(&group, 0)),
            "welcome": b64(&welcome),
            "welcome_to": [c.users[1].device_id.clone()],
        }),
    )
    .await?
    .ok(204)?;
    let f = b
        .wait_ty("call_e2ee_welcome", |f| f["call"] == call.as_str())
        .await?;
    ensure!(
        f["epoch"] == 0 && f["welcome"] == b64(&welcome),
        "frame {f}"
    );
    let seen = other.drain().await;
    ensure!(
        !seen.iter().any(|f| f["type"] == "call_e2ee_welcome"),
        "a device not named got a welcome: {seen:?}"
    );
    c.post(0, &c.w(&format!("/calls/{call}/leave")), json!({}))
        .await?
        .ok(204)?;
    Ok(())
}
