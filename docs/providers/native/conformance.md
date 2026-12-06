# Parla protocol conformance suite

- Status: **draft** (2026-11-21). Companion to `protocol.md` section 16.
- Code: `crates/server/conformance` (crate `parla_conformance`, binary `parla-conformance`).

The suite is a black-box client. It needs an address and two or three bearer
tokens of users in one workspace, and nothing from the reference server: it
depends only on `parla_protocol`, an HTTP client and a WebSocket client. Any
server that implements the protocol can run it unchanged, which is what keeps
rules R1 and R4 true in practice.

```sh
# the reference server, in a temporary directory
mise run server:conformance
mise run server:conformance -- --only P10 --json target/conformance.json

# any other server
parla-conformance --url https://chat.example.org \
  --token TOKEN_ADMIN --token TOKEN_MEMBER --token TOKEN_MEMBER2
```

## Running it

- `--url` is the address a user would type; discovery is
  `{url}/.well-known/parla` and every other URL comes from it (R3).
- Give two tokens, or three for the checks that need a third person (private
  conversations, forwarding, group conversations). The first user should be an
  owner or admin of the workspace, otherwise the administration checks are
  skipped with a reason. The users should be ordinary test accounts: the suite
  creates channels, posts and a few settings, using a unique name for each.
- `--only` and `--skip` take comma-separated ids or id prefixes (`P10`,
  `P10.3-resume-after`); `--list` prints the checks; `--json FILE` (or `-`)
  writes the machine-readable report; `--strict` also fails on a SHOULD check;
  `--exhaust-rate-limit` also runs the check that exhausts a rate limit.
- The run prints a table and exits `0` when no MUST check failed, `1`
  otherwise, `2` when the suite could not start.
- A check for an optional capability is skipped, with the reason in the table
  and in the report, when the server does not advertise it. The capability
  gating checks (`P12.*-gating`) assert the other direction: every advertised
  capability's routes answer, and every unadvertised one answers
  `422 unsupported`.

## Ids and levels

An id is `P{section}-{name}`: the section of `protocol.md` it exercises and a
stable name. Ids never change meaning; a retired check is removed, not
renamed. **MUST** checks are required of every server; a **SHOULD** check
that fails is reported but does not fail the run unless `--strict` is given.

The report has `summary` (`total`, `passed`, `skipped`, `must_failed`,
`should_failed`) and `checks`, each with `id`, `section`, `level`, `title`,
`status` (`pass`, `fail` or `skip`), `reason` and `ms`.

## Checks

| Id | Level | Needs | What it checks |
|---|---|---|---|
| `P3.1-shape` | MUST |  | discovery document has the required fields |
| `P3.2-cacheable` | MUST |  | discovery is cacheable for at least 300 s |
| `P3.3-no-auth` | MUST |  | discovery needs no credentials |
| `P3.4-urls` | MUST |  | api_url and events_url are absolute http(s) or ws(s) URLs |
| `P3.5-capabilities-registry` | SHOULD |  | capabilities are core names or dotted extension names |
| `P3.6-extensions-shape` | MUST |  | extensions is a list of { name, version, url } |
| `P3.7-auth-shape` | MUST |  | auth names issuer, client_id and dev_tokens |
| `P3.8-bootstrap-caps-subset` | MUST |  | bootstrap capabilities are a subset of discovery capabilities |
| `P5.4-session` | MUST |  | session names the user and the workspaces |
| `P5.4-session-users` | MUST |  | every test user has a distinct id |
| `P5.6-no-token` | MUST |  | a request with no token is 401 unauthenticated |
| `P5.6-bad-token` | MUST |  | an unknown token is 401 |
| `P5.2-token-not-in-url` | MUST |  | a token in the query string is not accepted |
| `P5.2-socket-needs-token` | MUST |  | the event socket refuses an upgrade without a token |
| `P5.4-devices` | SHOULD |  | GET /v1/devices lists the user's devices |
| `P6.4-error-body` | MUST |  | an error body is { error: { code, message } } |
| `P6.4-unknown-workspace` | MUST |  | an unknown workspace is 404 not_found |
| `P6.4-invalid-json` | MUST |  | a body that is not JSON is 400 invalid_request |
| `P6.4-wrong-type` | MUST |  | a field of the wrong type is 400 invalid_request |
| `P6.4-not-found-conversation` | MUST |  | an unknown conversation is 404 not_found |
| `P6.4-conflict` | MUST |  | a taken channel name is 409 conflict |
| `P6.4-too-large` | MUST |  | a message over limits.message_bytes is 413 too_large |
| `P6.2-ids` | MUST |  | ids are at most 64 characters of [A-Za-z0-9_-] |
| `P6.3-ts-microseconds` | MUST |  | ts is an integer count of microseconds near the present |
| `P6.3-ts-increasing` | MUST |  | ts strictly increases in commit order in a conversation |
| `P6.3-ts-concurrent` | MUST |  | ts is unique under concurrent posts and history matches it |
| `P6.5-idempotent-post` | MUST |  | the same client_msg_id returns the same message once |
| `P6.5-idempotency-mismatch` | MUST |  | the same client_msg_id with another body is 409 idempotency_mismatch |
| `P6.5-idempotent-create` | MUST |  | the same idempotency_key creates one conversation |
| `P6.1-unknown-fields` | MUST |  | unknown request fields are ignored |
| `P6.6-pagination` | MUST |  | member pages carry no duplicates, honour limit and end with a null cursor |
| `P6.7-rate-limit-headers` | SHOULD |  | RateLimit fields, when sent, are well formed |
| `P7.2-shape` | MUST |  | bootstrap has the documented fields |
| `P7.2-self-in-members` | MUST |  | bootstrap members include the signed-in user |
| `P7.1-conversation-object` | MUST |  | conversation objects carry the documented fields |
| `P7.1-member-object` | MUST |  | member objects carry the documented fields |
| `P7.2-conversations-are-mine` | MUST |  | bootstrap lists joined conversations and omits unjoined public ones |
| `P7.2-policies` | MUST |  | policies.can holds booleans resolved for the user |
| `P7.2-seq-snapshot` | MUST |  | bootstrap seq is the log position of the snapshot |
| `P7.2-private-hidden` | MUST |  | a private conversation is absent from a non-member's bootstrap |
| `P7.1-workspaces-separate` | MUST |  | a workspace id never resolves another workspace's conversation |
| `P8.1-history-order` | MUST |  | history is newest first and bounded by before and after |
| `P8.1-history-paging` | MUST |  | limit and has_more page through history without gaps |
| `P8.1-history-limit-cap` | MUST |  | limit is capped by limits.history_page |
| `P8.1-around` | MUST |  | around returns messages centred on ts with has_more_before and has_more_after |
| `P8.1-single-message` | MUST |  | GET one message by ts; an unknown ts is 404 |
| `P8.2-message-shape` | MUST |  | a message carries the documented fields |
| `P8.2-text-and-content` | MUST |  | text becomes a paragraph; content fills text |
| `P8.3-edit` | MUST | `edit` | the author edits; others get 403; message_updated carries the whole message |
| `P8.3-edit-not-found` | MUST | `edit` | editing an unknown ts is 404 |
| `P8.3-delete` | MUST | `delete` | the author deletes; message_deleted is sent; others get 403 |
| `P8.3-post-event-to-author` | MUST |  | the poster receives its own message as an event, with client_msg_id |
| `P8.3-post-empty` | MUST |  | a post with no text, content or files is 400 |
| `P8.3-post-not-member` | MUST |  | posting to a public channel one is not in is 403 not_member |
| `P8.3-reactions` | MUST |  | reactions add, count, remove and are idempotent |
| `P8.3-reaction-events` | MUST |  | reaction_changed carries the whole entry; repeats send nothing |
| `P8.3-reaction-per-viewer` | MUST |  | me in a reaction is computed per viewer |
| `P8.3-reaction-invalid` | MUST |  | an invalid emoji is 400 with detail.field emoji |
| `P8.3-reaction-not-member` | MUST |  | reacting needs membership |
| `P8.3-typing` | MUST | `typing` | typing is ephemeral, rate limited and never echoed to the sender |
| `P8.7-text-inline-style` | MUST |  | rich text blocks round trip |
| `P8.7-reject-server-blocks` | MUST |  | card and call blocks from clients are 400 |
| `P8.7-reject-link-scheme` | MUST |  | link.url schemes other than http, https and mailto are 400 |
| `P8.7-reject-foreign-image` | MUST |  | an image block must name an uploaded file |
| `P8.4-reply` | MUST | `threads` | a reply updates the root and sends thread_updated |
| `P8.4-top-level-view` | MUST | `threads` | replies are not in the top-level history unless broadcast |
| `P8.4-thread-listing` | MUST | `threads` | GET thread: root first, replies oldest first, after pages |
| `P8.4-reply-to-reply` | MUST | `threads` | a reply to a reply attaches to the root |
| `P8.4-bad-root` | MUST | `threads` | an unknown root is 404; broadcast without a root is 400 |
| `P8.4-reply-users` | MUST | `threads` | reply_users holds recent distinct authors, newest first |
| `P8.4-tombstone` | MUST | `threads` | a deleted root with replies is a tombstone; the last reply removes it |
| `P8.4-follow` | MUST | `thread_inbox` | following, the inbox and thread_inbox_changed |
| `P8.4-thread-read` | MUST | `threads` | thread read moves the user's marker and sends thread_read_marker |
| `P8.5-unread` | MUST |  | another member's post makes the conversation unread; reading clears it |
| `P8.5-read-marker-event` | MUST |  | read_marker reaches the user's own sockets only, with unread and mentions |
| `P8.5-mark-unread` | MUST |  | a marker can move backwards |
| `P8.5-clamp` | MUST |  | a marker past the newest message is clamped |
| `P8.5-own-post-caught-up` | MUST |  | the poster's own post keeps them caught up |
| `P8.5-reply-not-unread` | MUST | `threads` | a thread reply that is not broadcast leaves the conversation read |
| `P8.5-counts` | MUST |  | GET /counts lists every conversation with its read state |
| `P8.7-mention-user` | MUST |  | a user inline counts as a mention and sends mentions_changed to that user only |
| `P8.7-mention-lifecycle` | MUST |  | edits, deletes and read markers keep mentions equal to the unread mentioning messages |
| `P8.7-mention-not-author` | MUST |  | the author is never mentioned by their own message |
| `P8.7-mention-no-join` | MUST |  | a mention does not add anyone to the conversation |
| `P8.7-broadcast-channel` | MUST |  | a channel broadcast mentions every other member |
| `P8.7-everyone-only-general` | MUST |  | an everyone mention outside the general channel is 400 |
| `P8.6-name-rules` | MUST |  | channel names are lower-cased; bad characters are 400 |
| `P8.6-join-leave` | MUST |  | join, leave, conversation_removed and system messages |
| `P8.6-join-private` | MUST |  | a private conversation cannot be joined |
| `P8.6-topic-purpose` | MUST |  | any member sets the topic; conversation_updated follows; 2000 characters at most |
| `P8.6-archive` | MUST |  | an archived conversation is read-only and unarchives |
| `P8.6-rename` | MUST |  | the creator renames; a taken name is 409; others get 403 |
| `P8.6-members` | MUST |  | invite, list and remove members |
| `P8.6-browse` | MUST |  | joinable lists unjoined public channels and filters by query |
| `P8.6-convert-private` | MUST |  | converting to private hides it from non-members; an admin makes it public again |
| `P8.6-posting-permission` | MUST |  | posting admins makes the channel announce-only |
| `P8.6-general` | MUST |  | the general channel cannot be left |
| `P8.6-direct` | MUST | `open_direct` | direct and group conversations open once per set of people |
| `P8.6-direct-errors` | MUST | `open_direct` | a direct conversation with an unknown user is 400 |
| `P8.6-prefs` | MUST | `notify_prefs` | prefs change mute and notify_level for the user only |
| `P8.6-close-reopen` | MUST | `open_direct` | closing a direct conversation hides it; a new message reopens it |
| `P8.6-groups` | MUST | `groups` | conversation groups: admins create, move and delete |
| `P8.6-delete` | MUST |  | an admin deletes a conversation; members get conversation_removed |
| `P9.1-lookup` | MUST | `member_lookup` | members?ids= returns the known ids and omits unknown ones; over 100 is 400 |
| `P9.1-directory-search` | MUST |  | members?query= matches the start of handle and name |
| `P9.1-profile` | MUST |  | a profile is a member plus its extra fields |
| `P9.1-profile-update` | MUST |  | profile changes send member_updated and validate their fields |
| `P9.1-status` | MUST | `status` | status sets, expires nothing early, clears, and a repeat sends nothing |
| `P9.1-presence` | MUST | `presence` | presence setting and presence_subscribe |
| `P9.1-dnd` | MUST | `dnd` | do-not-disturb snooze, schedule and lookup |
| `P9.1-user-groups` | MUST | `user_groups` | user groups: admins manage, members list; reserved handles refused |
| `P9.2-upload-flow` | MUST | `files` | three-step upload yields an attachable file with sniffed type and size |
| `P9.2-image-dimensions` | MUST | `files` | PNG width and height are read from the bytes |
| `P9.2-size-rules` | MUST | `files` | size 0 is 400, over file_bytes is 413, a short or long body is refused |
| `P9.2-upload-link` | MUST | `files` | an upload link is single use; the same idempotency_key gives the same file |
| `P9.2-type-from-bytes` | MUST | `files` | markup is stored as text/plain; kind follows the bytes |
| `P9.2-attach` | MUST | `files` | a message carries the uploader's completed files; others' files are 400 |
| `P9.2-files-per-message` | MUST | `files` | more than limits.files_per_message is 413 |
| `P9.2-visibility` | MUST | `files` | a file is visible to its uploader and to readers of a message carrying it |
| `P9.2-content-headers` | MUST | `files` | downloads are attachments with nosniff, sandbox and private caching |
| `P9.2-range-etag` | MUST | `files` | Range gives 206 or 416; If-None-Match gives 304 |
| `P9.2-thumbnails` | MUST | `files` | ?w= returns a re-encoded smaller image; bad widths are 400 |
| `P9.2-delete` | MUST | `files` | deleting leaves a tombstone, message_updated and file_deleted |
| `P9.2-storage` | SHOULD | `files` | GET /storage reports usage to administrators |
| `P9.2-no-bearer-needed-on-upload-url` | MUST | `files` | the upload URL works without the bearer token |
| `P9.2-content-search` | SHOULD | `file_content_search` | the text of an uploaded text file is found by file search, with a snippet |
| `P9.2-preview` | SHOULD | `file_content_search` | the uploader attaches a re-encoded preview image; another person cannot |
| `P9.3-messages` | MUST | `search` | q finds a message, snippet marks the match with U+0002 and U+0003 |
| `P9.3-scope` | MUST | `search` | private conversations are searched for their members only, public ones are marked when not joined; deleted messages are not found |
| `P9.3-filters` | MUST | `search` | in, from, has, is, before and after narrow the result |
| `P9.3-bad-params` | MUST | `search` | a bad has, is, sort or cursor is 400 |
| `P9.3-paging` | MUST | `search` | limit and next_cursor page the results without repeats |
| `P9.3-plain-words` | MUST | `search` | operators typed by the user are plain words and never an error |
| `P9.3-query-limits` | MUST | `search` | q over 512 bytes or 32 terms is 400 |
| `P9.3-prefix-and-case` | MUST | `search` | the last word matches as a prefix; case is ignored |
| `P9.3-files` | MUST | `search` | file search matches names and names the message |
| `P9.3-conversations` | MUST | `search` | conversation search treats % and _ literally |
| `P9.4-pins` | MUST | `pins` | pin, list, unpin; events; idempotent; system message |
| `P9.4-pins-rules` | MUST | `pins` | pinning needs membership and a user message |
| `P9.4-bookmarks` | MUST | `bookmarks` | bookmark create, move, edit and delete with dense positions |
| `P9.4-bookmark-validation` | MUST | `bookmarks` | bookmark urls are http, https or mailto; titles are 1 to 100 characters |
| `P9.4-saved` | MUST | `saved` | saved for later is per user, idempotent and event-driven |
| `P9.4-scheduled` | MUST | `scheduled_send` | scheduled messages are private to the author and can be sent now |
| `P9.4-scheduled-bounds` | MUST | `scheduled_send` | post_at under 5 s or over 120 days is 400 with detail.field |
| `P9.4-reminders` | MUST | `reminders` | reminders create, snooze, complete and delete; a reminder for another user is 403 unless `reminders_for_others` is advertised |
| `P9.4-emoji` | MUST | `custom_emoji` | custom emoji and aliases |
| `P9.5-calls` | MUST | `calls` | a call starts, is joined, left and ends |
| `P9.5-calls-relay` | MUST | `calls_relay` | the join answer lists transports with single-use tickets and limits; the media socket refuses an invented or a spent ticket |
| `P9.5.4-control-members` | MUST | `call_control` | a sealed control packet reaches its target, saying who sent it; an unsealed or oversized one is dropped |
| `P9.5.4-control-guests` | MUST | `call_control` | a guest never receives a control packet, and a guest's control packet reaches nobody (skipped without `call_guests`) |
| `P9.5.5-webinar-audience` | MUST | `call_webinars` | a webinar starts with its stage roles; an attendee joins counted in `webinar.attendees`, not in `participants`, and may set only a hand |
| `P9.5.5-webinar-roles` | MUST | `call_webinars` | a host brings an attendee on stage; a panelist changes nobody else; the last host stays |
| `P9.5.5-webinar-qa` | MUST | `call_webinars` | anyone in a webinar asks questions; nobody votes for their own; only the stage answers or dismisses |
| `P9.5.5-webinar-relay` | MUST | `call_webinars` | an attendee's media reaches nobody; the stage's reaches the attendee (skipped without `calls_relay`) |
| `P9.6-drafts` | MUST | `drafts` | drafts keep a revision; a stale revision is 409 with the current draft |
| `P9.6-draft-post` | MUST | `drafts` | posting with draft_id deletes the draft |
| `P9.7-stars` | MUST | `stars` | stars are idempotent and announced to the user |
| `P9.7-sections` | MUST | `sections` | sections create, patch, reorder and delete |
| `P9.8-forward` | MUST | `forward` | a forward resolves per viewer: ok, no_access, deleted |
| `P9.8-permalinks` | MUST | `permalinks` | a permalink resolves for readers only |
| `P9.8-keywords` | MUST | `keywords` | keywords count as mentions as whole words |
| `P9.8-email-prefs` | MUST | `email_notifications` | email notification modes validate |
| `P11.1-settings-read` | MUST | `admin` | any member reads /settings |
| `P11.1-admin-forbidden` | MUST | `admin` | a plain member is 403 on administration calls |
| `P11.1-settings-patch` | MUST | `admin` | an administrator patches settings; policies_changed and workspace_updated follow |
| `P11.1-settings-validate` | MUST | `admin` | an out-of-range setting is 400 and changes nothing |
| `P11.1-overview` | MUST | `admin` | overview and member list have the documented shape |
| `P11.1-workspaces` | SHOULD | `admin` | GET /v1/admin/workspaces lists the organisation's workspaces |
| `P9.4-reminders-others` | MUST | `reminders_for_others` | a reminder for another member reaches only them; the setter lists and deletes it |
| `P8.3-reaction-users` | MUST | `reaction_users` | GET .../reactions/{emoji} lists the people who reacted, paged |
| `P9.1-people-filters` | MUST | `people_filters` | the member directory filters by role and group and refuses unknown roles |
| `P8.6-notify-split` | MUST | `notify_prefs_split` | push_level and ignore_channel_mentions are set per conversation and validated |
| `P9.1-user-preferences` | MUST | `user_preferences` | synced preferences merge, validate, and are bounded |
| `P9.2-file-title` | MUST | `file_titles` | the uploader edits a file title; bad titles are 400 |
| `P8.6-browse-options` | MUST | `channel_browser_options` | the channel browser sorts, includes archived channels and refuses bad options |
| `P9.1-pronunciation` | MUST | `name_pronunciation` | pronunciation is part of the own profile and can be cleared |
| `P11-admin-channels` | MUST | `admin_channels` | GET /admin/conversations lists channels for admins only, with filters and paging |
| `P9.9-interactive-elements` | MUST | `interactive_elements` | a bot posts pickers, menus and choices; unknown kinds, bad definitions and submissions are 400 |
| `P9.12-modal-views` | MUST | `modal_views` | views are updated and pushed by id; unknown views are 404 |
| `P9.11-workflow-branches` | MUST | `workflow_branches` | an if step runs one arm; bad arms and deep nesting are 400 |
| `P9.11-workflow-actions` | MUST | `workflow_actions` | reply, channel, topic, reaction and row steps and the channel_created trigger are accepted and a run creates a channel |
| `P6.4a-server-languages` | MUST | `server_languages` | the own profile has a language (en, es or ca) that can be set and cleared; others are 400 |
| `P9.62-sign-ins` | MUST | `access_logs` | GET /me/sign-ins pages the caller's own sign-in records; a bad limit is 400 |
| `P9.62-integration-log` | MUST | `access_logs` | the integration log is readable by workspace admins only, filtered by kind and paged |
| `P9.13a-app-user-tokens` | MUST | `app_user_tokens` | an app registers documented user scopes, an admin approves it, a member lists their grants |
| `P11.workspace-deletion` | MUST | `workspace_deletion` | an unknown workspace is 404 to restore and never deleted, and the organisation list carries deleted_at and purge_at |
| `P9.60.5-invite-resend` | MUST | `invite_resend` | a pending invite is resent under a new link; a second resend at once is 429, a revoked invite 409, an unknown one 404 |
| `P9.9.6-more-app-events` | MUST | `more_app_events` | user_group_changed, conversation_topic_changed, user_status_changed and conversation_deleted are known event types |
| `P9.60.3-mobile-idle-setting` | MUST |  | notification settings carry `mobile_after_idle_minutes` (0, 1, 2, 5, 10 or 30); other values are 400 |
| `P9.9.8-app-message-blocks` | MUST | `app_message_blocks` | a bot posts section, context and image-by-address blocks and a name and icon of its own; a person may not; a bad image address is 400 |
| `P5.5.2-webhook-thread-root` | MUST | `app_message_blocks` | a webhook post may carry thread_root and lands in that thread; an unknown root is 404 |
| `P9.12-view-action-routes` | MUST | `app_view_actions` | using a control or asking for options of a form that does not exist is 404 for a member and 401 without a token |
| `P9.40.5-list-notifications` | MUST | `list_notifications` | a list has at most one due and one done column, a row is followed and unfollowed (404 for a missing row), and the list activity types are known |
| `P9.11a-workflow-app-steps` | MUST | `workflow_app_steps` | a bot registers a step with typed inputs and outputs (201, then 200), more than 20 fields or an unknown type is 400, a workflow may name only a registered step, and a run that does not exist is 404 to answer |
| `P5.3.1-named-scopes` | MUST | `named_scopes` | a bot token holds the named scopes asked for (an unknown name is 400), a call without its scope is 403 with `detail.scope` naming it, and `PATCH /bots/{id}` with `scopes` removes scopes but is 400 when it adds one |
| `P9.60.1-reminder-activity` | MUST |  | the activity view knows the type `reminder_due` (200), refuses an unknown type (400) and carries `unread`; marking `reminder_due` read answers 200 |
| `P11.d2-settings-flags` | MUST |  | the workspace settings carry `calls_enabled`, `display_real_names`, `members_edit_names` and `members_edit_email` as booleans, `display_real_names` round-trips and a non-boolean is 400 |
| `P8.6.d2-channel-calls-and-broadcast` | MUST |  | a channel takes `calls_allowed` and `broadcast` (`everyone`, `managers`, `admins`; another value is 400) |
| `P9.60.d2-invite-note-and-guest-end` | MUST |  | an invite carries a note (501 characters is 400) and, for a guest only, an end date ahead (400 on a member invite) |
| `P11.d2-export-schedules` | MUST |  | an export schedule is created (201), listed, refused a second time (409) and deleted (204); an unknown frequency is 400 |
| `P9.40.d3-permalinks` | MUST |  | a document and a list carry a `uuid` that `GET /v1/permalinks/{uuid}` resolves with `kind` document or list |
| `P9.10.d3-document-access` | MUST |  | a document is shared with the workspace (201, then 200), `share_by` takes author or editors (else 400) and a standalone document has no edit rule (400) |
| `P9.40.5.d3-column-kinds` | MUST |  | a list takes multi_select, people, email, phone and rating columns and refuses a rating of 6, an unknown option and a bad email |
| `P9.40.5.d3-board-views` | MUST |  | a board view needs a select or person `group_by` (400 otherwise) and keeps the order of its cards per group |
| `P9.40.5.d3-csv` | MUST |  | `GET /lists/{id}/rows.csv` is `text/csv` and defuses cells that start like a formula |
| `P9.1.d4-member-by-email` | MUST |  | `GET /members?email=` answers a page of at most one member; an unknown address gives an empty page |
| `P9.11a-list-row-trigger` | MUST | `workflow_app_steps` | a workflow may be triggered by list_row_changed of a list the owner can read; the trigger names the list and a missing or unknown list is refused |
| `P10.1-hello` | MUST |  | the first frame is hello with the current seq and the epoch |
| `P10.1-hello-without-after` | MUST |  | a socket opened without after still gets hello |
| `P10.2-live-seq-increasing` | MUST |  | live durable events carry a strictly increasing seq; ephemeral ones carry none |
| `P10.3-resume-after` | MUST |  | after=N replays exactly the events with seq > N, in order, once |
| `P10.3-resume-no-repeat` | MUST |  | resuming at the last applied seq repeats nothing |
| `P10.3-replay-equals-live` | MUST |  | the replay of a span equals what a live socket saw |
| `P10.3-state-at-delivery` | MUST |  | a replayed event carries the state at delivery time; deleted content is never replayed |
| `P10.3-resume-after-removal` | MUST |  | after removal, replay hides the conversation's events but delivers conversation_removed |
| `P10.3-epoch-reset` | MUST |  | an unknown epoch gets hello and then reset |
| `P10.2-no-event-to-non-member` | MUST |  | events of a private conversation reach only its members |
| `P10.2-membership-live` | MUST |  | joining starts delivery and leaving stops it |
| `P10.4-ping-pong` | MUST |  | a ping frame is answered with pong |
| `P10.4-unknown-client-frame` | MUST |  | an unknown client frame is ignored and the socket stays open |
| `P10.5-idle-open` | SHOULD |  | an idle socket stays open and keeps working |
| `P10.2-two-sockets-same-seq` | MUST |  | two sockets of one user see the same seq for the same event |
| `P12.threads-gating` | MUST |  | `threads`: routes answer when advertised and 422 unsupported when not |
| `P12.thread_inbox-gating` | MUST |  | `thread_inbox`: routes answer when advertised and 422 unsupported when not |
| `P12.edit-gating` | MUST |  | `edit`: routes answer when advertised and 422 unsupported when not |
| `P12.delete-gating` | MUST |  | `delete`: routes answer when advertised and 422 unsupported when not |
| `P12.typing-gating` | MUST |  | `typing`: routes answer when advertised and 422 unsupported when not |
| `P12.presence-gating` | MUST |  | `presence`: routes answer when advertised and 422 unsupported when not |
| `P12.open_direct-gating` | MUST |  | `open_direct`: routes answer when advertised and 422 unsupported when not |
| `P12.member_lookup-gating` | MUST |  | `member_lookup`: routes answer when advertised and 422 unsupported when not |
| `P12.user_groups-gating` | MUST |  | `user_groups`: routes answer when advertised and 422 unsupported when not |
| `P12.groups-gating` | MUST |  | `groups`: routes answer when advertised and 422 unsupported when not |
| `P12.search-gating` | MUST |  | `search`: routes answer when advertised and 422 unsupported when not |
| `P12.files-gating` | MUST |  | `files`: routes answer when advertised and 422 unsupported when not |
| `P12.custom_emoji-gating` | MUST |  | `custom_emoji`: routes answer when advertised and 422 unsupported when not |
| `P12.status-gating` | MUST |  | `status`: routes answer when advertised and 422 unsupported when not |
| `P12.dnd-gating` | MUST |  | `dnd`: routes answer when advertised and 422 unsupported when not |
| `P12.notify_prefs-gating` | MUST |  | `notify_prefs`: routes answer when advertised and 422 unsupported when not |
| `P12.pins-gating` | MUST |  | `pins`: routes answer when advertised and 422 unsupported when not |
| `P12.bookmarks-gating` | MUST |  | `bookmarks`: routes answer when advertised and 422 unsupported when not |
| `P12.saved-gating` | MUST |  | `saved`: routes answer when advertised and 422 unsupported when not |
| `P12.scheduled_send-gating` | MUST |  | `scheduled_send`: routes answer when advertised and 422 unsupported when not |
| `P12.reminders-gating` | MUST |  | `reminders`: routes answer when advertised and 422 unsupported when not |
| `P12.calls-gating` | MUST |  | `calls`: routes answer when advertised and 422 unsupported when not |
| `P12.admin-gating` | MUST |  | `admin`: routes answer when advertised and 422 unsupported when not |
| `P12.link_previews-gating` | MUST |  | `link_previews`: routes answer when advertised and 422 unsupported when not |
| `P12.drafts-gating` | MUST |  | `drafts`: routes answer when advertised and 422 unsupported when not |
| `P12.stars-gating` | MUST |  | `stars`: routes answer when advertised and 422 unsupported when not |
| `P12.sections-gating` | MUST |  | `sections`: routes answer when advertised and 422 unsupported when not |
| `P12.forward-gating` | MUST |  | `forward`: routes answer when advertised and 422 unsupported when not |
| `P12.permalinks-gating` | MUST |  | `permalinks`: routes answer when advertised and 422 unsupported when not |
| `P12.keywords-gating` | MUST |  | `keywords`: routes answer when advertised and 422 unsupported when not |
| `P12.email_notifications-gating` | MUST |  | `email_notifications`: routes answer when advertised and 422 unsupported when not |
| `P12.bots-gating` | MUST |  | `bots`: routes answer when advertised and 422 unsupported when not |
| `P12.commands-gating` | MUST |  | `commands`: routes answer when advertised and 422 unsupported when not |
| `P12.event_subscriptions-gating` | MUST |  | `event_subscriptions`: routes answer when advertised and 422 unsupported when not |
| `P12.auto_replies-gating` | MUST |  | `auto_replies`: routes answer when advertised and 422 unsupported when not |
| `P12.documents-gating` | MUST |  | `documents`: routes answer when advertised and 422 unsupported when not |
| `P12.workflows-gating` | MUST |  | `workflows`: routes answer when advertised and 422 unsupported when not |
| `P12.bot_modals-gating` | MUST |  | `bot_modals`: routes answer when advertised and 422 unsupported when not |
| `P12.bot_home-gating` | MUST |  | `bot_home`: routes answer when advertised and 422 unsupported when not |
| `P12.bot_shortcuts-gating` | MUST |  | `bot_shortcuts`: routes answer when advertised and 422 unsupported when not |
| `P12.integrations-gating` | MUST |  | `integrations`: routes answer when advertised and 422 unsupported when not |
| `P12.email_posting-gating` | MUST |  | `email_posting`: routes answer when advertised and 422 unsupported when not |
| `P12.read_all-gating` | MUST |  | `read_all`: routes answer when advertised and 422 unsupported when not |
| `P12.channel_managers-gating` | MUST |  | `channel_managers`: routes answer when advertised and 422 unsupported when not |
| `P12.notify_anyway-gating` | MUST |  | `notify_anyway`: routes answer when advertised and 422 unsupported when not |
| `P12.registry-complete` | SHOULD |  | bootstrap names only core capabilities or dotted extension names |
| `P12.presence_watch-gating` | SHOULD |  | `presence_watch`: presence_subscribe is advertised or ignored |
| `P6.7-rate-limit-429` | SHOULD |  | an exhausted limit answers 429 with Retry-After and detail |

## Adding a check

Add a function to the module of its area in `crates/server/conformance/src/checks/`
and register it with `chk!`. Give it the id of the section it exercises, say
what it needs (a capability, a number of users) and make it independent of
the others: it creates its own conversations and never assumes an empty
workspace. A new capability or rule in `protocol.md` comes with its checks in
the same change.
