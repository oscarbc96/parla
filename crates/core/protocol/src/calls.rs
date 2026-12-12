//! Calls (§9.5).

use serde::{Deserialize, Serialize};

use crate::features::{CallFlags, StatesMap};
use crate::{Id, Micros};

/// The only suite this server takes (`mls1-0x0001+sframe-0x0004`, D 4.1).
pub const CALL_E2EE_SUITE: &str = "mls1-0x0001+sframe-0x0004";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub id: Id,
    pub conversation: Id,
    #[serde(default)]
    pub started: Micros,
    #[serde(default)]
    pub created_by: Id,
    #[serde(default)]
    pub participants: Vec<Id>,
    #[serde(default)]
    pub is_direct: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<Micros>,
    /// People still being rung.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ringing: Vec<Id>,
    #[serde(default, skip_serializing_if = "StatesMap::is_empty")]
    pub states: StatesMap,
    /// `ts` of the call's message in the conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<Micros>,
    /// The devices in the call's MLS group, with their public identity keys
    /// (P§9.5.3). Absent on a call without end-to-end encryption.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roster: Vec<CallRosterEntry>,
    /// `meeting` or `webinar` (P§9.5.5); always present.
    pub kind: String,
    /// The stage and audience of a webinar; absent for a meeting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webinar: Option<Webinar>,
}

/// `Call.kind` of an ordinary call.
pub const CALL_KIND_MEETING: &str = "meeting";
/// `Call.kind` of a webinar (P§9.5.5).
pub const CALL_KIND_WEBINAR: &str = "webinar";

/// The roles of a webinar (P§9.5.5).
pub const ROLE_HOST: &str = "host";
pub const ROLE_PANELIST: &str = "panelist";
pub const ROLE_ATTENDEE: &str = "attendee";

/// `Call.webinar`: who is on the stage and how large the audience is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Webinar {
    /// The stage roles: user id (or `guest:<id>`) to `host` or `panelist`.
    #[serde(default)]
    pub roles: std::collections::BTreeMap<Id, String>,
    /// Attendees in the call now, members and guests.
    #[serde(default)]
    pub attendees: u32,
    /// Raised hands among them.
    #[serde(default)]
    pub hands: u32,
    /// Whether questions may be asked.
    #[serde(default)]
    pub qa: bool,
}

/// The `webinar` object of `POST /conversations/{c}/calls`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartWebinar {
    /// At most 49 user ids, who are rung and join on stage.
    #[serde(default)]
    pub panelists: Vec<Id>,
    /// At most 9 user ids, co-hosts.
    #[serde(default)]
    pub hosts: Vec<Id>,
    /// Questions on (default true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qa: Option<bool>,
}

/// `PUT /calls/{id}/roles/{user}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PutCallRole {
    /// `host`, `panelist` or `attendee`.
    pub role: String,
}

/// One attendee of `GET /calls/{id}/attendees`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallAttendee {
    /// A user id, or `guest:<guest id>`.
    pub user: Id,
    pub display_name: String,
    #[serde(default)]
    pub guest: bool,
    #[serde(default)]
    pub hand: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hand_ts: Option<Micros>,
    pub joined: Micros,
}

/// A question of a webinar's Q&A (P§9.5.5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallQuestion {
    pub id: Id,
    pub text: String,
    /// Absent when `anonymous`, for everyone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<Id>,
    #[serde(default)]
    pub anonymous: bool,
    pub ts: Micros,
    #[serde(default)]
    pub votes: u32,
    /// The reader voted for it (absent in frames).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub voted: bool,
    /// `open`, `answered` or `dismissed`.
    pub state: String,
    /// The reader asked it (absent in frames).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mine: bool,
    /// Set in a `call_question` frame when the question was deleted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
}

/// `POST /calls/{id}/questions`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostCallQuestion {
    pub text: String,
    #[serde(default)]
    pub anonymous: bool,
}

/// `PATCH /calls/{id}/questions/{q}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchCallQuestion {
    /// `open`, `answered` or `dismissed`.
    pub state: String,
}

/// The optional body of `POST /calls/{id}/guest-links`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateCallGuestLink {
    /// Webinars only: 1 to `media.webinar_attendees` (default 100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_uses: Option<u32>,
    /// Webinars only: queue the link's guests for admission (default false).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lobby: Option<bool>,
}

/// One device in a call's group: a member's device or an admitted guest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallRosterEntry {
    pub user: Id,
    /// `guest:<guest id>` for a guest, so the entry is self-contained.
    pub device: Id,
    /// The device's Ed25519 call identity key, base64url. Absent while the
    /// device has not registered one (a guest before its key package).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_key: Option<String>,
}

/// The `e2ee` object of a join answer: the call's group and epoch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallE2ee {
    /// `mls1-0x0001+sframe-0x0004`.
    pub suite: String,
    /// Sixteen random bytes, base64url.
    pub group_id: String,
    pub epoch: u64,
}

/// The `e2ee` object a device sends with a join or a start (P§9.5.3).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CallE2eeJoin {
    pub suite: String,
    /// The group this device already knows, when it has one.
    #[serde(default)]
    pub group_id: String,
    #[serde(default)]
    pub epoch: u64,
    /// True when no device has created the group yet.
    #[serde(default)]
    pub create: bool,
}

/// `POST /calls/{id}/join` body.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CallJoinRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e2ee: Option<CallE2eeJoin>,
}

/// `POST /calls/{id}/e2ee/group`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallE2eeGroup {
    pub group_id: String,
    /// The group id this claim replaces (base64url), to reset a group no
    /// device can apply the commits of (P§9.5.3). Absent for a first claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
}

/// `POST /calls/{id}/e2ee/key-packages`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallE2eeKeyPackage {
    /// A serialised MLS KeyPackage, base64url.
    pub key_package: String,
}

/// `POST /calls/{id}/e2ee/commits`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallE2eeCommit {
    /// The epoch the commit was made in.
    pub epoch: u64,
    /// A serialised MLS message, base64url.
    pub commit: String,
    /// The Welcome for the devices named in `welcome_to`, base64url.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub welcome: Option<String>,
    /// Devices (`de_...`) or guests (`guest:<id>`) the Welcome is for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub welcome_to: Vec<Id>,
}

/// One accepted commit, as `GET /calls/{id}/e2ee/commits` returns it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallE2eeCommitEntry {
    pub epoch: u64,
    pub commit: String,
}

/// `GET /calls/{id}/e2ee/commits?after={epoch}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallE2eeCommits {
    pub commits: Vec<CallE2eeCommitEntry>,
    /// The group's current id (base64url). A device that missed the
    /// `call_e2ee_group` event learns a reset from it. Older servers omit it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group_id: String,
}

/// Re-export so `CallFlags` is documented next to [`Call`].
pub type Flags = CallFlags;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Join {
    /// An external media server's address; absent when the server's own
    /// relay carries the media.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// An external media server's room token; absent for the relay.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token: String,
    #[serde(default)]
    pub expires: Micros,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_origins: Vec<String>,
    /// The relay's transports, in order of preference (capability
    /// `calls_relay`). Each ticket is single use and lives sixty seconds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transports: Vec<MediaTransport>,
    /// What the relay enforces for this participant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<MediaLimits>,
    /// The call's MLS group and epoch (capability `call_e2ee`, P§9.5.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e2ee: Option<CallE2ee>,
    /// `host`, `panelist` or `attendee` (P§9.5.5); `panelist` for everyone
    /// in a meeting. Empty from servers without webinars.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub role: String,
}

/// One way to reach the relay.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaTransport {
    /// `webtransport` or `websocket`.
    pub kind: String,
    pub url: String,
    /// Opaque, single use; sent in the first message of the connection.
    pub ticket: String,
}

/// Limits the relay enforces on a participant (spec 8.6.9).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaLimits {
    /// Most a sender may send, audio, video and screen together.
    pub max_bitrate_kbps: u32,
    /// Video senders the call takes at once.
    pub video: u32,
    /// Screen shares the call takes at once.
    pub screen: u32,
}

/// Response of `POST /conversations/{c}/calls`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StartCallResponse {
    pub call: Call,
    pub join: Join,
}

// ------------------------------------------------------------ guest links

/// `POST /calls/{id}/guest-links` (P§9.5.2): the code is returned once, in
/// the address; only its hash is stored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreatedCallGuestLink {
    pub id: Id,
    /// `<public_url>/call/<code>`.
    pub url: String,
    pub expires: Micros,
    pub max_uses: u32,
}

/// One guest link of a call, as listed: never the code.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallGuestLink {
    pub id: Id,
    pub created: Micros,
    pub expires: Micros,
    pub uses: u32,
    pub max_uses: u32,
    #[serde(default)]
    pub revoked: bool,
}

/// `POST /v1/call-guests/{code}`: a guest picks a name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StartCallGuest {
    pub display_name: String,
}

/// The guest's credential for its socket: returned once.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallGuestSession {
    pub guest_id: Id,
    pub guest_secret: String,
}

/// The first frame of `GET /v1/call-guests/socket`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallGuestHello {
    pub guest_secret: String,
}

/// One person as a guest sees them: a display name and whether it is a
/// guest, never messages, files or the directory (P§9.5.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallGuestParticipant {
    /// The relay's identity for the person (`guest:<guest id>` for a guest),
    /// so the browser can label the media it receives.
    pub user: Id,
    pub display_name: String,
    #[serde(default)]
    pub guest: bool,
}

/// A frame of the guest socket (P§9.5.2). The server pushes; the guest
/// sends nothing after its hello.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CallGuestFrame {
    /// In the queue; a member in the call may admit or deny.
    Waiting {
        call: Id,
        guest: Id,
        display_name: String,
    },
    /// Admitted: the relay's tickets, issued for `guest:<guest id>`.
    Admitted {
        call: Id,
        guest: Id,
        #[serde(default)]
        transports: Vec<MediaTransport>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limits: Option<MediaLimits>,
        #[serde(default)]
        expires: Micros,
        /// The call's MLS group, when the members run end-to-end encryption.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        e2ee: Option<CallE2ee>,
        /// In a webinar, `attendee` or `panelist` (P§9.5.5): the page starts
        /// no capture before it knows. Absent in a meeting.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        /// In a webinar, whether questions are on. Absent in a meeting.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        qa: Option<bool>,
    },
    /// A member refused, or nobody answered within two minutes.
    Denied { call: Id, guest: Id },
    /// A member removed the guest, or its media ended.
    Removed { call: Id, guest: Id },
    /// The call ended; the socket closes after this.
    Ended { call: Id, guest: Id },
    /// The people in the call, names only.
    Participants {
        call: Id,
        participants: Vec<CallGuestParticipant>,
    },
    /// Guest to server, once, after `waiting`: its per-call KeyPackage
    /// (P§9.5.3).
    KeyPackage {
        /// A serialised MLS KeyPackage, base64url.
        key_package: String,
    },
    /// An accepted commit of the call's group.
    E2eeCommit {
        call: Id,
        epoch: u64,
        commit: String,
    },
    /// The Welcome for this guest.
    E2eeWelcome {
        call: Id,
        epoch: u64,
        welcome: String,
    },
    /// The guest's role in a webinar changed (P§9.5.5).
    Role { call: Id, role: String },
    /// The size of a webinar's audience, at most once a second.
    Audience { call: Id, attendees: u32 },
    /// A question was asked, changed state or was deleted.
    Question { question: CallQuestion },
    /// Vote counts that changed, at most once a second.
    QuestionVotes {
        votes: std::collections::BTreeMap<Id, u32>,
    },
    /// The audience's reactions summed per emoji, at most once a second.
    Reactions {
        counts: std::collections::BTreeMap<String, u32>,
    },
}

/// What an admitted guest sends on its socket (P§9.5.2, P§9.5.5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CallGuestInbound {
    KeyPackage {
        key_package: String,
    },
    Hand {
        up: bool,
    },
    Question {
        text: String,
        #[serde(default)]
        anonymous: bool,
    },
    Vote {
        question: Id,
        on: bool,
    },
    Reaction {
        emoji: String,
    },
}
