//! The sign-in panel. Sign-in itself is three entries in Parla's Settings
//! (the plugin's card): `site` and `email` as text and `api_token` as a
//! secret, which Settings draws masked and keeps in the system keychain
//! (the view toolkit has no masked field). This panel explains the steps,
//! opens Atlassian's API token page and checks what Settings holds with
//! `GET /rest/api/3/myself`. No local program is run.

use parla_client_plugin_sdk::view::{
    Builder, ButtonLook, Tone, button, callout, caption, column, heading, row, text,
};

use crate::api::{Account, Creds, Failure};
use crate::{ids, strings};

/// A note under the steps: title and text.
pub struct Notice {
    pub title: Option<String>,
    pub text: String,
}

/// What pressing Check sign-in found.
pub enum Outcome {
    Account(Account),
    Failed(Notice),
}

/// The panel. `site` is the site a card asked about (empty from the
/// panel's own button); `saved` is what Settings holds now.
pub fn panel(site: &str, saved: Option<&Creds>, outcome: Option<&Outcome>) -> Builder {
    let mut tree = column()
        .id(ids::PANEL_ROOT)
        .child(heading(strings::t("login-title")))
        .child(caption(strings::t("login-intro")));
    if !site.is_empty() && saved.is_none_or(|saved| saved.site != site) {
        tree = tree.child(callout(
            Tone::Info,
            strings::ta("login-for-site", &[("site", site)]),
        ));
    }
    tree = tree
        .child(text(strings::t("login-step-token")))
        .child(row().child(
            button(ids::LOGIN_TOKEN_PAGE, strings::t("login-create-token")).look(ButtonLook::Ghost),
        ))
        .child(text(strings::t("login-step-settings")))
        .child(text(strings::t("login-step-check")));
    tree = tree.child(match saved {
        Some(saved) => caption(strings::ta(
            "login-saved",
            &[
                ("site", saved.site.as_str()),
                ("email", saved.email.as_str()),
            ],
        )),
        None => caption(strings::t("login-not-saved")),
    });
    match outcome {
        Some(Outcome::Account(account)) => {
            let name = if account.name.is_empty() {
                account.email.as_str()
            } else {
                account.name.as_str()
            };
            let site = saved.map(|saved| saved.site.as_str()).unwrap_or_default();
            tree = tree.child(
                callout(
                    Tone::Success,
                    strings::ta(
                        "login-signed-in-text",
                        &[("name", name), ("email", account.email.as_str())],
                    ),
                )
                .title(strings::ta("login-signed-in-title", &[("site", site)])),
            );
        }
        Some(Outcome::Failed(notice)) => {
            let note = callout(Tone::Danger, notice.text.clone());
            tree = tree.child(match &notice.title {
                Some(title) => note.title(title.clone()),
                None => note,
            });
        }
        None => {}
    }
    tree.child(
        row()
            .child(button(ids::LOGIN_CHECK, strings::t("login-check")).look(ButtonLook::Primary))
            .child(button(ids::LOGIN_CLOSE, strings::t("login-close")).look(ButtonLook::Ghost)),
    )
}

/// The note for a failed check of `site`.
pub fn notice_for(failure: &Failure, site: &str) -> Notice {
    let title = Some(strings::t("login-failed-title"));
    let text = match failure {
        Failure::BadSite => strings::t("login-bad-site"),
        Failure::Unauthorized | Failure::Forbidden => {
            strings::ta("login-rejected", &[("site", site)])
        }
        Failure::Offline | Failure::NotFound => strings::ta("login-unreachable", &[("site", site)]),
        Failure::TooMany => strings::t("too-many"),
        Failure::TooLarge => strings::t("too-large"),
        Failure::Status(code) => strings::ta("jira-returned", &[("code", &code.to_string())]),
        Failure::Refused(message) => message.clone(),
        Failure::NotSignedIn | Failure::OtherSite(_) => strings::t("login-missing"),
    };
    Notice { title, text }
}
