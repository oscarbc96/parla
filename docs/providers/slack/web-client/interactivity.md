# interactivity

Interactive messages (buttons and selects from apps and workflows), modal forms (views) and
app shortcuts. Captured from the maintainer's own web client on 2026-12-15. Fixtures:
`crates/providers/slack/api/tests/fixtures/interactive-blocks/` (http) and
`crates/providers/slack/realtime/tests/fixtures/interactive-blocks/` (ws). Every request below
also carries the usual `token`, `_x_mode`, `_x_app_name`, `_x_sonic` form fields and the
`_x_*`/`slack_route` query string; only the params that matter are listed.

## Interactive message (ws `message`, history)

Fixture: `realtime/.../interactive-blocks/0001-message-interactive.json` (a workflow bot
message, subtype `bot_message`, `bot_profile.is_workflow_bot` true, with `workflow_id` and
`trigger_id`).

Blocks can sit at the top level (`blocks`) or inside `attachments[].blocks`. Here the top
level holds the text as a `rich_text` block and the buttons are in the attachment with `id` 1
(`attachments[0].blocks[0]`). Parla must read both places.

An `actions` block has `block_id` and `elements`. A `button` element:

| Field | Type | Optional | Notes |
|---|---|---|---|
| `type` | string | no | `button` (the only element seen) |
| `action_id` | string | no | a UUID here; apps may use any string |
| `text` | object | no | `plain_text` with `text` and `emoji` |
| `value` | string | yes | sent back on click |
| `style` | string | yes | `primary` seen; `danger` is documented by Slack, not seen |
| `third_party_auth` | object | yes | `{enable_dynamic_auth}`; ignored |

Select and date picker elements in `actions` blocks were not captured.

## Click an element (`blocks.actions`, http)

Fixture: `api/.../interactive-blocks/0001-blocks.actions.json`.

Form params (all required unless noted):

- `service_id`: the bot id of the message (`bot_id`).
- `service_team_id`: the team id (`bot_profile.team_id`).
- `client_token`: client generated token.
- `actions`: JSON array with one element: the clicked element as sent by the server, plus
  `block_id`. For the button this is `action_id`, `block_id`, `style`, `text`,
  `third_party_auth`, `type`, `value`.
- `container`: JSON `{type, channel_id, message_ts, is_ephemeral, attachment_id?}`.
  `type` is `message_attachment` with `attachment_id` (an integer) when the block was in an
  attachment (captured). For top-level blocks the type is `message` without `attachment_id`
  (inferred, not captured).
- `state`: JSON `{"values":{}}` (the message form state; empty here).
- `_x_reason`: `dispatch_action_to_developer`.

For a select the action carries `selected_option`, and for a date picker `selected_date`
(Block Kit shape, inferred, not captured).

Response: `{ok: true}`. Errors seen: none. The app's reaction (message update, a view) arrives
later as websocket events.

## Link buttons (`url`)

A `button` element with a `url` opens that address and is also pressed: the public Block Kit
reference says the app still receives the `block_actions` interaction and must acknowledge it
(read 2026-12-30, not captured). Parla sends `blocks.actions` as for any other button and opens
the address without waiting; a failed press does not undo the opening, and an address the link
rules refuse opens nothing while the press is still sent. A `confirm` is asked before both.
Old-style attachment buttons with a `url` only open it. A `button` element in a
`table` or `data_table` `action_cell` is pressed like any other button (`confirm`, press, then
`url`). Its `block_id` is the table block's: inferred, not captured. Other element types in an
`action_cell` stay text.

## Click an old-style attachment action (`chat.attachmentAction`, http)

Status: field names read from the client's code, not captured (read 2026-12-29). Types,
which fields are optional and the response are not confirmed. No fixture: test bodies are
hand-written.

For `attachments[].actions` (buttons and menus from before Block Kit).

Form params:

- `payload`: JSON, below.
- `client_token`: client generated token.
- `service_id`: the bot id of the message (`bot_id`).
- `app_id`, `bot_user_id`: of the sending app, when the message has them.
- `_x_reason`: sent by the web client; not sent here.

`payload` fields:

- `actions`: one element, the pressed action as the server sent it. A menu adds
  `selected_options: [{value}]` (inferred from the public reference).
- `attachment_id`, `callback_id`, `channel_id`, `message_ts`, `thread_ts`, `is_ephemeral`,
  `team_id`.

Not sent, because their values are not known: `original_request_id`, `prompt_app_install`,
`welcome_channel_ids`.

## Modal opened (ws `view_opened`)

Fixture: `realtime/.../interactive-blocks/0002-view_opened.json`. Sent after a click or
shortcut when the app opens a modal. The frame's `client_token` is the one of the request that
caused it; Parla remembers the tokens it sent (last 16) and shows only the modals whose token
matches, so a modal another client or an app flow opened is not shown.

Top-level fields: `type` (`view_opened`), `view_id`, `view_type` (`modal`), `root_view_id`,
`previous_view_id` (null), `app_id`, `app_installed_team_id` (null), `channel_id` (null),
`client_token` (the token of the request that caused it), `event_ts`, `timeout_range`
(10000, integer), `title`, `submit`, `close` (each a `plain_text` object `{type, text, emoji}`)
and `view`.

`view`:

| Field | Type | Optional | Notes |
|---|---|---|---|
| `id` | string | no | same as `view_id` |
| `type` | string | no | `modal` |
| `hash` | string | no | changes on each update |
| `callback_id` | string | no | app defined |
| `private_metadata` | string | no | may be empty; sent back to the app, never shown |
| `external_id` | string | no | may be empty |
| `state` | object | no | `{values: {}}` before input |
| `title`, `submit`, `close` | `plain_text` | submit/close may be absent per Slack docs | |
| `clear_on_close`, `notify_on_close` | bool | no | |
| `app_id`, `team_id`, `bot_id`, `root_view_id`, `previous_view_id` | string or null | no | |
| `blocks` | array | no | see below |

Blocks seen are all `input` blocks with `block_id`, `label` (`plain_text`), `optional` (bool),
`dispatch_action` (bool) and one `element`:

- `plain_text_input`: `action_id`, `multiline` (bool), `dispatch_action_config`
  (`trigger_actions_on` `["on_enter_pressed"]`).
- `static_select`: `action_id`, `placeholder` (`plain_text`), `options[]` of
  `{text, value}`. The option `text` arrived as a `rich_text` block
  (`{type, block_id, elements: [rich_text_section ...]}`), not a `plain_text` object, so
  option labels need the rich text reader.
- `datepicker`: `action_id` only.

## Fetch a modal (`views.get`, http)

Fixture: `api/.../interactive-blocks/0002-views.get.json`. Form `view_id`,
`_x_reason=fetchView`. Response `{ok, view}` with the same `view` shape as above.

## Submit a modal (`views.submit`, http)

Fixture: `api/.../interactive-blocks/0003-views.submit.json`. Form: `view_id`, `client_token`,
`state`, `_x_reason=submit-view`.

`state` is JSON `{"values": {<block_id>: {<action_id>: <value>}}}`; `<value>` by element type:

- `plain_text_input`: `{type, value}`.
- `static_select`: `{type, selected_option: {text, value}}` (the option echoed exactly as the
  server sent it in the view, `text` a `rich_text` block here). Parla keeps the raw view it
  showed and echoes the matching option object; without it, a `plain_text` text is built.
- `datepicker`: `{type, selected_date}` with `YYYY-MM-DD`.

Response when the app accepts: `{ok: true, response_action: "clear", view: null}`.

Other `response_action` values documented by Slack are not seen: `errors` (with an `errors`
map from block id to message), `update` (with a new `view`) and `push` (with a `view` to stack).
Parla must not assume them until captured.

## Elements not captured

Only `plain_text_input`, `static_select` and `datepicker` were captured. The others follow the
public Block Kit reference
(block elements, `docs.slack.dev/reference/block-kit/block-elements/`, and view submission,
`docs.slack.dev/reference/interaction-payloads/view-interactions-payload/`):

| `type` | value in `state` |
|---|---|
| `email_text_input`, `url_text_input`, `number_input` | `value` (string) |
| `radio_buttons`, `static_select` | `selected_option` |
| `checkboxes`, `multi_static_select` | `selected_options` |
| `timepicker` | `selected_time` (`HH:MM`) |
| `users_select`, `conversations_select`, `channels_select` | `selected_user`, `selected_conversation`, `selected_channel` |
| `multi_users_select`, `multi_conversations_select`, `multi_channels_select` | `selected_users`, `selected_conversations`, `selected_channels` |

A `section` may carry one of these as `accessory`, and an `actions` block several as
`elements`; they are keyed by the block's `block_id` like inputs.

## App shortcuts list (`client.appCommands`, http)

Fixture: `api/.../interactive-blocks/0004-client.appCommands.json`. The web client calls it at
boot; the captured request is a manual re-call with only `token` (the boot call ran before
recording), so its other params are not documented.

Response:

| Field | Type | Optional | Notes |
|---|---|---|---|
| `app_actions[]` | array | no | one entry per app |
| `app_actions[].app_id`, `app_name`, `team_id` | string | no | |
| `app_actions[].teams` | string[] | no | |
| `app_actions[].icons` | object | no | `image_32`, `image_48`, `image_64`, `image_72` URLs |
| `app_actions[].actions[]` | array | no | the shortcuts |
| `actions[].action_id` | string | no | |
| `actions[].callback_id`, `name`, `desc`, `description` | string | no | |
| `actions[].app_id` | string | no | |
| `actions[].payload` | null | no | always null here |
| `actions[].type` | string | no | `message_action` or `global_action` |
| `commands[]` | array | no | slash commands (`canonical_name`, `desc`, `usage`, `type` `core`, `teams`, `is_workspace_agnostic`) |
| `cache_ts` | string | no | |

## Run a shortcut (`apps.actions.v2.execute`, http)

Fixtures: `api/.../interactive-blocks/0005-apps.actions.v2.execute-message.json` and
`0006-apps.actions.v2.execute-global.json`.

Form params:

- `action_id`, `app_id`: from the shortcut entry.
- `team_id`: global shortcuts only.
- `context`: JSON. `{channel_id, message_ts}` for a message shortcut, `{channel_id}` for a
  global one.
- `client_token`.
- `_x_reason`: `message-shortcuts-menu` (message shortcut) or `command-autocomplete-menu`
  (global shortcut from the composer).

The capture did not record the response body (status 0, empty). Observed in the browser:
`{"ok":false,"error":"dispatch_failed"}` when the app's request URL does not answer. Success is
presumably `{"ok":true}` (not seen). After a successful run the app may open a modal
(`view_opened` above).

## Confirmations (`confirm`)

A Block Kit element may carry a confirmation object (public Block Kit reference, not captured):
`title`, `text`, `confirm`, `deny` and `style` (`primary` or `danger`). Old-style actions carry
`title`, `text`, `ok_text` and `dismiss_text`. Parla asks that question before the press, the
choice or, for a link button, opening the address; Cancel sends nothing, and the
question closes if the message is deleted. Checkboxes and radio buttons in messages are not
pressable, and dialog fields send only with Submit, so neither asks.

## Workflow link triggers (`workflows.triggers.trip`, http)

Seen in the capture, no fixture here and not used by Parla yet. Clicking a workflow shortcut
link calls it with `context` JSON `{bookmark_id, channel_id, location}`, the shortcut link
`url`, and `run_precheck`.

## Known gaps

- Old-style attachment actions: menus of users, channels, conversations and `external`
  menus are not pressable; the request and its response are unconfirmed. The web app cannot press these: the only
  provider it ships does not offer controls.
- Closing a form does not tell the service: no `views.close` or `view_closed` is sent, so an
  app that waits for it (`notify_on_close`) never hears of it.
- Ephemeral messages (only you can see them) have no special rendering, and pressing a control
  in one is sent with `is_ephemeral: false`.
- Rich info fields in modals (`section`, `context`, `header`) show as plain parsed blocks.
- These show "cannot show" and, when required, stop the submit; each needs a call that is not
  captured: `external_select` and `multi_external_select`, `file_input`, `rich_text_input`,
  `datetimepicker`, buttons and overflow menus, and any input with `dispatch_action`.
- A change to an accessory or `actions` control is not reported to the app at once
  (`block_actions` from a view is not captured); its value goes with the submit.
- A picker's `filter` is ignored, and pickers offer only what the workspace has loaded.
- `max_selected_items` is ignored: a multi-select takes any number, and the app's own answer
  reports a broken limit.
- The `description` under an option is not shown.
- It is not captured how the web client treats a later view whose starting choices are empty
  after you cleared or changed the field; here the field keeps your choice.
- `bot_profile.team_id` of the message is the `service_team_id` of a press; the workspace id is
  used when the message does not carry it.
