//! A deny-by-default sandbox for the extraction child, entered before the
//! file is parsed: on Linux, Landlock takes away every filesystem access and
//! the TCP bind and connect rights the running kernel knows about. It fails
//! open: on a kernel without Landlock (or with it switched off) the child
//! runs as before and the parent logs one warning. Elsewhere there is no
//! equivalent and the answer is always "unavailable".

/// How far the sandbox is in force.
pub const ENFORCED: &str = "enforced";
/// Some rights could not be handled by this kernel.
pub const PARTIAL: &str = "partial";
/// No sandbox: the child runs with its user's rights.
pub const UNAVAILABLE: &str = "unavailable";

/// Enters the sandbox for the rest of this process's life.
#[cfg(target_os = "linux")]
pub fn enter() -> &'static str {
    use landlock::{ABI, Access, AccessFs, AccessNet, Ruleset, RulesetAttr, RulesetStatus};
    // A newer kernel handles more; an older one handles what it knows.
    let abi = ABI::V4;
    let done = Ruleset::default()
        .handle_access(AccessFs::from_all(abi))
        .and_then(|r| r.handle_access(AccessNet::from_all(abi)))
        .and_then(|r| r.create())
        .and_then(landlock::RulesetCreated::restrict_self);
    match done.map(|s| s.ruleset) {
        Ok(RulesetStatus::FullyEnforced) => ENFORCED,
        Ok(RulesetStatus::PartiallyEnforced) => PARTIAL,
        Ok(RulesetStatus::NotEnforced) | Err(_) => UNAVAILABLE,
    }
}

#[cfg(not(target_os = "linux"))]
pub fn enter() -> &'static str {
    UNAVAILABLE
}
