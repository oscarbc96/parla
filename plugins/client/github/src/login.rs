//! GitHub's OAuth device flow: the only sign-in the plugin has. The user
//! opens a code on github.com, authorizes Parla, and the token is kept in
//! the system keychain through the host's `secrets` API. No local program is
//! run and no client secret is needed.
//!
//! A GitHub OAuth app's client ID is public, but Parla cannot ship one for
//! every installation: the first sign-in asks for it and keeps it with the
//! plugin's own secrets.

use parla_client_plugin_sdk::host::http::{self, Method, Request};
use parla_client_plugin_sdk::host::secrets;
#[cfg(test)]
use parla_client_plugin_sdk::host::settings::{self, SettingValue};
use parla_client_plugin_sdk::view::{
    Builder, ButtonLook, Tone, button, callout, caption, code, column, heading, row, text,
};
use serde_json::Value;

use crate::api::{self, Failure};
use crate::ids;
use crate::strings;

const DEVICE_CODE: &str = "https://github.com/login/device/code";
const ACCESS_TOKEN: &str = "https://github.com/login/oauth/access_token";
const TIMEOUT_MS: u32 = 15_000;
const TOKEN_SECRET: &str = "token";
/// Scopes the plugin uses: private pull requests, issues and gists.
const SCOPE: &str = "repo gist";
/// The public client ID of Parla's own GitHub OAuth app. Fill this when the
/// app is registered; while it is empty the sign-in panel asks the user for
/// one. A build can override it with `PARLA_GITHUB_CLIENT_ID=<id>`.
const APP_CLIENT_ID: &str = "Ov23lil93ZNVP9OfFlVF";
const DEFAULT_CLIENT_ID: &str = match option_env!("PARLA_GITHUB_CLIENT_ID") {
    Some(id) => id,
    None => APP_CLIENT_ID,
};

/// The part of an open sign-in the next poll needs.
#[derive(Clone, Debug)]
pub struct Session {
    pub view: String,
    pub client: String,
    pub device: String,
    pub user_code: String,
    pub uri: String,
    pub interval: u64,
    pub expires_at: Option<i64>,
}

/// What one poll of the token endpoint says.
pub enum Poll {
    Pending,
    SlowDown(u64),
    Token(String),
    Denied,
    Expired,
    Refused(String),
}

pub struct Device {
    pub device: String,
    pub user_code: String,
    pub uri: String,
    pub interval: u64,
    pub expires_at: Option<i64>,
}

/// Parla's own client ID, baked into the official package. A user cannot
/// substitute another one: the sign-in panel never asks for a client ID.
pub fn client_id() -> Option<String> {
    // Unit tests choose an ID through the fake host.
    #[cfg(test)]
    if let Ok(Some(SettingValue::Text(id))) = settings::setting("client_id")
        && !id.trim().is_empty()
    {
        return Some(id.trim().to_owned());
    }
    let baked = DEFAULT_CLIENT_ID.trim();
    (!baked.is_empty()).then(|| baked.to_owned())
}

/// The user's authorized-app page, where an org restriction or a missing
/// SAML grant can be approved.
pub fn app_access_url() -> Option<String> {
    client_id().map(|id| format!("https://github.com/settings/connections/applications/{id}"))
}

pub fn save_token(token: &str) -> Result<(), Failure> {
    // Answers kept for the old token are not for the new one.
    api::clear_cache();
    secrets::secret_set(TOKEN_SECRET, token.trim()).map_err(api::host_failure)
}

pub fn sign_out() -> Result<(), Failure> {
    api::clear_cache();
    secrets::secret_delete(TOKEN_SECRET).map_err(api::host_failure)
}

pub fn start(client: &str) -> Result<Device, Failure> {
    let value = form(DEVICE_CODE, &[("client_id", client), ("scope", SCOPE)])?;
    let device = text_of(&value, "device_code");
    let user_code = text_of(&value, "user_code");
    let uri = text_of(&value, "verification_uri");
    if device.is_empty() || user_code.is_empty() {
        return Err(Failure::Refused(strings::t("login-failed-text")));
    }
    let interval = value
        .get("interval")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .max(1);
    let expires_in = value
        .get("expires_in")
        .and_then(Value::as_u64)
        .unwrap_or(900);
    Ok(Device {
        device,
        user_code,
        uri: if uri.is_empty() {
            strings::LOGIN_DEVICE_URL.into()
        } else {
            uri
        },
        interval,
        expires_at: crate::time::now().map(|now| now + (expires_in as i64) * 1_000),
    })
}

pub fn poll(client: &str, device: &str) -> Result<Poll, Failure> {
    let value = form(
        ACCESS_TOKEN,
        &[
            ("client_id", client),
            ("device_code", device),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ],
    )?;
    if let Some(token) = value
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|token| !token.trim().is_empty())
    {
        return Ok(Poll::Token(token.to_owned()));
    }
    match value
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "authorization_pending" => Ok(Poll::Pending),
        // GitHub does not always send the new interval; zero tells the
        // panel to add five seconds to the one it already has.
        "slow_down" => Ok(Poll::SlowDown(
            value.get("interval").and_then(Value::as_u64).unwrap_or(0),
        )),
        "expired_token" => Ok(Poll::Expired),
        "access_denied" => Ok(Poll::Denied),
        other => {
            let description = value
                .get("error_description")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .unwrap_or(other);
            Ok(Poll::Refused(description.chars().take(200).collect()))
        }
    }
}

fn text_of(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// Posts an `application/x-www-form-urlencoded` body and reads the JSON
/// answer. GitHub answers JSON only when asked for it.
fn form(url: &str, fields: &[(&str, &str)]) -> Result<Value, Failure> {
    let body = fields
        .iter()
        .map(|(key, value)| format!("{}={}", api::encode(key), api::encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    let response = http::fetch(&Request {
        method: Method::Post,
        url: url.into(),
        headers: vec![
            ("accept".into(), "application/json".into()),
            (
                "content-type".into(),
                "application/x-www-form-urlencoded".into(),
            ),
        ],
        body: Some(body.into_bytes()),
        timeout_ms: TIMEOUT_MS,
    })
    .map_err(api::host_failure)?;
    let value: Value =
        serde_json::from_slice(&response.body).map_err(|_| Failure::Status(response.status))?;
    if !(200..=299).contains(&response.status) {
        let message = value
            .get("error_description")
            .or_else(|| value.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .chars()
            .take(200)
            .collect::<String>();
        return Err(if message.is_empty() {
            Failure::Status(response.status)
        } else {
            Failure::Refused(message)
        });
    }
    Ok(value)
}

/// A development build without Parla's client ID. The official package
/// always has one.
pub fn not_configured() -> Builder {
    column()
        .child(heading(strings::t("login-title")))
        .child(
            callout(Tone::Danger, strings::t("login-not-configured-text"))
                .title(strings::t("login-not-configured-title")),
        )
        .child(
            row().child(
                button(ids::LOGIN_CLOSE, strings::t("login-close")).look(ButtonLook::Primary),
            ),
        )
}

/// The code the user has to enter on GitHub, and the browser button.
pub fn waiting(user_code: &str, uri: &str) -> Builder {
    column()
        .child(heading(strings::t("login-title")))
        .child(text(strings::t("login-code-text")))
        .child(code(user_code, Some("plaintext")))
        .child(caption(strings::t("login-code-expires")))
        .child(
            row()
                .child(button(ids::LOGIN_OPEN, strings::t("login-open")).look(ButtonLook::Primary))
                .child(button(ids::LOGIN_COPY, strings::t("login-copy-code"))),
        )
        .child(caption(strings::t("login-waiting")))
        .child(caption(uri))
}

pub fn signed_in() -> Builder {
    column()
        .child(heading(strings::t("login-signed-in-title")))
        .child(callout(Tone::Success, strings::t("login-signed-in-text")))
        .child(
            row()
                .child(
                    button(ids::LOGIN_CLOSE, strings::t("login-close")).look(ButtonLook::Primary),
                )
                .child(
                    button(ids::LOGIN_SIGNOUT, strings::t("login-sign-out"))
                        .look(ButtonLook::Ghost),
                ),
        )
}

pub fn signed_out() -> Builder {
    column()
        .child(heading(strings::t("login-signed-out-title")))
        .child(callout(Tone::Success, strings::t("login-signed-out-text")))
        .child(
            row()
                .child(
                    button(ids::LOGIN_RETRY, strings::t("login-retry")).look(ButtonLook::Primary),
                )
                .child(button(ids::LOGIN_CLOSE, strings::t("login-close")).look(ButtonLook::Ghost)),
        )
}

pub fn failure(title: &str, text: &str) -> Builder {
    column()
        .child(heading(strings::t("login-title")))
        .child(callout(Tone::Danger, text.to_owned()).title(title.to_owned()))
        .child(
            row()
                .child(
                    button(ids::LOGIN_RETRY, strings::t("login-retry")).look(ButtonLook::Primary),
                )
                .child(button(ids::LOGIN_CLOSE, strings::t("login-close")).look(ButtonLook::Ghost)),
        )
}

pub fn expired() -> Builder {
    failure(
        &strings::t("login-expired-title"),
        &strings::t("login-expired-text"),
    )
}

pub fn denied() -> Builder {
    failure(
        &strings::t("login-denied-title"),
        &strings::t("login-denied-text"),
    )
}

pub fn failed(failure: &Failure) -> Builder {
    failure_with(&strings::t("login-failed-title"), failure)
}

pub fn failure_with(title: &str, why: &Failure) -> Builder {
    let text = match why {
        Failure::NotSignedIn => strings::t("login-failed-text"),
        Failure::Offline => strings::t("offline"),
        Failure::TooMany => strings::t("too-many"),
        Failure::TooLarge => strings::t("too-large"),
        Failure::NotFound => strings::t("not-found"),
        Failure::Refused(reason) => reason.clone(),
        Failure::Status(_) => strings::t("login-failed-text"),
    };
    failure(title, &text)
}
