//! The sign-in pages: every piece of HTML lives here; every sentence comes
//! from the catalog in `crate::lang` (English, Spanish, Catalan), in the
//! language of the request. The pages carry no script
//! and no external asset; one inline style block, allowed by its hash.

use std::sync::OnceLock;

use crate::auth::tokens::{b64url, sha256_hex};
use crate::lang::{self, t};

const CSS: &str = "\
:root{color-scheme:light dark;--bg:#f6f6f7;--fg:#1c1d1f;--card:#fff;--line:#c9ccd1;--accent:#2f5fd0;--accent-fg:#fff;--bad:#b3261e}\
@media (prefers-color-scheme:dark){:root{--bg:#17181a;--fg:#e8e9ea;--card:#222427;--line:#44474c;--accent:#7a9cf0;--accent-fg:#101114;--bad:#f2a29c}}\
*{box-sizing:border-box}\
body{margin:0;min-height:100vh;display:grid;place-items:center;background:var(--bg);color:var(--fg);font:16px/1.45 system-ui,sans-serif}\
main{width:min(26rem,calc(100vw - 2rem));background:var(--card);border:1px solid var(--line);border-radius:8px;padding:1.5rem}\
h1{font-size:1.25rem;margin:0 0 1rem}\
label{display:block;margin:.75rem 0 .25rem;font-size:.9rem}\
input{width:100%;padding:.55rem .6rem;border:1px solid var(--line);border-radius:6px;background:var(--bg);color:var(--fg);font:inherit}\
button{margin-top:1rem;padding:.55rem 1rem;border:1px solid var(--accent);border-radius:6px;background:var(--accent);color:var(--accent-fg);font:inherit;cursor:pointer}\
button.plain{background:transparent;color:var(--fg);border-color:var(--line)}\
.error{color:var(--bad);margin:0 0 .75rem}\
.hint{font-size:.9rem;opacity:.8}\
a{color:var(--accent)}";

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
            "<p class=\"hint\" id=\"passkey-hint\" hidden>{}</p>",
            et("p.signin.passkey_hint")
        )
    } else {
        String::new()
    };
    format!(
        "{hint}<p class=\"hint\" id=\"passkey-error\" role=\"alert\" hidden {}></p>\
         <button type=\"button\" class=\"plain\" id=\"passkey-signin\" hidden>{}</button>\
         <script src=\"{}/static/passkey.js\"></script>",
        js_messages(),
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

fn page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"{}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"referrer\" content=\"same-origin\">\
         <title>{}</title><style>{CSS}</style></head><body><main><h1>{}</h1>{body}</main></body></html>",
        lang::current().code(),
        esc(title),
        esc(title)
    )
}

fn error(e: Option<&str>) -> String {
    e.map_or_else(String::new, |m| {
        format!("<p class=\"error\" role=\"alert\">{}</p>", esc(m))
    })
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

/// A titled page with one paragraph; both are catalog keys.
fn note(title: &str, text: &str) -> String {
    page(t(title), &format!("<p>{}</p>", et(text)))
}

/// A page with a title key and a paragraph that is already final text
/// (a catalog sentence with its values filled in).
fn note_text(title: &str, text: &str) -> String {
    page(t(title), &format!("<p>{}</p>", esc(text)))
}

pub fn authorize_error() -> String {
    note("p.invalid_request.title", "p.invalid_request.text")
}

pub fn session_expired() -> String {
    note("p.expired.title", "p.expired.text")
}

/// An account page opened by a script of this site, framed, or posted to
/// from another site (`opener`).
pub fn opened_elsewhere() -> String {
    note("p.opened.title", "p.opened.text")
}

pub fn too_many(retry_s: u64) -> String {
    note_text(
        "p.too_many.title",
        &lang::plain(
            lang::current(),
            "p.too_many.text",
            &[("secs", &retry_s.to_string())],
        ),
    )
}

pub fn unavailable() -> String {
    note("p.unavailable.title", "p.try_again.text")
}

pub fn server_error_page() -> String {
    note("p.error.title", "p.try_again.text")
}

pub fn sign_in(ctx: &Ctx<'_>, csrf: &str, err: Option<&str>, identifier: &str) -> String {
    if !ctx.password {
        if ctx.passkey {
            return page(
                t("p.signin.title"),
                &format!(
                    "<form><input type=\"hidden\" name=\"csrf\" value=\"{}\"></form>{}",
                    esc(csrf),
                    passkey_block(ctx, false)
                ),
            );
        }
        return note("p.signin.title", "p.signin.password_off");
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
        out += &format!("<p class=\"hint\">{}</p>", links.join(" "));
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
        out += &form(ctx, "/signin/email", csrf, &inner);
    }
    page(t("p.signin.title"), &out)
}

/// The page that asks for the code emailed to `email`.
pub fn email_code(ctx: &Ctx<'_>, csrf: &str, email: &str, err: Option<&str>) -> String {
    let mut inner = error(err);
    inner += &format!("<p class=\"hint\">{}</p>", et("p.email_code.hint"));
    inner += &format!(
        "<input type=\"hidden\" name=\"email\" value=\"{}\">",
        esc(email)
    );
    inner += &field(
        "p.code",
        "code",
        "text",
        "",
        "autocomplete=\"one-time-code\" inputmode=\"numeric\" autofocus required",
    );
    inner += &format!("<button type=\"submit\">{}</button>", et("p.signin.button"));
    page(
        t("p.email_code.title"),
        &form(ctx, "/signin/email", csrf, &inner),
    )
}

pub fn second_factor(ctx: &Ctx<'_>, csrf: &str, err: Option<&str>) -> String {
    let mut inner = error(err);
    inner += &format!("<p class=\"hint\">{}</p>", et("p.second.hint"));
    inner += &field(
        "p.code",
        "code",
        "text",
        "",
        "autocomplete=\"one-time-code\" inputmode=\"numeric\" autofocus required",
    );
    inner += &format!("<button type=\"submit\">{}</button>", et("p.second.button"));
    let mut out = form(ctx, "/signin/code", csrf, &inner);
    out += &passkey_block(ctx, true);
    page(t("p.second.title"), &out)
}

pub fn continue_page(ctx: &Ctx<'_>, csrf: &str, who: &str, req: &str) -> String {
    let inner = format!(
        "<input type=\"hidden\" name=\"req\" value=\"{}\">\
         <p>{}</p>\
         <button type=\"submit\" name=\"action\" value=\"allow\">{}</button> \
         <button class=\"plain\" type=\"submit\" name=\"action\" value=\"deny\">{}</button> \
         <button class=\"plain\" type=\"submit\" name=\"action\" value=\"switch\">{}</button>",
        esc(req),
        rich("p.continue.text", &[("who", strong(who))]),
        et("p.continue.button"),
        et("p.cancel"),
        et("p.switch")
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
        .map(|s| format!("<li><code>{}</code> {}</li>", esc(s), scope_words(s)))
        .collect();
    let inner = format!(
        "<input type=\"hidden\" name=\"req\" value=\"{}\">\
         <p>{}</p>\
         <p>{}</p>\
         <ul>{list}</ul>\
         <button type=\"submit\" name=\"action\" value=\"allow\">{}</button>
         <button class=\"plain\" type=\"submit\" name=\"action\" value=\"deny\">{}</button>
         <button class=\"plain\" type=\"submit\" name=\"action\" value=\"switch\">{}</button>",
        esc(req),
        rich("p.consent.signed_in", &[("who", strong(who))]),
        rich(
            "p.consent.text",
            &[("client", strong(client)), ("workspace", strong(workspace))]
        ),
        et("p.allow"),
        et("p.deny"),
        et("p.switch")
    );
    page(
        t("p.consent.title"),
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
        .map(|s| {
            format!(
                "<li><code>{}</code> {}</li>",
                esc(s),
                et(&format!("user_scope.{s}"))
            )
        })
        .collect();
    let inner = format!(
        "<input type=\"hidden\" name=\"req\" value=\"{}\">\
         <p>{}</p>\
         <p>{}</p>\
         <ul>{list}</ul>\
         <p class=\"hint\">{}</p>\
         <button type=\"submit\" name=\"action\" value=\"allow\">{}</button>
         <button class=\"plain\" type=\"submit\" name=\"action\" value=\"deny\">{}</button>
         <button class=\"plain\" type=\"submit\" name=\"action\" value=\"switch\">{}</button>",
        esc(req),
        rich("p.consent.signed_in", &[("who", strong(who))]),
        rich(
            "p.user_consent.text",
            &[("client", strong(client)), ("workspace", strong(workspace))]
        ),
        et("p.user_consent.hint"),
        et("p.allow"),
        et("p.deny"),
        et("p.switch")
    );
    page(
        t("p.user_consent.title"),
        &form(ctx, "/oauth/continue", csrf, &inner),
    )
}

pub struct SetupValues<'a> {
    pub workspace: &'a str,
    pub handle: &'a str,
    pub display_name: &'a str,
    pub email: &'a str,
}

pub fn setup(ctx: &Ctx<'_>, csrf: &str, err: Option<&str>, v: &SetupValues<'_>) -> String {
    let mut inner = error(err);
    inner += &format!("<p class=\"hint\">{}</p>", et("p.setup.hint"));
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
    inner += &field("p.display_name", "display_name", "text", v.display_name, "");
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
    inner += &format!("<button type=\"submit\">{}</button>", et("p.setup.button"));
    page(t("p.setup.title"), &form(ctx, "/setup", csrf, &inner))
}

pub fn setup_done() -> String {
    note("p.setup.done.title", "p.setup.done.text")
}

pub fn setup_already() -> String {
    note("p.setup.done.title", "p.setup.already")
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
    s += &field("p.display_name", "display_name", "text", v.display_name, "");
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
    let mut inner = error(err);
    if let Some(e) = email_fixed {
        inner += &format!(
            "<p class=\"hint\">{}</p>",
            rich("p.invite.for", &[("email", esc(e))])
        );
    }
    inner += &account_fields(email_fixed.is_some(), v);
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
    note("p.invite.done.title", "p.invite.done.text")
}

pub fn invite_gone() -> String {
    note("p.invite.gone.title", "p.invite.gone.text")
}

pub fn not_found() -> String {
    note("p.not_found.title", "p.not_found.text")
}

pub fn reset_request(ctx: &Ctx<'_>, csrf: &str, err: Option<&str>) -> String {
    let mut inner = error(err);
    inner += &field(
        "p.email",
        "email",
        "email",
        "",
        "autocomplete=\"email\" autofocus required",
    );
    inner += &format!("<button type=\"submit\">{}</button>", et("p.reset.send"));
    page(t("p.reset.title"), &form(ctx, "/reset", csrf, &inner))
}

pub fn reset_sent() -> String {
    note("p.reset.sent.title", "p.reset.sent.text")
}

pub fn reset_unavailable() -> String {
    note("p.reset.off.title", "p.reset.off.text")
}

pub fn reset_form(ctx: &Ctx<'_>, csrf: &str, token: &str, err: Option<&str>) -> String {
    let mut inner = error(err);
    inner += &field(
        "p.reset.new",
        "password",
        "password",
        "",
        "autocomplete=\"new-password\" autofocus required",
    );
    inner += &format!("<button type=\"submit\">{}</button>", et("p.reset.change"));
    page(
        t("p.reset.form.title"),
        &form(ctx, &format!("/reset/{token}"), csrf, &inner),
    )
}

pub fn reset_done() -> String {
    note("p.reset.done.title", "p.reset.done.text")
}

pub fn reset_gone() -> String {
    note("p.link.gone.title", "p.link.gone.text")
}

pub fn signup_closed() -> String {
    note("p.signup.closed.title", "p.signup.closed.text")
}

pub fn signup_email(ctx: &Ctx<'_>, csrf: &str, err: Option<&str>) -> String {
    let mut inner = error(err);
    inner += &field(
        "p.email",
        "email",
        "email",
        "",
        "autocomplete=\"email\" autofocus required",
    );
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
    let mut inner = error(err);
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
                 <button class=\"plain\" type=\"submit\">{}</button>",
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
                 <button class=\"plain\" type=\"submit\">{}</button>",
                esc(id),
                et("p.remove")
            ),
        );
        body += &format!(
            "<section><p><strong>{}</strong> <span class=\"hint\">{}</span></p>{rename}{remove}</section>",
            esc(name),
            rich("p.passkeys.added", &[("when", esc(added))])
        );
    }
    if ctx.passkey {
        body += &format!(
            "<p><label for=\"passkey-name\">{}</label>\
             <input id=\"passkey-name\" type=\"text\" maxlength=\"64\" value=\"{}\">\
             <input type=\"hidden\" name=\"csrf\" value=\"{}\"></p>\
             <p class=\"hint\" id=\"passkey-error\" role=\"alert\" hidden {}></p>\
             <button type=\"button\" id=\"passkey-add\" hidden>{}</button>\
             <script src=\"{}/static/passkey.js\"></script>",
            et("p.passkeys.new_name"),
            et("p.passkeys.default_name"),
            esc(csrf),
            js_messages(),
            et("p.passkeys.add"),
            esc(ctx.prefix)
        );
    }
    page(t("p.passkeys.title"), &body)
}
