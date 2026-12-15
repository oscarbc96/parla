//! Profiles, status, presence setting, do-not-disturb and notification levels.

use std::sync::Arc;

use crate::ids::UserId;
use crate::rich::{EmojiRef, ImageRef};

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub emoji: Option<EmojiRef>,
    pub text: Arc<str>,
    /// Unix seconds.
    pub expires: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresenceSetting {
    Auto,
    Away,
}

/// One custom profile field with a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileField {
    /// The provider's id for the field (what an edit addresses).
    pub id: Arc<str>,
    pub label: Arc<str>,
    pub value: Arc<str>,
}

/// An editable text field the workspace defines for profiles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileFieldDef {
    pub id: Arc<str>,
    pub label: Arc<str>,
    pub hint: Arc<str>,
}

/// The most field definitions held.
pub const MAX_PROFILE_FIELD_DEFS: usize = 50;

/// A change of the own profile: only what changed is `Some`; `Some("")`
/// clears the value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileEdit {
    pub display_name: Option<Arc<str>>,
    pub real_name: Option<Arc<str>>,
    pub title: Option<Arc<str>>,
    pub pronouns: Option<Arc<str>>,
    /// Custom fields changed, as (field id, new value).
    pub fields: Vec<(Arc<str>, Arc<str>)>,
}

/// Which own-profile write failed last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileWriteKind {
    Save,
    Photo,
    RemovePhoto,
}

#[derive(Clone, Debug)]
pub struct Profile {
    pub user: UserId,
    /// The name shown: the user's own display name, else the real name.
    pub display_name: Arc<str>,
    /// The display name the user set themselves (empty when none): what the
    /// profile editor prefills.
    pub own_display_name: Arc<str>,
    pub real_name: Arc<str>,
    pub title: Option<Arc<str>>,
    pub pronouns: Option<Arc<str>>,
    /// IANA time zone name.
    pub tz: Option<Arc<str>>,
    pub status: Option<Status>,
    pub email: Option<Arc<str>>,
    pub phone: Option<Arc<str>>,
    pub fields: Vec<ProfileField>,
    pub image: Option<ImageRef>,
    pub is_bot: bool,
    pub deleted: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DndStatus {
    pub enabled: bool,
    pub next_start: Option<i64>,
    pub next_end: Option<i64>,
    pub snooze_until: Option<i64>,
}

impl DndStatus {
    /// Snoozed, or enabled and inside `[next_start, next_end)` (unix seconds).
    pub fn active(&self, now: i64) -> bool {
        if self.snooze_until.is_some_and(|until| now < until) {
            return true;
        }
        self.enabled
            && matches!((self.next_start, self.next_end),
                (Some(s), Some(e)) if s <= now && now < e)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NotifyLevel {
    #[default]
    Default,
    All,
    Mentions,
    Nothing,
}

/// What Parla keeps per conversation beyond the provider's level and mute
/// flag. Local only: no provider is asked. The default is "no entry".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NotifyExtras {
    /// Replies in followed threads do not notify (a mention still does).
    pub threads_off: bool,
    /// Notifications of this conversation are silent.
    pub sound_off: bool,
    /// Muted until this unix time (a stored deadline, so it survives a restart).
    pub mute_until: Option<i64>,
}

impl NotifyExtras {
    /// The timed mute holds at `now` (unix seconds).
    pub fn muted_at(&self, now: i64) -> bool {
        self.mute_until.is_some_and(|until| now < until)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConversationPrefs {
    pub level: NotifyLevel,
    pub muted: bool,
}
