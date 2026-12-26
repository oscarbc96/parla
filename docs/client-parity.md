# Client parity: desktop, web, iOS, Android

Snapshot at `45b13877d` (2026-12-26). Every cell was read from source and docs;
nothing was built or launched. Cells marked (browser) or (device) need a
running app to confirm the visible behaviour. Re-check a row before acting on
it, and update it in the pull request that closes the gap.

Values: **done**, **partial**, **missing**, **n.a.** (not applicable, with the
reason). Feature rows come from `site/content/docs/(desktop)/` and the desktop
code.

**done** and **partial** cells name a file. A **missing** cell with no file
rests on the client's file set below: the feature was looked for in all of it
and is not there.

- Web: `apps/web/src/`, including the trait methods it overrides.
- iOS: the FFI surface `crates/mobile/ffi/src/`, `apps/ios/ParlaApp/Views/`
  and `apps/ios/ParlaApp/Services/`.
- Android: the FFI surface `crates/mobile/ffi/src/` and
  `apps/android/app/src/main/java/com/justparla/parla/`.

Path prefixes: `D/` = `apps/desktop/src/`, `C/` =
`crates/desktop/components/src/`, `S/` = `crates/desktop/settings_window/src/`,
`W/` = `apps/web/src/`, `I/` = `apps/ios/ParlaApp/`, `A/` =
`apps/android/app/src/main/java/com/justparla/parla/`, `F/` =
`crates/mobile/ffi/src/`. "No override" means the client keeps the shared
trait's no-op default for that method, so the control is hidden or does nothing.

The web app is served by Parla Server and only speaks to it (`W/sign_in.rs`,
`W/session.rs`), so provider-specific features of other services do not apply
to it.

## Accounts and workspaces

| Feature | Desktop | Web | iOS | Android |
|---|---|---|---|---|
| Sign in | done `D/sign_in_window.rs` | done `W/sign_in.rs` (server pages) | done `I/Views/SignInView.swift` | done `A/signin/SignInScreen.kt` |
| Add another workspace | done `D/multi_sign_in.rs` | n.a.: one account per tab `W/root.rs` | missing: only Back to Welcome `I/ParlaApp.swift` | missing `A/home/WorkspacesScreen.kt` |
| Switch workspace | done `D/workspaces.rs` | n.a.: one account per tab `W/root.rs` | partial: cross-workspace links only, no switcher `I/ParlaApp.swift` | done `A/home/WorkspacesScreen.kt` |
| First sync progress | done `C/onboarding.rs` | n.a.: history loads on demand `W/session.rs` | done `I/Views/SidebarScreen.swift` | partial: no way to open the app early `A/firstsync/FirstSyncScreen.kt` |
| Sign in again after expiry | done `D/expiry_banner.rs` | done `W/root.rs` | done `I/Services/SessionModel.swift` | done `A/home/HomeScreen.kt` |
| Warning before a session expires | done `D/expiring_banner.rs` | missing | missing | missing |
| Keep me signed in, saved credentials | done `D/session.rs` | missing: session lives in the tab `W/root.rs` | done `I/Services/KeychainStore.swift` | done `A/signin/KeystoreKeychain.kt` |
| Remove workspace, sign out | done `D/removal.rs` | done: Sign out `W/shell.rs` | missing: no screen `I/Views/` | missing: no screen `A/` |
| Onboarding tour, welcome | done `C/tour.rs` | missing `W/root.rs` | done `I/Views/WelcomeView.swift` | done `A/WelcomeScreen.kt` |

## Sidebar and navigation

| Feature | Desktop | Web | iOS | Android |
|---|---|---|---|---|
| Channel and DM list, unread, mentions, muted | done `C/sidebar.rs` | done `W/session/sidebar.rs` | done `I/Views/SidebarScreen.swift` | done `A/home/HomeScreen.kt` |
| Collapse sections | done `D/session.rs` | missing: no override of `toggle_section` `W/session/sidebar.rs` (browser) | done `I/Views/SidebarScreen.swift` | done `A/home/HomeScreen.kt` |
| "Show more" direct messages | done `D/session.rs` | missing: no override of `toggle_direct_messages` `W/session/sidebar.rs` (browser) | done `F/sidebar.rs` | done `F/sidebar.rs` |
| Own sections, sort, options | done `D/sidebar_sections.rs` | missing: no override of `section_op`, `set_sidebar_option` | partial: read only `F/sidebar.rs` | partial: read only `F/sidebar.rs` |
| Star a conversation | done `D/notify_controls.rs` | missing: no Star control; the server provider drops star events `crates/providers/native/provider/src/map.rs` | partial: Starred section shown, no star action `F/sidebar.rs` | partial: Starred section shown, no star action `F/sidebar.rs` |
| New message, "+", workspace menu, row menu | done `D/root_view.rs` | missing: drawn but inert, only `QuickSwitch` handled `W/shell/switcher.rs` (browser) | missing `I/Views/SidebarScreen.swift` | missing `A/home/HomeScreen.kt` |
| Threads view | done `C/threads_view.rs` | missing: no override of `threads_entry` | missing `I/Views/` | missing `A/` |
| Later (saved) view | done `C/saved_view.rs` | missing: no override of `later_entry` | missing `I/Views/` | missing `A/` |
| Drafts view | done `C/drafts_view.rs` | missing: no override of `drafts_entry` | missing `I/Views/` | missing `A/` |
| Scheduled and Reminders views | done `C/scheduled_view.rs`, `C/reminders_view.rs` | missing: no override of `scheduled_entry`, `reminders_entry` | missing `I/Views/` | missing `A/` |
| People directory | done `C/people_directory.rs` | missing: no override of `people_entry` | missing `I/Views/` | missing `A/` |
| Files page | done `C/files_page.rs` | missing: no override of `files_entry` | missing `I/Views/` | missing `A/` |
| Activity, unreads and mentions across workspaces | done `C/aggregate_views.rs` | missing: no `AggregateSource` `W/session.rs` | missing `I/Views/` | missing `A/` |
| Quick switcher | done `C/quick_switcher.rs` | done `W/shell/switcher.rs` | missing `I/Views/` | missing `A/` |
| Links to conversations and messages | done `D/link_handler.rs` | done `W/address.rs`, `W/route.rs` | partial: no links from other apps `I/Services/SessionEnvironment.swift` | partial: no links from other apps `A/MainActivity.kt` |
| Back and forward | done `D/nav_history.rs` | done: browser history through the address `W/boot.rs` (browser) | n.a.: single-screen phone app, system back | n.a.: single-screen phone app, system back |
| Command palette | done `C/command_palette.rs` | missing | n.a.: keyboard feature, touch app | n.a.: keyboard feature, touch app |
| Resize or hide the sidebar | done `C/sidebar_handle.rs` | missing: fixed width `W/shell.rs` | n.a.: full-screen list on a phone | n.a.: full-screen list on a phone |
| Window menu, keyboard navigation and shortcuts sheet | done `D/menus.rs`, `C/shortcuts_sheet.rs` | partial: a few keys only `W/shell.rs` | n.a.: touch | n.a.: touch |
| Split panes, one window per workspace, pop-outs | done `D/split/mod.rs`, `D/popout.rs` | missing: menu still offers "Open in new window", which is ignored `W/shell/message_actions.rs` (browser) | n.a.: single-window phone app | n.a.: single-window phone app |
| Phone layout | n.a.: desktop windows | missing: fixed sidebar `W/shell.rs` (browser) | done: native `I/Views/SidebarScreen.swift` | done: native `A/home/HomeScreen.kt` |
| Top bar, account menu | done `D/main_window.rs` | missing: buttons under the sidebar `W/shell.rs` | missing: navigation shell `I/Views/` | missing `A/home/HomeScreen.kt` |

## Reading

| Feature | Desktop | Web | iOS | Android |
|---|---|---|---|---|
| Timeline, grouping, day and New dividers | done `C/timeline.rs` | done `W/session/timeline.rs` | done `I/Views/ConversationScreen.swift` | done `A/conversation/TimelineScreen.kt` |
| Older history | done `D/session.rs` | done `W/session/timeline.rs` | done `I/Services/ConversationModel.swift` | done `A/conversation/TimelineController.kt` |
| Mark read | done `D/session.rs` | done `W/session/unread.rs` | done: via focus `I/Services/ConversationModel.swift` | done: via focus `A/conversation/TimelineController.kt` |
| Mark unread | done `C/message_actions.rs` | missing: menu item shown, does nothing (no override of `mark_unread`) (browser) | missing | missing |
| Jump to date | done `D/session.rs` | done `W/session/timeline.rs` | missing `I/Views/ConversationScreen.swift` | missing `A/conversation/TimelineScreen.kt` |
| Jump to latest message | done `C/timeline.rs` | done `W/session/timeline.rs` | missing | missing |
| Empty and channel start block | done `C/timeline.rs` | partial: start text only, no Add people or Set a topic (no `set_channel_intro_actions`) `W/session/timeline.rs` | partial: no tile or actions `I/Views/ConversationScreen.swift` | partial: title and line only `A/conversation/TimelineScreen.kt` |
| Conversation header: members, pins, details, profile | done `C/header.rs`, `C/channel_details.rs` | missing: only call and webinar actions `W/shell.rs` | missing: name only `I/Views/ConversationScreen.swift` | missing: back and title `A/conversation/TimelineScreen.kt` |
| Pins and bookmarks | done `C/pins_popover.rs`, `C/bookmarks_bar.rs` | missing: capability off `W/session.rs` | missing | missing |
| Channel administration, join a channel | done `C/channel_admin.rs` | missing: no override of `must_join`, `join_conversation` | missing | missing |
| Group direct messages, close a DM | done `D/session.rs` | partial: opens one-to-one only `W/session/direct.rs` | partial: reads existing only `F/sidebar.rs` | partial: reads existing only `F/sidebar.rs` |
| Profile panel | done `C/profile_panel.rs` | missing: no `ProfileSource`; clicking a name or mention does nothing (browser) | done `I/Views/ProfileScreen.swift` | done `A/conversation/ProfileScreen.kt` |
| Edit own profile and photo, set status | done `C/profile_editor.rs`, `C/status_dialog.rs` | missing | missing | missing |
| Presence, typing indicator | done `D/session.rs` | done `W/session/presence.rs`, `W/session/typing.rs` | partial: presence only, no typing line `I/Theme/PresenceMark.swift` | partial: presence on profile and rows, no typing line `A/home/HomeScreen.kt` |
| Channel links and user group mentions | done `C/group_panel.rs` | missing: no override of `open_conversation`, `open_user_group` (browser) | partial: channels open, groups do not `F/taps.rs` | partial: channels open, groups do not `F/taps.rs` |
| Shared-organisation marks | done `C/external.rs` | n.a.: Parla Server has no channels shared between organisations | partial: mark on the sidebar row only `I/Views/SidebarScreen.swift` | missing |

## Writing and message actions

| Feature | Desktop | Web | iOS | Android |
|---|---|---|---|---|
| Send, drafts, retry, offline queue | done `C/composer.rs` | done `W/session/composer.rs` | partial: no queued state `I/Services/ComposerModel.swift` | partial: no queued state `A/conversation/ComposerController.kt` |
| Formatting toolbar and live formatting | done `C/format_toolbar.rs`, `C/live_format/` | done: shared composer `W/session/composer.rs` (browser) | missing: plain field `I/Views/ConversationScreen.swift` | missing: plain field `A/conversation/TimelineScreen.kt` |
| `@`, `#`, `:` autocomplete | done `C/completion.rs` | missing: no override of `completions` (browser) | missing | missing |
| Emoji picker | done `C/emoji_picker.rs` | done `W/session/emoji.rs` | missing: keyboard only | missing: keyboard only |
| Slash and app commands | done `C/slash_menu.rs` | missing: no override of `run_slash` | missing | missing |
| Code snippets, long paste | done `C/snippet.rs` | missing: no override of `supports_snippets` | missing | missing |
| GIF picker | done `C/gif_picker/picker.rs` | missing: no `GifSource` | missing | missing |
| Threads: read, reply, also send | done `C/thread_panel.rs` | done `W/session/threads.rs` | done `I/Views/ThreadScreen.swift` | done `A/conversation/ThreadScreen.kt` |
| Start a thread on a message | done `D/session.rs` | done `W/shell/threads.rs` | missing: only from a summary `I/Views/MessageRowView.swift` | missing: only from "N replies" `A/conversation/TimelineScreen.kt` |
| Follow a thread | done `C/thread_panel.rs` | done `W/shell/threads.rs` | missing | missing |
| React | done `C/reactions.rs` | done `W/session/message_actions.rs` | missing: display only `I/Views/MessageRowView.swift` | missing: static chips `A/conversation/TimelineScreen.kt` |
| Edit and delete own message | done `C/message_actions.rs` | done `W/shell/message_actions.rs` | missing: no FFI method `F/session.rs` | missing: no FFI method `F/session.rs` |
| Delete a file | done `C/message_actions.rs` | done `W/session/message_actions.rs` | missing | missing |
| Save for later | done `C/message_actions.rs` | missing: capability off `W/session.rs` | missing | missing |
| Forward | done `C/forward_dialog.rs` | missing: not offered `W/shell/message_actions.rs` | missing | missing |
| Copy link to message | done `D/session.rs` | missing: no override of `web_url` | missing | missing |
| Send later | done `C/send_later.rs` | missing: no override of `send_later` | missing | missing |
| Remind me | done `D/reminders.rs` | missing: no override of `can_remind` | missing | missing |

## Files, documents and apps

| Feature | Desktop | Web | iOS | Android |
|---|---|---|---|---|
| Attach and upload files | done `C/upload.rs` | done `W/session/attach.rs`, `W/attach.rs` | missing `I/Views/ConversationScreen.swift` | missing `A/conversation/TimelineScreen.kt` |
| Image previews and viewer | done `C/media_viewer.rs` | done `W/shell/files.rs` | missing: placeholder `I/Views/MessageRowView.swift` | missing: text chip `A/conversation/TimelineScreen.kt` |
| Download other files | done `D/files.rs` | done, 50 MiB cap `W/download.rs` | missing | missing |
| PDF and HTML previews | done `D/html_preview.rs` | missing: file row only `W/shell/files.rs` | missing | missing |
| Files tab of a conversation | done `C/files_tab.rs` | missing: no `FilesSource` | missing | missing |
| Clips: play and record | done `C/clip.rs`, `D/clip_recorder.rs` | missing: no override of `open_clip`, `send_clip` (browser) | missing | missing |
| Open in editor | done `C/external_editor.rs` | n.a.: no local editor from a browser | n.a.: no local editor | n.a.: no local editor |
| Code viewer | done `D/code_viewer.rs` | missing: no override of `open_code` | missing | missing |
| Canvases | done `D/canvas_viewer.rs` | missing: capability off `W/session.rs` | missing | missing |
| Lists | done `D/list_viewer.rs` | missing: capability off `W/session.rs` | missing | missing |
| Link previews | done `C/timeline.rs` | missing: no override of `link_previews` | missing | missing |
| Interactive app messages (blocks, buttons) | done `C/timeline.rs` | missing: no override of `interact` | missing | missing |
| Client plugins | done `D/plugins/mod.rs` | n.a.: the plugin host is a native WebAssembly runtime `crates/desktop/plugin_runtime/` | n.a.: same host, not built for phones | n.a.: same host, not built for phones |

## Search and AI

| Feature | Desktop | Web | iOS | Android |
|---|---|---|---|---|
| Search messages, files, people, channels | done `C/search_panel.rs` | partial: side panel, no context pane `W/shell/search.rs` | missing `I/Views/` | missing `A/` |
| Search offline | done `crates/core/store_sqlite/src/search.rs` | n.a.: server search only `W/session/search.rs` | missing | missing |
| Catch up, Ask, semantic search | done `D/catch_up.rs`, `D/ask.rs`, `D/semantic_index.rs` | missing `W/` | missing | missing |
| MCP server, command line, audit log | done `D/mcp_host.rs`, `C/audit_log.rs` | n.a.: needs a local process | n.a.: needs a local process | n.a.: needs a local process |

## Calls

| Feature | Desktop | Web | iOS | Android |
|---|---|---|---|---|
| Join and start calls | partial: provider calls done; Parla Server relay calls cannot connect (PAR-373) `D/call_manager.rs` | done `W/session/calls.rs` | missing `I/Views/` | missing `A/` |
| See who is in the call | done `C/call_bar.rs` | missing: `people: Vec::new()`, video strip only `W/session/calls.rs` (browser) | missing | missing |
| Camera video | done `D/call_video.rs` | done `W/session/calls.rs` (browser) | missing | missing |
| Add people to a call | done `D/call_invite.rs` | missing: guest link only `W/session/calls.rs` | missing | missing |
| Security code | missing: needs the relay engine (PAR-373) | missing: guest page has it (`apps/web/call/src/web/mod.rs`), members do not | missing | missing |
| Device choice | done `C/call_bar.rs` | missing: `devices: None` `W/session/calls.rs` | missing | missing |
| Screen share | done `C/share_picker.rs` | missing: `screen: Unavailable` `W/session/calls.rs` | missing | missing |
| Reactions and raise hand | done `D/call_video.rs` | missing: `set_gestures` never called `W/session/calls.rs` | missing | missing |
| Call card shows In call | done `C/call_card.rs` | partial: PAR-342 open `W/session/live_calls.rs` (browser) | missing | missing |
| Call window, mini window, ringing | done `D/call_window.rs`, `D/ringer.rs` | partial: ring banner with Join and Decline, no call or mini window `W/shell/call.rs` | missing: no CallKit `I/` | missing: no call notification `A/` |
| Webinars | missing: PAR-249, PAR-373 | partial: host and guest link; members cannot join as audience (PAR-374) `W/session/calls.rs` | missing | missing |

## Notifications, offline, settings

| Feature | Desktop | Web | iOS | Android |
|---|---|---|---|---|
| Message notifications | done `D/notifications.rs` | partial: only while the tab is open `W/notify.rs` | missing `I/` | missing `A/` |
| Reply and Mark as read on a notification | done `D/notifications.rs` | missing: none offered `W/notify.rs` | missing | missing |
| Pause notifications (DND) | done `C/dnd_menu.rs` | partial: honoured, not set; no strip `W/session/notify.rs` | missing | missing |
| Per-conversation levels | done `C/notify_menu.rs` | missing: no row menu `W/shell/switcher.rs` | missing | missing |
| Badge for unread mentions | done `D/tray.rs` | done: tab title `W/notify.rs` | missing | missing |
| Offline banner with Retry now | done `D/offline_banner.rs` | missing (browser) | partial: banner after a failure, no offline state `I/Views/SidebarScreen.swift` | partial: Home only, danger colours `A/home/HomeScreen.kt` |
| Catch up after reconnect | done `D/session.rs` | done `W/session/catch_up.rs` | done `F/session.rs` | done `F/session.rs` |
| Persistent local store, offline reading | done, encrypted `crates/core/store_sqlite/src/store_impl.rs` | partial: unencrypted browser copy `W/session/store.rs` | missing: in memory `F/session.rs` | missing: in memory `F/session.rs` |
| Cache controls: retention, clear, rebuild, disk warning | done `S/accounts_page.rs`, `D/store_banner.rs` | partial: drops messages older than 30 days, no controls `W/device_store.rs` | n.a.: nothing stored yet (in-memory store) | n.a.: nothing stored yet (in-memory store) |
| Language and theme | done `S/lib.rs` | done `W/settings_panel.rs` | partial: follows the system `I/Theme/Theme.swift` | partial: follows the system `A/theme/ParlaTheme.kt` |
| Theme files, accent presets | done `S/theme_editor_page.rs` | missing: built-in list only `W/settings_panel.rs` | missing (PAR-340) `I/Theme/ParlaTokens.swift` | missing (PAR-340) `A/theme/ParlaTokens.kt` |
| Settings screens (notifications, calls, keymap, privacy) | done `S/lib.rs` | partial: language, theme, notifications `W/settings_panel.rs` | missing: no screen `I/Views/` | missing: no screen `A/` |
| Account: profile, password, two-factor, sessions, passkeys, export | n.a.: server pages `crates/server/http/` | missing: no account page `W/settings_panel.rs` | n.a.: server pages | n.a.: server pages |
| Members, invites, server status | n.a.: admin clients and command line | missing: browser asks for the `chat` scope only (`WEB_SCOPE`) `crates/providers/native/provider/src/auth.rs` | n.a.: not a phone task | n.a.: not a phone task |
| App lock when idle | done `D/idle_lock.rs` | missing | missing | missing |
| Logs, diagnostics export, crash report | done `D/diagnostics.rs`, `D/crash.rs` | missing | missing | missing |
| Open at login, tray and menu bar | done `D/login_item.rs`, `D/tray.rs` | n.a.: browser tab | n.a.: phone app | n.a.: phone app |
| Screen readers | done `C/a11y.rs` | done: opt-in mirror `apps/web/a11y_dom/src/lib.rs` | done: VoiceOver labels `I/Views/MessageRowView.swift` | done: TalkBack actions `A/conversation/TimelineScreen.kt` |
| Updates | done `D/updates/mod.rs` | partial: no reload offer (PR for PAR-248) `W/boot.rs` | n.a.: store updates | n.a.: store updates |

## Shared code that would close gaps faster

The web app already shares `components`, `domain` and `effects`; the phones
share `domain` and `effects` through `crates/mobile/ffi`. Most gaps are wiring,
not new logic.

1. **Web: implement the missing trait methods.** The controls, pages and state
   are in `C/`; `W/session/*.rs` only has to override them. Cheapest wins:
   `toggle_section`, `toggle_direct_messages`, `completions`, `mark_unread`,
   `people`, `join_conversation`, then the `ProfileSource`,
   `CollectionsSource`, `ScheduledSource` and `RemindersSource` traits.
2. **Make the trait defaults safe.** A no-op default lets a control be drawn
   and do nothing. Gate each control on a capability or an `Option` returned by
   the source (as `threads_entry` already does), starting with "New message",
   the "+", the workspace menu, "Mark unread" and "Open in new window".
3. **Move desktop view logic behind `components` sources.** The desktop
   implements these traits in the 6,000+ line `D/session.rs`; the mapping from
   domain state to view data (profile, collections, files, groups) belongs in
   `domain` or `components` so web and `ffi` call it instead of copying it, as
   `domain::sidebar`, `domain::timeline` and `domain::rich_view` already do.
4. **One FFI slice per action group.** `F/session.rs` has no `react`, `edit`,
   `delete`, mark unread, search or notification calls, although
   `effects` already runs them. Add them once for both phones, with the
   capability flags, so each app only draws.
5. **A persistent mobile store.** `F/session.rs` uses `store::MemoryStore`.
   Using `store_sqlite` with the keychain key unlocks offline reading,
   cached conversations after a failure (PAR-263), search offline and queued
   sends.
6. **Parity guard.** A repo test listing the source-trait methods each client
   overrides, with an allow list that only shrinks, would make a new desktop
   feature show up as a web gap in review.

## Method

- Web versus desktop: compared the methods of every `*Source` trait in
  `C/` with the `impl` blocks of `apps/web/src` and `apps/desktop/src`.
- Phones: the public methods of `crates/mobile/ffi` and the screens under
  `apps/ios/ParlaApp/Views` and `apps/android/app/src/main`.
- Docs: `site/content/docs/mobile/index.mdx` still says the phone apps have no
  sign-in or messaging screens, which the code contradicts.
