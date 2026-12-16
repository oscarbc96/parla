# conversations

No sections yet.

## Fallback when `client.userBoot` lists no conversations

If `client.userBoot` returns neither `channels` nor `ims`, bootstrap lists the
user's conversations with `users.conversations`
(`types=public_channel,private_channel,mpim,im`, `exclude_archived=true`,
paged by cursor) and maps them like boot conversations, so the sidebar is
never left empty by a thin boot payload.

## Membership and group names

`client.userBoot` lists only the user's own conversations and leaves
`is_member` out of its `channels`, so bootstrap treats every channel it carries
as a membership (the `users.conversations` fallback does the same). A group DM
has no title: its name is `mpdm-<user>--<user>--...-<n>` made of user names
(handles), which the mapper splits into the group's participants. The app shows
the participants' display names once their members are loaded.

## Detecting a removed channel

`client.userBoot` has not been captured for this and may carry only a hint of
the conversation list; archived channels, Slack Connect and Grid channels may
be missing from it too. A cached member channel absent from the bootstrap is
therefore only a candidate (public and private channels that are not archived;
at most 32 per bootstrap). The core asks the provider about each one with
`conversations.info` (`channel=<id>`) and drops it only on a definite answer:
an explicit `is_member: false` on a public channel, or `channel_not_found`
(deleted, or a private channel the user was removed from). Kept instead: a
missing `is_member` key (it reads as false elsewhere, here it proves nothing),
any archived channel, a private channel that answers (only members can read it,
and `is_member` is not always sent), a shared channel (`is_shared`,
`is_ext_shared` or `is_org_shared` on the cached row: Slack Connect and org
channels) that is `channel_not_found`, since visibility there can differ per
workspace, and any channel when the call fails (network, rate limit, other
errors). A nomination is withdrawn when anything shows the user still has the
channel while the call is in flight (a live message or event, a membership or
metadata change, a join or create result, a message sent). The outbox and local
schedules are read from the store before dropping, so a channel with an unsent
message or a local schedule is kept. Channels asked about before go last in the
next bootstrap, so the same 32 do not starve the rest. Direct and group
conversations are never dropped this way (a closed one is not listed).
Unverified against a capture; the answers in
`crates/providers/slack/provider/tests/channel_admin.rs` are synthetic.

## Topic and member count

The conversation header shows `topic.value` and `num_members` when the
conversation objects carry them (`users.conversations`, `conversations.info`).
Boot payloads that leave them out show a header with the name only; they are
not stored in the local cache and fill in from the next listing.

## Shared channels (`is_ext_shared`)

A conversation row (boot, `conversations.info`, `users.conversations`) maps
`is_ext_shared == true` to `Conversation.external` (shared with people from another
organisation: Slack Connect). `is_org_shared` is the same organisation's Enterprise Grid and
`is_shared` alone only says it spans workspaces; neither marks it external. A provider
re-send of the conversation carries the flag again and the reducer follows it. The extension
`SlackConversationExt.shared` (any of the three) is unchanged and still guards removal
detection above. Synthetic, unverified against a capture.

## Opening a direct message (`conversations.open`)

The profile panel's "Message" button opens the one-to-one conversation with a
person we have none with: `conversations.open` with form fields `users=<id>` and
`return_im=true`; the answer carries `channel` (`id`, `is_im`, `user`), which is
mapped like any direct message and shown in the sidebar. Opening an existing
direct message returns the same channel (`already_open`). Unverified against a
capture (public Web API method; the fixture
`crates/providers/slack/api/tests/fixtures/conversations/open.json` is
synthetic), so the web client's own call may differ.

## Open and closed direct messages

Direct and group conversations carry `is_open` (the official client lists
only open ones; a closed one reappears when a new message arrives). The mapper
reads `is_open` from `client.userBoot` `ims` and `channels` entries (group DMs)
and `users.conversations` results and maps it to the neutral
`Conversation.is_open`; the sidebar hides closed ones (search and jump still
reach them). When the field is absent the conversation counts as open, except a group DM
(`is_mpim`): the boot payload never carries `is_open` for those, so the mapper
infers it (`group_dm_fallback_open`). A group DM is open when `client.counts`
lists it with unreads or a `latest` within the last 30 days; one missing from
`client.counts` (which lists only conversations with recent state) or older is
closed. Closed ones are hidden like closed 1:1 DMs and reopen on a new message.
A group DM that carries `is_open` (from `users.conversations`) uses it as is.
The inferred value never overrides a close the person made: when the bootstrap
shows a held, closed group as open and its `latest` is not newer than the held
one, the group stays closed (the domain's bootstrap merge). A newer message, or
a realtime `mpim_open` / `im_open`, still reopens it.
Not verified against a capture: no `client.userBoot` response is saved yet (see
[boot.md](boot.md)), so which entries actually carry `is_open` is assumed from
the public conversation object. A live `message` in a closed conversation
reopens it in the app.

Closing is no longer only inferred: Parla closes a direct or group DM itself
with `conversations.close`, and the events `im_open`, `im_close`, `mpim_open`,
`mpim_close` and `mpim_joined` set `is_open` live (see "Group DMs" below).

## Peer names

A DM is named after its peer: display name, else real name, else handle, else
the localized "Unknown" placeholder. The raw user id is never shown; the peer
is looked up on demand when the directory does not carry it.

## Channel admin

Seen in the 2026-11-24 web-client capture in the test workspace (shapes only;
fixtures are hand-written from them in
`crates/providers/slack/api/tests/fixtures/channel_admin/`). Every call is a
form POST with the session token; the web client also sends `_x_*` tracing
fields, which Parla leaves out. All answered `ok: true`.

| Method | Params the web client sends | Answer | Parla |
|---|---|---|---|
| `conversations.validateName` | `name`, `team_id` | `{ok}`; an error for a taken or invalid name | `validate_channel_name` (not called yet: `create` validates too) |
| `conversations.create` | `name`, `validate_name=true`, `team_id`; `is_private=true` for a private channel (verified in a live capture) | `{ok, channel}`: `id`, `created`, `creator`, `name`, `name_normalized`, `is_channel`, `is_group`, `is_mpim`, `is_private`, `is_org_shared`, `context_team_id`, `updated`, ... | `create_channel`; Parla sends no `team_id` (single-team sessions) |
| `conversations.join` | `channel`, `request_in_background=true` | `{ok, channel, ...}` | `join_channel` |
| `conversations.leave` | `channel` | `{ok}` | `leave_channel` |
| `conversations.archive` | `channel` | `{ok}` | `archive_channel` |
| `conversations.unarchive` | `channel` (not captured; the mirror of archive) | `{ok}`; errors seen: none (not captured); `not_archived` is expected when it is not archived | `unarchive_channel` |
| `conversations.rename` | `channel`, `name`, `validate` | `{ok, channel}` | `rename_channel` (`validate=true`) |
| `conversations.setTopic` | `channel`, `topic` | `{ok, channel}` | `set_channel_topic` |
| `conversations.setPurpose` | `channel`, `purpose`, `name_tagging` | `{ok, channel}`; the UI calls the purpose "description" | `set_channel_purpose` (`name_tagging=true`) |
| `conversations.invite` | not captured (it would notify the second user); public Web API `channel`, `users` (comma-separated) | assumed `{ok, channel}`; a batch with someone already in fails as a whole with `already_in_channel` | `invite_to_channel`; on a per-person error with more than one person the provider asks again one by one, so the app says who could not be added |
| `conversations.members` | not captured; public Web API `channel`, `limit`, `cursor` | `{ok, members: [user id], response_metadata.next_cursor}` | `channel_members` (every page, `limit=1000`; stops on a repeated cursor or after 1000 pages); the invite picker leaves these people out |
| `stars.add` / `stars.remove` | `channel` | `{ok}`; `already_starred` / `not_starred` when it already is (or is not) starred, which Parla treats as done | `star_channel`; the web client shows stars as the Favorites sidebar section |
| `search.modules.channels` (browse) | `module=channels`, `query`, `page=1`, `count=50`, `sort=recommended`, `channel_type=all`, `exclude_my_channels=0`, `search_only_my_channels=false`, `search_context=desktop_channel_browser` (live capture, empty query) | `{ok, items, pagination, filters, ...}`; each item `id`, `name`, `is_archived`, `member_count`, `is_member`, `context_team_id`, `is_private`, `purpose {value, creator, last_set}`, `timestamp` | `browse_channels` |

The browser's `pagination` is `{total_count, page, per_page, page_count,
first, last}` (live capture), so the next page is `page + 1` until
`page_count`. `member_count` maps to the neutral `member_count`,
`purpose.value` to `Conversation.purpose`. Parla asks once the typed text
settles (250 ms after the last key) and drops the page on its way when the
text changes again.

The browser's Archived chip asks the service for the archived channels
instead: Parla sends `channel_type=archived`, a best guess that is **not yet
captured** (the constant `BROWSE_ARCHIVED` in `slack_api` waits for a live
capture of the web client's archived filter). The other chips send
`channel_type=all` and drop archived items.

The browser's Joined / Not joined chips and its Name / Most members sort
apply to the pages loaded: only `sort=recommended`, `exclude_my_channels=0` and
`search_only_my_channels=false` were captured, so Parla does not send other
values. A "Newest" sort is left out: the captured items carry a `timestamp`
whose meaning is not known, and no `created`.

Stars are one-way for now: Parla sends `stars.add` and `stars.remove` but
does not read the stars back at start (no cheap list call captured), so a
star set in another client does not show in Parla.

Errors the provider maps to its own text (`crates/providers/slack/provider/src/channel_admin.rs`):
`name_taken`; `invalid_name*` and `no_channel` (invalid name);
`cant_leave_general`, `cant_archive_general`; `already_archived`,
`is_archived`; `method_not_supported_for_channel_type`, `not_authorized`,
`restricted_action` (not allowed); `already_in_channel`, `not_in_channel`,
`cant_invite_self`, `user_is_restricted` (and `user_is_ultra_restricted`,
`ura_max_channels`); `too_long` from `setTopic` and `setPurpose` (topic or
description too long). Others read as the generic provider error.

Channel names follow the provider's rule (`check_channel_name`): trimmed,
lowercase, spaces and dots become hyphens, at most 80 characters of letters,
digits, `-` and `_`. The create and edit dialogs ask the provider; the core
has no name rules of its own.

Live events (public event shapes, synthetic fixtures in
`crates/providers/slack/realtime/tests/fixtures/events/`, not captured):
`channel_rename` and `group_rename` carry the channel object with its new
`name`; `channel_archive`, `group_archive`, `channel_unarchive`,
`group_unarchive` carry the channel id; `channel_left` and `group_left` say
the signed-in user left. `member_joined_channel` and `member_left_channel`
for the signed-in user change its membership; for anyone else they change the
conversation's member list (when one is held) and its member count. Each maps
to a neutral `ConversationMetaChanged` or `ConversationMemberChanged`.

A live change of a conversation the app does not hold yet (the socket URL
carries `lazy_channels=1`) is not dropped: the core asks for it with
`conversations.info` (`channel=<id>`, `Priority::Visible`; the answer is a
`{channel}` object mapped like any conversation) and adds it with what the
event said about membership and archive state, so a channel created or joined
from another client appears without a reload. At most 32 ids are asked for at
once; a failed request is forgotten and the next change asks again. A fetched
conversation that is already held only refreshes its name, topic, description,
member count and archive state, never its read, mute or unread state.

## Removing a member (`conversations.kick`)

Captured 2026-12-13 in a test workspace (redacted, `recon:check` clean).
Fixtures: `crates/providers/slack/api/tests/fixtures/kick/0001-conversations.kick.json`
and `crates/providers/slack/realtime/tests/fixtures/kick/`.

- Kind: http, form POST with `token`, the tail (`_x_reason=submitKickFromChannel`,
  `_x_mode=online`, `_x_app_name=client`, `_x_sonic=true`) and the query
  `slack_route=<team>`, `fp`. Params: `channel` (required), `user` (required,
  the member to remove).
- Response `{ok: bool, errors: {}}`; `errors` is an object, empty on success
  (its keys on a partial failure are unseen). No error seen.
- Frames to every member: `member_left_channel` (`channel`, `channel_type`
  (seen `C`), `user`, `team`, `ts`, `event_ts`; `ws-0004-member_left_channel.json`)
  and a `message` with `subtype` `channel_leave` (`channel`, `user`, `team`,
  `text`, `ts`, `event_ts`; `ws-0005-message.json`). The frames do not name the
  kicker.

## Adding a person to a direct message (`conversations.createChild`)

Captured 2026-12-13 in a test workspace (redacted, `recon:check` clean).
Fixtures: `crates/providers/slack/api/tests/fixtures/group-dm-add/` and
`crates/providers/slack/realtime/tests/fixtures/group-dm-add/`.

Adding a person to a one-to-one direct message does not change it: it creates
a new group DM (a new conversation id) and shares no history with the old one.

- `conversations.createChild` (`0007`): form POST, `_x_reason=add-to-mpdm`.
  Params: `channel` (required, the source DM id), `user_ids` (required,
  comma list of the people to add). Response `{ok, channel}` where `channel`
  is the new group DM: `id`, `name`, `name_normalized`, `creator`, `created`,
  `updated`, `context_team_id`, `members` (array<string>), `is_mpim`,
  `is_open`, `is_private`, `is_group`, `is_channel`, `is_im`, `is_archived`,
  `is_general`, `is_member`, `is_shared`, `is_ext_shared`, `is_org_shared`,
  `is_pending_ext_shared`, `is_slackbot_channel_*` (bool), `last_read`
  (string), `latest` (null), `topic` and `purpose` (`value`, `creator`,
  `last_set`), `properties` (object), `shared_team_ids`, `pending_shared`,
  `pending_connected_team_ids` (arrays), `parent_conversation` (null),
  `unlinked`, `unread_count`, `unread_count_display` (number). No error seen.
- Follow-up reads the web client sends for the new conversation: `conversations.history`
  (`0008`: `limit=28`, `include_pin_count`, `inclusive`, `no_user_profile`,
  `include_free_team_extra_messages`, `include_date_joined`,
  `cached_latest_updates={}`; answers `messages: []`, `has_more: false`,
  `date_joined`, `pin_count`), `bookmarks.list` (`0009`: `channel`,
  `include_folders`, `include_legacy_workflows`; `{ok, bookmarks: []}`),
  `client.counts` and `messages.list` (`0011`: `message_ids` JSON
  `[{channel, timestamps}]`, `org_wide_aware`, `cached_latest_updates`;
  `{ok, messages, messages_data.<channel>}`).
- Frames: `mpim_open` (`channel`, `user`, `is_mpim`, `event_ts`;
  `ws-0010-mpim_open.json`), `mpim_joined` (`channel`: the same object as the
  response plus `is_frozen`, `priority`; `ws-0011-mpim_joined.json`) and
  `member_joined_channel` (`channel`, `channel_type` (seen `C`), `user`,
  `inviter`, `team`, `ts`, `event_ts`; `ws-0012-member_joined_channel.json`).

## Group DMs: open several people, close, leave

Captured 2026-12-14 in a test workspace by calling the public methods with the
session token (not by watching the web client UI), redacted, `recon:check`
clean. Fixtures: `crates/providers/slack/api/tests/fixtures/group-dms/` and
`crates/providers/slack/realtime/tests/fixtures/group-dms/` (plus
`group-dm-add/` for `mpim_open` and `mpim_joined`).

- `conversations.open` (`0003-conversations.open-group.json`): form POST with
  `users=<id>,<id>` (comma list of the other people, the signed-in user left
  out) and `return_im=true`. Answer `{ok, channel}` with `is_mpim` true,
  `is_open` true, `members` (the signed-in user included) and a generated
  `name`. Opening again with the same people, in any order, answers the same
  conversation id. With one person it is the one-to-one call above. Parla
  sends the people sorted and, when it already holds a group with exactly
  these people, opens that without a call.
- `conversations.close` (`0005`, group DM; `0006`, one-to-one DM): form POST
  with `channel`. Answer `{ok: true}`; a repeat on a closed one-to-one DM
  answers `{ok: true, already_closed: true, no_op: true}`, which is not an
  error.
- `conversations.leave` on a group DM (`0009`) answers `ok: false`,
  `error: method_not_supported_for_channel_type`. Slack has no leave for group
  DMs, so Parla offers close only.
- Frames: `mpim_open` (`ws-0003`: `channel`, `user` (self), `is_mpim`,
  `event_ts`), `mpim_close` (`ws-0004`: the same fields), `im_close` (`ws-0005`:
  `channel`, `user` (the peer), `event_ts`), `im_open` (not captured, the same
  shape as `im_close`) and `mpim_joined` (`group-dm-add/ws-0011`, a `channel`
  object). The mapper turns each into a conversation metadata change with
  `is_open` (true for the opens, false for the closes) and, for `mpim_joined`,
  `is_member` true. Adding a person to a DM is `conversations.open` with the
  old peer plus the new people: it starts a new group DM and shares no history.
