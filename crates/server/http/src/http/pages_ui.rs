//! The sign-in pages: every piece of HTML lives here; every sentence comes
//! from the catalog in `crate::lang` (English, Spanish, Catalan), in the
//! language of the request. The pages carry no script
//! and no external asset; one inline style block, allowed by its hash.

use std::sync::OnceLock;

use crate::auth::tokens::{b64url, sha256_hex};
use crate::lang::{self, t};

const CSS: &str = include_str!("pages.css");

/// The `Content-Security-Policy` of every page: no script, the one style
/// block by hash, forms to this site or the app's loopback and private-use
/// redirect.
pub fn csp() -> &'static str {
    static CSP: OnceLock<String> = OnceLock::new();
    CSP.get_or_init(|| {
        let digest = hex_to_bytes(&sha256_hex(CSS));
        let std64 = {
            let mut s = b64url(&digest).replace('-', "+").replace('_', "/");
            while !s.len().is_multiple_of(4) {
                s.push('=');
            }
            s
        };
        format!(
            "default-src 'none'; style-src 'sha256-{std64}'; form-action 'self' http://127.0.0.1:* parla:; \
             frame-ancestors 'none'; base-uri 'none'"
        )
    })
}

fn hex_to_bytes(h: &str) -> Vec<u8> {
    (0..h.len() / 2)
        .filter_map(|i| u8::from_str_radix(&h[2 * i..2 * i + 2], 16).ok())
        .collect()
}

pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

/// Where the pages are mounted and which options they show.
pub struct Ctx<'a> {
    pub prefix: &'a str,
    /// Password reset by email is available.
    pub reset: bool,
    /// Open sign-up is available.
    pub signup: bool,
    pub password: bool,
    /// Passkey sign-in is offered (secure context, script allowed).
    pub passkey: bool,
    /// Sign-in with a code sent by email is offered.
    pub email_code: bool,
    /// The sign-in methods that redirect the browser: name and button text.
    pub methods: &'a [(String, String)],
}

/// The escaped catalog text of `key` in the page language.
fn et(key: &str) -> String {
    esc(t(key))
}

/// `{text}` of `key` with each `{name}` replaced by an HTML fragment (the
/// caller escapes or marks up the values; the catalog text is escaped here).
fn rich(key: &str, vars: &[(&str, String)]) -> String {
    // One pass over the catalog text: a value that itself contains `{name}`
    // is never substituted again.
    let text = et(key);
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    'scan: while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let tail = &rest[open..];
        for (k, v) in vars {
            let name = format!("{{{k}}}");
            if tail.starts_with(&name) {
                out.push_str(v);
                rest = &tail[name.len()..];
                continue 'scan;
            }
        }
        out.push('{');
        rest = &tail[1..];
    }
    out.push_str(rest);
    out
}

fn strong(v: &str) -> String {
    format!("<strong>{}</strong>", esc(v))
}

/// The texts the passkey script shows, as data attributes of the error line.
fn js_messages() -> String {
    format!(
        "data-failed=\"{}\" data-not-added=\"{}\" data-not-accepted=\"{}\"",
        et("p.passkeys.js_failed"),
        et("p.passkeys.js_not_added"),
        et("p.passkeys.js_not_accepted")
    )
}

/// The passkey button and the one script that drives it (hidden until the
/// script finds a WebAuthn-capable browser). Empty when passkeys are off.
fn passkey_block(ctx: &Ctx<'_>, with_hint: bool) -> String {
    if !ctx.passkey {
        return String::new();
    }
    let hint = if with_hint {
        format!(
            "<p class=\"or\" id=\"passkey-hint\" hidden>{}</p>",
            et("p.signin.passkey_hint")
        )
    } else {
        String::new()
    };
    format!(
        "{hint}<p class=\"error\" id=\"passkey-error\" role=\"alert\" hidden {}></p>\
         <button type=\"button\" class=\"plain\" id=\"passkey-signin\" hidden>{}{}</button>\
         <script src=\"{}/static/passkey.js\"></script>",
        js_messages(),
        svg(icon::KEY),
        et("p.signin.passkey_button"),
        esc(ctx.prefix)
    )
}

/// The policy for a page: no script, unless the page carries the passkey
/// script, which is allowed from this site only.
pub fn csp_for(body: &str) -> String {
    if body.contains("<script src=\"") {
        format!("{}; script-src 'self'; connect-src 'self'", csp())
    } else {
        csp().to_owned()
    }
}

tokio::task_local! {
    /// The organisation's name, shown above the card.
    static ORG: String;
}

/// Renders the request's pages under the name of `org`.
pub async fn with_org<F: std::future::Future>(org: String, f: F) -> F::Output {
    ORG.scope(org, f).await
}

/// Line icons of `assets/icons/ui`.
mod icon {
    pub const ALERT: &str =
        "<path d=\"M12 4 21 19.5H3z\"/><path d=\"M12 10v4.5\"/><path d=\"M12 17h.01\"/>";
    pub const BELL_OFF: &str = "<path d=\"M6 16v-5a6 6 0 0 1 12 0v5l1.5 2h-15z\"/><path d=\"M10 20.5a2 2 0 0 0 4 0\"/><path d=\"M4 4l16 16\"/>";
    pub const CHECK: &str = "<path d=\"M3.5 12a8.5 8.5 0 1 0 17 0a8.5 8.5 0 1 0 -17 0\"/><path d=\"M8 12.5l2.7 2.7L16 9.8\"/>";
    pub const CLOCK: &str =
        "<path d=\"M3.5 12a8.5 8.5 0 1 0 17 0a8.5 8.5 0 1 0 -17 0\"/><path d=\"M12 7.5V12l3 2\"/>";
    pub const COMPOSE: &str = "<path d=\"M12 4H6a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-6\"/><path d=\"M17.5 3.5l3 3L13 14l-4 1 1-4z\"/>";
    pub const EXTERNAL: &str = "<path d=\"M14 4h6v6\"/><path d=\"M20 4l-9 9\"/><path d=\"M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5\"/>";
    pub const EYE: &str = "<path d=\"M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z\"/><path d=\"M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0\"/>";
    pub const INBOX: &str = "<path d=\"M4 13l2.5-8h11L20 13\"/><path d=\"M4 13v6h16v-6\"/><path d=\"M4 13h4.5l1 2h5l1-2H20\"/>";
    pub const INFO: &str = "<path d=\"M3.5 12a8.5 8.5 0 1 0 17 0a8.5 8.5 0 1 0 -17 0\"/><path d=\"M12 11v5\"/><path d=\"M12 8h.01\"/>";
    pub const KEY: &str = "<path d=\"M4 15a4 4 0 1 0 8 0a4 4 0 1 0 -8 0\"/><path d=\"M11 12l8.5-8.5\"/><path d=\"M16 7l2.5 2.5\"/><path d=\"M14 9l2 2\"/>";
    pub const LINK: &str = "<path d=\"M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1\"/><path d=\"M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1\"/>";
    pub const PHONE_OFF: &str = "<path d=\"M4 14.5c4.4-4 11.6-4 16 0l-2.2 2.8-3.3-1.3v-2.4a10 10 0 0 0-5 0V16l-3.3 1.3z\"/>";
    pub const PLUS: &str = "<path d=\"M12 5v14\"/><path d=\"M5 12h14\"/>";
    pub const SERVER: &str = "<path d=\"M4 5h16v6H4z\"/><path d=\"M4 13h16v6H4z\"/><path d=\"M7.5 8h.01\"/><path d=\"M7.5 16h.01\"/>";
    pub const TRASH: &str =
        "<path d=\"M4.5 7h15\"/><path d=\"M9.5 7V4.5h5V7\"/><path d=\"M6.5 7l1 13h9l1-13\"/>";
}

/// A decorative inline icon (no `xmlns`: the pages name no address).
fn svg(paths: &str) -> String {
    format!(
        "<svg viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.75\" \
         stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\">{paths}</svg>"
    )
}

/// The first letter of `name`, for a mark or an avatar.
fn initial(name: &str) -> String {
    esc(&name.chars().take(1).collect::<String>().to_uppercase())
}

/// The document of every page: the organisation above the card, then `lead`
/// (a status tile), the title and `body`.
pub fn shell(
    lang: lang::Lang,
    title: &str,
    org: Option<&str>,
    wide: bool,
    lead: &str,
    body: &str,
) -> String {
    let org = org.map_or_else(String::new, |n| {
        format!(
            "<p class=\"org\"><span class=\"mk\" aria-hidden=\"true\">{}</span>{}</p>",
            initial(n),
            esc(n)
        )
    });
    format!(
        "<!doctype html><html lang=\"{}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"referrer\" content=\"same-origin\">\
         <title>{}</title><style>{CSS}</style></head><body><div class=\"col{}\">{org}\
         <main class=\"card\">{lead}<h1>{}</h1>{body}</main></div></body></html>",
        lang.code(),
        esc(title),
        if wide { " wide" } else { "" },
        esc(title)
    )
}

fn page_with(title: &str, wide: bool, lead: &str, body: &str) -> String {
    let org = ORG.try_with(Clone::clone).ok();
    shell(lang::current(), title, org.as_deref(), wide, lead, body)
}

fn page(title: &str, body: &str) -> String {
    page_with(title, false, "", body)
}

fn error(e: Option<&str>) -> String {
    e.map_or_else(String::new, |m| {
        format!(
            "<p class=\"error\" role=\"alert\">{}<span>{}</span></p>",
            svg(icon::ALERT),
            esc(m)
        )
    })
}

/// The field a message is about, when it is about one. The password rules
/// are not in the catalog; each names "password" as its second word.
fn field_of(message: &str) -> Option<&'static str> {
    let is = |key| message == t(key);
    Some(if is("p.handle.bad") || is("p.handle.retry") {
        "handle"
    } else if is("p.email.bad") {
        "email"
    } else if is("p.setup.bad_token") {
        "setup_token"
    } else if is("p.code.bad") || is("p.second.bad") {
        "code"
    } else if message.split(' ').nth(1) == Some("password") {
        "password"
    } else {
        return None;
    })
}

/// A form's inputs with `err` beside the input it is about, or above them
/// when it is about none of them.
fn with_error(inner: String, err: Option<&str>) -> String {
    let Some(message) = err else { return inner };
    if let Some(name) = field_of(message)
        && let Some(at) = inner.find(&format!("<input id=\"{name}\""))
        && let Some(end) = inner[at..].find('>').map(|i| at + i)
    {
        return format!(
            "{} aria-invalid=\"true\" aria-describedby=\"{name}-error\">\
             <p class=\"field-error\" role=\"alert\" id=\"{name}-error\">{}</p>{}",
            &inner[..end],
            esc(message),
            &inner[end + 1..]
        );
    }
    error(err) + &inner
}

fn form(ctx: &Ctx<'_>, action: &str, csrf: &str, inner: &str) -> String {
    format!(
        "<form method=\"post\" action=\"{}{}\"><input type=\"hidden\" name=\"csrf\" value=\"{}\">{inner}</form>",
        esc(ctx.prefix),
        esc(action),
        esc(csrf)
    )
}

/// A labelled input; `label` is a catalog key.
fn field(label: &str, name: &str, kind: &str, value: &str, extra: &str) -> String {
    format!(
        "<label for=\"{name}\">{}</label><input id=\"{name}\" name=\"{name}\" type=\"{kind}\" value=\"{}\" {extra}>",
        et(label),
        esc(value)
    )
}

/// The display name, which may be left empty.
fn display_name_field(value: &str) -> String {
    field("p.display_name", "display_name", "text", value, "").replacen(
        "</label>",
        &format!(" <span class=\"opt\">{}</span></label>", et("p.optional")),
        1,
    )
}

/// How a notice reads: its tile's colour and icon.
pub type Status = (&'static str, &'static str);

pub const OK: Status = ("ok", icon::CHECK);
/// Notification mail, about to be stopped.
pub const MUTE: Status = ("off", icon::BELL_OFF);
/// Guest links are off on this server.
pub const NO_CALLS: Status = ("info", icon::PHONE_OFF);
/// An address that leads nowhere.
pub const BAD_LINK: Status = ("bad", icon::LINK);

pub fn tile((kind, paths): Status) -> String {
    format!("<div class=\"status {kind}\">{}</div>", svg(paths))
}

fn notice(status: Status, title: &str, text_html: &str) -> String {
    page_with(
        title,
        false,
        &tile(status),
        &format!("<p class=\"muted\">{text_html}</p>"),
    )
}

/// A titled page with one paragraph; both are catalog keys.
fn note(status: Status, title: &str, text: &str) -> String {
    notice(status, t(title), &et(text))
}

/// A page with a title key and a paragraph that is already final text
/// (a catalog sentence with its values filled in).
fn note_text(status: Status, title: &str, text: &str) -> String {
    notice(status, t(title), &esc(text))
}

pub fn authorize_error() -> String {
    note(
        ("bad", icon::ALERT),
        "p.invalid_request.title",
        "p.invalid_request.text",
    )
}

pub fn session_expired() -> String {
    note(("warn", icon::CLOCK), "p.expired.title", "p.expired.text")
}

/// An account page opened by a script of this site, framed, or posted to
/// from another site (`opener`).
pub fn opened_elsewhere() -> String {
    note(("warn", icon::EXTERNAL), "p.opened.title", "p.opened.text")
}

pub fn too_many(retry_s: u64) -> String {
    note_text(
        ("warn", icon::CLOCK),
        "p.too_many.title",
        &lang::plain(
            lang::current(),
            "p.too_many.text",
            &[("secs", &retry_s.to_string())],
        ),
    )
}

pub fn unavailable() -> String {
    note(
        ("info", icon::SERVER),
        "p.unavailable.title",
        "p.try_again.text",
    )
}

pub fn server_error_page() -> String {
    note(("bad", icon::ALERT), "p.error.title", "p.try_again.text")
}

pub fn sign_in(ctx: &Ctx<'_>, csrf: &str, err: Option<&str>, identifier: &str) -> String {
    if !ctx.password {
        if ctx.passkey || !ctx.methods.is_empty() {
            let mut out = error(err);
            if ctx.passkey {
                out += &format!(
                    "<form><input type=\"hidden\" name=\"csrf\" value=\"{}\"></form>{}",
                    esc(csrf),
                    passkey_block(ctx, false)
                );
            }
            out += &method_buttons(ctx, csrf);
            return page(t("p.signin.title"), &out);
        }
        return note(
            ("info", icon::INFO),
            "p.signin.title",
            "p.signin.password_off",
        );
    }
    let mut inner = error(err);
    inner += &field(
        "p.signin.identifier",
        "identifier",
        "text",
        identifier,
        "autocomplete=\"username\" autofocus required",
    );
    inner += &field(
        "p.password",
        "password",
        "password",
        "",
        "autocomplete=\"current-password\" required",
    );
    inner += &format!("<button type=\"submit\">{}</button>", et("p.signin.button"));
    let mut out = form(ctx, "/signin", csrf, &inner);
    out += &passkey_block(ctx, true);
    let mut links = vec![];
    if ctx.reset {
        links.push(format!(
            "<a href=\"{}/reset\">{}</a>",
            esc(ctx.prefix),
            et("p.signin.forgot")
        ));
    }
    if ctx.signup {
        links.push(format!(
            "<a href=\"{}/signup\">{}</a>",
            esc(ctx.prefix),
            et("p.signin.create")
        ));
    }
    if !links.is_empty() {
        out += &format!("<p class=\"links\">{}</p>", links.join(" "));
    }
    if ctx.email_code {
        let inner = field(
            "p.email",
            "email",
            "email",
            "",
            "autocomplete=\"email\" required",
        ) + &format!(
            "<button type=\"submit\">{}</button>",
            et("p.signin.email_me")
        );
        out +=
            &form(ctx, "/signin/email", csrf, &inner).replacen("<form", "<form class=\"alt\"", 1);
    }
    out += &method_buttons(ctx, csrf).replacen("<form", "<form class=\"alt\"", 1);
    page(t("p.signin.title"), &out)
}

/// One form with one button per method that redirects the browser.
fn method_buttons(ctx: &Ctx<'_>, csrf: &str) -> String {
    ctx.methods
        .iter()
        .map(|(name, label)| {
            let button = format!(
                "<button type=\"submit\" class=\"plain\">{}</button>",
                esc(label)
            );
            form(ctx, &format!("/signin/with/{name}"), csrf, &button)
        })
        .collect()
}

/// The page shown while the browser goes to another site to sign in.
pub fn leaving(url: &str) -> String {
    page(
        t("p.leaving.title"),
        &format!(
            "<p class=\"muted\">{}</p><p><a href=\"{}\">{}</a></p>",
            et("p.leaving.text"),
            esc(url),
            et("p.leaving.link")
        ),
    )
}

/// The page that asks for the code emailed to `email`.
pub fn email_code(ctx: &Ctx<'_>, csrf: &str, email: &str, err: Option<&str>) -> String {
    let mut inner = format!("<p class=\"hint\">{}</p>", et("p.email_code.hint"));
    inner += &format!(
        "<input type=\"hidden\" name=\"email\" value=\"{}\">",
        esc(email)
    );
    inner += &field(
        "p.code",
        "code",
        "text",
        "",
        "class=\"code\" autocomplete=\"one-time-code\" inputmode=\"numeric\" autofocus required",
    );
    let mut inner = with_error(inner, err);
    inner += &format!("<button type=\"submit\">{}</button>", et("p.signin.button"));
    page(
        t("p.email_code.title"),
        &form(ctx, "/signin/email", csrf, &inner),
    )
}

pub fn second_factor(ctx: &Ctx<'_>, csrf: &str, err: Option<&str>) -> String {
    let mut inner = format!("<p class=\"hint\">{}</p>", et("p.second.hint"));
    inner += &field(
        "p.code",
        "code",
        "text",
        "",
        "class=\"code\" autocomplete=\"one-time-code\" inputmode=\"numeric\" autofocus required",
    );
    let mut inner = with_error(inner, err);
    inner += &format!("<button type=\"submit\">{}</button>", et("p.second.button"));
    let mut out = form(ctx, "/signin/code", csrf, &inner);
    out += &passkey_block(ctx, true);
    page(t("p.second.title"), &out)
}

/// Who is signed in, with an optional control beside it.
fn who_row(who: &str, control: &str) -> String {
    format!(
        "<div class=\"who\"><span class=\"av\" aria-hidden=\"true\">{}</span>\
         <span class=\"as\">{}</span>{control}</div>",
        initial(who),
        rich("p.consent.signed_in", &[("who", strong(who))])
    )
}

/// One of the answers of a sign-in or consent form.
fn action(value: &str, class: &str, label: &str) -> String {
    format!(
        "<button class=\"{class}\" type=\"submit\" name=\"action\" value=\"{value}\">{}</button>",
        et(label)
    )
}

pub fn continue_page(ctx: &Ctx<'_>, csrf: &str, who: &str, req: &str) -> String {
    let inner = format!(
        "<input type=\"hidden\" name=\"req\" value=\"{}\">{}<p>{}</p>{}<div class=\"acts\">{}{}</div>",
        esc(req),
        who_row(who, ""),
        et("p.continue.ask"),
        action("allow", "", "p.continue.button"),
        action("deny", "plain", "p.cancel"),
        action("switch", "quiet", "p.switch")
    );
    page(
        t("p.continue.title"),
        &form(ctx, "/oauth/continue", csrf, &inner),
    )
}

/// What an integration may do, in words, for the consent page.
fn scope_words(scope: &str) -> String {
    if crate::auth::scopes::NAMED.contains(&scope) {
        et(&format!("scope.{scope}"))
    } else {
        et("scope.unknown")
    }
}

/// Scopes that reach further than their sentence may suggest: speaking as the
/// member, searching all they can read, seeing which conversations they are
/// in, hearing of events, seeing email addresses, or changing who is where.
const SENSITIVE: &[&str] = &[
    "admin",
    "channels_manage",
    "conversations_read",
    "post_as_user",
    "search_read",
    "subscriptions",
    "usergroups_write",
    "users_email_read",
];

/// One row of a consent list. A sensitive one says so in words as well as in
/// its icon and colour.
fn scope_row(scope: &str, words: &str, known: bool) -> String {
    let (class, paths, flag) = if !known || SENSITIVE.contains(&scope) {
        (
            " class=\"sensitive\"",
            icon::ALERT,
            format!("<span class=\"flag\">{}</span>", et("p.sensitive")),
        )
    } else if crate::auth::scopes::is_read_only(scope) {
        ("", icon::EYE, String::new())
    } else {
        ("", icon::COMPOSE, String::new())
    };
    format!(
        "<li{class}>{}<span>{words}{flag}<code>{}</code></span></li>",
        svg(paths),
        esc(scope)
    )
}

/// The consent form of both kinds: who is signed in, the request, the list,
/// then deny and allow.
fn consent_form(
    ctx: &Ctx<'_>,
    csrf: &str,
    who: &str,
    text: String,
    list: String,
    hint: String,
    req: &str,
) -> String {
    let inner = format!(
        "<input type=\"hidden\" name=\"req\" value=\"{}\">{}<p>{text}</p>\
         <ul class=\"scopes\">{list}</ul>{hint}<div class=\"acts\">{}{}</div>",
        esc(req),
        who_row(who, &action("switch", "quiet", "p.switch")),
        action("deny", "plain", "p.deny"),
        action("allow", "", "p.allow")
    );
    form(ctx, "/oauth/continue", csrf, &inner)
}

/// The consent page of an integration install: who asks, for which
/// workspace, and what it will be allowed to do.
pub fn consent_page(
    ctx: &Ctx<'_>,
    csrf: &str,
    who: &str,
    client: &str,
    workspace: &str,
    scopes: &[&str],
    req: &str,
) -> String {
    let list: String = scopes
        .iter()
        .map(|s| {
            let known = crate::auth::scopes::NAMED.contains(s);
            scope_row(s, &scope_words(s), known)
        })
        .collect();
    let text = rich(
        "p.consent.text",
        &[("client", strong(client)), ("workspace", strong(workspace))],
    );
    page_with(
        t("p.consent.title"),
        true,
        "",
        &consent_form(ctx, csrf, who, text, list, String::new(), req),
    )
}

/// Instead of the consent page when another member holds the install: what to
/// do next, with nothing to approve. It does not name that member.
pub fn installed_page(
    ctx: &Ctx<'_>,
    csrf: &str,
    who: &str,
    client: &str,
    workspace: &str,
    req: &str,
) -> String {
    let text = rich(
        "p.installed.text",
        &[("client", strong(client)), ("workspace", strong(workspace))],
    );
    let inner = format!(
        "<input type=\"hidden\" name=\"req\" value=\"{}\">{}<p>{text}</p><p>{}</p>\
         <div class=\"acts\">{}</div>",
        esc(req),
        who_row(who, &action("switch", "quiet", "p.switch")),
        et("p.installed.next"),
        action("deny", "plain", "p.cancel")
    );
    page_with(
        t("p.consent.title"),
        true,
        "",
        &form(ctx, "/oauth/continue", csrf, &inner),
    )
}

/// The consent page of an app that asks to act for the member: who asks, in
/// which workspace, and what it will be allowed to do for them.
pub fn user_consent_page(
    ctx: &Ctx<'_>,
    csrf: &str,
    who: &str,
    client: &str,
    workspace: &str,
    scopes: &[&str],
    req: &str,
) -> String {
    let list: String = scopes
        .iter()
        .map(|s| scope_row(s, &et(&format!("user_scope.{s}")), true))
        .collect();
    let text = rich(
        "p.user_consent.text",
        &[("client", strong(client)), ("workspace", strong(workspace))],
    );
    let hint = format!("<p class=\"hint\">{}</p>", et("p.user_consent.hint"));
    page_with(
        t("p.user_consent.title"),
        true,
        "",
        &consent_form(ctx, csrf, who, text, list, hint, req),
    )
}

pub struct SetupValues<'a> {
    pub workspace: &'a str,
    pub handle: &'a str,
    pub display_name: &'a str,
    pub email: &'a str,
}

/// A page of the first set-up, before the server has a name.
fn bare(title: &str, lead: &str, body: &str) -> String {
    shell(lang::current(), title, None, false, lead, body)
}

fn para(key: &str) -> String {
    format!("<p class=\"muted\">{}</p>", et(key))
}

pub fn setup(ctx: &Ctx<'_>, csrf: &str, err: Option<&str>, v: &SetupValues<'_>) -> String {
    let mut inner = format!("<p class=\"hint\">{}</p>", et("p.setup.hint"));
    inner += &field(
        "p.setup.token",
        "setup_token",
        "password",
        "",
        "autocomplete=\"off\" required",
    );
    inner += &field(
        "p.setup.workspace",
        "workspace",
        "text",
        v.workspace,
        "required",
    );
    inner += &field(
        "p.handle",
        "handle",
        "text",
        v.handle,
        "autocomplete=\"username\" required",
    );
    inner += &display_name_field(v.display_name);
    inner += &field(
        "p.email",
        "email",
        "email",
        v.email,
        "autocomplete=\"email\" required",
    );
    inner += &field(
        "p.password_new",
        "password",
        "password",
        "",
        "autocomplete=\"new-password\" required",
    );
    let mut inner = with_error(inner, err);
    inner += &format!("<button type=\"submit\">{}</button>", et("p.setup.button"));
    bare(t("p.setup.title"), "", &form(ctx, "/setup", csrf, &inner))
}

pub fn setup_done() -> String {
    bare(
        t("p.setup.done.title"),
        &tile(OK),
        &para("p.setup.done.text"),
    )
}

pub fn setup_already() -> String {
    bare(
        t("p.setup.done.title"),
        &tile(("info", icon::INFO)),
        &para("p.setup.already"),
    )
}

pub struct AccountValues<'a> {
    pub handle: &'a str,
    pub display_name: &'a str,
    pub email: &'a str,
}

fn account_fields(email_fixed: bool, v: &AccountValues<'_>) -> String {
    let mut s = String::new();
    s += &field(
        "p.handle",
        "handle",
        "text",
        v.handle,
        "autocomplete=\"username\" required",
    );
    s += &display_name_field(v.display_name);
    if !email_fixed {
        s += &field(
            "p.email",
            "email",
            "email",
            v.email,
            "autocomplete=\"email\" required",
        );
    }
    s += &field(
        "p.password_new",
        "password",
        "password",
        "",
        "autocomplete=\"new-password\" required",
    );
    s
}

pub fn invite(
    ctx: &Ctx<'_>,
    csrf: &str,
    token: &str,
    email_fixed: Option<&str>,
    err: Option<&str>,
    v: &AccountValues<'_>,
) -> String {
    let mut inner = String::new();
    if let Some(e) = email_fixed {
        inner += &format!(
            "<p class=\"hint\">{}</p>",
            rich("p.invite.for", &[("email", esc(e))])
        );
    }
    inner += &account_fields(email_fixed.is_some(), v);
    let mut inner = with_error(inner, err);
    inner += &format!(
        "<button type=\"submit\">{}</button>",
        et("p.account.create")
    );
    page(
        t("p.invite.title"),
        &form(ctx, &format!("/invite/{token}"), csrf, &inner),
    )
}

pub fn invite_done() -> String {
    note(OK, "p.invite.done.title", "p.invite.done.text")
}

pub fn invite_gone() -> String {
    note(BAD_LINK, "p.invite.gone.title", "p.invite.gone.text")
}

pub fn not_found() -> String {
    note(
        ("info", icon::INFO),
        "p.not_found.title",
        "p.not_found.text",
    )
}

pub fn reset_request(ctx: &Ctx<'_>, csrf: &str, err: Option<&str>) -> String {
    let mut inner = String::new();
    inner += &field(
        "p.email",
        "email",
        "email",
        "",
        "autocomplete=\"email\" autofocus required",
    );
    let mut inner = with_error(inner, err);
    inner += &format!("<button type=\"submit\">{}</button>", et("p.reset.send"));
    page(t("p.reset.title"), &form(ctx, "/reset", csrf, &inner))
}

pub fn reset_sent() -> String {
    note(
        ("info", icon::INBOX),
        "p.reset.sent.title",
        "p.reset.sent.text",
    )
}

pub fn reset_unavailable() -> String {
    note(
        ("info", icon::INBOX),
        "p.reset.off.title",
        "p.reset.off.text",
    )
}

pub fn reset_form(ctx: &Ctx<'_>, csrf: &str, token: &str, err: Option<&str>) -> String {
    let mut inner = String::new();
    inner += &field(
        "p.reset.new",
        "password",
        "password",
        "",
        "autocomplete=\"new-password\" autofocus required",
    );
    let mut inner = with_error(inner, err);
    inner += &format!("<button type=\"submit\">{}</button>", et("p.reset.change"));
    page(
        t("p.reset.form.title"),
        &form(ctx, &format!("/reset/{token}"), csrf, &inner),
    )
}

pub fn reset_done() -> String {
    note(OK, "p.reset.done.title", "p.reset.done.text")
}

pub fn reset_gone() -> String {
    note(BAD_LINK, "p.link.gone.title", "p.link.gone.text")
}

pub fn signup_closed() -> String {
    note(
        ("info", icon::INFO),
        "p.signup.closed.title",
        "p.signup.closed.text",
    )
}

pub fn signup_email(ctx: &Ctx<'_>, csrf: &str, err: Option<&str>) -> String {
    let mut inner = String::new();
    inner += &field(
        "p.email",
        "email",
        "email",
        "",
        "autocomplete=\"email\" autofocus required",
    );
    let mut inner = with_error(inner, err);
    inner += &format!(
        "<button type=\"submit\">{}</button>",
        et("p.signup.send_code")
    );
    page(t("p.signin.create"), &form(ctx, "/signup", csrf, &inner))
}

/// The details step; `with_code` when an emailed code must be entered.
pub fn signup_details(
    ctx: &Ctx<'_>,
    csrf: &str,
    with_code: bool,
    err: Option<&str>,
    v: &AccountValues<'_>,
) -> String {
    let mut inner = String::new();
    if with_code {
        inner += &format!(
            "<p class=\"hint\">{}</p><input type=\"hidden\" name=\"email\" value=\"{}\">",
            rich("p.signup.code_sent", &[("email", esc(v.email))]),
            esc(v.email)
        );
        inner += &field(
            "p.code",
            "code",
            "text",
            "",
            "autocomplete=\"one-time-code\" inputmode=\"numeric\" required",
        );
        inner += &account_fields(true, v);
    } else {
        inner += &account_fields(false, v);
    }
    let mut inner = with_error(inner, err);
    inner += &format!(
        "<button type=\"submit\">{}</button>",
        et("p.account.create")
    );
    page(t("p.signin.create"), &form(ctx, "/signup", csrf, &inner))
}

/// The passkey management page: the passkeys, a form each to rename or
/// remove one, and (with script) a button that registers another.
pub fn passkeys(
    ctx: &Ctx<'_>,
    csrf: &str,
    rows: &[(String, String, String)],
    err: Option<&str>,
) -> String {
    let mut body = error(err);
    if rows.is_empty() {
        body += &format!("<p class=\"hint\">{}</p>", et("p.passkeys.none"));
    }
    for (id, name, added) in rows {
        let rename = form(
            ctx,
            "/security/passkeys/rename",
            csrf,
            &format!(
                "<input type=\"hidden\" name=\"id\" value=\"{}\">{}\
                 <button class=\"plain small\" type=\"submit\">{}</button>",
                esc(id),
                field("p.name", "name", "text", name, "maxlength=\"64\" required"),
                et("p.rename")
            ),
        );
        let remove = form(
            ctx,
            "/security/passkeys/delete",
            csrf,
            &format!(
                "<input type=\"hidden\" name=\"id\" value=\"{}\">\
                 <button class=\"danger small\" type=\"submit\">{}{}</button>",
                esc(id),
                svg(icon::TRASH),
                et("p.remove")
            ),
        );
        body += &format!(
            "<section class=\"key\"><p class=\"keyhead\"><span class=\"tile\">{}</span>\
             <span><strong>{}</strong><span class=\"hint\">{}</span></span></p>{rename}{remove}</section>",
            svg(icon::KEY),
            esc(name),
            rich("p.passkeys.added", &[("when", esc(added))])
        );
    }
    if ctx.passkey {
        body += &format!(
            "<div class=\"add\"><label for=\"passkey-name\">{}</label>\
             <input id=\"passkey-name\" type=\"text\" maxlength=\"64\" value=\"{}\">\
             <input type=\"hidden\" name=\"csrf\" value=\"{}\">\
             <p class=\"error\" id=\"passkey-error\" role=\"alert\" hidden {}></p>\
             <button type=\"button\" id=\"passkey-add\" hidden>{}{}</button></div>\
             <script src=\"{}/static/passkey.js\"></script>",
            et("p.passkeys.new_name"),
            et("p.passkeys.default_name"),
            esc(csrf),
            js_messages(),
            svg(icon::PLUS),
            et("p.passkeys.add"),
            esc(ctx.prefix)
        );
    }
    page(t("p.passkeys.title"), &body)
}
