//! Named scopes of bot tokens, integration clients and personal access tokens
//! (protocol 5.3 and 9.9.0): the vocabulary and the wire types of narrowing.

use serde::{Deserialize, Serialize};

/// The named scopes a token may carry, in the order they are stored and shown.
pub const NAMED: [&str; 26] = [
    "history_read",
    "channels_read",
    "channels_manage",
    "chat_write",
    "reactions_read",
    "reactions_write",
    "pins_read",
    "pins_write",
    "users_read",
    "users_email_read",
    "usergroups_read",
    "usergroups_write",
    "files_read",
    "files_write",
    "reminders_write",
    "emoji_read",
    "dnd_read",
    "commands",
    "subscriptions",
    "views_write",
    "workflow_steps",
    "lists_read",
    "lists_write",
    "documents_write",
    "emoji_write",
    "profile_write",
];

/// The reads stored with `admin`: every `*_read` scope except the one that
/// shows email addresses.
pub const READ_SET: [&str; 10] = [
    "history_read",
    "channels_read",
    "reactions_read",
    "pins_read",
    "users_read",
    "usergroups_read",
    "files_read",
    "emoji_read",
    "dnd_read",
    "lists_read",
];

/// The scopes a request may name: the named ones and `admin`.
pub fn known(s: &str) -> bool {
    NAMED.contains(&s) || s == "admin"
}

/// The requested scopes in their fixed order, duplicates gone; `admin` also
/// brings [`READ_SET`] and stays last. An unknown name is an error.
pub fn expand(requested: &[String]) -> Result<Vec<String>, String> {
    let mut have = [false; NAMED.len()];
    let mut admin = false;
    let set = |names: &[&str], have: &mut [bool; NAMED.len()]| {
        for n in names {
            if let Some(i) = NAMED.iter().position(|k| k == n) {
                have[i] = true;
            }
        }
    };
    for s in requested {
        match s.as_str() {
            "admin" => {
                admin = true;
                set(&READ_SET, &mut have);
            }
            other => match NAMED.iter().position(|k| *k == other) {
                Some(i) => have[i] = true,
                None => return Err(format!("unknown scope `{other}`")),
            },
        }
    }
    if !admin && !have.iter().any(|h| *h) {
        return Err("at least one scope is required".into());
    }
    let mut out: Vec<String> = NAMED
        .iter()
        .zip(have)
        .filter(|(_, h)| *h)
        .map(|(s, _)| (*s).to_owned())
        .collect();
    if admin {
        out.push("admin".into());
    }
    Ok(out)
}

/// [`expand`] for a stored or asked-for space separated string; unknown names
/// are an error.
pub fn expand_str(scope: &str) -> Result<Vec<String>, String> {
    let v: Vec<String> = scope.split_whitespace().map(str::to_owned).collect();
    expand(&v)
}

/// Whether a scope only reads (it does not let a token change anything).
pub fn is_read_only(s: &str) -> bool {
    s.ends_with("_read")
}

/// `PATCH /integrations/clients/{id}`: the scopes to keep; the client, its
/// installations and their tokens lose the others at once. Adding a scope is
/// `400`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchClient {
    pub scopes: Vec<String>,
}

/// One scope in plain words in each language the server speaks (the admin app
/// list's `scope_descriptions`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeText {
    pub en: String,
    pub es: String,
    pub ca: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn the_coarse_names_are_unknown() {
        for old in ["read", "write", "files", "chat"] {
            assert!(!known(old), "{old}");
            assert!(expand(&v(&[old])).is_err(), "{old}");
            assert!(expand_str(&format!("history_read {old}")).is_err(), "{old}");
        }
    }

    #[test]
    fn named_scopes_stand_alone_and_are_ordered_once() {
        assert_eq!(expand(&v(&["chat_write"])).unwrap(), v(&["chat_write"]));
        assert_eq!(
            expand(&v(&["pins_write", "history_read", "pins_write"])).unwrap(),
            v(&["history_read", "pins_write"])
        );
        assert!(expand(&v(&["nope"])).is_err());
        assert!(expand(&[]).is_err());
        assert_eq!(
            expand(&v(&["admin"])).unwrap().last().map(String::as_str),
            Some("admin")
        );
    }

    #[test]
    fn admin_brings_the_reads_but_not_email() {
        for s in READ_SET {
            assert!(NAMED.contains(&s), "{s}");
        }
        let a = expand(&v(&["admin"])).unwrap();
        assert_eq!(a.len(), READ_SET.len() + 1);
        assert!(!a.contains(&"users_email_read".to_owned()));
        assert_eq!(NAMED.len(), 26);
        assert!(known("chat_write") && known("admin") && !known("nope"));
    }

    #[test]
    fn narrowing_bodies_round_trip() {
        let p: PatchClient = serde_json::from_str(r#"{"scopes":["history_read"]}"#).unwrap();
        assert_eq!(p.scopes, v(&["history_read"]));
        let t: ScopeText = serde_json::from_str(r#"{"en":"a","es":"b","ca":"c"}"#).unwrap();
        assert_eq!(t.ca, "c");
    }
}
