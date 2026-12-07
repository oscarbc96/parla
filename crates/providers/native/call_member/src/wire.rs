//! The protocol's frames and bodies (P§9.5.3) as engine inputs and effects. The engine holds
//! bytes; the wire holds base64url strings (no padding), which are decoded and encoded here
//! and nowhere else. A frame that does not decode maps to nothing: the engine catches up from
//! the commits route when a commit is missing, and an undecodable key package never existed.

use base64ct::{Base64UrlUnpadded, Encoding};
use parla_call_crypto::SUITE_NAME;
use parla_protocol as p;

use crate::engine::{CommitsAfter, Input, OutgoingCommit, RosterDevice};

/// Base64url without padding, as the server writes it.
pub fn b64(bytes: &[u8]) -> String {
    Base64UrlUnpadded::encode_string(bytes)
}

/// Strict base64url without padding.
pub fn unb64(s: &str) -> Option<Vec<u8>> {
    Base64UrlUnpadded::decode_vec(s.trim()).ok()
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

/// The roster of a call object, as the engine takes it.
pub fn roster(call: &p::Call) -> Vec<RosterDevice> {
    call.roster
        .iter()
        .map(|r| RosterDevice {
            user: r.user.clone(),
            device: r.device.clone(),
            identity_key: r.identity_key.as_deref().and_then(unb64),
        })
        .collect()
}

/// The call's roster as an input.
pub fn roster_input(call: &p::Call) -> Input {
    Input::Roster(roster(call))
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
        _ => None,
    }
}

/// `POST /calls/{id}/e2ee/group`.
pub fn group_body(group_id: &[u8]) -> p::CallE2eeGroup {
    p::CallE2eeGroup {
        group_id: b64(group_id),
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
    Input::Commits(CommitsAfter::Commits(out))
}
