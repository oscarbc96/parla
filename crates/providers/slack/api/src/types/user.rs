use serde::Deserialize;
use serde_json::Value;

use crate::page::{Paged, ResponseMetadata};
use crate::people::null_default;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Profile {
    #[serde(deserialize_with = "null_default")]
    pub display_name: String,
    #[serde(deserialize_with = "null_default")]
    pub real_name: String,
    pub image_48: Option<String>,
    pub image_72: Option<String>,
    pub image_192: Option<String>,
    pub image_512: Option<String>,
    #[serde(deserialize_with = "null_default")]
    pub status_text: String,
    /// `:name:` form, empty for none.
    #[serde(deserialize_with = "null_default")]
    pub status_emoji: String,
    /// Unix seconds, `0` for none.
    #[serde(deserialize_with = "null_default")]
    pub status_expiration: i64,
    /// Job title; empty for none.
    #[serde(deserialize_with = "null_default")]
    pub title: String,
    #[serde(deserialize_with = "null_default")]
    pub email: String,
    #[serde(deserialize_with = "null_default")]
    pub phone: String,
    #[serde(deserialize_with = "null_default")]
    pub pronouns: String,
    /// The values of the custom fields, when the payload has them.
    #[serde(deserialize_with = "field_values")]
    pub fields: Vec<String>,
}

/// `{"<id>": {"value": ..}}`; anything else (`null`, `[]`) is no fields.
fn field_values<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let fields = Value::deserialize(d)?;
    Ok(fields
        .as_object()
        .into_iter()
        .flat_map(|o| o.values())
        .filter_map(|f| f.get("value")?.as_str())
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .collect())
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct User {
    #[serde(deserialize_with = "null_default")]
    pub id: String,
    #[serde(deserialize_with = "null_default")]
    pub name: String,
    #[serde(deserialize_with = "null_default")]
    pub deleted: bool,
    #[serde(deserialize_with = "null_default")]
    pub is_bot: bool,
    pub tz: Option<String>,
    #[serde(deserialize_with = "null_default")]
    pub profile: Profile,
    /// The workspace the person belongs to; empty when the payload omits it.
    #[serde(deserialize_with = "null_default")]
    pub team_id: String,
    /// Present on Enterprise Grid: the organisation the person belongs to.
    pub enterprise_user: Option<EnterpriseUser>,
}

/// `enterprise_user` of a user object (Enterprise Grid).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct EnterpriseUser {
    #[serde(deserialize_with = "null_default")]
    pub enterprise_id: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct UsersPage {
    pub members: Vec<User>,
    pub response_metadata: Option<ResponseMetadata>,
}

impl Paged for UsersPage {
    fn next_cursor(&self) -> Option<&str> {
        self.response_metadata.as_ref()?.next_cursor.as_deref()
    }
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct UserInfo {
    pub user: User,
}

/// `bots.info`: a bot's display name.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Bot {
    pub id: String,
    pub name: String,
    pub deleted: bool,
    pub user_id: Option<String>,
    /// The bot's icons (`image_36`, `image_48`, `image_72`).
    #[serde(deserialize_with = "crate::people::null_default")]
    pub icons: BotIcons,
}

/// A bot's icon URLs; each is `None` when absent.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct BotIcons {
    pub image_36: Option<String>,
    pub image_48: Option<String>,
    pub image_72: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct BotInfo {
    pub bot: Bot,
}
