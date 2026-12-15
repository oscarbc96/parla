//! Profiles, own status and presence (`users.profile.*`, `users.info`, `users.setPresence`).
//! All endpoints are unverified against a capture; every field tolerates `null` and absence.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use crate::client::{FilePart, Retry};
use crate::{ApiError, Priority, WebClient, method};

/// `null` counts as the default (the server may send `"title": null`).
pub(crate) fn null_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// Own presence setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresenceMode {
    Auto,
    Away,
}

/// One person's profile: `users.profile.get` (fields, status) joined with `users.info` (zone,
/// bot and deleted flags).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileRaw {
    pub id: String,
    pub display_name: String,
    pub real_name: String,
    pub title: String,
    pub pronouns: String,
    pub tz: Option<String>,
    pub status_text: String,
    pub status_emoji: String,
    /// Unix seconds, `0` for none.
    pub status_expiration: i64,
    pub email: String,
    pub phone: String,
    /// Custom profile fields as `(id, label, value)`, empty values dropped, sorted by label.
    pub fields: Vec<(String, String, String)>,
    /// URL of the largest avatar served over https.
    pub image: Option<String>,
    pub is_bot: bool,
    pub deleted: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ProfileEnvelope {
    #[serde(deserialize_with = "null_default")]
    profile: ProfileBody,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ProfileBody {
    #[serde(deserialize_with = "null_default")]
    display_name: String,
    #[serde(deserialize_with = "null_default")]
    real_name: String,
    #[serde(deserialize_with = "null_default")]
    title: String,
    #[serde(deserialize_with = "null_default")]
    pronouns: String,
    #[serde(deserialize_with = "null_default")]
    email: String,
    #[serde(deserialize_with = "null_default")]
    phone: String,
    #[serde(deserialize_with = "null_default")]
    status_text: String,
    #[serde(deserialize_with = "null_default")]
    status_emoji: String,
    #[serde(deserialize_with = "null_default")]
    status_expiration: i64,
    image_192: Option<String>,
    image_512: Option<String>,
    image_72: Option<String>,
    image_48: Option<String>,
    /// An object keyed by field id, or `[]` when the person has none.
    fields: Value,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct InfoEnvelope {
    #[serde(deserialize_with = "null_default")]
    user: InfoUser,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct InfoUser {
    #[serde(deserialize_with = "null_default")]
    deleted: bool,
    #[serde(deserialize_with = "null_default")]
    is_bot: bool,
    tz: Option<String>,
}

fn fields_of(v: &Value) -> Vec<(String, String, String)> {
    let Some(o) = v.as_object() else {
        return Vec::new();
    };
    // Keyed by label so the order is by label, as before.
    let mut out: BTreeMap<String, (String, String)> = BTreeMap::new();
    for (id, f) in o {
        let label = f.get("label").and_then(Value::as_str).unwrap_or_default();
        let value = f.get("value").and_then(Value::as_str).unwrap_or_default();
        if !label.is_empty() && !value.is_empty() {
            out.insert(label.to_string(), (id.clone(), value.to_string()));
        }
    }
    out.into_iter().map(|(l, (id, v))| (id, l, v)).collect()
}

/// What an own-profile edit changes; `None` leaves a key out, `Some("")` clears it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileEditRaw {
    pub display_name: Option<String>,
    pub real_name: Option<String>,
    pub title: Option<String>,
    pub pronouns: Option<String>,
    /// Custom fields changed, as (field id, value).
    pub fields: Vec<(String, String)>,
}

/// An editable text field the workspace defines (`team.profile.get`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileFieldDefRaw {
    pub id: String,
    pub label: String,
    pub hint: String,
}

/// The most field definitions kept.
pub const MAX_FIELD_DEFS: usize = 50;

#[derive(Deserialize, Default)]
#[serde(default)]
struct TeamProfileEnvelope {
    #[serde(deserialize_with = "null_default")]
    profile: TeamProfileBody,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TeamProfileBody {
    #[serde(deserialize_with = "null_default")]
    fields: Vec<TeamField>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TeamField {
    #[serde(deserialize_with = "null_default")]
    id: String,
    #[serde(deserialize_with = "null_default")]
    label: String,
    #[serde(deserialize_with = "null_default")]
    hint: String,
    #[serde(rename = "type", deserialize_with = "null_default")]
    kind: String,
    #[serde(deserialize_with = "null_default")]
    is_hidden: bool,
    #[serde(deserialize_with = "null_default")]
    ordering: i64,
    options: TeamFieldOptions,
    permissions: TeamFieldPermissions,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TeamFieldOptions {
    #[serde(deserialize_with = "null_default")]
    is_protected: bool,
    #[serde(deserialize_with = "null_default")]
    is_scim: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TeamFieldPermissions {
    ui: Option<bool>,
}

#[derive(Deserialize, Default)]
struct PhotoId {
    #[serde(default)]
    id: String,
}

impl ProfileBody {
    fn image(&mut self) -> Option<String> {
        [
            self.image_192.take(),
            self.image_512.take(),
            self.image_72.take(),
            self.image_48.take(),
        ]
        .into_iter()
        .flatten()
        .find(|u| u.starts_with("https://"))
    }
}

impl WebClient {
    /// `users.profile.get` (with labels) and `users.info`, joined. Either failing fails the
    /// call; `user_not_found` stays an `ApiError::Slack`.
    pub async fn profile_get(&self, user: &str) -> Result<ProfileRaw, ApiError> {
        let profile_params = [("user", user), ("include_labels", "true")];
        let info_params = [("user", user)];
        let profile = self.call::<ProfileEnvelope>(
            method::USERS_PROFILE_GET,
            &profile_params,
            Priority::Visible,
        );
        let info = self.call::<InfoEnvelope>(method::USERS_INFO, &info_params, Priority::Visible);
        let (p, i) = futures::future::try_join(profile, info).await?;
        let mut b = p.profile;
        let image = b.image();
        Ok(ProfileRaw {
            id: user.to_string(),
            fields: fields_of(&b.fields),
            display_name: b.display_name,
            real_name: b.real_name,
            title: b.title,
            pronouns: b.pronouns,
            tz: i.user.tz.filter(|t| !t.is_empty()),
            status_text: b.status_text,
            status_emoji: b.status_emoji,
            status_expiration: b.status_expiration,
            email: b.email,
            phone: b.phone,
            image,
            is_bot: i.user.is_bot,
            deleted: i.user.deleted,
        })
    }

    /// `users.profile.set` of the status fields. Empty `text` and `emoji` with `0` clear it.
    /// `expiration` is unix seconds, `0` for none.
    pub async fn profile_set_status(
        &self,
        text: &str,
        emoji: &str,
        expiration: i64,
    ) -> Result<(), ApiError> {
        let profile = serde_json::json!({
            "status_text": text,
            "status_emoji": emoji,
            "status_expiration": expiration,
        })
        .to_string();
        self.call_ok(
            method::USERS_PROFILE_SET,
            &[("profile", profile.as_str())],
            Priority::User,
            Retry::Write,
        )
        .await
    }

    /// `users.profile.set` of the changed profile keys only: `fields` goes in only when some
    /// field changed, as `{"<id>": {"value": v, "alt": ""}}`.
    pub async fn profile_set(&self, edit: &ProfileEditRaw) -> Result<(), ApiError> {
        let mut o = serde_json::Map::new();
        for (k, v) in [
            ("display_name", &edit.display_name),
            ("real_name", &edit.real_name),
            ("title", &edit.title),
            ("pronouns", &edit.pronouns),
        ] {
            if let Some(v) = v {
                o.insert(k.to_string(), Value::String(v.clone()));
            }
        }
        if !edit.fields.is_empty() {
            let fields: serde_json::Map<String, Value> = edit
                .fields
                .iter()
                .map(|(id, v)| (id.clone(), serde_json::json!({"value": v, "alt": ""})))
                .collect();
            o.insert("fields".to_string(), Value::Object(fields));
        }
        let profile = Value::Object(o).to_string();
        self.call_ok(
            method::USERS_PROFILE_SET,
            &[("profile", profile.as_str())],
            Priority::User,
            Retry::Write,
        )
        .await
    }

    /// `team.profile.get`: the workspace's profile fields a person may edit as text, in
    /// display order (text type, shown, writable in the UI, not protected or SCIM-managed).
    pub async fn team_profile_fields(&self) -> Result<Vec<ProfileFieldDefRaw>, ApiError> {
        let r = self
            .call::<TeamProfileEnvelope>(method::TEAM_PROFILE_GET, &[], Priority::Visible)
            .await?;
        let mut fields: Vec<TeamField> = r
            .profile
            .fields
            .into_iter()
            .filter(|f| {
                f.kind == "text"
                    && !f.id.is_empty()
                    && !f.is_hidden
                    && f.permissions.ui != Some(false)
                    && !f.options.is_protected
                    && !f.options.is_scim
            })
            .collect();
        fields.sort_by_key(|f| f.ordering);
        fields.truncate(MAX_FIELD_DEFS);
        Ok(fields
            .into_iter()
            .map(|f| ProfileFieldDefRaw {
                id: f.id,
                label: f.label,
                hint: f.hint,
            })
            .collect())
    }

    /// `users.preparePhoto`: uploads the image (multipart part `image`) and returns the
    /// pending photo id for [`set_photo`](Self::set_photo).
    pub async fn prepare_photo(
        &self,
        bytes: Vec<u8>,
        file_name: &str,
        mime: &str,
    ) -> Result<String, ApiError> {
        let file = FilePart {
            name: "image",
            file_name: file_name.to_string(),
            mime: mime.to_string(),
            bytes: bytes::Bytes::from(bytes),
        };
        let r: PhotoId = self
            .call_write_file(method::USERS_PREPARE_PHOTO, &[], &file, Priority::User)
            .await?;
        Ok(r.id)
    }

    /// `users.setPhoto`: makes the prepared image `id` the photo, cropped to the square at
    /// (`x`, `y`) of side `w` pixels.
    pub async fn set_photo(&self, id: &str, x: u32, y: u32, w: u32) -> Result<(), ApiError> {
        let (x, y, w) = (x.to_string(), y.to_string(), w.to_string());
        self.call_ok(
            method::USERS_SET_PHOTO,
            &[("id", id), ("crop_x", &x), ("crop_y", &y), ("crop_w", &w)],
            Priority::User,
            Retry::Write,
        )
        .await
    }

    /// `users.deletePhoto`.
    pub async fn delete_photo(&self) -> Result<(), ApiError> {
        self.call_ok(
            method::USERS_DELETE_PHOTO,
            &[],
            Priority::User,
            Retry::Write,
        )
        .await
    }

    /// `users.setPresence`.
    pub async fn set_presence(&self, mode: PresenceMode) -> Result<(), ApiError> {
        let presence = match mode {
            PresenceMode::Auto => "auto",
            PresenceMode::Away => "away",
        };
        self.call_ok(
            method::USERS_SET_PRESENCE,
            &[("presence", presence)],
            Priority::User,
            Retry::Write,
        )
        .await
    }
}
