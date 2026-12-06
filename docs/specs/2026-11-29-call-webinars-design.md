# Webinars: calls with a stage and an audience

Status: decided 2026-11-29 (owner asked that "calls can be like webinars").
Builds on the calls design (relay calls, guests, screen share), the call E2EE
design (`docs/specs/2026-11-27-call-e2ee-design.md`, "D") and remote control
(`docs/specs/2026-11-28-call-remote-control-design.md`, "RC").

## 1. What people get

A **webinar** is a call of a channel with a **stage** and an **audience**.

- **Hosts** run it: the person who started it, and anyone a host makes a host.
  They speak, share, promote and demote, remove people, moderate Q&A and make
  guest links.
- **Panelists** are on the stage: they speak, show video and share a screen,
  as in any call.
- **Attendees** watch and listen. They do not send audio, video or a screen,
  do not appear in the call's participant list, and do not see who else is in
  the audience, only how many. They raise a hand, react, and ask and upvote
  questions.

A host brings someone on stage ("Invite to speak" on a raised hand, or from
the attendee list). The person becomes a panelist at once, muted with the
camera off, and sees "You are on stage". A host moves a panelist back to the
audience; a panelist may step down. Nobody reconnects.

**Q&A.** Attendees and panelists post questions (optionally anonymous) and
upvote others'. Everyone sees open and answered questions sorted by votes;
hosts and panelists mark one answered or dismiss it.

**Guests.** A host's guest link of a webinar lets people with no account
straight into the audience (no lobby, unless the host turns the lobby on).
A guest is an attendee like any other and may be brought on stage.

Scale: the stage holds up to the call limit (`media.max_people`, 50); the
audience up to `media.webinar_attendees` (default 500, hard cap 900, members
and guests together), so the whole webinar stays within the 1024 entries of
an encrypted group (D).

Not in this version: scheduling and registration, waiting rooms with a
countdown, recording, live streaming to other platforms, polls inside the
webinar (channel polls exist), breakout rooms, turning a running meeting
into a webinar, direct and group conversations, attendee chat (call chat,
§9.40.7, keeps its rules: members only, and it is the channel's).

## 2. Roles and rights

| | host | panelist | attendee (member) | attendee (guest) |
|---|---|---|---|---|
| send audio/video | yes | yes | no | no |
| share screen | yes | yes | no | no (`call_guest_screen` once on stage) |
| in `call.participants` / `states` | yes | yes | no (counted) | no (counted) |
| raise hand | yes | yes | yes | yes |
| reactions | yes | yes | yes (summed) | yes (summed) |
| ask / upvote questions | yes | yes | yes | yes |
| answer / dismiss questions | yes | yes | no | no |
| see the attendee list | yes | yes | no | no |
| promote / demote / make host | yes | no | no | no |
| remove people, guest links | yes | no | no | no |
| pointers / remote control (RC) | yes | yes | no | no |
| commit in the E2EE group (D) | yes | yes | no | no |

Promotion makes an attendee a panelist; a host may also make any member on
stage or in the audience a host. Guests can be panelists, never hosts. The
last host cannot be demoted. A conversation manager (or an admin under
`manage_channels`) who joins a webinar joins as an attendee and may claim
the host role for themselves.

## 3. Protocol (capability `call_webinars`, §9.5.5)

Advertised with `calls_relay` and `call_e2ee`. Without it, the `webinar`
body and every route below answer `422 unsupported`.

### 3.1 Starting and joining

- `POST /conversations/{c}/calls` takes `webinar: { panelists?: [user ids,
  at most 49], hosts?: [user ids, at most 9], qa?: bool (default true) }`.
  Only a `channel` or `private` conversation (`400 invalid_request`,
  `detail.field` `webinar`, otherwise). The workspace setting
  `call_webinars` (`off`, `admins`, `managers`, `members`; default
  `managers`: conversation managers and admins) decides who may start one
  (`403 forbidden`, `detail.policy` `call_webinars`). A webinar never rings
  the channel; the people named in `panelists` and `hosts` get `call_ring`
  (from the starter) and join on stage. Starting a webinar while a call is
  active in the conversation is `409 conflict` (one active call); a plain
  start or join of a conversation whose active call is a webinar joins it.
- Joining (`POST /calls/{id}/join` or the conversation route): a person
  named as panelist or host, or already given a stage role, joins on stage;
  everyone else joins as an attendee. Over `webinar_attendees` is `409
  conflict` with `detail.limit` `attendees`.
- `Call` gains `kind` (`"meeting"` or `"webinar"`, always present) and, for
  a webinar, `webinar: { roles: { user: "host" | "panelist" }, attendees:
  n, hands: n, qa: bool }`. In a webinar `participants`, `ringing`,
  `states` and `roster` cover the stage only. `attendees` counts attendees
  in the call now (members and guests); `hands` the raised hands among them.
- `Join` gains `role` (`"host"`, `"panelist"`, `"attendee"`; `"panelist"`
  for every person of a meeting).
- An attendee joining or leaving sends no `call_updated`: it changes
  `attendees`, announced by the ephemeral `call_audience` frame (`call`,
  `conversation`, `attendees`, `hands`) to the conversation's members, at
  most once a second per call and only when a number changed. `GET
  /calls/{id}` always has the current numbers.

### 3.2 Roles

- `PUT /calls/{id}/roles/{user}` with `{ role }` (`host`, `panelist`,
  `attendee`): `204`. `user` is a user id or `guest:<guest id>`, and must
  be in the call (`404`). A host may set any role; a panelist may set only
  their own to `attendee`; a conversation manager in the call may set their
  own to `host`; anyone else is `403 forbidden`. A guest made `host` is
  `400 invalid_request` (`detail.field` `role`). Demoting the last host is
  `409 conflict` (`detail.reason` `last_host`); a promotion past the stage
  limit is `409 conflict` (`detail.limit` `stage`). Setting the same role is
  `204` with no event.
- Effects: the person's raised hand is lowered; their flags reset (muted,
  camera and screen off) on any change; `call_updated` to the conversation
  (the stage changed) and a `call_audience` when the counts change; the
  ephemeral `call_role` frame (`call`, `user`, `role`, `by`) to the
  person's event sockets, and `{ "type": "role", call, role }` on a
  guest's socket. Their media sessions get the new rights at once (§4).
- Removing (`DELETE /calls/{id}/participants/{user}`, and guests'
  `DELETE .../guests/{g}`): hosts too, in a webinar.

### 3.3 Hands and flags

- `PUT /calls/{id}/state`: an attendee may set only `hand`; `muted`,
  `camera` or `screen` from an attendee is `403 forbidden` with
  `detail.role` `attendee`. An attendee's hand is not a `call_state` frame
  to the conversation: it is the ephemeral `call_hand` frame (`call`,
  `user`, `hand`, `ts`) to the stage people's event sockets only, and it
  changes `hands`. The 500 ms rule of §9.5 applies.
- `GET /calls/{id}/attendees?cursor=&limit=` (hosts and panelists; others
  `403`): `{ items: [{ user, display_name, guest, hand, hand_ts?, joined }],
  next_cursor }`, raised hands first by the time they were raised, then by
  join time. `limit` 1 to 200, default 100.

### 3.4 Q&A (when `webinar.qa`)

- `POST /calls/{id}/questions` with `{ text, anonymous? }`: `201` with the
  Question. Any participant (stage or audience). `text` 1 to 500 characters
  after trimming, no control characters except newlines (`400`,
  `detail.field` `text`). A webinar with `qa` off, or a meeting, is `409
  conflict` (`detail.reason` `qa_off`).
- Question: `{ id, text, author?, anonymous, ts, votes, voted, state, mine
  }`; `state` is `open`, `answered` or `dismissed`; `author` is absent when
  `anonymous` (for everyone, hosts too; the server keeps it for limits and
  for the author's own `mine`); `voted` and `mine` are for the reader.
- `GET /calls/{id}/questions`: `{ items }`, every question for hosts and
  panelists; `open` and `answered` ones for attendees, plus their own
  dismissed ones. Sorted: open by votes then time, then answered.
- `PUT /calls/{id}/questions/{q}/vote` and `DELETE` the same: `204`,
  idempotent; nobody votes for their own (`409`, `detail.reason` `own`).
- `PATCH /calls/{id}/questions/{q}` with `{ state }`: hosts and panelists
  (`403` otherwise). `DELETE /calls/{id}/questions/{q}`: the author, while
  open, or a host: `204`.
- Frames, ephemeral, to the call's participants (stage and audience, guests
  on their socket): `call_question` (`call`, `question` without `voted` and
  `mine`, and without dismissed ones for attendees other than the author)
  on create, state change or deletion (`deleted: true`), and
  `call_question_votes` (`call`, `votes: { id: n }`) at most once a second
  per call with the counts that changed. Guests get `{ "type": "question",
  question }` and `{ "type": "question_votes", votes }`.
- Limits: one question per person every 10 seconds (`429`,
  `retry_after_s`), 200 questions per call (`409`, `detail.limit`
  `questions`), 20 votes per person per 10 seconds. Questions are stored
  (`call_questions`, `call_question_votes`) and removed with the call, its
  conversation or its workspace.

### 3.5 Reactions

In a webinar, an attendee's reaction is not sent as `call_reaction`: the
server sums attendee reactions per emoji and sends the ephemeral
`call_reactions` frame (`call`, `counts: { emoji: n }`, `ts`) to the call's
participants at most once a second. Stage people's reactions stay
`call_reaction`. The per-person rate of §9.5 applies to both.

### 3.6 Guests

- `POST .../calls/{id}/guest-links` of a webinar: hosts only (`403`
  otherwise), with an optional body `{ max_uses?, lobby? }`; `max_uses` 1
  to `webinar_attendees` (default 100); `lobby` default `false`. A link
  without a lobby admits its guests straight away as attendees: no
  `call_guest_waiting`, the guest gets `admitted` at once. The 25 live
  guests limit of §9.5.2 does not apply to webinars; guests count toward
  `webinar_attendees`.
- The guest socket gains, server to guest: `role`, `audience` (`{ "type":
  "audience", call, attendees }`, with the same throttle), `question`,
  `question_votes`, `reactions` (`counts`); and `participants` lists the
  stage only. Guest to server, after `admitted`: `{ "type": "hand", up }`,
  `{ "type": "question", text, anonymous? }`, `{ "type": "vote", question,
  on }`, `{ "type": "reaction", emoji }`, under the same rules and limits as
  the routes and the guest socket's frame rate. A malformed frame closes the
  socket with `1008`.

### 3.7 Settings and configuration

- Workspace setting `call_webinars` (§9.60.7), default `managers`.
- Server configuration `media.webinar_attendees` (default 500, hard cap
  900).

## 4. The relay

- A session carries the person's role. Attendee sessions have no publish and
  no screen right: their `AUDIO`, `VIDEO`, `SCREEN`, `HEARTBEAT` and control
  (RC, type 64) packets are dropped (counted as `no_right`). They still send
  `RTT` and keyframe requests.
- Keyframe requests from the audience: at most two a second per named sender
  and stream from all attendees together (on top of the per-session rule),
  so 500 joins do not flood a speaker.
- `MEETING` packets to an attendee name stage people only; nobody gets
  `PARTICIPANT_JOINED` / `LEFT` for attendees.
- Congestion: a full attendee queue drops for that attendee only and never
  sends `CONGESTION` to the sender; stage receivers keep the §9.5.1 rule.
- Control packets (RC) reach stage sessions only.
- A role change updates the person's live sessions at once: promotion grants
  publish (and screen, and for a guest only under `call_guest_screen`),
  demotion revokes them and frees their video and screen slots.
- Limits: the stage counts toward `max_people` and the video and screen
  limits; attendees toward `webinar_attendees` (`4021` over it).

## 5. End-to-end encryption

The whole webinar is one MLS group (D), so the audience decrypts the stage's
media and the server still sees none of it.

- Attendees (members' devices and guests) are passive members: they send a
  key package, get a Welcome, apply commits, and never commit (`403` for a
  member attendee's commit, as for guests today).
- Only hosts' and panelists' devices commit. In a webinar the clients elect
  one committer: the stage device with the smallest device id among the
  stage roster's devices online; others commit only when the committer's
  pending adds are older than 5 seconds (fallback), and the epoch
  compare-and-set settles races as before.
- Batching: the committer adds up to 50 pending key packages in one commit,
  and removes leavers in one commit, at most one commit a second, so a burst
  of 500 joins is ten commits.
- Key packages of attendees go only to stage devices, with the attendee's
  `identity_key` in the `call_e2ee_key_package` frame (attendees are not on
  `call.roster`); the server already checked that the package's signature
  key is that device's registered identity key (members) or the guest's
  per-call key.
- A Welcome in a webinar is up to 1 MiB (the ratchet tree of a large group);
  commits stay at 64 KiB.
- Threat model note: an attendee who left keeps the keys of the current
  epoch until the next commit removes them (at most about a second with
  batching); they could only decrypt, and only what is still sent to them,
  which the relay stops at once.

## 6. Engine (crate `calls`, native provider)

- `RelayCall` knows its role from `join.role` and `CallEvent::Role(Role)`
  reports changes (`Role::{Host, Panelist, Attendee}`; meeting calls report
  `Panelist`).
- An attendee opens no capture: no microphone, camera or screen prompt, no
  audio or video encoders; it only receives and decodes. On promotion the
  engine starts the microphone muted and allows camera and screen; on
  demotion it stops capture and drops its tracks.
- Audience numbers, hands, Q&A and summed reactions arrive as call events
  from the event socket: `CallEvent::Audience { attendees, hands }`,
  `CallEvent::Hand { user, up }`, `CallEvent::Question(Question)`,
  `CallEvent::QuestionVotes(HashMap<String, u32>)`,
  `CallEvent::Reactions(HashMap<String, u32>)`.
- E2EE: passive membership for attendees; committer election and batching
  (section 5) for stage devices.
- Provider (native) API: start a webinar, set a role, list attendees, Q&A
  (post, list, vote, unvote, set state, delete), hands.

## 7. App

- Start: the channel's call menu gains "Start a webinar…": a sheet with the
  name, panelists and co-hosts (people picker), and "Allow questions".
  Joining a channel whose call is a webinar: "Webinar in progress · Join"
  joins as an attendee.
- Attendee view: the stage grid (speakers and shared screens), a "Live ·
  N watching" chip, and a bar with Raise hand, Reactions, Q&A and Leave (no
  microphone or camera buttons). Summed reactions float up as in a call.
- Stage view (host, panelist): the usual call, plus an Attendees panel (count,
  raised hands first, Invite to speak, Make host, Move to audience, Remove)
  and the Q&A panel (sorted, upvote, Answered, Dismiss), a hands badge, and
  for hosts the webinar's guest link (copy, lobby toggle).
- Promotion: a "You are on stage" toast with Unmute and Turn on camera, and a
  "Leave the stage" action; demotion: "You are back in the audience".
- i18n en/es/ca; client docs page "Webinars"; visual baselines of the
  attendee view, the stage view with both panels, and the promotion toast.

## 8. Guest page

An attendee guest gets no microphone or camera prompt; the page shows the
stage, the audience count, Raise hand, Reactions and Q&A. When brought on
stage it asks for the microphone (and camera) then, starts muted, and shows
"You are on stage". Demotion stops capture.

## 9. Tests and conformance

- Server: route tests for every rule above, relay tests (attendee packets
  dropped, rights change live, keyframe coalescing, no congestion from
  attendees, meeting packets stage-only), E2EE (attendee commit refused,
  key package frames to stage only, welcome size), guest socket frames.
  Conformance checks `P9.5.5-*`. A relay perf row: one speaker to 500
  attendee sessions (forwarded packets per second, CPU, memory).
- Engine: attendee opens no capture, promotion starts it muted, demotion
  stops it; committer election and batching with a fake server; an
  end-to-end example over a real server (`mise run server:webinar-e2e`): a
  host, a panelist and three attendees (one a guest), promotion, Q&A, hands,
  summed reactions, E2EE throughout.
- App: view tests and baselines (section 7).
