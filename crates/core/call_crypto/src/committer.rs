//! Who commits (design doc section 5.3) and the roster check (section 7.2), as pure
//! functions every device computes the same way from the same tree and roster.

use std::time::Duration;

use crate::identity::{Identity, RosterEntry, RosterLeaf};

/// A pending change not committed within this passes to the next device in order.
pub const FAILOVER: Duration = Duration::from_secs(3);
/// The committer waits this long after the first pending key package, to batch joins.
pub const BATCH_WAIT: Duration = Duration::from_millis(200);
/// An unknown device is removed after this (section 7.2).
pub const UNKNOWN_DEVICE_GRACE: Duration = Duration::from_secs(5);

/// The commit order: leaf indices of member devices (never guests) that are still on the
/// call's roster, lowest first.
pub fn order(leaves: &[(u32, Identity)], roster: &[Identity]) -> Vec<u32> {
    let mut out: Vec<u32> = leaves
        .iter()
        .filter(|(_, id)| !id.is_guest() && roster.contains(id))
        .map(|(leaf, _)| *leaf)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The committer: the first of [`order`].
pub fn committer(leaves: &[(u32, Identity)], roster: &[Identity]) -> Option<u32> {
    order(leaves, roster).first().copied()
}

/// Who should commit a change pending for `pending_for`: the first in `order`, then the
/// next after each [`FAILOVER`], wrapping around.
pub fn at(order: &[u32], pending_for: Duration) -> Option<u32> {
    if order.is_empty() {
        return None;
    }
    let step = (pending_for.as_millis() / FAILOVER.as_millis()) as usize;
    Some(order[step % order.len()])
}

/// The `(leaf, identity)` pairs of a roster of leaves, for [`order`].
pub fn leaves(roster: &[RosterLeaf]) -> Vec<(u32, Identity)> {
    roster
        .iter()
        .map(|l| (l.leaf, l.identity.clone()))
        .collect()
}

/// The result of comparing the group's leaves with the server's roster.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RosterCheck {
    /// Leaves whose identity and key are not on the roster: unknown devices, shown with a
    /// warning and removed by the committer.
    pub unknown: Vec<RosterLeaf>,
    /// Roster entries with no matching leaf: joining until their Welcome.
    pub joining: Vec<RosterEntry>,
}

/// Compares the leaves of the group with the call's roster as sets of `(identity, key)`
/// (section 7.2).
pub fn roster_check(group: &[RosterLeaf], roster: &[RosterEntry]) -> RosterCheck {
    let unknown = group
        .iter()
        .filter(|l| {
            !roster
                .iter()
                .any(|e| e.identity == l.identity && e.identity_key == l.signature_key)
        })
        .cloned()
        .collect();
    let joining = roster
        .iter()
        .filter(|e| {
            !group
                .iter()
                .any(|l| e.identity == l.identity && e.identity_key == l.signature_key)
        })
        .cloned()
        .collect();
    RosterCheck { unknown, joining }
}
