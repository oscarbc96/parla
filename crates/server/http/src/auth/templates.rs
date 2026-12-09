//! The plain-text messages the server sends, in the recipient's language
//! (`crate::lang`). One place, so wording, tone and header safety are
//! reviewed together. Every subject is one line of text
//! with no variable parts; user-influenced values only ever appear in
//! bodies, and the SMTP mailer refuses control characters in headers anyway.

use crate::lang::{Lang, plain};
use crate::store::Digest;

/// A rendered message: the pieces of [`super::Mail`] without a recipient.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rendered {
    pub subject: String,
    pub body: String,
}

impl Rendered {
    /// Addresses the message.
    pub fn to(self, to: impl Into<String>) -> super::Mail {
        super::Mail {
            to: to.into(),
            subject: self.subject,
            body: self.body,
        }
    }
}

fn one_line(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// A message with no variable parts in its subject.
fn msg(l: Lang, key: &str, vars: &[(&str, &str)]) -> Rendered {
    Rendered {
        subject: plain(l, &format!("m.{key}.subject"), &[]),
        body: plain(l, &format!("m.{key}.body"), vars),
    }
}

/// An invitation to join, with the link to accept it.
pub fn invite(l: Lang, url: &str) -> Rendered {
    msg(l, "invite", &[("url", url)])
}

/// An invitation to join that carries the inviter's personal note.
pub fn invite_with_note(l: Lang, url: &str, note: &str) -> Rendered {
    msg(l, "invite_note", &[("url", url), ("note", note)])
}

/// The code that proves an address at sign-up.
pub fn verification_code(l: Lang, code: &str) -> Rendered {
    msg(l, "verify", &[("code", code)])
}

/// The code that signs in without a password.
pub fn signin_code(l: Lang, code: &str) -> Rendered {
    msg(l, "signin", &[("code", code)])
}

/// The code that confirms a new address for an account.
pub fn email_change_code(l: Lang, code: &str) -> Rendered {
    msg(l, "email_change", &[("code", code)])
}

/// The code that confirms the address a member asked to use.
pub fn email_change_self_code(l: Lang, code: &str) -> Rendered {
    msg(l, "email_change_self", &[("code", code)])
}

/// Tells the old address that the account's address is being changed.
pub fn email_change_notice(l: Lang) -> Rendered {
    msg(l, "email_notice", &[])
}

/// Tells a member that an administrator removed their second factor.
pub fn second_factor_reset_notice(l: Lang) -> Rendered {
    msg(l, "second_reset", &[])
}

/// The link that sets a new password.
pub fn password_reset(l: Lang, url: &str) -> Rendered {
    msg(l, "reset", &[("url", url)])
}

/// Tells a member that a passkey was added to their account.
pub fn passkey_added(l: Lang, name: &str) -> Rendered {
    msg(l, "passkey", &[("name", &one_line(name))])
}

fn counted(l: Lang, kind: &str, n: u32) -> String {
    let which = if n == 1 { "one" } else { "many" };
    plain(
        l,
        &format!("m.digest.{kind}.{which}"),
        &[("n", &n.to_string())],
    )
}

/// The missed-activity digest: conversation names and counts; message text
/// only when the digest carries it.
pub fn digest(l: Lang, d: &Digest, public_url: &str) -> Rendered {
    let mut body = plain(l, "m.digest.intro", &[]);
    for line in &d.lines {
        let mut parts = vec![];
        if line.mentions > 0 {
            parts.push(counted(l, "mention", line.mentions));
        }
        if line.directs > 0 {
            parts.push(counted(l, "direct", line.directs));
        }
        if line.list_items > 0 {
            parts.push(counted(l, "list", line.list_items));
        }
        body.push_str(&format!("{}: {}\n", one_line(&line.name), parts.join(", ")));
        for t in &line.texts {
            body.push_str(&format!("  - {t}\n"));
        }
    }
    body.push_str(&plain(l, "m.digest.outro", &[]));
    if let Some(t) = &d.token {
        body.push_str(&plain(
            l,
            "m.digest.unsub",
            &[("url", &format!("{public_url}/v1/unsubscribe/{t}"))],
        ));
    }
    Rendered {
        subject: plain(l, "m.digest.subject", &[]),
        body,
    }
}

/// An export is ready; the link works once, for `minutes` minutes.
pub fn export_ready(l: Lang, url: &str, minutes: u64) -> Rendered {
    msg(
        l,
        "export",
        &[("url", url), ("minutes", &minutes.to_string())],
    )
}

/// The message `admin test-mail` sends.
pub fn test_message(l: Lang) -> Rendered {
    msg(l, "test", &[])
}
