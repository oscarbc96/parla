//! Secret, identifier and file-host patterns of the Slack web client.

use regex::Regex;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("static pattern compiles")
}

/// Bot, user, cookie and app-level tokens (`xoxc-`, `xoxd-`, `xoxp-`, `xapp-`, ...).
/// A raw cookie may carry `/`, `+`, `=` and JSON escapes (`\/`), so those are part of the token.
/// The `[A-Za-z0-9]` after the dash keeps prose such as `xoxc-...` from matching.
pub fn tokens() -> Vec<Regex> {
    vec![
        re(r"(?:xox[a-zA-Z]|xapp)-[A-Za-z0-9][A-Za-z0-9%._/+=\\-]*"),
        // `frt` is the websocket fast-reconnect token carried in the socket URL and in
        // `reconnect_url` frames. At least 20 characters, so `frt=REDACTED` is left alone.
        re(r"\bfrt=[A-Za-z0-9%._=/-]{20,}"),
        // Workflow shortcut link code: `shortcuts/<trigger id>/<32 hex>`, also JSON-escaped (`\/`).
        // The trigger id before it is an ID and is mapped by `ids()`.
        re(r"shortcuts(?:\\?/)[A-Za-z0-9]{8,14}(?:\\?/)[0-9a-fA-F]{32}\b"),
    ]
}

/// IDs: a type letter (or `Dr`, a draft) plus 8-10 upper-case alphanumerics; a view id (`V` + digit +
/// 8-10 upper-case alphanumerics); or a two-letter prefix (capital, lower-case: `Aa`
/// action, `Ft` trigger, `Wf` workflow, `Fn` function, `Fx` function run, `Tr` trigger
/// run) + a digit + 7-11 upper-case alphanumerics. The digit keeps words such as
/// `Frequently` out. Synthetic IDs (`T0000001`, `Ft0000001`) have a 7-digit body and never match. No `\b` here: `_` is a word
/// character, so `key_U...` and `U..._T...` would slip through; the engine keeps
/// only matches with no ASCII letter or digit on either side.
pub fn ids() -> Regex {
    re(
        r"(?:Dr|[TUWCGDFBEARLS])[A-Z0-9]{8,10}|V[0-9][A-Z0-9]{8,10}|(?:Aa|Ft|Wf|Fn|Fx|Tr)[0-9][A-Z0-9]{7,11}",
    )
}

/// Hosts that serve user files and avatars (and gravatar), optionally with a scheme and path.
pub fn file_hosts() -> Regex {
    re(
        r#"(?i)(?:https?://|//)?[a-z0-9.-]*(?:slack-edge\.com|slack-files\.com|files\.slack\.com|gravatar\.com)(?:[/?#][^\s"'<>\\)\]]*)?"#,
    )
}

/// `<any host under slack.com>/t/<slug>[/login/<code>|/shared_invite/<code>]`, also
/// percent-encoded or JSON-escaped. The slug is the workspace name; the code is a
/// one-time login code or an invite code (`join.slack.com/t/<slug>/shared_invite/<code>`).
/// The pattern is not anchored on the left, so every subdomain matches.
pub fn path_slugs() -> Regex {
    re(&format!(
        r"(?i)(?P<pre>slack\.com(?::[0-9]+)?{S}t{S})(?P<slug>[a-z0-9][a-z0-9-]*)(?:(?P<mid>{S}(?:login|shared_invite){S})(?P<secret>{C}))?",
        S = redact::PATH_SLASH,
        C = redact::LOGIN_CODE,
    ))
}
