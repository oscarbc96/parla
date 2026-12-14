# people

Profiles, own status and presence, do not disturb and notification preferences. All HTTP
endpoints on this page are **unverified**: written from the public method docs and the
plan, tested against synthetic fixtures (`crates/providers/slack/api/tests/fixtures/{people,dnd,prefs}/`,
`crates/providers/slack/realtime/tests/fixtures/events/`), no capture yet. Only
`users.prefs.set` (name/value form) and the `user_change` and `pref_change` frames come
from the first captures. Every response field tolerates `null` and absence; entries with an empty
id are dropped.

## Profile (`users.profile.get`, `users.info`)

One profile is two calls joined: `users.profile.get` (form `user`, `include_labels=true`)
for `display_name`, `real_name`, `title`, `pronouns`, `email`, `phone`, `status_text`,
`status_emoji`, `status_expiration`, `image_192` (then `image_512`, `image_72`, `image_48`;
https only) and `fields` (an object keyed by field id of `{value, alt, label}`, or `[]`
when empty); `users.info` (form `user`) for `tz`, `is_bot` and `deleted`. Custom fields
with an empty label or value are dropped and the rest sorted by label. Error
`user_not_found` / `user_not_visible` maps to `NotAllowed`.

## Profile pictures

A user (boot, `users.list`, `users.info`, search) carries `profile.image_48`, `image_72`,
`image_192` and `image_512`. A member's picture, shown in list rows (36 px, so 72 px at 2x), is
the first https one of `image_72`, `image_48`, `image_192`, `image_512`; the profile card
uses `image_192` (see above). A bot's is `bot.icons.image_72`, then `image_48` (`bots.info`,
unverified like the rest of that call). A URL on one of the provider's own file hosts (the same
check as file downloads, `is_file_host`) is fetched through the session; any other https URL
(a gravatar) is fetched without credentials; a non-https URL is dropped.
Members with no picture show initials.

## People from another organisation (`team_id`, `enterprise_user`, `team.info`)

Unverified: written from the public user object docs and synthetic fixtures
(`crates/providers/slack/api/tests/fixtures/shared-channels/`); the `user_change` frame
fixture (`realtime/tests/fixtures/spike/ws-user_change.json`) shows `team_id`.

A user (`users.list`, `users.info`, search, `user_change`) carries `team_id` (the person's
own workspace) and, on Enterprise Grid, `enterprise_user.enterprise_id`. Either may be
absent or null. A person is **external** (`Member.external`) when:

- their `team_id` is non-empty and is not the signed-in workspace's team id, and
- their `enterprise_user.enterprise_id` is not the signed-in workspace's enterprise id (a
  person from a sibling workspace of the same Grid organisation is not external). When
  the signed-in workspace is on Grid and the user has no `enterprise_user` (search
  results and `user_change` frames may omit it) they are not called external; when it is
  not on Grid, no `enterprise_user` means external.

The signed-in enterprise id is seeded at start from the stored account (an account with
none is a non-Grid workspace) and replaced by `team.enterprise_id` from `client.userBoot`.
With no stored account it is unknown until boot has been read, and a person who has an
organisation of their own is then not called external (no guessing).

The organisation's name is `team.info` with form `team=<id>` (public documented
parameter; the answer's `team.name`). Parla asks once per unknown team and session, at
background priority, with no retry; a failure leaves the name empty. The provider keeps at
most 64 names (the oldest is dropped), asks about at most 256 teams per session and holds at
most 256 external members until their name arrives; when it does, those members are
emitted again as member updates with `org` set, and members mapped later get it at once.

## Own status (`users.profile.set`)

Form `profile` = JSON `{"status_text", "status_emoji", "status_expiration"}`. Clearing
sends empty text and emoji and `0`. The emoji is `:name:` (Slack's emoji name, see Reactions in messages.md) with `::skin-tone-N` (N 2 to 6: Parla's tone 1 to 5 plus one) when a
tone is set. Errors `profile_status_set_failed_not_valid_emoji` and
`profile_status_set_failed_not_valid_text` map to `NotAllowed`. The `user_change` frame
carries the new `profile.status_*` and maps to a member update plus a profile change.

## Presence (`users.setPresence`)

Form `presence=auto|away`.

## Do not disturb (`dnd.info`, `dnd.teamInfo`, `dnd.setSnooze`, `dnd.endSnooze`)

- `dnd.info` (no params, own state): `dnd_enabled`, `next_dnd_start_ts`,
  `next_dnd_end_ts`, `snooze_enabled`, `snooze_endtime`, `snooze_remaining`.
- `dnd.teamInfo`: form `users` (comma list, at most 50 per call; larger asks are split,
  repeated and empty ids are not sent, and the provider refuses more than 500 in one ask).
  Response `users`: id to `{dnd_enabled, next_dnd_start_ts, next_dnd_end_ts}`.
- `dnd.setSnooze`: form `num_minutes`. The answer carries only the snooze fields, so the
  provider reads `dnd.info` afterwards for the schedule.
- `dnd.endSnooze`: no params. `snooze_not_active` counts as success (already over).
- Frames `dnd_updated` (own; `user` may be absent and is then the signed-in user) and
  `dnd_updated_user` carry `dnd_status`; both map to `DndChanged`.

## Notification preferences (`users.prefs.get`, `users.prefs.set`)

`users.prefs.get` returns `prefs.all_notifications_prefs` (a JSON string) and
`prefs.muted_channels` (comma list). Assumed shape of the JSON: a `global` object and
per-conversation objects `{desktop, mobile, muted, ...}` either under `channels` or at the
top level; both are read. `desktop` `everything` / `mentions` / `nothing` maps to the
level, anything else to the default; a conversation is muted when its entry says so or it
is in `muted_channels`.

`users.prefs.set` (form `name`, `value`, shape from the first captures) is a
read-modify-write: Parla reads the current prefs, changes only that conversation's entry
(`desktop` set to the level, or removed for the default; `muted`; `mobile` is left
untouched) keeping
every other key, writes `all_notifications_prefs`, and writes `muted_channels` when the
mute changed. Two writes are not atomic: a failure after the first leaves the second
undone and the domain refetches. Nothing is written unless `all_notifications_prefs` parsed as
a JSON object and `muted_channels` is present (a null or garbled read is an error, not an
empty start), and the provider runs one such write at a time. The `notify_prefs` capability
stays off until a capture confirms this shape.

The `pref_change` frame (`name`, `value`) for `all_notifications_prefs` or
`muted_channels` queues one coalesced `users.prefs.get` and a `NotifyPrefsChanged`
event; other names are ignored.

## User groups (`usergroups.list`, `usergroups.users.list`, `subteam_*`)

**Unverified, needs recon confirmation**: written from the public method, not from a
capture of the web client's own call. Tested against the synthetic fixture
`crates/providers/slack/api/tests/fixtures/usergroups/list.json`. Form
`include_count=true`, `include_users=true`, `include_disabled=false`; read once per
bootstrap (tier 2, background). Each entry of `usergroups` gives `id`, `handle`, `name`,
`description` (empty when absent), `user_count` (a number, or a numeric string) and `users` (member ids). Entries with an
empty `id` or `handle`, or a non-zero `date_delete`, are dropped. The provider maps each to
a neutral user group with `is_member` set when `users` holds the signed-in user, and the
domain keeps at most `MAX_USER_GROUPS` per workspace. A group mention is written
`<!subteam^ID>` and read from `<!subteam^ID|@handle>` or a rich-text `usergroup` element.
`usergroups.users.list` (unverified, synthetic; fixture
`crates/providers/slack/api/tests/fixtures/usergroups/users_list.json`, added 2026-12-14):
form `usergroup=<id>`, `include_disabled=false`, tier 2, user priority (a person opened the
group's panel). The response is `users`, an array of member ids; empty ids are dropped.

Realtime frames (unverified, synthetic; fixtures under
`crates/providers/slack/realtime/tests/fixtures/usergroups/`, added 2026-12-14):

| Frame | Fields read | Event |
| --- | --- | --- |
| `subteam_created`, `subteam_updated` | `subteam`: `id`, `handle`, `name`, `description`, `date_delete`, `user_count`, `users` (all tolerate absence and null) | `UserGroupChanged`, or `UserGroupRemoved` when `date_delete` is non-zero |
| `subteam_members_changed` | `subteam_id`, `added_users`, `removed_users` | `UserGroupMembersChanged` |
| `subteam_self_added`, `subteam_self_removed` | `subteam_id` | `UserGroupMembersChanged` with the signed-in user in `added` or `removed` |

Frames with an empty id are ignored. `is_member` on `UserGroupChanged` comes from `users`
holding the signed-in user. A `subteam_updated` without `users` maps to
`UserGroupDetailsChanged`, which keeps the membership the client holds; a
`subteam_created` without `users` is a group the user is not in. Management (create, edit, add or remove members) stays in Slack.

Verify every item above with a capture before treating it as settled.

## Profile pane calls (captured 2026-12-13)

The profile pane of a member sends four read-only calls. Captured in a test
workspace (redacted, `recon:check` clean); fixtures
`crates/providers/slack/api/tests/fixtures/profile/`. All are form POSTs with
`token`, the tail (`_x_mode=online`, `_x_app_name=client`, `_x_sonic=true`) and
the query `slack_route=<team>`, `fp`. No error seen.

| Method | Params (required in bold) | `_x_reason` | Response | Fixture |
|---|---|---|---|---|
| `users.profile.get` | **`user`** | `with-call-menu` | `{ok, profile, external_photo}` | `0001-users.profile.get.json` |
| `team.profile.get` | none | `MemberProfileFlexpane` | `{ok, profile: {fields[], sections[]}}` | `0003-team.profile.get.json` |
| `users.profile.getSections` | **`user`** | `profiles` | GraphQL-style `{ok, result: {data: {user}, errors}}` | `0005-users.profile.getSections.json` |
| `users.profile.getExtras` | **`user`**, **`keys`** (seen `im_mpim_ids`) | `useProfileExtras` | `{ok, channels, full_member_channels, shared_channels, im_mpim_ids, has_more_mpims, onboarding_complete}` | `0006-users.profile.getExtras.json` |

- `users.profile.get` `profile`: `real_name`, `real_name_normalized`,
  `display_name`, `display_name_normalized`, `first_name`, `last_name`, `title`,
  `email`, `phone`, `skype`, `avatar_hash`, `image_24/32/48/72/192/512`,
  `status_text`, `status_text_canonical`, `status_emoji`,
  `status_emoji_display_info` (array), `status_expiration`,
  `status_clear_on_focus_end` (bool), `huddle_state`,
  `huddle_state_expiration_ts`, `fields` (object). `external_photo`:
  `avatar_hash`, `image_72/192/512`, all null here. This capture omitted
  `include_labels`, which the existing call sends.
- `team.profile.get` `fields[]`: `id`, `field_name`, `label`, `hint`, `type`
  (seen `text`, `date`, `user`, `file`), `ordering`, `section_id`,
  `is_hidden`, optional `is_inverse`, `possible_values` (null), `options`
  (`is_protected`, `is_scim`), `permissions` (`api` array<string>, `scim`,
  `ui` bool). `sections[]`: `id`, `label`, `order`, `section_type`,
  `team_id`, `is_hidden`.
- `users.profile.getSections` `result.data.user`: `id`, `isSelf`, `__typename`,
  `team.prefs.scVisibility`, `profileSections[]` (`id`, `sectionId`, `label`,
  `order`, `type` (seen `ADDITIONAL_INFO`, `AFFILIATIONS`, `CONTACT`, `HEADER`,
  `PEOPLE`), `canEdit`, `profileElements[]` with `elementId`,
  `elementKey`, `legacyFieldId`, `label`, `hint`, `text`, `type` (seen
  `TEXT`), `order`, `defaultVisibility`, `isHidden`, `isMissing`,
  `isFilterable`, `isScimManaged`, `options` (null), `permissions`).
