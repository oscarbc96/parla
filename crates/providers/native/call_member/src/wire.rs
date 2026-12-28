//! The protocol's frames and bodies (P§9.5.3) as engine inputs and effects. The engine holds
//! bytes; the wire holds base64url strings (no padding), which are decoded and encoded here
//! and nowhere else. A frame that does not decode maps to nothing: the engine catches up from
//! the commits route when a commit is missing, and an undecodable key package never existed.

use base64ct::{Base64UrlUnpadded, Encoding};
use call_crypto::SUITE_NAME;
use protocol as p;

use std::time::Duration;

use crate::engine::{
    CommitAnswer, CommitsAfter, GroupClaim, Input, OutgoingCommit, RequestFailure, RosterDevice,
};

/// Base64url without padding, as the server writes it.
pub fn b64(bytes: &[u8]) -> String {
    Base64UrlUnpadded::encode_string(bytes)
}

/// Strict base64url without padding.
pub fn unb64(s: &str) -> Option<Vec<u8>> {
    Base64UrlUnpadded::decode_vec(s).ok()
}

/// The group id of a join answer's `e2ee` object: `None` for a suite this build does not
/// speak or a group id that is not sixteen bytes. Never downgraded: the caller refuses the
/// call, it does not join it in the clear.
pub fn group_id(e2ee: &p::CallE2ee) -> Option<Vec<u8>> {
    if e2ee.suite != SUITE_NAME {
        return None;
    }
    unb64(&e2ee.group_id).filter(|g| g.len() == 16)
}

/// A call's roster entries, as the engine takes them.
pub fn roster_of(entries: &[p::CallRosterEntry]) -> Vec<RosterDevice> {
    entries
        .iter()
        .map(|r| RosterDevice {
            user: r.user.clone(),
            device: r.device.clone(),
            identity_key: r.identity_key.as_deref().and_then(unb64),
        })
        .collect()
}

/// The input an event socket frame makes, with the id of the call it is for. `None` for any
/// other frame and for one whose bytes do not decode.
pub fn input_of(frame: &p::Ephemeral) -> Option<(&str, Input)> {
    match frame {
        p::Ephemeral::CallE2eeKeyPackage {
            call,
            device,
            user,
            key_package,
            identity_key,
        } => Some((
            call,
            Input::KeyPackage {
                user: user.clone(),
                device: device.clone(),
                key_package: unb64(key_package)?,
                identity_key: identity_key.as_deref().and_then(unb64),
            },
        )),
        p::Ephemeral::CallE2eeCommit {
            call,
            epoch,
            commit,
        } => Some((
            call,
            Input::Commit {
                epoch: *epoch,
                commit: unb64(commit)?,
            },
        )),
        p::Ephemeral::CallE2eeWelcome {
            call,
            epoch,
            welcome,
        } => Some((
            call,
            Input::Welcome {
                epoch: *epoch,
                welcome: unb64(welcome)?,
            },
        )),
        p::Ephemeral::CallE2eeGroupReset { call, group_id } => Some((
            call,
            Input::GroupReset {
                group_id: unb64(group_id).filter(|g| g.len() == 16)?,
            },
        )),
        _ => None,
    }
}

/// `POST /calls/{id}/e2ee/group`; `replaces` names the group a reset claim replaces.
pub fn group_body(group_id: &[u8], replaces: Option<&[u8]>) -> p::CallE2eeGroup {
    p::CallE2eeGroup {
        group_id: b64(group_id),
        replaces: replaces.map(b64),
    }
}

/// `POST /calls/{id}/e2ee/key-packages`.
pub fn key_package_body(key_package: &[u8]) -> p::CallE2eeKeyPackage {
    p::CallE2eeKeyPackage {
        key_package: b64(key_package),
    }
}

/// `POST /calls/{id}/e2ee/commits`.
pub fn commit_body(c: &OutgoingCommit) -> p::CallE2eeCommit {
    p::CallE2eeCommit {
        epoch: c.epoch,
        commit: b64(&c.commit),
        welcome: c.welcome.as_deref().map(b64),
        welcome_to: c.welcome_to.clone(),
    }
}

/// The answer of `GET /calls/{id}/e2ee/commits?after={epoch}` as an input. A commit that
/// does not decode is taken as a gap: the engine joins again rather than skip it.
pub fn commits_input(page: &p::CallE2eeCommits) -> Input {
    let mut out = Vec::with_capacity(page.commits.len());
    for c in &page.commits {
        match unb64(&c.commit) {
            Some(bytes) => out.push((c.epoch, bytes)),
            None => return Input::Commits(CommitsAfter::Gone),
        }
    }
    // A page that names the group lets a device that missed a reset learn it; an id that
    // does not decode to sixteen bytes (an older server names none) is no id.
    match unb64(&page.group_id) {
        Some(group_id) if group_id.len() == 16 => Input::Commits(CommitsAfter::Page {
            group_id,
            commits: out,
        }),
        _ => Input::Commits(CommitsAfter::Commits(out)),
    }
}

/// The longest wait a `429` may ask for; the server's own is a second or a few.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

fn error_info(body: &[u8]) -> Option<p::ErrorInfo> {
    serde_json::from_slice::<p::ErrorBody>(body)
        .ok()
        .map(|b| b.error)
}

/// The epoch of a `409`'s `detail` (the group moved on, or another device created it);
/// `None` for the `409` of a call with no group yet.
fn conflict_epoch(body: &[u8]) -> Option<u64> {
    error_info(body)?.detail.get("epoch")?.as_u64()
}

/// How a refused request is told to the engine: `429` waits `detail.retry_after_s`;
/// `400`, `403`, `404`, `409` (no group), `410`, `413` and `422` are for good; a dropped
/// connection (`status` 0), `401` (the driver refreshes its token), `408` and `5xx` pass.
pub fn failure_of(status: u16, body: &[u8]) -> RequestFailure {
    match status {
        429 => {
            let secs = error_info(body)
                .and_then(|e| e.detail.get("retry_after_s").and_then(|v| v.as_f64()))
                .filter(|s| s.is_finite() && *s > 0.0)
                .unwrap_or(1.0);
            RequestFailure::RateLimited {
                retry_after: Duration::try_from_secs_f64(secs)
                    .unwrap_or(MAX_RETRY_AFTER)
                    .min(MAX_RETRY_AFTER),
            }
        }
        400 | 403 | 404 | 409 | 410 | 413 | 422 => RequestFailure::Permanent,
        _ => RequestFailure::Transient,
    }
}

/// The answer of `POST /e2ee/commits`: `204` accepted, `409` with `detail.epoch` a lost
/// race, anything else a failure.
pub fn commit_result(status: u16, body: &[u8]) -> Input {
    match status {
        204 => Input::CommitAnswer(CommitAnswer::Accepted),
        409 => match conflict_epoch(body) {
            Some(epoch) => Input::CommitAnswer(CommitAnswer::Moved { epoch }),
            None => Input::CommitFailed(RequestFailure::Permanent),
        },
        _ => Input::CommitFailed(failure_of(status, body)),
    }
}

/// The answer of `GET /e2ee/commits?after=`: `200` a page, `410` too old, anything else a
/// failure (a page that does not parse is a transient one).
pub fn fetch_result(status: u16, body: &[u8]) -> Input {
    match status {
        200 => match serde_json::from_slice::<p::CallE2eeCommits>(body) {
            Ok(page) => commits_input(&page),
            Err(_) => Input::FetchFailed(RequestFailure::Transient),
        },
        410 => Input::Commits(CommitsAfter::Gone),
        _ => Input::FetchFailed(failure_of(status, body)),
    }
}

/// The answer of `POST /e2ee/group`: `204` created (or already this device's), `409` with
/// `detail.epoch` another device has it, anything else a failure.
pub fn claim_result(status: u16, body: &[u8]) -> Input {
    match status {
        204 => Input::GroupClaimed(GroupClaim::Created),
        409 => match conflict_epoch(body) {
            Some(epoch) => Input::GroupClaimed(GroupClaim::Taken { epoch }),
            None => Input::ClaimFailed(RequestFailure::Permanent),
        },
        _ => Input::ClaimFailed(failure_of(status, body)),
    }
}

/// The answer of the attendee list as the host gathers it: `200` with a JSON array of every
/// attendee's user id, anything else a failure (a list that does not parse is a transient one).
pub fn audience_result(status: u16, body: &[u8]) -> Input {
    match status {
        200 => match serde_json::from_slice::<Vec<String>>(body) {
            Ok(users) => Input::Audience(users),
            Err(_) => Input::AudienceFailed(RequestFailure::Transient),
        },
        _ => Input::AudienceFailed(failure_of(status, body)),
    }
}

/// The answer of `POST /e2ee/key-packages`: nothing to tell on `202`, else a failure.
pub fn key_package_result(status: u16, body: &[u8]) -> Option<Input> {
    (status != 202).then(|| Input::KeyPackageFailed(failure_of(status, body)))
}
