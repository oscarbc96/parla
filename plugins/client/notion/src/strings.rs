//! Every string the user can see. The text lives in the plugin catalog
//! (`i18n/*.ftl`) and is read through [`t`] and [`ta`].

/// A string of the plugin's catalog in the app's language. A key the host
/// does not know comes back as the key itself.
pub fn t(key: &str) -> String {
    ta(key, &[])
}

/// [`t`] with `{ $name }` placeholders filled.
pub fn ta(key: &str, args: &[(&str, &str)]) -> String {
    parla_client_plugin_sdk::host::t(key, args).unwrap_or_else(|_| key.to_string())
}

fn plural(n: u64, base: &str) -> String {
    let key = format!("{base}-{}", if n == 1 { "one" } else { "other" });
    ta(&key, &[("n", &n.to_string())])
}

pub fn minutes_ago(n: u64) -> String {
    plural(n, "n-minutes-ago")
}

pub fn hours_ago(n: u64) -> String {
    plural(n, "n-hours-ago")
}

pub fn days_ago(n: u64) -> String {
    plural(n, "n-days-ago")
}

pub fn on_date(date: &str) -> String {
    ta("on-date", &[("date", date)])
}

/// "Edited 3 hours ago" and, with a name, "Edited 3 hours ago by Marta Vidal".
pub fn edited(when: &str, by: &str) -> String {
    if by.is_empty() {
        ta("edited", &[("when", when)])
    } else {
        ta("edited-by", &[("when", when), ("name", by)])
    }
}

/// "Name: value" for a property, in a chip or a line of the panel.
pub fn property(name: &str, value: &str) -> String {
    ta("property", &[("name", name), ("value", value)])
}

pub fn yes_no(on: bool) -> String {
    t(if on { "yes" } else { "no" })
}

/// "Try again in 30 seconds"; the plain text when Notion gave no delay.
pub fn too_many(seconds: Option<u32>) -> String {
    match seconds {
        Some(seconds) => ta("too-many-wait", &[("seconds", &seconds.to_string())]),
        None => t("too-many"),
    }
}

/// "Unsupported block: image".
pub fn block_unsupported(kind: &str) -> String {
    ta("block-unsupported", &[("kind", kind)])
}

/// "Signed in as Parla bot".
pub fn signed_in_as(name: &str) -> String {
    ta("login-signed-in-as", &[("name", name)])
}

pub fn kind_line(row: bool) -> String {
    t(if row { "kind-row" } else { "kind-page" })
}

pub fn confirm_comment(title: &str) -> String {
    ta("confirm-comment", &[("title", title)])
}

pub fn confirm_new(database: &str) -> String {
    ta("confirm-new", &[("database", database)])
}

pub fn created_text(title: &str) -> String {
    ta("new-created-text", &[("title", title)])
}
