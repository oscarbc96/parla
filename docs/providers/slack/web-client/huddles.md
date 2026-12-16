# huddles

Seen in the 2026-11-13 `huddle-typing` capture (join, update, leave of a huddle
in a test channel). Fixtures: `crates/providers/slack/realtime/tests/fixtures/spike/`
(ws) and `crates/providers/slack/api/tests/fixtures/spike/` (http). See also
[realtime.md](realtime.md).

### rooms.join

Kind: http. Params: `channel_id`, `regions`, `multidevice` (plus the usual
envelope). Response keys: `call{call_id,...}`, `canvas{canvas_file_id,root_thread_ts,thread_channel_id}`,
`huddle{id,channels,created_by,date_start,date_end,has_ended,participants,participant_history,pending_invitees,thread_root_ts,huddle_link,...}`,
`ok`. Request params seen: `token`, `channel_id`, `regions` (a media region such as `eu-west-3`), `multidevice` (`false`), `_x_reason`, `_x_mode`, `_x_app_name` (`client`), `_x_sonic`; Parla sends `_x_reason=rooms-join`, `_x_mode=online`, `_x_app_name=client`, `_x_sonic=true`. Verified 2026-11-21 against the test workspace (one call, shapes only; no value was kept). The real response carries media-service join credentials and meeting URLs, so it is never fixtured: the synthetic `crates/providers/slack/api/tests/fixtures/huddles/rooms-join-native.json` has the same key paths with fake values.

Key paths and types (2026-11-21), under `call`:
`call_id: string`, `survey_percent: number`,
`free_willy.attendee`: `AttendeeId: string`, `ExternalUserId: string`, `JoinToken: string` (secret), `Capabilities.{Audio,Content,Video}: string`, `EventActions: null`;
`free_willy.meeting`: `MeetingId: string`, `ExternalMeetingId: string`, `MeetingArn: string`, `MediaRegion: string`, `is_prewarmed: bool`, `MeetingFeatures: null`, `MeetingHostId: null`, `PrimaryMeetingId: null`, `TenantIds: array (empty)`,
`free_willy.meeting.MediaPlacement`: `SignalingUrl`, `AudioHostUrl`, `AudioFallbackUrl`, `TurnControlUrl`, `EventIngestionUrl`, `ScreenDataUrl`, `ScreenSharingUrl`, `ScreenViewingUrl` (all `string`).
Other top-level keys: `canvas{canvas_file_id,root_thread_ts,thread_channel_id: string}`, `ok: bool`, and `huddle{id,created_by,name,locale,background_id,external_unique_id,huddle_link,thread_root_ts: string; date_start,date_end: number; has_ended: bool; channels: array(string); participants,participant_history,attached_file_ids: array; prototypes{is_prewarmed,is_scheduled: bool}; recording{can_record_summary: string}}`.

Leaving: no leave call is known. A `rooms.join` without a media connection leaves the huddle running with no participants for at least several seconds; the web client leaves by closing its media connection (client `leave` frame, see "Media"). Parla maps `call.free_willy` to `domain::NativeCallJoin` (`slack_api::WebClient::rooms_join`); the mapping fails with an error, never a panic, when a required field (join token, attendee id, external user id, meeting id, signalling URL, audio host URL) is missing or empty, and `TurnControlUrl` is optional. Parla reads `call.free_willy.attendee.Capabilities.Video` (cameras) and `.Content` (screen shares). Each is one of `SendReceive`, `Send`, `Receive` or `None`, matched case-insensitively. A missing key, a `null`, a non-string or an unknown string is `SendReceive`, the media service's default. Parla maps them onto `domain::NativeCallJoin`'s `video` and `content` as `domain::MediaCapability`. Also seen: `huddles.get` (`huddle_id`),
`huddles.history` (`limit`), `screenhero.rooms.info` (`room`); the
`screenhero.rooms.proxyLogs` and `proxyMeetingEvents` calls are media-client
telemetry and are not fixtured.

### rooms.join (start)

The web client starts a huddle with the same `rooms.join` call; only
`_x_reason` differs: `calls-api/joinRoom` instead of `rooms-join`. Params
seen: `token`, `channel_id`, `regions` (`eu-west-3`), `multidevice` (`false`),
`_x_reason=calls-api/joinRoom`, `_x_mode=online`, `_x_app_name=client`,
`_x_sonic=true`. The response has the `rooms.join` shape above, with empty
`huddle.participants` and `participant_history`, plus `huddle.pending_invitees`
and `huddle.last_invite_status_by_user` objects (empty). Follow-up calls seen:
`huddles.listBackgrounds`, `huddles.get` and the media-client telemetry
(`screenhero.rooms.proxyMeetingEvents`, `proxyLogs`). Verified 2026-12-11
against the test workspace (one start, shapes only; no value was kept).
Parla sends it from `slack_api::WebClient::rooms_start` through the provider's
`native_call_start`, and opens the call like a join. Fixture (synthetic):
`api/tests/fixtures/huddles/rooms-join-start.json`.

### sh_room_join, sh_room_update, sh_room_leave (ws)

`{"type":..,"event_ts":..,"ts":..,"huddle":{"channel_id":..},"room":{...},"user":..}`
. `room` holds `id`, `channels`, `created_by`,
`date_start`, `date_end` (non-zero in the final update), `has_ended`,
`participants`, `participant_history`, `participants_camera_on/off`,
`participants_screenshare_on/off`, `pending_invitees`, `canvas_thread_ts`,
`call_family: "huddle"`, `media_backend_type`. Order seen: join, then
`huddle_invite_cancel`, leave, and a final update with `date_end` set.
Fixtures: `ws-sh_room_join.json`, `ws-sh_room_update.json`,
`ws-sh_room_leave.json`, `ws-huddle_invite_cancel.json`.

### user_huddle_changed (ws)

`user` object whose `profile.huddle_state` is `default_unset` or `in_a_huddle`
(with `huddle_state_call_id`) and `huddle_state_expiration_ts`. Arrives with
`user_invalidated` and `user_change` on every join and leave. Fixture:
`ws-user_huddle_changed.json`. The huddle also posts a `message` with subtype
`huddle_thread` (`ws-message-huddle_thread.json`).

Parla can show "in a huddle" from `user_huddle_changed` alone; `sh_room_*` adds
participants.

### Thread

`huddle.thread_root_ts` (in `huddles.get`, `rooms.join` and the `sh_room_*` events; empty
when none) is the `ts` of the message in the huddle's channel that roots the huddle's
thread, where its people chat. Parla keeps it in `slack_api::Room::thread_root_ts` and maps
it to the neutral live call's `thread`; a later update without it keeps the known one.

### Direct huddle URL

`huddle.huddle_link` in `rooms.join` and `huddles.get` (fixtured in
`api/tests/fixtures/spike/huddles.get.json`) and in the `sh_room_join` event is
`https://app.slack.com/huddle/<team id>/<channel id>`. Parla builds
that shape with `slack_auth::webview::huddle_url`. Whether
the URL opens the huddle surface for a signed-in session is still unverified.
Media hosts are in "Media" below.

### huddles/list and huddles/info (edge API)

Seen in the 2026-11-18 captures. Kind: http, on the edge host, not `/api/`:
`POST https://edgeapi.slack.com/cache/<team id>/huddles/list?_x_app_name=client&fp=..&_x_num_retries=0`.
Body: JSON sent as `content-type: text/plain;charset=UTF-8`, only
`{"token":"<xoxc>"}` (the session cookie rides along). The web client calls it
once on page load; it returns every running huddle in the team that the user can
see, so no channel ids are needed. `huddles/info` (same host, body
`{"channel_ids":[...],"token":..}`) has the same response shape and is what the
client calls afterwards to refresh single channels.
Response: `{"ok":true,"huddles":[{call_id,channel_id,created_by,start_date,active_members,dropped_members,pending_invitees,last_invite_status_by_user,knocks,expiration,is_private,is_scheduled,background_id,locale,name,recording{...},thread_root_ts,updated}]}`.
`huddles.history` lists ended rooms only, so it cannot give the active state.
Fixtures in `crates/providers/slack/api/tests/fixtures/huddles-active/`:
`0205-post.json` (`huddles/list`, a channel huddle), `0002-post.json`
(`huddles/info`, a ringing DM huddle), `0054-huddles.get.json` (`huddles.get`).

### ended_huddle_update (ws)

Seen in the 2026-11-18 capture. `{"type":"ended_huddle_update","huddle":{id,channels,created_by,date_start,date_end,has_ended:true,participant_history,participants,...}}`;
unlike `sh_room_*` the room is under `huddle`, not `room`. It follows the final
`sh_room_update` (`has_ended` true, `date_end` set) of a huddle. Fixtures for the
live set (DM join with a pending invitee, update, leave, channel final update,
`ended_huddle_update`): `crates/providers/slack/realtime/tests/fixtures/huddles-live/`.
Only frames from the `wss-primary` socket are kept; the media-service
signalling frames are never fixtured.

### Media (Chime SDK signalling)

Seen in the 2026-11-21 `huddle-media` capture (join a channel huddle in the
test workspace for about 20 s, then leave). Only shapes, hosts and frame
types were read; the raw capture was deleted, and no media or signalling
frame is fixtured (they carry meeting credentials, ICE credentials and SDP).

- `media_backend_type: "free_willy"` (in `sh_room_*`) is the Amazon Chime
  SDK. `rooms.join`'s `call.free_willy` holds the meeting and attendee
  credentials (`attendee.JoinToken` and the meeting's media placement).
- Hosts during the call: `signal.<region>.m.chime.aws` (websocket),
  `static.sdkassets.chime.aws` (the SDK's wasm and workers, not needed
  natively), `data.svc.<region>.ingest.chime.aws/v1/client-events`
  (telemetry, not needed), plus `screenhero.rooms.info`, `huddles.get`,
  `huddles.listBackgrounds` and `screenhero.rooms.proxyLogs` on the
  workspace host.
- Signalling websocket: `wss://signal.<region>.m.chime.aws/control/<meeting id>`
  with query params `X-Chime-Control-Protocol-Version`,
  `X-Amzn-Chime-Send-Close-On-Error`, `X-Amzn-Version`, `X-Amzn-User-Agent`.
  From the SDK source (`aws/amazon-chime-sdk-js` at
  `eb93c7d902f8952edf1b2b2abb83cb23d8802ccf`,
  `src/signalingclient/SignalingClientConnectionRequest.ts`, last changed in
  `0a2f560c408b71910cdb0bfbc77e7941bdef2b0d`; `src/task/OpenSignalingConnectionTask.ts`
  passes `urls.signalingURL` and `credentials.joinToken`): the URL is the
  meeting's `SignalingUrl` as is (the `/control/<meeting id>` path comes with
  it) plus `?X-Chime-Control-Protocol-Version=3&X-Amzn-Chime-Send-Close-On-Error=1`.
  The join token is presented as WebSocket subprotocols, so the upgrade
  request carries `Sec-WebSocket-Protocol: _aws_wt_session, <join token>`;
  there is no `Authorization` header and no token in the URL. The
  `X-Amzn-Version` and `X-Amzn-User-Agent` params seen in the capture are not
  in that file and are not required by it. A fresh upgrade capture (header
  names only) still confirms Slack's web client does the same.
- Meeting to join (`MeetingSessionConfiguration`, same SDK commit): the
  meeting response gives `Meeting.MeetingId`, `Meeting.MediaPlacement.SignalingUrl`,
  `AudioHostUrl` and `TurnControlUrl`; the attendee gives `Attendee.AttendeeId`,
  `ExternalUserId` and `JoinToken`. `domain::NativeCallJoin` maps them as
  `meeting_id`, `signaling_url`, `audio_host_url`, `turn_control_url`,
  `attendee_id`, `external_user_id` and `join_token` (secret). They sit in `rooms.join`'s
  `call.free_willy.attendee` and `.meeting` (see `rooms.join` above).
- Subscribe (SDK `SubscribeAndReceiveSubscribeAckTask` and
  `DefaultSignalingClient.subscribe`): a normal join sends `audio_checkin =
  false`, and when `audio_host` is set it declares one audio send stream in
  `send_streams`: media type audio, track label `AmazonChimeExpressAudio`,
  the attendee's own attendee id, stream id 1, group id 1, framerate 15, max
  bitrate 600 kbps, average bitrate 400000 bps. Duplex stays `RX` for audio
  only. With the stream declared (and `audio_checkin` false) the server sent
  downlink RTP to a native attendee; with `audio_checkin = true` and no send
  stream it sent none.
- Frames are binary: one type byte (`0x05` client to server, `0x02` server
  to client), then an `SdkSignalFrame` from Chime's published
  `SignalingProtocol.proto` (`aws/amazon-chime-sdk-js`, Apache-2.0). The
  sequence seen, by `SdkSignalFrame` field: `ping_pong` (20) both ways
  first, then client `join` (4), server
  `joinack` (5, TURN credentials), server `index` (8), client `sub` (6, SDP
  offer, about 1.8 KB), server `suback` (7, SDP answer, about 1.3 KB),
  server `audio_stream_id_info` (19) and `audio_metadata` (18, frequent),
  client `data_message` (23) and `client_metric` (22) periodically, server
  `bitrates` (14), client `leave` (11). 45 frames received and 10 sent in
  about 20 s.
- Drops and rejoin (Parla's rule, from no capture: no close code or frame of
  a server-ended call or a removal has been seen). An end of the huddle
  arrives on the workspace websocket (`ended_huddle_update`), not as a
  signalling frame, and the native client never rejoins after it. On the
  signalling socket only these are a drop: no close frame, a transport error,
  a write stuck for 5 s, a lost media path, and close codes 1001, 1006 and
  1011 to 1013. Everything else ends the call: 1000, 1008, every 4xxx, any
  frame with an `error` set (the `X-Amzn-Chime-Send-Close-On-Error` close
  follows it) and any `AUDIO_STATUS` (type 20) frame seen before the drop (its
  status codes are not documented in the proto or the captures, so none is
  trusted as a plain success). Before a write error or a media loss is called
  a drop, Parla reads the socket for up to 250 ms and honours a close or error
  frame that is already there.
  A drop is rejoined only when it is under 30 s old by the wall clock (from
  the last frame or media packet received; checked at the drop, before the
  credentials request and when the join lands), the workspace session is
  connected, the huddle is still started and our roster seat was not seen
  leaving once the new engine was installed. Parla stops the old engine, asks
  `rooms.join` again and starts the new engine only if it answers with the
  same meeting id; otherwise nothing starts and the call ends. A call rejoins
  at most twice, always muted, and camera and screen share stay off.
  Residual seat: cancelling the call while the `rooms.join` request is in
  flight aborts the request, but the server may already have seated us. Parla
  sends no `leave` for an answer it never saw (there is nothing to name), so
  that seat lingers until the server times it out. Whether `rooms.join`
  accepts a user who is still seated is unverified.
- Speaking and sharing (from the published proto and the SDK source, not yet
  checked on a live huddle): `audio_metadata.attendee_states` carry
  `audio_stream_id`, `volume` (attenuation, 0 loudest, 127 silent) and
  `muted`; Parla counts a stream as speaking at `volume <= 39` unless muted,
  and names it through `audio_stream_id_info`. A screen share joins as a
  second attendee whose id ends in `#content`.
- `audio_stream_id_info` is a delta, not the full roster (published SDK
  source, not yet checked on a live huddle). A stream's first entry carries
  `attendee_id` and `external_user_id`; later entries for the same
  `audio_stream_id` may carry only `muted`; `dropped: true` removes the
  stream. Parla keeps the roster per stream id (bounded), merges each frame
  (a field that is absent or empty keeps the stored value), lists a new
  stream only once it has an attendee id, replaces an older stream of the
  same attendee (a rejoin) and reports the whole list only when it changed.
  Its own attendee is the one the join answered with (or that id plus
  `#content`), or any attendee whose external id maps to the signed-in user.
- The external user id is the bare Slack user id, or three ids joined by `-`
  (the first starts with `T`, see the video notes below). The provider maps
  it to the part that starts with `U` or `W` and is alphanumeric. A user not
  in the workspace directory is requested by id (the provider's member lookup) and
  named when it arrives; "Someone" shows only when the user cannot be found
  or looked up (lookup off, or lean mode).

**Video** (from the published SDK source and `SignalingProtocol.proto`; see
"Checked on a live huddle" below for what a live run confirmed): Cameras and screen shares are video streams of
the same peer connection as the audio. The `index` frame lists the meeting's
video sources: stream id, group id and attendee id. The client asks for
streams in `sub.receive_stream_ids`, one entry per video media section of its
SDP offer in order, using 0 for the section it sends on or for an inactive
one. It sends a new `sub` with a new offer whenever that changes. A client
that sends its camera sets `duplex = DUPLEX` and declares a second send
stream: media type video, track label `AmazonChimeExpressVideo`, stream id 2,
group id 2. `suback.allocations` and `suback.tracks` map streams. A screen
share joins as a second attendee whose attendee id and join token are the
person's with `#content` appended, over its own signalling connection. Parla
offers H.264 (constrained baseline, packetization-mode 1) only, and the
service picks a codec every attendee can decode. Whether the workspace host
must be told when a camera or share starts is unknown: `participants_camera_on`
and `participants_screenshare_on` in `sh_room_update` are seen, their trigger
is not.

### Raise hand and reactions
Verified 2026-12-15 on the web client in a test workspace. No Slack HTTP call
is made: a hand and a reaction are Chime data messages on the signalling
websocket, `SdkSignalFrame.data_message` (field 23, `SdkDataMessageFrame`, a
list of `SdkDataMessagePayload`). The signalling frames are not fixtured (the
connection carries join credentials); the shapes below are what Parla's
codec is unit-tested against with synthetic bytes. Outgoing payloads set only
`topic` (1) and `data` (2), no lifetime. Incoming ones also carry
`sender_attendee_id` (4), `ingest_time_ns` (5) and `sender_external_user_id`
(6, three ids joined by `-`). `data` is itself protobuf, with these field
numbers (strings unless noted):

- Topic `awareness-sync-channel`
  - Hello (on join, a state request): `{12: {1: <room id>, 2: <user id>}}`,
    then the client's own state `{11: {1: room, 2: user}}` (hand down).
  - Raise hand: `{11: {1: room, 2: user, 3: {1: "stickyEmoji", 2: "raised_hand",
    3: <unix ms, varint>}}}`.
  - Lower hand: `{11: {1: room, 2: user}}` (field 3 absent). The web client
    sent it twice; once is enough.
  - A `12` from another session means "send me your state": answer with the
    current `11`.
- Topic `data-channel`, a reaction: `{1: {1: <emoji shortcode, e.g. "heart" or
  "+1">, 2: 2 (varint, meaning unknown)}, 4: <sender's own attendee id>}`.

The room id is the huddle id (`huddle.id` in `rooms.join`) and the user id the
signed-in user. Parla sends the hello when the media is up, sends a state
with the hand up or down on request, a reaction from a fixed set (`clap`,
`heart`, `joy`, `tada`, `+1`, `open_mouth`) and ignores messages from its own
attendee id. Decoding is tolerant: unknown fields are skipped and malformed
data is dropped. A hand is up when the state carries the `raised_hand` sticky
emoji.

### Parla's huddle client
`capabilities().huddles` and `capabilities().call_surface` are on.
- **Active state at load:** one `huddles/list` call (`WebClient::huddles_list` in
`slack_api`, `edge_base` in `ClientConfig`). `call_id` is the room id,
`active_members` the participants, `start_date` the start; a `D...` channel id is
a DM. Parla never sweeps channels with `huddles/info`. After that, `sh_room_join`,
`sh_room_update`, `sh_room_leave` and `ended_huddle_update` (an end) keep the
state live. `huddles.get` takes `huddle_id` (seen).
- **Decline (`rooms.inviteResponse`, from the web client's code, not verified live):** the
  callee answers a ring with `rooms.inviteResponse`: `response` (`accept`, `decline` or
  `joining_soon`), `channel_id`, `room_id`, `_x_reason=respond-to-huddle-invite`. Errors in the
  client code: `user_not_found`, `already_in_call`, `channel_not_found`, `huddle_not_found`,
  `invalid_response`, `invite_not_found`, `permission_denied`, `team_not_found`,
  `max_potential_participants`, `invite_failed`. Parla sends `decline` from
  `WebClient::rooms_invite_response` (`decline_live_call`). It is a write: only a 429 is
  retried. It replaces the guessed `huddles.decline`, which is gone.
- **Invite (`rooms.notifyMember`, observed live in the web client on 2026-12-15; no committed fixture):** rings one user into a huddle,
  one call per person. Params: `token`, `channel_id`, `user_id`, `_x_reason=huddle-notify-member`,
  `_x_mode=online`, `_x_app_name=client`, `_x_sonic=true`. Response `{"ok":true}`. Errors in the
  client code: `invalid_user`, `channel_not_found`, `invalid_channel_id`, `permission_denied`,
  `user_is_external_guest`, `cannot_invite_external`, `invite_failed`, `huddle_not_found`,
  `team_not_found`. Parla sends it from `WebClient::rooms_notify_member`
  (`invite_to_live_call`): the errors about one person (`invalid_user`,
  `user_is_external_guest`, `cannot_invite_external`, `permission_denied`, `invite_failed`) go
  in the report and the next person is still rung; any other error stops the loop.
  A write that notifies someone: only a 429 is retried.
- **Invite state:** after an invite, `sh_room_update` carries `room.pending_invitees` =
  `{uid: "pending"}` and `room.last_invite_status_by_user` = `{uid: "pending"}` (also in the
  edge `huddles/list` entry). The value for a declined invite was never captured (unverified):
  Parla treats any status containing `declin` or `reject` as declined. `LiveCall.invited` is
  `pending_invitees` minus the decliners; `LiveCall.declined` the decliners.
- **DM ring:** no extra call. In a DM the server rings the other member on `rooms.join`
  (Parla's native start already uses `rooms.join`), so the caller sends nothing more.
- **Leave:** `rooms.leave` exists (`channel_id`, `call_id`, `attendee_id`, `reason`). Not
  implemented in Parla.
- **Ring:** derived, not a frame (the DM join with a pending invitee is seen in the 2026-11-18 capture). A `sh_room_join` or `sh_room_update` whose `pending_invitees`
  (object keys, or a list) contains the signed-in user, and not among the decliners, rings that
  user (the update case covers an invite to a running huddle; it is not captured, the
  `sh_room_update` after an invite is). The caller is `created_by`, else the joining user (a join).
  The mapper is stateless, so an update that repeats the pending state rings again; `domain`
  drops it (one ring at a time, none for a dismissed call). No dedicated ring
  event is known. `huddle_invite_cancel` (seen) stops the ring; the callee-answered-elsewhere
  and unanswered cases are not captured. The 45 s ring timeout is a fallback value.
- **Tolerance:** every room field may be missing or `null`; rooms and frames without an id are
  dropped (frames stay `Unknown`).
- **Ring rules (Parla side):** rings only start from a `sh_room_join` or a `sh_room_update`
  that lists the user as pending, never from a leave, and only while the huddle capability is on. A huddle the user declined or that
  timed out does not ring again. `user_huddle_changed` (`huddle_state`, seen) is advisory: it
  only updates the displayed in-huddle flag and never starts, ends or rings a huddle.

- **Video:** a native call offers H.264 video from the same signaling meeting,
  negotiated by a resubscribe after the audio-only first offer (`m=video`,
  direction sendrecv or recvonly as needed). Parla sends the system camera and
  the main display (Parla's own windows excluded) as separate streams, and
  paints the remote cameras and screen it receives; the camera and screen
  buttons in the call bar start and stop the senders.
- **Screen shares:** a share joins the meeting as a second attendee, `#content`
  appended to the attendee id and join token, whose content stream Parla
  receives as a `Screen` tile.
- **Checked on a live huddle (2026-11-28, one run with the official client on
  the other side):** receiving a remote camera, and sending a screen share that
  the other side saw. Not checked live: sending a camera, receiving a remote
  screen share, more than two participants. What the live service does that
  the SDK source did not show:
  - The `suback` answer repeats the RTX payload type on each video `m=` line
    (`96 97 97`) with its `a=rtpmap` and `a=fmtp` lines twice. Parla keeps each
    once per section before parsing.
  - The answer's sending sections carry no `a=ssrc` lines and no mid header
    extension, so `suback.tracks` (stream id to SSRC) is the only way to tell
    which section a packet belongs to. Parla registers each track's SSRC on the
    section subscribed to that stream id.
  - A video source's `external_user_id` in `index` is three ids joined by `-`
    (the first starts with `T`), not the bare user id, and the roster entry may
    have no external user id. Parla names a tile by the part that is a known
    workspace member.
  A call that fails still has **Open in browser**.

## Timeline cards (`slack_markup`)

- **Huddle card:** a `huddle_thread` message carries the huddle `room` (seen,
  `spikes` fixture `ws-message-huddle_thread.json`). `slack_markup::huddle_card` shows who
  (`participant_history`, else `participants`), start (`date_start`), end (`date_end`, 0 =
  running) and the `huddle_link` as the join URL; the join URL is dropped once `has_ended`.
- **Third-party call block (unverified):** a `call` block with `call.v1`. Provider name from
  `provider_name`, `app_name` or `external_display_id`, else "Call"; `join_url` (or
  `desktop_app_join_url`), `date_start`, `date_end`, `all_participants[].slack_id`. Never
  captured: the fixture `call_block_message.json` is synthetic and the field names are
  unverified. A missing URL or name still renders a card.
