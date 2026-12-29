//! The `MediaServer` seam: the service that carries call audio and video
//! (spec 11). The server only issues join credentials; media never flows
//! through it.

use std::sync::Arc;

use crate::BoxFuture;

/// What a participant needs to join a room on the media server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaJoin {
    pub url: String,
    pub token: String,
    /// When the token stops working (microseconds since the Unix epoch).
    pub expires_us: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MediaError {
    #[error("no media server is configured")]
    Unavailable,
    #[error("media server failed: {0}")]
    Failed(String),
}

/// What the server decided a participant may do (spec 8.6.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaRights {
    /// May send audio and video.
    pub publish: bool,
    /// May share a screen.
    pub screen: bool,
    /// A webinar attendee: receives the stage, sends no media, and is
    /// neither announced to nor counted with the stage (P 9.5.5).
    pub audience: bool,
}

/// Who asks to join a room, and where the organisation is reached.
#[derive(Clone, Copy, Debug)]
pub struct MediaJoinRequest<'a> {
    pub org: &'a str,
    /// The call id.
    pub room: &'a str,
    pub user: &'a str,
    /// The device (session or token) the person is on; a ticket belongs to it.
    pub device: &'a str,
    /// The organisation's public URL, without a trailing slash: the relay
    /// builds the addresses of its transports from it.
    pub base: &'a str,
    pub rights: MediaRights,
}

/// What the relay enforces for one participant (spec 8.6.9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaLimits {
    pub max_bitrate_kbps: u32,
    pub video: u32,
    pub screen: u32,
}

/// One way to reach the relay, with the ticket that opens it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaTransport {
    /// `webtransport` or `websocket`.
    pub kind: String,
    pub url: String,
    pub ticket: String,
}

/// The answer of a media server that carries the media itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaAccess {
    /// In order of preference.
    pub transports: Vec<MediaTransport>,
    pub limits: MediaLimits,
    /// When the tickets stop working (microseconds since the Unix epoch).
    pub expires_us: u64,
}

/// Where a media server reports back: the one entry point of the server for
/// the relay's twenty second rule and for an external media server's
/// notifications (spec 8.6.3).
pub trait MediaSink: Send + Sync + 'static {
    /// `user` has had no media session in `room` for the grace period: they
    /// have left the call, with the effects of `POST /calls/{id}/leave`.
    fn media_left(&self, org: &str, room: &str, user: &str);
    /// No one is left in `room`: the call ends.
    fn media_empty(&self, org: &str, room: &str);
    /// Whether `user` is a current participant of the call `room` (checked
    /// again when a ticket is spent).
    fn is_participant<'a>(
        &'a self,
        org: &'a str,
        room: &'a str,
        user: &'a str,
    ) -> BoxFuture<'a, bool>;
    /// What `user` may do in the call `room` now, or `None` when they are
    /// not a current participant. A webinar answers from the person's role
    /// of this moment; a meeting has no roles to change and keeps `held`,
    /// the rights the ticket or the session has.
    fn rights<'a>(
        &'a self,
        org: &'a str,
        room: &'a str,
        user: &'a str,
        held: MediaRights,
    ) -> BoxFuture<'a, Option<MediaRights>> {
        Box::pin(async move { self.is_participant(org, room, user).await.then_some(held) })
    }

    /// [`rights`](Self::rights), with a read that failed told apart from a
    /// person who is not in the call: an error gives no right, and the media
    /// server asks again before it ends anything.
    fn try_rights<'a>(
        &'a self,
        org: &'a str,
        room: &'a str,
        user: &'a str,
        held: MediaRights,
    ) -> BoxFuture<'a, Result<Option<MediaRights>, MediaError>> {
        Box::pin(async move { Ok(self.rights(org, room, user, held).await) })
    }
}

pub trait MediaServer: Send + Sync + 'static {
    /// True when calls can run. The `calls` capability follows it.
    fn enabled(&self) -> bool;

    /// Credentials for `user` to join `room` (a call id).
    fn join<'a>(
        &'a self,
        room: &'a str,
        user: &'a str,
        can_publish: bool,
    ) -> BoxFuture<'a, Result<MediaJoin, MediaError>>;

    // The rest has defaults: a media server that only mints tokens (`join`)
    // needs none of it. The built-in relay implements all of it.
    /// Decides the transport addresses and issues the tickets for one
    /// participant (the server calls it only for a current participant of
    /// the call). `Ok(None)` means this media server
    /// uses the credential of `join` instead.
    fn join_media<'a>(
        &'a self,
        _req: MediaJoinRequest<'a>,
    ) -> BoxFuture<'a, Result<Option<MediaAccess>, MediaError>> {
        Box::pin(async { Ok(None) })
    }

    /// Ends one person's media sessions in a room.
    fn remove(&self, _org: &str, _room: &str, _user: &str) {}

    /// Ends every media session of a person in an organisation (their
    /// account is deactivated or their sessions end).
    fn remove_user(&self, _org: &str, _user: &str) {}

    /// Ends the media sessions opened with one device (its session ended).
    fn remove_device(&self, _org: &str, _device: &str) {}

    /// Ends a room.
    fn end(&self, _org: &str, _room: &str) {}

    /// The people with a media session (or a departure pending) in a room.
    fn members(&self, _org: &str, _room: &str) -> Vec<String> {
        vec![]
    }

    /// Where to report `media_left` and `media_empty`.
    fn attach(&self, _sink: Arc<dyn MediaSink>) {}

    /// Wakes the deadline of the departure rule after the clock moved.
    fn wake(&self) {}
}

/// The built-in: no media server.
pub struct NoMedia;

impl MediaServer for NoMedia {
    fn enabled(&self) -> bool {
        false
    }
    fn join<'a>(
        &'a self,
        _room: &'a str,
        _user: &'a str,
        _can_publish: bool,
    ) -> BoxFuture<'a, Result<MediaJoin, MediaError>> {
        Box::pin(async { Err(MediaError::Unavailable) })
    }
}
