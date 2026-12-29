# Slack provider: feature parity

This page lists the features of the official Slack client, area by area, and
says how much of each one the Parla Slack provider (codename `slack`) supports
today. Each status comes from the code, its tests and the
[web-client](web-client/README.md) docs as of 2026-12-13, not from guesses.
Where a feature is built but its capability is switched off for Slack until a
capture confirms the endpoint, it counts as **partial**.

Status values:

- **supported**: works end to end in the desktop app.
- **partial**: works in part; the note says what is missing.
- **missing**: not built.
- **won't do**: out of scope for Parla (for example, workspace administration).

Paths are relative to the repository root. `api`, `realtime`, `markup` and
`provider` mean `crates/providers/slack/<name>/src`; `components` means
`crates/desktop/components/src`; `desktop` means `apps/desktop/src`; `domain`
means `crates/core/domain/src`. Tickets live in the owner's local tracker
(`PAR-NNN`).

## Messaging

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Send a message | supported | `api/writes.rs` (`chat.postMessage`, outbox, retried on 429) | |
| Edit own message | supported | `api/writes.rs` (`chat.update`), `components/composer.rs` (edit mode) | |
| Edit last message with Up | supported | `components/composer.rs`; works in the thread composer too | |
| Delete own message | supported | `api/writes.rs` (`chat.delete`), `desktop/delete_confirm.rs` | |
| Drafts | synced: local per conversation and thread, with a Drafts view, and kept on Slack's server drafts (`drafts.*`, `draft_*` events) | `slack/provider/src/drafts.rs`, `desktop/drafts.rs` | PAR-084 |
| Mentions (`@user`, `@here`, `@channel`, `@everyone`) | supported: a typed name that is not picked from the list is sent as plain text | `markup/encode.rs` | |
| User group mentions | supported | `provider/provider.rs` (`usergroups.list`), `markup/encode.rs` | |
| Large-channel `@channel` warning | missing | | |
| Message actions (hover bar, right-click menu, plugin actions) | supported | `components/message_actions.rs` | |
| Copy link | supported: permalink built locally, `chat.getPermalink` not called | `provider/provider.rs` | |
| Copy message text | missing | | |
| Mark unread | supported (`conversations.mark`, Cmd+Shift+U, Alt+click) | `domain/reduce.rs` | |
| Pins | supported (`pins.list`/`add`/`remove`, `pin_added`/`pin_removed`; recorded 2026-12-13, web-client/pins.md; the `already_pinned` and `no_pin` errors were not provoked) | `provider/provider.rs`, `desktop/root_view.rs` | |
| Forward / share a message | supported (`chat.shareMessage`, note as rich text; the forward arrives as an `is_share` attachment card with the original's rich text, and its files show as message files; verified 2026-12-15, web-client/messages.md) | `provider/provider.rs`, `markup/attachments.rs`, `provider/map.rs` | PAR-086 |
| Link previews (unfurls) | supported: Slack unfurls render as cards; plugins can add previews | `markup/attachments.rs` | |
| Remove a link preview | missing | | |
| Block Kit rendering | supported: section, header, divider, image, context, rich text, table, call, layout, data visualization (line, area, bar, pie), card, carousel and data table blocks render; any other block shows "Unsupported block" with its text (`container`, `alert`, `markdown`, `plan`, `task_card`, `video`, `file` and `context_actions` have no renderer of their own); buttons, selects, overflow menus and date pickers are live | `markup/blocks.rs`, `components/rich_text.rs`, `components/app_controls.rs` | PAR-082 |
| Legacy attachments | supported | `markup/attachments.rs` | |
| Bot and app messages | supported (APP tag, `bot_profile`, `bots.info`) | `web-client/messages.md` | |
| History paging and gap fill | supported (`conversations.history` cursors) | `desktop/session.rs`, `provider/provider.rs` | |
| Jump to a date | supported: click a day divider for Yesterday, Last week, Last month or a day on a calendar; `conversations.history` with `oldest`/`latest` around the day's start | `domain/jump.rs`, `components/timeline.rs` | |
| Day dividers and the **New** divider | supported | `components/timeline_dividers.rs` | |
| Typing indicator | supported: sending `user_typing` works; the received shape and thread typing are unverified | `domain/typing.rs` | |
| Ephemeral messages | missing: no special rendering of messages only you can see | `realtime/event.rs` | |
| Undo send | missing | | |
| Edit history of a message | missing | | |
| `/me` messages | done: `chat.command` with `/yo`, text as one `rich_text` text element (no mention or link blocks); the row arrives as a `me_message` frame and shows as a plain message | `slack_api` `writes.rs`, `slack` `send_me` | PAR-080 |
| Message length limit guard | missing | | |

## Formatting

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Bold, italic, strikethrough | supported: live formatting in the composer, sent as mrkdwn | `markup/encode.rs`, `markup/rich_text.rs` | |
| Inline code and code blocks | supported, with syntax highlighting | `markup/rich_text.rs`, `components/rich_text.rs` | |
| Quotes | supported | `markup/rich_text.rs` | |
| Lists | supported: incoming lists render; outgoing lists are sent as `rich_text_list` (bullet, ordered, indent, offset) | `markup/rich_text.rs`, `markup/outgoing.rs` | PAR-085 |
| Links with labels | supported (link editor, paste over a selection) | `markup/encode.rs` | |
| Underline | supported: sent as `style.underline` in the `rich_text` block, shown when incoming, kept when editing | `markup/outgoing.rs`, `markup/edit_text.rs` | PAR-085 |
| Rich text sent as blocks | supported: posts, replies, edits and scheduled messages carry one `rich_text` block, `text` stays the mrkdwn fallback; a message with a date or unknown `<!command>` goes as text only | `markup/outgoing.rs`, `api/writes.rs` | PAR-085 |
| Emoji shortcodes | supported (`:` completion, Slack and gemoji names) | `markup/emoji.rs` | |
| Custom emoji | supported (`emoji.list`, `emoji_changed`) | `provider/provider.rs` | |
| Mention and channel chips | supported | `components/timeline.rs`, `markup/entities.rs` | |
| Date tokens (`<!date^...>`) | partial: parsed, but the format string and link are dropped; shown in Parla's own format | `markup/entities.rs` | |

## Threads

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Reply in a thread, pop out a thread | supported | `components/thread_panel.rs` | |
| Also send to channel | supported (`reply_broadcast`) | `components/thread_panel.rs` | |
| Threads view | supported: `subscriptions.thread.getTimestamps`, then `conversations.replies` for threads with unread replies (captured 2026-12-13) | `components/threads_view.rs` | |
| Follow / unfollow a thread | supported (`subscriptions.thread.*`, verified 2026-11-24) | `provider/provider.rs` | |
| Thread unread state | supported: `subscriptions.thread.mark` is assumed, not captured | `web-client/realtime.md` | |

## Reactions

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Add and remove reactions | supported (`reactions.add`/`remove` hand-written, events verified) | `provider/provider.rs` | |
| Emoji picker | supported (search, categories, keyboard, Cmd+Shift+\\) | `components/emoji_picker.rs` | |
| Custom emoji in reactions | supported | `components/emoji_picker.rs` | |
| Who reacted | supported (tooltip with names) | `components/reactions.rs` | |
| Skin tones | supported | `web-client/messages.md` | |
| Frequently used emoji | partial: a local Recent row per device; Slack's synced frecency is not read | `desktop/session.rs` | |

## Files and media

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Upload files (button, paste, drag and drop, several at once) | supported (`files.getUploadURLExternal`, `files.completeUploadExternal`; synthetic fixtures) | `desktop/files.rs`, `components/composer.rs` | |
| Image previews and viewer (gallery, zoom, copy, download) | supported | `components/files.rs`, `desktop/media_viewer.rs` | |
| Video previews | partial: inline player on macOS only; Windows and Linux get a poster and Open in browser | `components/clip.rs` | |
| Audio previews | supported | `components/files.rs` | |
| PDF previews | partial: the server's first-page thumbnail only | `site/content/docs` files | |
| Code snippet previews and viewer | supported | `components/snippet.rs`, `desktop/code_viewer.rs` | |
| Create a snippet | partial: offered only for long pastes; no explicit New snippet entry | `components/composer.rs` | |
| Voice clips | partial: macOS only | `desktop/clip_recorder.rs` | |
| Video clips | partial: camera and screen recorder (camera macOS and Windows, screen macOS, Windows, Linux); no live preview, no trimming | `desktop/clip_recorder.rs`, `web-client/files.md` | PAR-101 |
| Clip playback, captions, transcript | supported | `components/vtt.rs` | |
| Download | supported (allowed hosts, quarantine mark) | `desktop/files.rs` | |
| Files browser | supported: a per-conversation Files tab from stored messages, and the workspace Files page backed by `list_files` over `search.modules.files` (type and creator filters, newest first) | `components/files_tab.rs` | PAR-099 |
| Delete own file | supported (`files.delete`, captured 2026-12-14): "Delete file" in the message's actions menu, after a confirmation; the card shows the deleted tombstone | `api/files.rs`, `provider/provider.rs` | PAR-100 |
| Share a file to another conversation | missing | | PAR-086 |
| GIF picker | supported through a GIF plugin (`/gif`, Cmd+Shift+G), not Slack's `/giphy` | `components/gif_picker/` | |
| File comments | won't do: Slack replaced them with threads | | |

## Search

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Messages, files, people, channels | supported (`search.modules.*` merged with local results; synthetic fixtures) | `api/search.rs`, `desktop/session.rs` | |
| Modifiers `in:` `from:` `before:` `after:` `has:` | partial: `has:` covers file, link, reaction, pin only; no `during:`, `on:`, `is:thread`, `to:`, `with:`, `-term` | `domain/search.rs` | PAR-098 |
| Filter buttons | partial: in, from, before, has; no after button or pickers | `components/search_panel.rs` | PAR-098 |
| Sort | partial: the server sorts newest first; Relevant and Oldest sort only loaded hits | `provider/provider.rs` | |
| Recent searches and suggestions | missing | `components/search_panel.rs` | PAR-098 |
| Jump to a result, in-context pane | supported | `components/search_panel.rs` | |

## Channels and DMs

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Browse channels | supported (`search.modules.channels`); filters and sort apply to loaded pages only | `components/channel_admin.rs` | |
| Join and leave | supported (`conversations.join`/`leave`) | `components/channel_details.rs` | |
| Create a public or private channel | supported | `components/channel_admin.rs` | |
| Rename, edit topic and purpose | supported | `components/channel_admin.rs` | |
| Archive | supported: archive, unarchive, and an Archived filter in the channel browser | `components/channel_details.rs` | PAR-096 |
| Channel details and members | supported (`conversations.members`, live member events) | `components/channel_details.rs` | |
| Invite members | supported (`conversations.invite`, not captured) | `components/channel_details.rs` | |
| Remove a member | supported (`conversations.kick`) | `components/channel_details.rs` | |
| Start a group DM, add people to a DM | supported: New message picks several people; Add people opens the group with the old and new people (`conversations.open` with `users`) | `components/quick_switcher.rs`, `components/channel_admin.rs` | PAR-077 |
| Leave or close a DM or group DM | partial: close (`conversations.close`, `im_close`, `mpim_close`); leave is not supported by Slack for group DMs (`method_not_supported_for_channel_type`) | `domain/provider.rs` | PAR-077 |
| Convert a group DM to a channel | missing | | |
| Shared channels (Slack Connect) | supported: shared mark on channels; people from other organisations show their organisation; no invitations | `provider/ext.rs` | PAR-093 |
| Mute a conversation | supported: kept in the workspace both ways (`users.prefs.setNotifications`, `pref_change`) | `components/notify_menu.rs`, `api/prefs.rs` | |
| Star a conversation | done (full): `stars.add`/`remove` are sent; the stars section of `users.channelSections.list` (hand-built, unverified) is read at start-up and after a reconnect, and `star_added`/`star_removed` channel frames update it live | `domain/stars_logic.rs`, `provider/sections.rs` | PAR-078 |
| Open a DM with anyone | supported | `desktop/root_view.rs` | |
| Channel settings (posting permissions, huddles, channel managers) | missing; partly captured in PR 611 (`channel-settings.md`) | | |

## Sidebar and sections

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Create, rename, delete, reorder sections | supported (`users.channelSections.*`, captured 2026-12-11) | `provider/sections.rs` | PAR-037, PAR-038 |
| Move conversations, drag and drop | supported (in Organise mode) | `components/sidebar.rs` | |
| Sync sections with Slack | partial: `users.channelSections.list` is hand-built and unverified | `web-client/sections.md` | PAR-038 |
| Section emoji | missing: always sent empty | `provider/sections.rs` | |
| Sort | partial: one global sort (alphabetical or recent); no per-section sort | `crates/core/settings/src/model.rs` | |
| Show unreads only | partial: an optional Unreads section; no per-section filter | `crates/core/settings/src/model.rs` | |
| Collapse sections | partial: local only, not synced | `components/sidebar.rs` | |
| Resize the sidebar | supported | | PAR-023 |

## Notifications and Do Not Disturb

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Desktop notifications (all, mentions and DMs, nothing) | supported | `domain/notify.rs`, `desktop/notifications.rs` | |
| Per-conversation notification levels and mute | supported: both ways through `users.prefs.setNotifications` and `pref_change` (`nothing` and `default` values unverified) | `api/prefs.rs`, `domain/state.rs` | PAR-074 |
| Keywords | supported: the workspace's highlight keywords (`global_keywords`, `highlight_words`) notify next to Parla's own list; read only, edited in Slack | `api/prefs.rs`, `domain/notify.rs` | PAR-074 |
| Pause notifications (DND) | supported (`dnd.*`, `dnd_updated`, `/dnd`, Cmd+Shift+D) | `api/dnd.rs`, `desktop/notify_controls.rs` | |
| Notification schedule | partial: Slack's schedule is read and obeyed but not editable; Parla has its own quiet hours | `domain/dnd_logic.rs` | |
| Sounds | partial: Subtle or None | `desktop/notifications.rs` | PAR-070, PAR-071 |
| Dock, tray and tab badges | supported | `desktop/notifications.rs`, `desktop/tray.rs` | |
| Mark read when read, mark read from a notification | supported | `domain/unread.rs`, `desktop/notifications.rs` | |
| Reply from a notification | partial: Reply opens the conversation; no inline typed reply (GPUI returns no text) | `desktop/notifications.rs` | |
| Followed-thread and call ring notifications | supported | `desktop/ringer.rs` | |

## Presence and status

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Presence of others | supported (`presence_sub`, `presence_change`) | `realtime/event.rs` | |
| Set yourself away or active | supported (`users.setPresence`, `/away`, `/active`) | `components/profile_panel.rs` | |
| Custom status with emoji and expiry, clear status | supported (`users.profile.set`); presets are Parla's, not the workspace's | `components/status_dialog.rs` | |
| Status shown next to names | supported: header, message author, profile, sidebar DM rows, People cards and `@` mention suggestions (emoji with the text on hover) | `components/header.rs`, `components/message_row.rs`, `components/sidebar.rs`, `components/people_directory.rs`, `components/composer.rs` | PAR-079 |
| Pause notifications from the status dialog | supported | `components/status_dialog.rs` | |

## Profiles

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| View a profile (local time, pronouns, custom fields) | supported, read-only | `components/profile_panel.rs` | PAR-024, PAR-049 |
| Edit own profile fields | supported: names, title, pronouns and the workspace's editable text fields (`users.profile.set`, `team.profile.get`) | `components/profile_panel.rs` | PAR-094 |
| Upload a profile photo | supported: set (centre square crop) and remove (`users.preparePhoto`, `users.setPhoto`, `users.deletePhoto`) | `components/profile_panel.rs` | PAR-094 |
| User groups | supported: browse via the group panel and People search, live updates; management stays in Slack | `domain/user_groups.rs`, `provider/provider.rs` (`usergroups.users.list`) | |

## Calls and huddles

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Start and join a huddle | supported (`rooms.join`, `huddles/list`, `sh_room_*`; verified 2026-12-11) | `provider/provider.rs`, `web-client/huddles.md` | PAR-031, PAR-018 |
| Audio (mute, devices, speaking indicator) | supported | `crates/desktop/calls`, `desktop/call_manager.rs` | |
| Video | partial: camera sent from macOS only; no backgrounds | `crates/desktop/calls/src/video/` | PAR-056, PAR-058, PAR-060, PAR-066 |
| Screen share | partial: 720p at 5 fps, no system audio, no drawing | `crates/desktop/calls/src/video/capture/` | PAR-053, PAR-055 |
| Huddle chat thread | partial: the huddle thread opens as a normal thread; no chat panel in the call window | `markup/calls.rs` | PAR-090 |
| Invite someone into a huddle | partial: `rooms.notifyMember` (observed live, no fixture) in the provider; Add people in the call window, ringing and declined people shown for those you rang | `web-client/huddles.md` | PAR-091 |
| Ring a DM peer, decline a ring | partial: incoming rings work; the DM ring is the server's on `rooms.join`; decline uses `rooms.inviteResponse` (from client code, not verified live) | `web-client/huddles.md` | PAR-091 |
| Knock to join | missing (`knocks` field seen in `huddles/list`) | `web-client/huddles.md` | |
| Raise hand, reactions in a call | supported in the native huddle client: Chime data messages (`provider/call_gestures.rs`, `web-client/huddles.md`) | `provider/call_gestures.rs` | PAR-092 |
| Captions, recording, AI notes | won't do for now: no documented endpoint, paid-plan features | | |
| Third-party call cards | supported (card with a join link; field names unverified) | `markup/calls.rs` | |

## Canvases

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| View a canvas (file or channel tab) | missing: the `canvases` capability is set but unused; captured in PR 611 (`canvas.md`) | `provider/provider.rs`, `desktop/root_view.rs` | PAR-087 |
| Create and edit canvases | missing | | PAR-087 |

## Lists

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| View a list | supported: `files.info` (schema, views) and `lists.records.list` (paged, at most 5000 rows) read into a read-only table; columns follow the all-items view; channel, vote, attachment, message and canvas cells are not shown (`lists.md`) | `provider/lists.rs`, `provider/provider.rs`, `api/lists.rs` | PAR-088 |
| Edit list records | missing | | PAR-088 |

## Workflows and apps

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Built-in slash commands | partial: `/remind`, `/dnd`, `/status`, `/away`, `/active`, `/invite`, `/topic`, `/leave`, `/mute`, `/msg`, `/me`, `/shrug`, `/gif`, `/collapse`, `/expand` (both Parla-local: a per-conversation preview switch, nothing sent to Slack); others say "not supported" with a link to Slack | `domain/slash.rs`, `components/slash_menu.rs` | PAR-080 |
| App slash commands | supported: installed app commands are listed in the slash menu and run with `chat.command`; replies arrive on the socket; a dialog the command opens is shown when its `view_opened` carries the command's `client_token` | `components/slash_menu.rs` | PAR-104 |
| Interactive Block Kit (buttons, selects, modals) | partial: `blocks.actions`, `view_opened`/`view_updated` and `views.submit` work; only dialogs Parla caused are shown (matched by `client_token`); known gaps: closing a form does not tell the service (no `views.close` or `view_closed` sent), ephemeral replies, local required-field checks and rich info fields pending | `api/interact.rs`, `components/app_form.rs` | PAR-082 |
| Message and global shortcuts | supported: listed in message actions and the command palette, run through `apps.actions.v2.execute` | `api/interact.rs`, `components/message_actions.rs` | PAR-082 |
| Run a workflow, link triggers | missing: the `workflows` capability is set but unused | `provider/provider.rs` | |
| App Home tab | missing | | |
| Bot messages, app unfurls | supported | `components/message_row.rs`, `markup/attachments.rs` | |

## Bookmarks

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Bookmarks bar | done: `bookmarks.list` (links only, shown flat) and the `bookmarks` capability on, from the 2026-12-13 capture | `components/bookmarks_bar.rs`, `provider/provider.rs`, `api/bookmarks.rs` | PAR-105 |
| Add, edit and remove a link | done: `bookmarks.add`, `bookmarks.edit`, `bookmarks.remove` and the `bookmark_added`, `bookmark_updated`, `bookmark_removed` events | `provider/provider.rs`, `api/bookmarks.rs`, `realtime/event.rs` | PAR-105 |
| Folders, file and canvas bookmarks | not handled: skipped in the list (links inside a folder show flat) | `api/bookmarks.rs` | PAR-105 |

## Saved and Later

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Save a message, Later view | supported (`saved.add`, `saved.list`; `saved` capability on; tabs In progress, Completed read `todo_with_completed`, the Archived listing reads `saved_with_archived`; live `saved_added`, `saved_updated`) | `api/saved.rs`, `components/saved_view.rs` | PAR-076 |
| Mark complete, set or clear a due date | supported (`saved.update`, captured; `saved_manage` capability) | `api/saved.rs` | PAR-076 |
| Archive a saved item | pending capture: the archive listing (`saved_with_archived`) is wired, but the Archived tab is hidden for Slack (`saved_archive` off) until the archive call is captured (`saved.update` archive param not seen; refused unsent) | `api/saved.rs` | PAR-076 |

## Reminders

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Create, list, complete, snooze, edit | supported: reminders are Later items with a due date (`saved.*`), listed, added, completed, snoozed and deleted in sync with Slack; no repeating reminders and none for someone else (Later keeps neither); snooze and delete not captured; no edit (not offered); refused kinds say so; reminders Parla kept locally before move to Slack once at start, a refused one stays and retries next start | `desktop/reminders.rs`, `components/reminders_view.rs` | PAR-083 |
| Remind me about a message | supported: "Remind me about this" in the message menu saves the message with a due date (`saved.add`) | `desktop/reminders.rs`, `components/message_actions.rs` | PAR-083 |
| `/remind` | supported: adds a Slack reminder for yourself; a repeating time or another user is refused with a message | `domain/slash.rs`, `components/slash_menu.rs` | PAR-083 |

## Scheduled messages

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Schedule a message (also in threads) | supported (`chat.scheduleMessage`) | `api/scheduled.rs` | |
| List scheduled messages, all workspaces | supported (`chat.scheduledMessages.list`, captured) | `components/scheduled_view.rs` | |
| Edit text and time | supported (delete and reschedule) | `domain/scheduling.rs` | |
| Cancel, send now | supported (`chat.deleteScheduledMessage`) | `web-client/messages.md` | |
| Local schedules (with files, or where the server cannot) | supported; Parla must be running | `desktop/local_schedules.rs` | |

## Activity, unreads and catch up

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Activity (Unreads, Threads, Mentions, Later) | supported: the All tab reads Slack's activity feed (reactions, mentions, invitations, threads, DMs, app items), follows the `activity_updated` event and marks items read | `slack_api/src/activity.rs`, `components/aggregate_views.rs` |  |
| All unreads view | supported (Cmd+Shift+A) | `components/aggregate_views.rs` | |
| Catch up | supported, different model: an AI summary through the user's own model | `desktop/catch_up.rs` | |

## Admin and workspace

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Several workspaces, switching, badges | supported | `components/rail.rs` | |
| Sign in (browser, token, refresh, remove) | supported | `provider/sign_in/` | PAR-007 |
| Enterprise organisations | partial: the rail groups workspaces by organisation; no organisation-wide views | `components/rail.rs`, `crates/providers/slack/auth/src/discover.rs` | |
| People directory | supported (`users.list` capped) | `components/people_directory.rs` | |
| Guest accounts | partial: no guest badge; only invite errors are mapped | `domain/model.rs` | |
| Invite people, workspace settings, manage user groups, deactivate users | won't do: administration stays in Slack's own admin pages | | |

## Accessibility

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Screen reader roles and live regions | supported | `components/a11y.rs`, `apps/desktop/tests/a11y.rs` | PAR-010 |
| Browser app screen reader | partial: opt-in DOM mirror | `apps/web/a11y_dom` | |
| Keyboard navigation (F6 panes, arrows, Tab) | supported | `site/content/docs` keymap | |
| Focus ring, high contrast themes | supported | `crates/desktop/themes` | |
| Text size | supported | `crates/core/settings/src/model.rs` | PAR-069 |
| Reduced motion | partial: follows the OS on macOS only; no in-app switch | `desktop/platform/mod.rs` | PAR-102 |

## Keyboard shortcuts

| Feature | Status | Where | Ticket |
| --- | --- | --- | --- |
| Quick switcher (Cmd+K), shortcuts list (Cmd+/) | supported | `components/shortcuts_sheet.rs` | |
| Next unread conversation (Alt+Shift+Down) | supported | `desktop/root_view.rs` | |
| Previous unread conversation (Alt+Shift+Up) | supported | `desktop/root_view.rs` | PAR-075 |
| Previous and next conversation (Alt+Up/Down) | supported | `desktop/root_view.rs` | PAR-075 |
| Back and forward (Cmd+[ and Cmd+]) | supported | `desktop/nav_history.rs` | |
| Mark conversation read (Esc), mark all read (Shift+Esc) | supported: Esc marks read only when nothing else uses it (a panel, menu or edit closes first); Shift+Esc opens All unreads and asks first | `desktop/root_view.rs` | PAR-075 |
| All unreads (Cmd+Shift+A), edit last (Up), react (Cmd+Shift+\\) | supported | `site/content/docs` keymap | |
| Threads view (Cmd+Shift+T) | partial: Cmd+Shift+T opens the selected message's thread; the Threads view opens from the sidebar and Activity | | |
| Search in the conversation (Cmd+F) | supported: opens search limited to the conversation | `desktop/root_view.rs` | PAR-075 |
