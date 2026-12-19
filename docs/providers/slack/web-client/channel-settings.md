# Channel settings

Captured live on 2026-12-13 in a test workspace (redacted, `recon:check`
clean): open the channel details, change who can manage tabs (to channel
managers and back), toggle the member-suggestions checkbox off and on.
Fixtures: `crates/providers/slack/api/tests/fixtures/channel-settings/` (HTTP)
and `crates/providers/slack/realtime/tests/fixtures/channel-settings/` (frames).

Not capturable on this plan, so undocumented: the huddles toggle (the control
is absent; `prefs.can_huddle` and `channels.prefs.get can_huddle` below are
what the plan exposes) and converting a private channel to public (not
permitted).

All calls are form POSTs with `token`, the tail `_x_reason`, `_x_mode=online`,
`_x_app_name=client`, `_x_sonic=true`, and the query `slack_route=<team>`,
`fp`. Errors seen: none (`canSetProperties` answers `ok` with per-prop
`can_set=false`, `reason` `disallowed_action`).

## Methods

| Method | Params (required in bold) | `_x_reason` | Response | Fixture |
|---|---|---|---|---|
| `conversations.canSetProperties` | **`channel_id`**, **`props`** (comma list, seen `restrict_guests,restrict_message_and_file_sharing`) | `channel-settings-can-set-properties` | `{ok, props[]: {prop, can_set (bool), reason (string, seen `disallowed_action`)}}` | `0004-conversations.canSetProperties.json` |
| `conversations.setProperties` | **`channel_id`**, **`props`** (JSON object) | `set_channel_tab_who_can_manage` | `{ok, props}` echoing what was set | `0019-...` (`{"who_can_manage_tabs":"managers"}`), `0021-...` (`"everyone"`) |
| `conversations.listPrefs` | **`channel`** | `client_redux_store` | `{ok, prefs}` (below) | `0006-...`, `0020-...` (after the change) |
| `channels.prefs.get` | **`channel_id`**, **`pref_name`** (seen `can_huddle`) | `channels-prefs-get-can-huddle` | `{ok, channel_id, pref_name, pref_value (object, empty here)}` | `0005-channels.prefs.get.json` |
| `admin.roles.entity.listAssignments` | **`entity_id`** (channel) | `fetch-channel-managers` | `{ok, role_assignments[]: {role_id, users[]}}` | `0001-...` |
| `conversations.teamConnections` | **`channel`** | `fetchAndUpsertSharedChannelTeamConnections` | `{ok, channel, connections[], pending_connections[], previous_connections[]}` | `0003-...` |
| `conversations.channelPrefixes.list` | **`team_id`** | `fetch-channel-prefixes` | `{ok, channel_prefixes[]: {prefix, description, creator_id}}` | `0008-...` |
| `users.prefs.set` | **`name`**, **`value`** (string; JSON object of channel id to `true`, `{}` to clear) | `channel-details-add-member-suggestions` | `{ok}` | `0017-...` (on), `0018-...` (off) |

Notes:

- `setProperties` `props.who_can_manage_tabs` values seen: `managers`,
  `everyone`. It is the tab permission of the channel.
- `listPrefs.prefs` keys: `can_huddle` (bool), `can_thread` and
  `who_can_post` (`{type: [string]}`, seen `["ra"]`), `can_upload_files`,
  `enable_at_channel`, `shared_channel_invite_requested`, `space_is_primary`,
  `space_open_by_default` (bool), `canvas_share_status`, `list_share_status`
  (seen `can_share`), `channel_canvas_summary`, `space_file_id`, `space_icon`
  (string).
- `teamConnections.connections[].team`: `id`, `name`, `domain`,
  `date_created`, `is_verified`, `requires_sponsorship`, `avatar_base_url`,
  `icon.image_*`; the connection has `allows_flag_content`,
  `is_disconnect_in_progress`, `is_private`. `channel` has
  `connected_team_ids`, `connected_limited_team_ids`, `conversation_host_id`,
  `is_sponsored`.
- `users.prefs.set` `name` is a pref key. The fixture carries a placeholder
  (`Name 10`) because the redactor treated the key as a name; the pref is the
  per-channel member-suggestion flag. The key is not known from the fixtures.

## Frames

Fixtures in `crates/providers/slack/realtime/tests/fixtures/channel-settings/`.

| Event | Fields | Fixture |
|---|---|---|
| `channel_updated` | `channel`, `channels[]`, `ts`, `event_ts`, `updates.updated` (ms), `updates.properties.who_can_manage_tabs` | `ws-0016-...` (managers), `ws-0019-...` (everyone) |
| `pref_change` | `name`, `value` (string, JSON object); same placeholder note as above | `ws-0012-...` (on), `ws-0013-...` (off) |

`setProperties` is echoed by one `channel_updated` to every member;
`users.prefs.set` by one `pref_change` to the user's own sockets.

## Notification level and mute (`users.prefs.setNotifications`)

Captured 2026-12-13 in the same test workspace: set one channel to mentions only, mute
it, set it back to all. Fixtures `crates/providers/slack/api/tests/fixtures/notify-web/`
(`0001`, `0002`, `0004-users.prefs.setNotifications.json`) and
`crates/providers/slack/realtime/tests/fixtures/notify-web/` (`ws-0004`, `ws-0005`,
`ws-0008-pref_change.json`). `_x_reason=prefs-store/setMultiChannelNotificationOverride`.

Params: `global=false`, `channel_ids` (the channel, required), `prefs` (required, a JSON
array of `{name, value, sync}`), `sync` (`true` or `false`). The fixtures redact the pref
names as `Name <n>`; resolved from the capture (owner's id map): `Name 43` is `desktop`,
`Name 44` `follow_all_threads`, `Name 45` `suppress_at_channel`, `Name 46` `muted`,
`Name 47` `badge_all_unreads`, and `Name 48` (the `pref_change` name) is
`all_notifications_prefs`. Mentions only sent `{desktop, "mentions_dms", sync: true}` plus
the two `false` flags above, top-level `sync=true` (the server also sets mobile); mute sent
`[{muted, "true", sync: false}]` with top-level `sync=false`; all sent `desktop` `everything`.

Parla sends one call per change: `[{desktop, <level>, sync: true}, {muted, "true"|"false",
sync: false}]`, `global=false`, `channel_ids`, `sync=true`, and the `_x_reason` above, and
ignores the reply's prefs (they list only conversations with overrides); the echoed
`pref_change` refetches the full prefs. Levels written: `everything` and `mentions_dms`
(captured), `nothing` and `default` (not captured: assumed). Parla reads `mentions_dms` and
`mentions` as mentions only.

Highlight keywords: `global.global_keywords` (comma list, empty in the capture); Parla also
reads the `highlight_words` pref of `users.prefs.get` (unverified) and unions both. Keywords
are read only; a `pref_change` for `all_notifications_prefs`, `muted_channels` or
`highlight_words` refetches `users.prefs.get`.

Response `{ok, all_notifications_prefs}`: `channels.<id>` (`desktop`, `mobile`: `everything` or
`mentions_dms`; `muted` bool, `temp_mute_expiration_ts` number, `follow_all_threads`,
`suppress_at_channel`, `badge_all_unreads`, `auto_muted` bool or null) and `global`
(`global_desktop`, `global_mobile`, `global_mpdm_*`, sounds, `global_keywords`, ...). Mute
leaves the level unchanged; `muted` is a separate flag. Each call is echoed by one
`pref_change` frame (`name` redacted, `value` a JSON string of the same
`all_notifications_prefs`) to the user's own sockets.
