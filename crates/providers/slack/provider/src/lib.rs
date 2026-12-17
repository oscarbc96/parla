//! The Slack provider: implements `domain::ChatProvider` and
//! `domain::ProviderFactory` on top of `slack_api`, `slack_realtime`,
//! `slack_auth` and `slack_markup`. Slack types are mapped to neutral
//! `domain` types here and never leave this crate.

i18n::namespace!("slack");

mod call_gestures;
mod channel_admin;
mod drafts;
mod ext;
mod factory;
mod files;
mod huddles;
mod interact;
mod lists;
mod map;
mod orgs;
mod permalink;
mod photo;
mod provider;
mod reminders;
mod search;
mod sections;
pub mod sign_in;

pub use call_gestures::SlackGestureCodec;
pub use ext::{SlackCodec, SlackConversationExt, SlackMessageExt, SlackParser};
pub use factory::{CredentialBackend, CredentialSource, SlackFactory, factory, refresh_account};
pub use files::map_file;
pub use interact::SentTokens;
pub use map::{
    Home, group_dm_fallback_open, map_conversation, map_events_as, map_message, map_message_as,
    map_user, map_user_in,
};
pub use permalink::{LINK_SCHEMES, parse_permalink};
pub use provider::{ConnTune, SlackProvider, WsOptions, user_in_call_external_id};
pub use search::{snippet, to_query};
pub use sign_in::SlackSignIn;

/// The provider catalog (namespace `slack`): error texts and the unofficial notice.
pub fn catalog() -> &'static i18n::Catalog {
    &CATALOG
}
