//! A person's profile for the phone apps: names, title, presence, status,
//! local time, custom fields and what "Message" does. The core's rules decide
//! everything (what shows, when a status ends, which presence it is); the
//! text is localised here, and the apps only draw it.

use std::sync::Arc;

use domain::rich_view;
use domain::timeline::hour_cycle;
use domain::{DndStatus, PresenceSetting, Profile, UserId, WorkspaceState};
use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::timeline::{Cx, RunBlockKind, TextRun, text};

/// What the app asks a profile view to show.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProfileRequest {
    /// The user id, as in `Session.open_profile`.
    pub user: String,
    /// Unix seconds "now": status expiry and the local time read from it.
    pub now: i64,
    /// The IANA zone of the viewer (the person looking at the profile), not of
    /// the one shown: their local time shows only when it differs from this.
    /// An unknown one reads as UTC.
    pub tz: String,
}

/// Where the profile's load stands.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ProfileTop {
    /// The profile is in flight (only the directory's name is known).
    Loading,
    /// Loading failed and nothing is cached: show `line` and a retry button
    /// calling `Session.retry_profile`, labelled `retry_label`.
    Failed { line: String, retry_label: String },
    /// The profile is held; every field of the view is set.
    Loaded,
}

/// How present a person is. The core decides, first match wins:
/// `Offline` for a deactivated account (it wins over everything);
/// `Dnd` when their do-not-disturb is on now; `Active` or `Away` from the
/// provider's presence (for the signed-in user, from their own setting:
/// auto is active); `Unknown` when it is not known (the provider does not
/// report presence, or nothing came yet).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PresenceKind {
    Active,
    Away,
    Dnd,
    Offline,
    Unknown,
}

/// A person's presence and its localised name.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PresenceView {
    pub kind: PresenceKind,
    /// "Active", "Away", "Do not disturb", "Offline" or "Unknown".
    pub label: String,
}

/// A custom status, shown only until it ends.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct StatusView {
    /// The emoji glyph (or `:shortcode:` for a custom one).
    pub emoji: Option<String>,
    pub text: String,
    /// "Until 15:30", or with the date when it ends another day; `None` when
    /// it does not end.
    pub until_label: Option<String>,
}

/// One custom profile field.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProfileFieldView {
    pub label: String,
    /// The value as runs; links and people in it are tappable with
    /// `Workspaces.tap`.
    pub value: Vec<TextRun>,
}

/// A profile as it stands now.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProfileView {
    pub top: ProfileTop,
    /// The name shown: display name, else real name, else "Unknown".
    pub name: String,
    /// The real name when it differs from `name`.
    pub secondary_name: Option<String>,
    pub title: Option<String>,
    pub pronouns: Option<String>,
    /// The avatar's letters (the image is not carried over the bridge).
    pub avatar: String,
    pub presence: PresenceView,
    /// The custom status, only while it has not ended at the request's `now`.
    pub status: Option<StatusView>,
    /// "17:42 · Tokyo (8 hours ahead)"; `None` when their zone is the
    /// request's (same offset now) or unknown.
    pub local_time_label: Option<String>,
    /// "In a call" while they are in a live call.
    pub in_live_call_label: Option<String>,
    /// The custom fields that have a value.
    pub fields: Vec<ProfileFieldView>,
    /// The profile is the signed-in user's.
    pub is_own: bool,
    /// "Message" can be offered: not the own profile, not a deactivated
    /// account, and a direct message exists or the provider can open one.
    pub can_message: bool,
    /// The label of the "Message" button ("Message").
    pub message_label: String,
    /// "Deactivated" for a deactivated account; `None` otherwise.
    pub deactivated_label: Option<String>,
    /// Why the last "Message" from this profile did not open a conversation
    /// (the provider refused or the call failed); cleared by the next
    /// `message_person`. `None` otherwise.
    pub message_error: Option<String>,
    /// `Session.message_person` returned `Pending` and the direct message
    /// is not there yet and has not failed. Set before that call returns
    /// (and an older `message_error` is hidden from then on); cleared when
    /// the direct message exists, the error lands, the provider stops, the
    /// app closes the profile or shows another one. Every change of it
    /// fires `ChangeKind::Profile`. Drive a spinner from this alone, and
    /// give it `message_busy_label` as its accessibility value.
    pub message_pending: bool,
    /// Localised, what the spinner of a pending "Message" tells a screen
    /// reader ("Opening the conversation"); always set.
    pub message_busy_label: String,
    /// The direct message with them, once it exists.
    pub dm_conversation: Option<String>,
    /// Localised, one phrase for a screen reader: name, secondary name,
    /// title, pronouns, presence, status.
    pub accessibility_label: String,
    /// Unix seconds when a text on show next changes (the next minute of the
    /// local time, a status ending, the next local midnight while a status
    /// end shows its date, a do-not-disturb starting or ending);
    /// pull the view again then. `None` when nothing changes by itself.
    pub refresh_at: Option<i64>,
}

/// What `Session.message_person` did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum MessageOutcome {
    /// The direct message exists: open this conversation.
    Open { conversation: String },
    /// The core is opening it: `ProfileView.dm_conversation` turns `Some`
    /// and `ChangeKind::Conversations` fires when it is there; when it fails,
    /// `ChangeKind::Profile` fires and `ProfileView.message_error` is set.
    Pending,
    /// It cannot be done now; show `text`.
    Rejected { text: String },
}

pub(crate) fn user_id(user: &str) -> UserId {
    UserId(Arc::from(user))
}

/// The direct message with `user`, if the core holds one.
pub(crate) fn dm_with(state: &WorkspaceState, user: &UserId) -> Option<String> {
    state
        .conversations
        .values()
        .find(|c| c.kind == domain::ConversationKind::Direct && c.peer.as_ref() == Some(user))
        .map(|c| c.id.0.to_string())
}

/// A direct message with `user` is held but not shown (closed): "Message"
/// reopens it.
pub(crate) fn dm_closed(state: &WorkspaceState, user: &UserId) -> bool {
    state.conversations.values().any(|c| {
        c.kind == domain::ConversationKind::Direct && c.peer.as_ref() == Some(user) && !c.is_open
    })
}

fn nonempty(s: &Option<Arc<str>>) -> Option<String> {
    s.as_ref().filter(|s| !s.is_empty()).map(|s| s.to_string())
}

/// The presence of `user` at `now` (see [`PresenceKind`]).
fn presence(
    state: &WorkspaceState,
    user: &UserId,
    p: Option<&Profile>,
    now: i64,
    l: &i18n::Localizer,
) -> PresenceView {
    let own = state.self_user.as_ref() == Some(user);
    let kind = if p.is_some_and(|p| p.deleted) {
        PresenceKind::Offline
    } else if state.dnd.get(user).is_some_and(|d| d.active(now)) {
        PresenceKind::Dnd
    } else if own {
        match state.presence_setting {
            Some(PresenceSetting::Auto) => PresenceKind::Active,
            Some(PresenceSetting::Away) => PresenceKind::Away,
            None => PresenceKind::Unknown,
        }
    } else {
        match state.presence.get(user) {
            Some(true) => PresenceKind::Active,
            Some(false) => PresenceKind::Away,
            None => PresenceKind::Unknown,
        }
    };
    let id = match kind {
        PresenceKind::Active => "mobile-profile-presence-active",
        PresenceKind::Away => "mobile-profile-presence-away",
        PresenceKind::Dnd => "mobile-profile-presence-dnd",
        PresenceKind::Offline => "mobile-profile-presence-offline",
        PresenceKind::Unknown => "",
    };
    // "Unknown" is the core's own string, shared with the sidebar.
    let label = if id.is_empty() {
        l.format("i18n", "name-unknown", None).into_owned()
    } else {
        text(l, id, None)
    };
    PresenceView { kind, label }
}

/// The next moment a do-not-disturb on show starts or ends after `now`.
fn dnd_change(d: &DndStatus, now: i64) -> Option<i64> {
    [d.snooze_until, d.next_start, d.next_end]
        .into_iter()
        .flatten()
        .filter(|&t| t > now)
        .min()
}

/// A status on show, when it ends and the next local midnight when its
/// "until" shows a date (the label then reads time-only).
type StatusShown = (StatusView, Option<i64>, Option<i64>);

fn status_view(p: &Profile, now: i64, tz: &TimeZone, cx: &Cx) -> Option<StatusShown> {
    let s = p
        .status
        .as_ref()
        .filter(|s| domain::status_visible(s, now))
        .filter(|s| s.emoji.is_some() || !s.text.is_empty())?;
    let l = cx.localizer;
    let mut midnight = None;
    let until_label = s
        .expires
        .and_then(|e| Timestamp::from_second(e).ok())
        .map(|end| {
            let today = Timestamp::from_second(now)
                .ok()
                .map(|t| t.to_zoned_datetime(tz.clone()).date());
            let mut a = i18n::FluentArgs::new();
            if today == Some(end.to_zoned_datetime(tz.clone()).date()) {
                a.set("when", l.time(end, tz, hour_cycle(cx.clock)));
            } else {
                a.set("when", l.date_time(end, tz, hour_cycle(cx.clock)));
                midnight = today
                    .and_then(|d| d.tomorrow().ok())
                    .and_then(|d| d.to_zoned_datetime(tz.clone()).ok())
                    .and_then(|z| z.start_of_day().ok())
                    .map(|z| z.timestamp().as_second());
            }
            text(l, "mobile-profile-status-until", Some(&a))
        });
    Some((
        StatusView {
            emoji: s.emoji.as_ref().map(domain::reactions::glyph),
            text: s.text.to_string(),
            until_label,
        },
        s.expires,
        midnight,
    ))
}

/// A field's value as runs, from the provider's own parser.
fn value_runs(state: &WorkspaceState, value: &str, tz: &TimeZone, cx: &Cx) -> Vec<TextRun> {
    let span = rich_view::SpanCx {
        source: state,
        localizer: cx.localizer,
        tz,
        clock: cx.clock,
        custom_emoji_images: false,
    };
    let nodes = cx
        .parser
        .parse_text(value)
        .blocks
        .iter()
        .map(|b| rich_view::block_node(b, &span))
        .collect();
    let mut out: Vec<TextRun> = Vec::new();
    for f in rich_view::flatten(nodes, cx.localizer) {
        let block = crate::timeline::block(f, cx.localizer);
        let runs = match block.kind {
            RunBlockKind::Text { runs }
            | RunBlockKind::Heading { runs }
            | RunBlockKind::CardTitle { runs }
            | RunBlockKind::Context { runs }
            | RunBlockKind::ListItem { runs, .. }
            | RunBlockKind::CheckItem { runs, .. } => runs,
            RunBlockKind::Code { text, .. } => vec![TextRun {
                text,
                bold: false,
                italic: false,
                strike: false,
                underline: false,
                code: true,
                subtle: false,
                target: None,
                action_label: None,
            }],
            _ => continue,
        };
        if !out.is_empty() {
            out.push(TextRun {
                text: "\n".into(),
                bold: false,
                italic: false,
                strike: false,
                underline: false,
                code: false,
                subtle: false,
                target: None,
                action_label: None,
            });
        }
        out.extend(runs);
    }
    out
}

/// The profile of `request.user` in `state`.
pub(crate) fn view(
    state: &WorkspaceState,
    request: &ProfileRequest,
    tz: &TimeZone,
    cx: &Cx,
    asked: bool,
) -> ProfileView {
    let l = cx.localizer;
    let user = user_id(&request.user);
    let now = request.now;
    let own = state.self_user.as_ref() == Some(&user);
    let p = state.profiles.get(&user);
    let top = if p.is_some() {
        ProfileTop::Loaded
    } else if state.profile_load_failed(&user) {
        ProfileTop::Failed {
            line: text(l, "mobile-profile-failed", None),
            retry_label: text(l, "mobile-profile-retry", None),
        }
    } else {
        ProfileTop::Loading
    };
    let name = match p {
        Some(p) => [&p.display_name, &p.real_name]
            .into_iter()
            .find(|n| !n.is_empty())
            .map(|n| n.to_string()),
        None => state
            .members
            .get(&user)
            .map(|m| m.display_name.to_string())
            .filter(|n| !n.is_empty()),
    }
    .unwrap_or_else(|| domain::sidebar::unknown_name(l));
    let presence = presence(state, &user, p, now, l);
    let (status, status_end, status_midnight) = p
        .and_then(|p| status_view(p, now, tz, cx))
        .map_or((None, None, None), |(s, e, m)| (Some(s), e, m));
    let at = Timestamp::from_second(now).unwrap_or(Timestamp::UNIX_EPOCH);
    let local_time_label = p
        .filter(|p| {
            p.tz.as_deref()
                .and_then(|n| TimeZone::get(n).ok())
                .is_some_and(|theirs| theirs.to_offset(at) != tz.to_offset(at))
        })
        .and_then(|p| domain::local_time_line(p, at, tz, cx.clock, l));
    let in_live_call_label = state
        .in_live_call
        .contains(&user)
        .then(|| text(l, "mobile-profile-in-call", None));
    let fields = p
        .map(|p| {
            p.fields
                .iter()
                .filter(|f| !f.value.is_empty())
                .map(|f| ProfileFieldView {
                    label: f.label.to_string(),
                    value: value_runs(state, &f.value, tz, cx),
                })
                .collect()
        })
        .unwrap_or_default();
    let dm_conversation = dm_with(state, &user);
    let deactivated = p.is_some_and(|p| p.deleted);
    let can_message =
        !own && (dm_conversation.is_some() || (!deactivated && state.caps.open_direct));
    let deactivated_label = deactivated.then(|| text(l, "mobile-profile-deactivated", None));
    // The ask is over once the direct message exists.
    let message_pending = asked && dm_conversation.is_none();
    let message_error =
        (dm_conversation.is_none() && !message_pending && state.open_direct_failed(&user))
            .then(|| text(l, "mobile-profile-message-failed", None));
    let secondary_name = p
        .filter(|p| !p.real_name.is_empty() && *p.real_name != *name)
        .map(|p| p.real_name.to_string());
    let mut parts = vec![name.clone()];
    parts.extend(secondary_name.clone());
    parts.extend(p.and_then(|p| nonempty(&p.title)));
    parts.extend(p.and_then(|p| nonempty(&p.pronouns)));
    if presence.kind != PresenceKind::Unknown {
        parts.push(presence.label.clone());
    }
    if let Some(s) = &status {
        parts.push(match (&s.emoji, s.text.is_empty()) {
            (Some(e), true) => e.clone(),
            _ => s.text.clone(),
        });
    }
    let minute = local_time_label
        .is_some()
        .then(|| (now.div_euclid(60) + 1) * 60);
    let refresh_at = [
        minute,
        status_end.filter(|&e| e > now),
        status_midnight.filter(|&m| m > now),
        state.dnd.get(&user).and_then(|d| dnd_change(d, now)),
    ]
    .into_iter()
    .flatten()
    .min();
    ProfileView {
        top,
        avatar: domain::initials(&name),
        name,
        secondary_name,
        title: p.and_then(|p| nonempty(&p.title)),
        pronouns: p.and_then(|p| nonempty(&p.pronouns)),
        presence,
        status,
        local_time_label,
        in_live_call_label,
        fields,
        is_own: own,
        can_message,
        message_label: text(l, "mobile-profile-message", None),
        deactivated_label,
        message_error,
        message_pending,
        message_busy_label: text(l, "mobile-profile-message-opening", None),
        dm_conversation,
        accessibility_label: parts.join(", "),
        refresh_at,
    }
}
