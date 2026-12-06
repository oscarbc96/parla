//! People (§9.1).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Id, Member, Status};

/// `GET /members/{u}/profile`: the member plus profile fields.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MemberProfile {
    #[serde(flatten)]
    pub member: Member,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pronouns: Option<String>,
    /// How to say the name (at most 100 characters of text).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pronunciation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    /// The member's own language for the server's pages and mail (`en`,
    /// `es` or `ca`); only in the member's own profile (capability
    /// `server_languages`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, Value>,
}

/// `PATCH /v1/me/profile`: absent leaves a field, `null` clears it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatchProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::nullable"
    )]
    pub real_name: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::nullable"
    )]
    pub title: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::nullable"
    )]
    pub pronouns: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::nullable"
    )]
    pub pronunciation: Option<Option<String>>,
    /// `en`, `es`, `ca` or `null` (capability `server_languages`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::nullable"
    )]
    pub language: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::nullable"
    )]
    pub tz: Option<Option<String>>,
    /// File id of the new avatar.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::nullable"
    )]
    pub avatar_file: Option<Option<Id>>,
    /// Loosely validated phone number; `null` or an empty string clears it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::nullable"
    )]
    pub phone: Option<Option<String>>,
    /// The workspace the field values belong to; required with `fields`
    /// (the caller must be a member).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<BTreeMap<String, Value>>,
}

/// `PUT /v1/me/status` body: a status, or `null` (as `Option<Status>`) to clear.
pub type PutStatus = Option<Status>;

string_enum!(PresenceSetting { Auto = "auto", Away = "away" });

/// `PUT /v1/me/presence`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Presence {
    pub setting: PresenceSetting,
}

/// `GET /dnd?users=`: do-not-disturb state by user id.
pub type DndMap = BTreeMap<Id, crate::Dnd>;

/// `GET /user-groups` item (the document gives no shape).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserGroup {
    pub id: Id,
    pub handle: String,
    pub name: String,
    #[serde(default)]
    pub member_ids: Vec<Id>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Channels the people who join the group are added to (at most 20).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_conversation_ids: Vec<Id>,
    /// A disabled group cannot be mentioned; it keeps its members.
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub disabled: bool,
}

/// One day of the week in a do-not-disturb schedule: `mon` to `sun`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DndSchedule {
    /// `HH:MM`, 24 hours, in the user's time zone.
    pub start: String,
    /// `HH:MM`; at or before `start` it means the next day.
    pub end: String,
    /// Days the window starts on: `mon`, `tue`, `wed`, `thu`, `fri`, `sat`, `sun`.
    pub days: Vec<String>,
}

/// `PUT /v1/me/dnd`: an absent field is left alone, `null` clears it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PutDnd {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::nullable"
    )]
    pub snooze_until: Option<Option<crate::Micros>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::nullable"
    )]
    pub schedule: Option<Option<DndSchedule>>,
    /// Whether senders may "notify anyway" (default true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_notify_anyway: Option<bool>,
    /// Replaces the VIP list (at most 50 people).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vips: Option<Vec<Id>>,
}

/// A custom profile field a workspace defines.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProfileField {
    pub id: String,
    pub label: String,
    /// `text` (default), `date` (`YYYY-MM-DD`), `link` (an http or https URL),
    /// `choice` (one of `options`) or `person` (a member id).
    #[serde(
        rename = "type",
        default = "text_kind",
        skip_serializing_if = "is_text_kind"
    )]
    pub kind: String,
    /// A short help text shown beside the field (at most 200 characters).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// Fields are listed by `order`, then as defined.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub order: i64,
    /// The values of a `choice` field (1 to 20).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
}

fn text_kind() -> String {
    "text".into()
}

fn is_text_kind(k: &String) -> bool {
    k == "text"
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// `GET /settings`, and the writable part of `PATCH /settings`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceSettings {
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profile_fields: Vec<ProfileField>,
}

/// `POST /user-groups`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateUserGroup {
    pub handle: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub member_ids: Vec<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_conversation_ids: Vec<Id>,
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub disabled: bool,
}

/// `PATCH /user-groups/{id}`; `member_ids` replaces the membership.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatchUserGroup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_ids: Option<Vec<Id>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_conversation_ids: Option<Vec<Id>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
}

/// `PATCH /admin/members/{u}`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatchAdminMember {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deactivated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub real_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pronouns: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}
