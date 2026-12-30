//! Typed client for the Slack web-client API. Provider crate of the
//! Slack provider.

mod activity;
mod app_commands;
mod bookmarks;
mod boot;
mod channel_admin;
mod client;
pub mod dnd;
mod drafts;
mod emoji;
mod error;
mod files;
mod huddles;
mod inbox;
mod interact;
mod later;
mod limit;
mod lists;
mod megaphone;
pub mod method;
mod page;
mod people;
mod pins;
mod prefs;
mod reactions;
mod reads;
mod retry;
mod saved;
mod scheduled;
mod search;
mod secret;
mod sections;
mod signin;
mod team;
mod threads;
pub mod types;
mod usergroups;
pub mod validate;
mod writes;

pub use activity::{
    ActivityLatest, ActivityMessage, ActivityRaw, ActivityReaction, ActivityThread,
};
pub use app_commands::{AppCommandFailure, AppCommandRaw, plain_blocks};
pub use bookmarks::BookmarkRaw;
pub use client::{ClientConfig, DEFAULT_USER_AGENT, WebClient};
pub use dnd::DndRaw;
pub use drafts::{DraftDestination, DraftRaw};
pub use error::{AUTH_ERRORS, ApiError};
pub use files::{ClipFile, FileHosts, SharedClips, UploadContent, is_file_host};
pub use huddles::{Capability, HISTORY_LIMIT, Huddles, Room, RoomsJoin};
pub use inbox::{InboxPage, InboxRaw};
pub use interact::{AppActionRaw, AppActionsRaw, AttachmentAction, BlockAction, ViewSubmitted};
pub use later::{LaterItem, LaterPage, LaterTarget};
pub use limit::RateLimits;
pub use lists::{
    ListChoice, ListColumnDef, ListColumnOptions, ListField, ListInfo, ListLink, ListRecord,
    ListView, ListViewColumn,
};
pub use megaphone::SessionWarning;
pub use method::{Method, Priority, Tier};
pub use page::{Paged, ResponseMetadata};
pub use people::{PresenceMode, ProfileEditRaw, ProfileFieldDefRaw, ProfileRaw};
pub use pins::PinRaw;
pub use prefs::{ChannelPrefRaw, NotifyPrefsRaw};
pub use saved::{SavedPage, SavedRaw, SavedUpdate};
pub use scheduled::ScheduledRaw;
pub use search::{SearchFile, SearchMessage, SearchResults};
pub use secret::{CredentialError, Secret, SessionCookie, XoxcToken};
pub use sections::ChannelSection;
pub use signin::{SigninWorkspace, find_workspaces};
pub use team::{TeamInfo, TeamName};
pub use types::{
    AuthTest, Boot, BootSelf, BootTeam, Bot, BotProfile, ChannelCount, Conversation, Counts,
    Edited, EnterpriseUser, File, HistoryPage, Message, Profile, ReactionRaw, ThreadCounts, Thumb,
    User,
};
pub use usergroups::UserGroupRaw;
pub use writes::PostedMessage;

/// Recorder for `PARLA_RECORD=<dir>` with the Slack rules; `None` unless set (debug builds only).
pub fn recorder_from_env() -> Option<std::sync::Arc<redact::record::Recorder>> {
    redact::record::Recorder::from_env(std::sync::Arc::new(slack_redact::Rules::default()))
        .map(std::sync::Arc::new)
}
