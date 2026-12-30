# Native mobile clients

Parla's native clients are thin Swift/SwiftUI and Kotlin/Jetpack Compose shells
over the same provider-neutral core as the desktop app. The bridge lives in
`crates/mobile/ffi`; [UniFFI](https://mozilla.github.io/uniffi-rs/) generates the Swift
and Kotlin bindings from its exported types, so there is no hand-written FFI
glue and no second implementation of the model.

The screens are placeholders on purpose. The pipeline, the headers, the
generated bindings and the two app projects are wired; filling them in is the
next slice. Both shells open on the animated brand mark: the Lottie intro in
`assets/brand/parla-logo-intro.json` plays once while the core starts, on the
light or dark brand background.

## Splash

The splash is the same animation on both platforms. It plays the `intro` marker
(frames 0-120, two seconds at 60 fps) and stops before the `idle` loop, so the
hand-off to the first screen is equally long on every launch. The core starts
in parallel and the app waits for whichever takes longer, with a 2.2 second
minimum.

`mobile:lottie` derives the dark variant from the light source: bubble
`#211F47`, rim `#3A3A78` and the dark accent palette, plus the `#121215`
background. The light variant stays byte-for-byte the brand file and uses the
`#F8F7F5` background. iOS reads `BrandBackground` from the asset catalog;
Android uses `parla_background` in `values` and `values-night`. The generated
`parla-logo-intro*.json` files are committed, and `test:repo` fails when they
drift from the source. App builds use the committed files, so the mobile CI
jobs need no Bun: run `mobile:lottie` after editing the brand animation.

`mobile:tokens` generates `theme/ParlaTokens.kt` and the iOS
`Theme/ParlaTokens.swift` (colours per theme, accent presets, space, radius and
font sizes, plus the optional `mobile` screen metrics and unitless `opacity`
groups) from `docs/design/parla.tokens.json`, with the same names on both
platforms (camelCase token paths: `space6`, `mobileWelcomeTopPadding`,
`opacityDimmed`); `ParlaTheme.kt` maps it onto Material 3. `test:repo` fails on drift, and the
`parla_background` resources must equal the light and dark `bg.app` tokens.

## Theme files

Appearance (opened from the Home header on both apps) imports a theme file
through the system file picker, and picks a Light and a Dark theme as the
desktop does (`/theme/light`, `/theme/dark`). The bridge
(`crates/mobile/ffi/src/themes.rs`) does the work: it reads the file with the
desktop's format crate (`crates/core/theme_file`), refuses one over 256 KiB,
with more than 32 themes, a built-in name, or a name that is empty, over-long or
holds control or bidi characters (names are trimmed), stores
it under the data directory's `themes/`, and gives `theme_colors(dark)`: the
overrides of the generated tokens, by token name, as ARGB. The fallback table
there mirrors the desktop's; a test checks that a full theme reaches every
mobile colour token, so a new token needs a row. Native code only applies the
map. Removing a theme rewrites its file without it, and deletes the file with
its last theme. `ThemeOverrides` behind the Swift `ParlaTokens` colours and
`ParlaColors.withOverrides` in Compose. Each iOS token is one `Color` whose
provider reads the overrides when UIKit resolves it, so `ThemeStore` sets a
window trait that affects colour appearance to have views on screen redrawn
(below iOS 17 it flips the window's interface style and back). Launch screens
never change.

## Layout

```
crates/mobile/ffi/          Rust bridge (UniFFI exports, no GPUI; providers only in src/providers.rs)
apps/ios/                   Swift Package (ParlaCore) + XcodeGen project (ParlaApp)
apps/android/               Gradle project + Jetpack Compose activity
mise-tasks/mobile/          Cross-compile, binding generation and app builds
.github/workflows/          ios.yml, android.yml, mobile-bindings.yml,
                           ios-release.yml, android-release.yml
```

App icons are committed: iOS gets a light and a transparent dark `AppIcon`
variation, Android gets legacy light/dark mipmaps plus an adaptive icon with a
light/dark background and a monochrome layer. `mise run mobile:icons`
regenerates them from `assets/icons/app/Parla.icon`.

Generated files are gitignored and recreated by the tasks below:

- `apps/ios/ParlaCore/ParlaFFI.xcframework`
- `apps/ios/ParlaCore/Sources/ParlaKit/ParlaKit.swift`
- `apps/ios/Parla.xcodeproj`
- `apps/android/app/src/main/jniLibs/<abi>/libparla_ffi.so`
- `apps/android/app/src/main/java/com/justparla/parla/core/parla.kt`

## Sign-in screens (iOS)

The Welcome and Choose service screens are thin SwiftUI views over the bridge:

- `ParlaCore::sign_in_sections()` returns `available` and `planned` lists of
  view-ready records (id, name, initials, description, available, capability
  labels) in the current language, plus `default_id` (the first available
  service); the app only keeps the selected id.
- `ParlaCore::welcome_features(platform)` returns the Welcome rows (id, neutral
  icon id, title, body) worded for `MobilePlatform::Ios` or `Android`; the app
  maps the icon id to its own symbols.
  Wired providers are built from their registered `sign_in::SignIn` impls
  (`provider_name`, `provider_description`, `provider_capabilities`), the same
  source as the desktop picker; planned ones are the neutral `sign_in::PLANNED_SERVICES` list, shared with
  the desktop. Only
  `crates/mobile/ffi/src/providers.rs` names a provider (the core boundary test
  exempts it, and `ffi` is a wiring crate like `parla`).
- `ParlaCore::set_locale(code)` and `localize(id, args)` format the shared
  catalog `crates/mobile/ffi/i18n/{en,es,ca}.ftl` (`mobile-` ids, mobile-only
  strings). Capability labels and `initials` come from the `sign_in` crate and
  the core `i18n` catalog (`signin-capability-*`), shared with the desktop.
- Sizes of these screens are the `mobile` group, and dimming is the `opacity`
  group, of `docs/design/parla.tokens.json`. `mise run mobile:tokens` generates
  them with the rest into `ParlaTokens.swift` (and the Kotlin `ParlaTokens.kt`). Tokens under `mobile.android` go only into Kotlin and `mobile.ios` only into Swift.
  The Android logo drawables are generated from `assets/brand/logo-{light,dark}.svg` by
  `mise run mobile:logo` (`-- --check` fails on drift).
- `ParlaTests` holds the Swift unit tests (selection state).

## Home (Android)

Home is a thin Compose view over the session bridge (`apps/android/.../home/`):

- `HomeCoordinator` (kept in the `AppModel`, so a rotation keeps the sidebar) reads
  `Workspaces.list()` and `Workspaces.launch_key()` off the main thread and opens Home
  on the key the core names (the workspace used last, else the first saved; no Kotlin
  picking rule; an expired one offers "Sign in again"; `None` goes to Welcome). One
  exception: "Open Parla" on the first sync passes the key on screen as the preferred
  key, which wins while it is saved (its setup starts again in Home; other waiting
  workspaces are set up when opened). That key, and the first workspace a sign-in adds,
  go to `Workspaces.prefer()`, so Try again and a restart still open it.
  `switchTo` and `follow` call `Workspaces.chose()`. It owns the one open `HomeController`, and
  `switchTo` drops a `launch` still running.
  A failed `list()` is `Launch.Failed` (an error with Try again), never "no
  workspaces"; until the answer Home shows a loading state.
- `HomeController` holds a `SidebarRequest` (selection, pinned, folds, show more) and
  the `SidebarView` the core returns. Bridge calls run one at a time on the bridge
  thread; callbacks are posted to the main thread. Selecting asks the core's `select`
  and keeps the folds the user holds when the answer arrives. A change the core marks
  with `sidebar_affected` pulls again; the only timer is one one-shot re-pull at
  `SidebarView.next_expiry`, replaced on every pull and cancelled by a pause. After `end` or a shut-down thread nothing runs.
- The Home list reports the conversation ids of the visible rows
  (`LazyListState.layoutInfo`, distinct, `snapshotFlow`) to `HomeController.visible(ids)`,
  which forwards the whole set to `Session.watch_visible` on the bridge thread; the core
  debounces and dedupes, so there is no Kotlin timer or diff. Presence changes arrive as
  `on_changed(Presence)`, which `sidebar_affected` already pulls on. Nothing is sent after `end`.
- The open direct message's peer is watched too, beside the rows (`focus` adds them, `blur`
  drops them; no app call). When their presence changes the core sends `Header { conversation }`:
  check it with `header_affected` and replace the bar from `Session.header`, without pulling the
  timeline. iOS does; the same pair is there for Android.
- The activity pauses the session on stop and resumes it on start, except during a
  rotation; a controller bound while the app is stopped starts paused.
- A failure after the sidebar loaded shows a banner with Try again above it; an
  expired session shows "Sign in again", which calls `FirstSyncList.sign_in_again(key)`
  (false shows Home's error with Try again). Back from that sign-in reopens Home.
- Accessibility: section headers announce expanded or collapsed, the selected row has
  a leading bar and selected semantics, each row reads as the core's one phrase.
- The ids are `mobile-home-*`, `mobile-sidebar-expanded`, `mobile-sidebar-collapsed` and `mobile-session-sign-in-again` in the mobile catalog.

## Conversation (Android)

Tapping a Home row opens the conversation over Home's one session
(`apps/android/.../conversation/`); Home's `select` still runs. It has the composer
(see the Composer notes under "Workspace sessions"); thread and person taps are under
"Thread (Android)" and "Profile (Android)".

- `HomeController.openTimeline(id, title)` makes a `TimelineController` over the
  same `Session` (no second session, no second listener) and `closeTimeline()`
  (Back, system or header) drops it. It lives in the `HomeController`, so a rotation
  keeps it, and `end()` closes it first.
- On enter it calls `Session.open(conversation)`, `focus(conversation, at_bottom)`
  and pulls `Session.timeline(TimelineRequest { conversation, now, tz })` with the
  device zone. Home's `on_changed` fans out: when `timeline_affected(kinds,
  conversation)` is true it pulls again. The only timer is one one-shot re-pull at
  `TimelineView.refresh_at`, replaced on every pull and dropped by a pause; resume
  pulls once. No polling.
- `atBottom(Boolean)` calls `focus` again only when the value changes (the list
  reports `firstVisibleItemIndex == 0` and offset 0 of the reversed list).
  `loadOlder()` and `retry()` forward to `load_older` and `retry_history`; leaving
  calls `blur`. Bridge calls run on the bridge thread and results are posted to
  main; nothing runs after leave and a shut-down executor is swallowed.
- `TimelineScreen` is a `LazyColumn` keyed by `TimelineItem.key`, drawn with
  `reverseLayout` so the newest row is at the bottom. The top edge is one composable
  per `TopEdgeView` case. `LoadOlder` asks for the page when it is composed (once per
  page of rows, so a failing page is not asked again in a loop) and keeps a button
  for TalkBack. Rows read as `a11y_name`; blocks are `AnnotatedString`s from the
  `TextRun` flags, and every colour and size is a `ParlaTokens` or theme value.
- New id: `mobile-timeline-load-older`; Back is `onboarding-back`. The `Intro` edge
  draws the core's `title` (a heading) and `line`; file chips show `FilePart.a11y_label`.
- A new view keeps the newest message in view when the list was at the bottom
  before it (`BottomTracker`: the insert shift is not reported as scrolled away),
  and a failed pull keeps the refresh timer; a session failure closes the open
  conversation so Home shows the notice.

## Conversation (iOS)

Tapping a sidebar row opens the conversation over the workspace's one session
(`apps/ios/ParlaApp/Views/ConversationScreen.swift`); the row's selection (the
core's pin rule) still runs. The Android screen above is its peer: every rule is
the core's, the screen is a thin view over `Session.timeline` and the composer calls.

- `SessionModel.conversation(for:)` returns a `ConversationModel` (one per open
  conversation, Hashable by identity, held weakly by the session model); the route
  stack holds it as `Route.conversation`. Popping the screen calls
  `SessionModel.close(_:)`, which ends the model and calls `blur` only while it is
  still the current one (a conversation opened meanwhile keeps the focus). Ending
  the session ends it too. A session failure after the sidebar was shown keeps
  the conversation, thread or profile open over what it has loaded: `SessionBanner`
  draws the failure banner (Retry now, or Sign in again) on top of it and the
  conversation's subtitle says it shows cached messages. Android still pops it,
  until it has a persistent store. A lost connection alone shows no banner.
  While the sign-in is expired `send` is `Rejected` and keeps the draft; when an
  expired session closes (`end`, or `open` of the same workspace) its unsent
  outbox messages leave the outbox and become drafts, older first, ahead of a
  newer draft. Nothing is resent, and "also send to the conversation" is not
  kept. Drafts also belong to the signed-in user (`Composer::claim`, after the
  bootstrap): until the session knows who that is, no stored draft is read or written, and
  another user of the workspace signing in drops them. All of it is in the
  bridge, so Android shares it.
- `start()` (from the screen's `.task`) calls `open(conversation)`, then
  `focus(conversation, at_bottom)`, then pulls, but only once the session called
  `on_ready` (`open` is ignored before it): a model made earlier waits for
  `sessionReady()`.
- A pull builds a fresh `TimelineRequest` (the injected clock and
  `TimeZone.current.identifier`) and runs `Session.timeline` off the main thread:
  one in flight, a change meanwhile pulls again, and a result is published only if
  nothing changed since and it names this conversation. `on_changed` fans out from
  `SessionModel`; the core's `timeline_affected(kinds, conversation)` decides.
- The only timer is one `OneShotTimer` wait until `refresh_at` (the same type the
  sidebar's status expiry uses), replaced on every pull, dropped by a pause or
  leaving; resume pulls once. No polling.
- `setAtBottom` calls `focus` only when the value changes. A `BottomTracker`
  ignores the shift a new last row causes (as Android's); the bottom marker
  coming back into view ends it. `loadOlder()` (the "Load older messages" button,
  id `mobile-timeline-load-older`) forwards only while the top edge is
  `LoadOlder`; `autoLoadOlder()` (the top marker) also waits until the list first
  reached the newest message (`positioned`, so iOS 16's first scroll is not
  yanked) and asks once per row count, like Android's `requestedAt`, so a failed
  page is not asked again in a loop. `retry()` forwards `retry_history`, and its
  button is drawn only when the core sends a text for it.
- The screen is a `ScrollView` and `LazyVStack` keyed by `TimelineItem.key`. It
  starts at the newest row (`defaultScrollAnchor(.bottom)` from iOS 17; earlier it
  scrolls once), follows the newest row while live and at the bottom, and keeps
  the first message (by item kind, not the day divider) in place when older rows
  are added above while reading up. A message is one accessibility element
  reading `a11y_name`, with one action per tappable run (the core's `action_label`). The avatar and code
  text scale with Dynamic Type, and the avatar column is dropped at accessibility
  sizes.
- While there is nothing to show, the screen draws still placeholder rows (`SkeletonRows`, with `mobile-loading-history`), never a spinner; loading an older page keeps a spinner. The navigation bar shows the name (a "#" or lock for a channel) over `header.subtitle`. The composer field floats on glass over a fade, and its send button appears once there is text.
- `RunText` turns `TextRun`s into an `AttributedString` (bold, italic, code,
  strike, underline, muted, mention colours). There is no scheme list in Swift:
  every run with a target links to `x-parla-run:<index>` (its place in the
  block's runs); `RunText.target(for:in:)` maps a tapped address back, and
  `RunText.actions` lists the VoiceOver actions from `action_label`. Pictures
  and files are placeholders, reactions do not open yet.
- Taps: the block's `OpenURLAction` hands the run's `RunTarget` up
  (`ConversationScreen` -> `MessageRowView` -> `onTap`) to `RootView`, which asks
  `Workspaces.tap(key, target)` (`SessionEnvironment.tap`, synchronous) and routes
  the `TapAction` with `RootView.follow` (no side effects but taking the
  conversation's model; `RootView.perform` selects the row, jumps and opens
  addresses): `OpenUrl` goes to the system
  (`openURL`); `OpenConversation` takes the conversation's model
  (title: the sidebar label, else the id), drops the
  session's conversation routes and pushes the new one (so stacking never leaves
  two), and with a message calls `ConversationModel.jump(to:)`. `jump` calls
  `Session.focus_message` at once when the conversation began, else after its
  `open` and `focus`. The screen scrolls to `TimelineView.scroll_to` once per
  `seq` (`pendingScroll()`), centred, with no timers. `OpenThread` pushes the
  thread screen and `ShowPerson` the profile (see below). Links arriving from
  outside the app (`open_link`, a URL scheme) are not wired yet.
- Cross-workspace taps (iOS): `RootView.follow` takes an `entry` lookup
  (`SessionEnvironment.entry(key:)`, the core's memory-only snapshot). An action
  whose workspace is not shown but is saved gives `TapStep.switchTo(entry,
  action)`: `RootView.apply` makes the stack `[.session(model)]` (the old session
  leaves it and ends as today), awaits `opened()`, and replays the same action
  when `RootView.shouldReplay` holds: no newer tap (a generation counter), the
  stack still starts with that session, and the workspace is not expired (it
  stays on its sign-in-again state). No entry: nothing (the core sent the
  browser case as `OpenUrl`). No prompt and no way back to the previous workspace.
- The composer (`ComposerModel`, owned by `ConversationModel`, the iOS peer of
  Android's `ComposerController`; a thread has its own) holds the
  text field and nothing else. Every bridge call runs on one private serial queue,
  so a `set_draft` queued before a pause stays ahead of its `leave_composer`.
  `begin()` (after `on_ready`) calls `composer` once for the draft, the placeholder
  and `can_send`; the field is disabled until then. Each edit calls `set_draft`
  (ignored before ready or after leaving; only the latest edit may set `can_send`)
  and clears the core's rejection line. `send` ignores a tap while sending or while
  `can_send` is false (the blank rule is the core's, none in Swift) and calls
  `send(request, text, false)`: `Sent` clears the field only if the text is still
  what was sent (text typed after the tap stays), queues `set_draft("")`, and the
  screen scrolls to the newest row (`sendCount`); `Rejected` keeps the draft and
  shows the core's line (announced to VoiceOver). `pause()` and `leave()` call
  `leave_composer` (`leave` once, nothing after). A failed row (`MessageRow.client_id`)
  gets Retry and Discard buttons below it (`retry_send`, `discard_send`; ids
  `mobile-composer-retry`, `mobile-composer-discard`); the field is
  `mobile-composer-field` and the send button `mobile-composer-send` (Command-Return
  sends). No timers, no polling.
- Debug builds: `-ParlaStartRoute channel` (the demo's C1) or
  `channel:<id>` (`C6` empty, `D0` direct message).
  `-ParlaStartRoute thread` opens the demo's "Kicking off the roadmap thread".
- CI runs `ParlaTests` on a simulator with `mise run mobile:ios-test`, except
  `KeychainStoreTests`, which needs a signed app.

## Threads

The shared core of thread replies (the screens are "Thread screen (iOS)" and
"Thread (Android)" below). A thread is named by its conversation id and the root's ts.

- `Session.open_thread(conversation, root, reply)` opens it
  (`Input::OpenThread`): the core fetches the replies and `on_changed` reports
  `ChangeKind::Thread { conversation, root }`. With `reply` the next
  `thread` carries `scroll_to` for that reply, with the timeline's semantics:
  `ScrollTo { key, seq }`, `seq` from the session counter shared with
  `focus_message`, set once the row is in `items`, scroll when `seq` differs
  from the one last handled; apps never build keys. Every `open_thread` call
  is one viewer and pairs with one `Session.close_thread` (a close without an
  open is ignored; `end` releases all that are open). A call with `reply` moves
  the jump; one without leaves a pending jump alone. The jump ends with the
  last close or when another thread is focused, not at `blur`. Call order:
  `open_thread`, then `focus_thread`; `close_thread` when the screen goes. A
  reconnect fetches every open thread again (a fetch in flight when the
  connection stopped is dropped). `TapAction::OpenThread` stays as is: apps
  call `open_thread` with its `reply`.
- `Session.thread(ThreadRequest { conversation, root, now, tz })` returns
  `ThreadView { root, top, items, scroll_to, title, refresh_at, live, heading, subtitle }`. The
  root row and the replies come from the timeline's own row builder, with its
  day dividers and the same `MessageRow`/`TimelineItem` records. `title` is
  "Thread in #general" (`mobile-thread-title`); `heading` ("Thread") and `subtitle` ("#general") are the same in two lines, for a navigation bar. `top` is `Loading` until the
  first page lands, `Failed` (draw the retry button calling
  `Session.retry_thread`) when it failed, else `None`. `refresh_at` and `live`
  read as in `TimelineView`.
- Paging: the core fetches one page of replies per thread (`FetchReplies`
  with an `after` cursor for what is newer than the newest held reply; the
  reducer never asks for a following or an older page, and the desktop panel
  works the same). So `thread` returns every reply the core holds and has no
  load-older edge or `load_older_thread`.
- `thread_affected(kinds, conversation, root)` is true for that thread's
  `Thread` kind and for `Members` and `Conversations` (the title after a
  rename). A reply also changes the root's reply count
  in the conversation, which reports its usual `Timeline` kind.
- `Session.focus_thread(conversation, root, at_bottom)`: with `at_bottom` the
  thread is read up to its newest held reply, once per newest reply: the
  conversation's thread mentions drop and the provider is told (`Input::ThreadSeen`,
  `MarkThreadRead`). With `false` nothing is marked, locally or at the
  provider: the session sets `WorkspaceState::thread_reads_by_focus`, so
  opening a thread or landing its page marks nothing (the desktop keeps its
  mark at open). A paused session marks nothing; `resume` applies the focus. `blur` ends the thread focus as well as the timeline's.
- Composer: see `ComposerView.also_send_label` and the thread placeholder
  above. Strings: `mobile-thread-title`, `mobile-thread-placeholder`,
  `mobile-thread-also-send`.

### Thread screen (iOS)

`ThreadModel` (shaped like `ConversationModel`, sharing `ScrollState` with it)
and `ThreadScreen`. Opened by a tap on a message's thread summary (the row is one
accessibility element, so VoiceOver reaches the thread through an accessibility
action named by the core's text) or by
`TapAction::OpenThread`; both go through `RootView.follow`, which pushes the
conversation if it is not on the stack, replaces any thread of the session
already there, and pushes `Route.thread`. A link to a reply of the thread
already on top calls `ThreadModel.jump(to:)` (`open_thread` with the reply,
then `close_thread`, so the viewer count holds); a new thread takes the reply
with its own `open_thread`.

- `begin` (after `on_ready`): `open_thread(conversation, root, reply)`, then
  `focus_thread(.., false)` always, then the composer and the first `thread`
  pull, off the main thread. `thread_affected` decides each later pull;
  `refresh_at` is one `OneShotTimer`, cancelled on pause.
- The tracker reports the bottom marker to `focus_thread(at_bottom)` only when
  it changes; the background is the session's `pause`, which marks nothing.
  Marker reports are gated: they are ignored until the first published view
  whose top is not `Loading` and, when the thread opened at a reply (or
  `jump(to:)` moved it), until `scrollStep` returned `.jump` for that reply's
  `scroll_to`. A non-loading view with no unhandled `scroll_to` (the core never
  found the reply) opens the gate too, so it never stays shut. A `jump(to:)`
  on an open thread closes the gate again; an unrelated publish without a
  target before the core answers can open it early. The screen re-keys its
  marker when the gate opens (`markerEpoch`), so a marker already on screen
  reports its real state.
- The thread list has no bottom anchor: it starts at the root, and a growing
  composer can push the newest reply up; reading pauses until the person scrolls.
- `leave` (route popped, session ended) sends the one `close_thread`; a thread
  that never opened sends none.
- The screen: `heading` over `subtitle` in the navigation bar, the root row (without its thread summary), a rule carrying that summary ("3 replies"), the top edge
  (`Loading` with its text, `Failed` with the core's retry button calling
  `retry_thread`, id `mobile-thread-retry`), the replies as the timeline's
  `ItemView`, the bottom marker, and the composer (`ComposerRequest.thread`).
  `ComposerView.also_send_label` becomes a switch (id `mobile-thread-also-send`)
  whose state goes to `send(..., broadcast)` and resets after a send.
  No reply paging.

### Thread (Android)

`ThreadController` and `ThreadScreen` show one open thread over Home's session. Home
opens the new controller before leaving the old one (a link to the open thread keeps
its viewers above zero) and the leave does not blur, so the new thread keeps the
focus. The thread opens with `focus_thread(false)`; position reports reach the core
only once the first page has landed and a requested jump to a reply has been scrolled
to (or the page has no row for it; a failed page keeps waiting), so nothing is marked
read early. A cancelled scroll still releases the jump. The conversation stays
composed, hidden, under the thread so Back finds its scroll position; it reports
nothing meanwhile, and Back calls `refocus` on it. `ScrollPlan` picks one scroll per
update: the core's jump wins over following the newest reply.

## Profiles

The shared core of a person's profile. A person is named by
their user id.

- `Session.open_profile(user)` and `Session.close_profile(user)`: one viewer per
  open, one release per close (a close without an open is ignored; `end` releases
  all). The core holds one open profile, so the latest one still viewed is the
  core's `open_profile`, and only that person has presence watched.
- `Session.profile(ProfileRequest { user, now, tz })` returns `ProfileView { top,
  name, secondary_name, title, pronouns, avatar, presence, status,
  local_time_label, in_live_call_label, fields, is_own, can_message,
  deactivated_label, message_label, message_error, message_pending,
  message_busy_label, dm_conversation, accessibility_label, refresh_at }`. `accessibility_label` is one
  phrase: name, secondary name, title, pronouns, presence, status. `message_label` is the "Message" button's text and `message_busy_label` what a screen reader hears for its spinner while `message_pending`. `ProfileRequest.tz` is the viewer's zone (the local time
  shows only when the person's differs). `secondary_name` is the real name when
  it differs from the shown `name`. `top` is `Loading` until
  the profile lands, `Failed { line, retry_label }` (draw a retry button labelled `retry_label` calling
  `Session.retry_profile`, which takes effect once the provider is connected
  again) when the load failed, else `Loaded`. `avatar` is the
  initials only.
- `presence` is a `PresenceView { kind, label }`, first match wins: `Offline` for
  a deactivated account (it wins over everything), then `Dnd`, then `Unknown`
  when the provider has not said, else `Active` or `Away`.
- `status` is `Some` only while it is visible (not expired); `until_label` is
  "Until ...". `local_time_label` is `None` when the person's offset equals the
  request's `tz` or their zone is unknown (text from `domain::local_time_line`,
  shared with the desktop panel; its ids live in the core i18n catalog).
- `fields` are `ProfileFieldView { label, value }` with `value` as tappable
  `TextRun`s.
- `refresh_at` is the earliest of the next local-time minute, the status expiry,
  the next local midnight while the status end shows its date (it then reads
  time-only) and the next do-not-disturb change.
- `Session.message_person(user)` returns `MessageOutcome`: `Open { conversation }`
  when a direct message exists (a closed one is reopened first), `Pending` while
  one is opened (the answer reports `Conversations`; if the provider fails it
  reports `Profile` and `message_error` is set until the next call, which
  clears it whatever it answers; it is also hidden once the direct message
  exists). Before `Pending` returns, `message_pending` is true (and an older
  `message_error` is hidden); it clears when the direct message exists, the
  error lands, the provider stops, or the app closes the profile or shows
  another one (the close or open call ends it before it returns), and every
  flip reports `Profile`. An ask for a person whose direct message is already
  being opened waits for that call instead of starting another. While the
  provider is not connected the call is `Rejected` (not ready). Apps draw their wait from it alone, `Rejected { text }` when not ready, for the own user, for a
  deactivated person with no direct message (`can_message` is false and
  `deactivated_label` is set; with one, `Open` as on the desktop) or when the
  provider cannot open one.
- A profile load dropped because the provider went away settles as failed, so
  `Failed` with a retry shows instead of loading forever.
- `profile_affected(kinds, user)` is true for that user's `Profile` kind and for
  `Members`, `Presence` and `Conversations`.
- Strings: `mobile-profile-*`.

## Cross-workspace links (Android)

A tap that opens a conversation, a thread or a person in another saved workspace
(`TapAction` naming a workspace other than the shown one) switches to it. The
controller looks the key up with `Workspaces.entry(key)` (memory only, called on the
bridge thread after `tap`); `null` does nothing. Otherwise `HomeCoordinator.follow`
switches the way the picker does and keeps that one action as its pending action; it
is applied once the new session has reported ready, is bound and has loaded its
first sidebar (so the conversation has its title; never before `on_ready`). A newer link
replaces it. A switch elsewhere, `end`, a failure (including a session that cannot
open, so a later Try again applies nothing) or the user selecting or opening anything in
the new workspace first drops it. An expired workspace lands on Home's expired notice
(Sign in again) and the action is dropped. A paused session still applies it. An
unknown conversation id still opens (the core's `OpenConversation` stands). Back does
not return to the previous workspace. No timer and no queue: one optional value.

## Profile (Android)

`ProfileController` (`conversation/`) and `ProfileScreen` show one profile over
the conversation or thread it was opened from; `HomeController.profile` holds
it and `TapAction.ShowPerson` for the open workspace opens it over the conversation
or thread (a profile opened from a profile replaces it, no stack). Back returns to
the conversation or thread underneath, keeping its scroll. The layers under stay
composed in one `Box` (one call site, so scroll state survives), covered: the
profile swallows every touch, and each layer under is told `focus(false)` /
`focus_thread(false)` on open (never `blur`) and re-sends its kept position on close. Each open calls `open_profile` and each
leave `close_profile` (a same-person reopen opens the new one first). It pulls
`profile(ProfileRequest)` on `ChangeKind` batches where `profile_affected` is
true and at `refresh_at` (one one-shot, dropped by a pause; no polling). Failed
shows the core's line with Retry (`retry_profile`, the core's `retry_label`). Message
(`message_label`) is disabled from the tap itself; `Open` closes the profile (and
thread) and shows the conversation; `Pending` shows a spinner (`message_busy_label`)
driven by `message_pending` until a profile view carries `dm_conversation` (go there);
the core's `message_error` is hidden meanwhile; `Rejected` shows its text. Presence is a shape plus the core's label.

### Profile screen (iOS)

`ProfileModel` (shaped like `ThreadModel`) and `ProfileScreen`. Opened by
`TapAction::ShowPerson`, through `RootView.follow`: the session is pushed if it
is not on the stack, a profile of the session already on top is replaced (a
profile of the same person is kept as it is), and `Route.profile` is pushed;
a link to a conversation drops the session's profiles as it does its threads.

- `begin` (after `on_ready`): `open_profile(user)` and the first `profile`
  pull, off the main thread. `profile_affected` decides each later pull;
  `refresh_at` is one `OneShotTimer`, cancelled on pause.
- `SessionModel.profile(user:)` hands back the model on screen for the same
  person, so a repeat tap never opens a second viewer. `leave` (route popped,
  session ended) sends the one `close_profile`; a profile that never opened
  sends none, and a profile never blurs the session's conversation.
- `retry()` calls `retry_profile` (the core's button, id `mobile-profile-retry`,
  from `ProfileTop::Failed { retry_label }`).
- `message()` calls `message_person`: `Open` navigates like a link to the
  conversation; `Pending` is remembered by this screen (`awaitingDM`) and the
  first view that carries `dm_conversation` navigates (a direct message that
  appears without this screen asking opens nothing); a view that shows
  `!message_pending` and no `dm_conversation` ends the wait; `Rejected { text }`
  shows its text inline until the next try. The button (id
  `mobile-profile-message`, text `message_label`) is hidden for the own profile
  and disabled when `can_message` is false or this screen is opening or
  `message_pending` is true; then a spinner (labelled `message_busy_label`)
  shows beside the label. A
  `message_error` or a `Rejected` text is announced to VoiceOver.
- The screen draws only what the core carries: avatar initials, `name`,
  `secondary_name`, `title`, `pronouns`, the presence as a shape and its label
  (never colour alone), `status` with `until_label`, `local_time_label`,
  `in_live_call_label`, `deactivated_label`, and the `fields` as tappable runs
  through the same `Workspaces.tap` path as messages. The header is one
  accessibility element read with `accessibility_label` (the presence and
  status rows inside it are hidden from VoiceOver as duplicates); each field is
  one element (label and value) with the links as custom actions. At
  accessibility text sizes the header stacks vertically.
- `-ParlaStartRoute profile` (debug) opens the demo workspace's first person.

## Sign-in bridge

`ParlaCore::sign_in(host, keychain, web_view = false)` returns a `SignInService` that drives the
registered providers' `sign_in::SignIn` impls with real stores. The apps only
render and forward input: no URL building, token parsing, validation or retry.

- The app implements two foreign traits: `PlatformHost.open_url(url)` (fire and
  forget) and `PlatformKeychain` (`read`, `write`, `delete` per url; failures are
  `KeychainFailure` `Locked`, `Denied`, `Damaged` or `Failed`). `Damaged` is
  only for an entry that can never be read again (corrupt bytes, a lost key):
  signing in again may replace it, and never one that failed in another way.
  Slack credentials and the
  native secrets live in that keychain; accounts are `<data_dir>/accounts.json`
  and `<data_dir>/native_accounts.json`, as on the desktop. The bridge wraps
  the keychain once (`KeychainAdapter`, a `sign_in::ImmediateKeychain`) and
  hands it to the shared `slack_auth::KeychainStore` and `native::KeychainSecrets`,
  so entries and errors match the desktop's. The generic fallback texts
  ("Sign-in was interrupted.", "The session has expired.") are core `i18n`
  ids (`signin-error-interrupted`, `signin-error-expired`,
  `signin-error-no-workspace`, `signin-error-unavailable`).
- `ParlaCore::sign_in` returns a `Result` (Kotlin: throws `ParlaException.Io`
  when the bridge thread cannot be spawned). `SignInService.start(provider_id,
  option_id)` gives a `SignInSession`; an unknown id is
  `ParlaError.InvalidInput` and a dead bridge (a panic outside a run) is
  `ParlaError.Io`. `SignInService.error_text(error)` turns any `ParlaError` the
  sign-in calls throw into a line in the core's current language: `InvalidInput`
  is "This way of signing in is not available." (`signin-error-unavailable`),
  every other error is "Sign-in was interrupted." It reads the shared locale
  directly, so it works even when the bridge is dead.
- `PlatformKeychain` contract: `write` is an upsert (a second write for the same
  url replaces the entry, never duplicates it); `delete` of a missing entry is
  `Ok`; `read` of a missing entry is `None`. Secrets cross the boundary as
  bytes; the core zeroizes its copies, and `KeychainEntry`'s `Debug` redacts
  the secret.
- `SignInService.options(provider_id)` lists the provider's sign-in options as
  `SignInChoice(id, label, web)`, in the provider's order (the first is the
  default), labelled in the core's current language (call it again after `set_locale`).
  Pass an `id` to `start`. An unknown provider or a dead bridge gives an empty
  list. `web` marks an option that needs a web view: it is listed only when
  the app passed `web_view = true` to `sign_in`, and it starts with `start_web`
  (see "Web sign-in"), never `start`.
- `SignInSession.form()` returns the option's fields (each `SignInFormField(id,
  label, kind)`; `kind` is `Text`, `Url`, `Email` or `Secret` and picks the
  keyboard, only `Secret` is masked), help, steps, warning,
  guide url and copy text in the core's current language; call it again after
  `set_locale`. The button and screen labels the desktop shares (`sign-in-title`,
  `sign-in-waiting`, `sign-in-cancel`, `sign-in-copy`, `sign-in-submit`,
  `sign-in-guide`) are core `i18n` ids, read with `localize(id, args)`.
  `field_status(field_id, value)` gives a "looks right" line or
  nothing (both are empty if the bridge is dead).
- `SignInSession.run(values, listener)` returns at once. The `SignInListener`
  gets `on_progress` lines, then exactly one of `on_done(candidates)`,
  `on_switch(option_id, reason)`, `on_failed(text)` or `on_pick(picker)` (see
  "Workspace picker" below). `on_confirm_host` may come before that (next
  item). `run` on a session
  silences its live run (the old listener hears nothing more) and starts a new
  one.
- `on_confirm_host(HostConfirmView(typed, host))`: the sign-in page is on another
  host than the typed address. The provider compares them; the app decides
  nothing. No browser has opened and the run waits. The app names `host` whole
  and offers Continue and Cancel. Continue calls `accept_host(host)`, which goes
  on only when the run waits on exactly that host (a late or repeated tap does
  nothing), and only then does `open_url` fire. Cancel, leaving the screen, a new
  `run` or dropping the service ends the run with nothing opened. The texts are
  the ids `mobile-signin-other-host`, `-label` (one spoken line) and `-hint`,
  `mobile-continue` and `sign-in-cancel`. On both apps the question replaces the
  form until it is answered, and Cancel brings the form back with the typed
  values (iOS phase `confirming`, Android phase `CONFIRMING`).
- `cancel()` is a guarantee: once it returns, no callback of that run is
  running or will start. It takes the run's lock, so it waits for a callback in
  flight, except when called from inside a callback on the bridge thread, where
  it only sets the flag. Cancel after the run ended is a no-op.
- `take_refreshed()`: the workspaces (`<provider>/<id>`) a cancelled run had
  already saved, each returned once and complete once `cancel()` returned. No
  callback names them, so the app asks after `cancel()` and restarts them
  (Android does). A save still running at the cancel does not count: the provider
  stores nothing, or puts the old sign-in back.
- Re-entry: a listener callback or `PlatformHost.open_url` may call `start`,
  `form`, `field_status`, `run`, `accept_host` and `cancel`. Calls made on the bridge thread
  are handled inline, so they never wait on their own thread.
- Panics are contained. A panicking run ends with exactly one
  `on_failed("Sign-in was interrupted.")` and its slot is freed; a panicking
  listener is not retried. The bridge thread survives both.
- Callbacks arrive on a bridge thread, never the main thread (except the
  `on_failed` of a refused second `run`, which arrives on the thread that
  called `run`), so the app hops to main.
- Android glue (`apps/android/.../signin/`): `CustomTabHost` is the
  `PlatformHost` (a Chrome Custom Tab, posted to main). `KeystoreKeychain` is
  the `PlatformKeychain`: one AES-GCM sealed file per url (account plus secret)
  in the app's private files, the key in the Android Keystore
  (`parla_signin_v1`). An entry that key cannot open is `Damaged`.
  `SignInController` keeps one session, hops callbacks to
  main and maps them to `SignInState` (a failed `start` shows
  `SignInService.error_text`); `SignInScreen` only renders it: the keyboard and
  masking come from `SignInFormField.kind`, the steps are a static numbered list
  and only the latest `on_progress` line is shown, and the title and button
  labels are the core `sign-in-*` ids.
- Android web sign-in (`WebSignInHost`, an `android.webkit.WebView`): offered
  only when `WebViewFeature` supports `DOCUMENT_START_SCRIPT` and
  `WEB_MESSAGE_LISTENER` (`sign_in(.., web_view = supported)`); the controller
  does not filter the choices, the core does. The controller calls
  `startWeb` instead of `start` for a `web` choice, off the main thread, then
  binds the session on main, which builds the view from `web_setup()` (it
  ignores `webkit_bridge_script`). A web session runs once: when
  `can_run()` is false (after a failure or cancel) Retry opens a new session
  and runs it. Every `SignInWebView` call is posted to main and skipped after
  `done()`; `done()` (idempotent) removes and destroys the view and clears
  `CookieManager`, `WebStorage`, `WebViewDatabase` (http auth, form data), the
  view's cache and its history, but only when this host was bound (a late
  teardown of a superseded session must not wipe a live one). The same data is
  cleared before the view is built, which also covers a process that died
  mid sign-in. `eval` passes the raw `evaluateJavascript` result through. `cookies`
  reads `CookieManager.getCookie` (HTTP-only included) for each URL of
  `done.urls()` and resolves `resolve_headers`; the core parses the headers
  (the app keeps no visited set and no cookie parser). The view
  sits in a full-screen overlay with a close bar while `set_visible(true)`;
  hidden it stays attached at full size, `View.INVISIBLE` and drawn under the
  form so it takes no taps (the "waiting" line shows). An invisible view
  reports a hidden page: `requestAnimationFrame` stops and timers are
  throttled, so it does not behave exactly as when shown. The visible overlay
  pads for the system bars and the keyboard. Close and
  system Back call `web_closed()`. `onCreateWindow`
  (`javaScriptCanOpenWindowsAutomatically` is off) hands the page a throwaway
  view with network loads blocked, which only records the target URL (a probe
  that never navigates is destroyed at the next window or at `done()`), then
  `new_window(url, isUserGesture)` decides whether the main view loads it; the
  core ignores non-gesture opens and `about:` URLs. The view is built over a `MutableContextWrapper`: the screen
  attaches the Activity while the overlay is composed and resets it to the
  application context when it leaves (and `done()` does too), and `dispose()`
  destroys the view, so no Activity outlives a configuration change.
- Each service owns one bridge thread (a current-thread runtime and a
  `LocalSet`, because the sign-ins are `!Send`) and a small multi-thread runtime
  for network work. Dropping the service ends them and any run still live ends
  with no callback.
- `on_done(candidates)` carries only verified (`ready`) candidates; a run that
  verified none (made-up pasted values) ends in `on_failed("No workspace could
  be verified.")`, never in `on_done`. `Restart(candidates)` ends the run the
  same way (the saved workspaces). A `Pick` result ends the run with
  `on_pick(picker)`: the app gets a `WorkspacePicker` (next section).

## Web sign-in

A provider can offer an option that signs in inside the app (a web view the
app owns). The core owns the whole flow (navigation policy, scripts, the
cookie read, the capture); the app only builds the view and forwards its
events.

Call order:

1. `ParlaCore::sign_in(host, keychain, web_view)`: pass
   `web_view = <this platform's WebView supports what the host needs>` (for
   Android: `WebViewFeature.WEB_MESSAGE_LISTENER` and
   `DOCUMENT_START_SCRIPT`). Without `true` the core never lists web options.
2. `SignInService.options(provider_id)`: the web option has `web = true`. The
   app does not filter the list itself: the core omits web choices when it was
   built without `web_view`.
3. `SignInService.start_web(provider_id, option_id, web)` with the app's
   `SignInWebView` (`load`, `eval`, `cookies`, `set_visible`, `done`). A web
   option passed to `start`, or a plain option to `start_web`, is
   `ParlaError.InvalidInput`. `form()` of a web option has no fields or steps.
4. `SignInSession.web_setup()`, read before the view exists: `user_agent`,
   `init_scripts`, `message_handler` (`ipc`), `ephemeral`,
   `allowed_message_origins` and `webkit_bridge_script`.
5. Build the view, wire its navigation events to the session (`should_load`,
   `new_window`, `page_loaded`, `script_message`, `web_closed`), then call
   `run({}, listener)`. While the view is hidden the app shows the core
   `sign-in-waiting` line; the run ends as any other (`on_done`, `on_switch`,
   `on_failed`).

`SignInService.start` and `start_web` block on round trips to the bridge
thread: call them off the main thread.

A web session runs once: a second `run` on it fails with `on_failed`
("interrupted", in the core's language) and the first run goes on untouched.
`SignInSession.can_run()` says whether `run` can still start the session: it is
`false` once the run was taken or the session was torn down (and always `true`
for a plain session). When it is `false` the app opens a new session
(`start_web`) instead of reusing the old one.

The generated `WebCookie` and `CookieHeader` types (Kotlin `toString`, Swift
`description`) include the cookie values (a `CookieHeader`'s header holds
them): the app must never log, print or interpolate either.

Threading: every app-to-core call (`should_load`, `new_window`, `page_loaded`,
`script_message`, `web_closed`) may come on the main thread and never blocks;
`should_load` answers from state the core already holds. The core calls
`SignInWebView` from its bridge thread (or from whichever thread drops the last
reference to the session) and expects each call to return at once: post to the
main thread. The completions (`EvalResult`, `CookiesResult`) may be resolved on
any thread, once; a completion dropped unresolved fails the script or keeps the
previous cookie snapshot. A script that is not resolved within 10 seconds fails
with "script timed out". A cookie read that fails or takes more than 5 seconds
is retried once before the page URL is reported to the run; if both fail the
previous snapshot stays.

`done()` may be called on any thread: synchronously inside `cancel()`, from the
bridge thread when the run ends, or when the last reference to the session (or
the service) drops. The app must not block in it and must not call back into
the core expecting a lock to be free: post the teardown to the main thread.

Eval contract: the app returns JSON text. `eval(script, done)` gets a script the
app runs in the top frame (the core does not wrap it), and resolves
`EvalResult.resolve_json(raw)` with the JSON text of the script's result
(`None`, or the text `null`, for no value). iOS wraps the script in
`JSON.stringify(...)` itself (`callAsyncJavaScript` and `evaluateJavaScript`
return native values) and passes the string it gets. Android passes the raw
result of `WebView.evaluateJavascript` through unwrapped: it already is JSON
text (a string result arrives quoted, no value as `null`). The scripts the
provider evaluates return strings, so `"abc"` is read as `abc` and anything
else as no value. Cookie reads include HTTP-only cookies, and the core takes a
snapshot at each page URL before it reports that URL to the run.

Teardown: the core calls `SignInWebView.done()` once, on success, failure,
`cancel()`, `web_closed()` or when the session drops (a dropped web session
stops its run without callbacks and tears the view down, so the app need not
keep the session alive for the view's sake, but must keep it for as long as
the sign-in should run). The core treats `done` as final: later events are
ignored (`should_load` answers false) and late completions are dropped. `done`
is still idempotent in the app. When the user closes the view, call
`web_closed()` to end the run as a failure with the provider's "closed" text,
or `cancel()` to end it silently. After teardown `web_closed()` is a no-op.

Navigation events:

- `should_load(url, is_main_frame)` is called for every navigation the page or
  the user starts, with the real frame flag (iOS:
  `navigationAction.targetFrame?.isMainFrame`; Android:
  `request.isForMainFrame`); both arguments are required. Load only when it
  returns true. The app does not filter subframes: the core answers true for a
  subframe navigation (a third-party iframe) without asking the policy, so it
  is neither reported to the capture (each report costs a cookie read) nor
  opened in the browser after sign-in. A URL the core asks the view to load itself
  (`SignInWebView.load`, and the URL of a `new_window` that returned true) is
  already vetted: on Android `loadUrl` bypasses `shouldOverrideUrlLoading`, so
  nothing is checked twice, and on iOS such a load does reach the delegate and
  is simply allowed again. The core never depends on that echo.
- `new_window(url, user_gesture)` returns a bool: true means "load this URL in
  the current view now" (the app calls its own load, as for any navigation; the
  view never opens a second window). Pass the platform's real gesture flag
  (Android: `onCreateWindow`'s `isUserGesture`, with
  `javaScriptCanOpenWindowsAutomatically = false` as well; iOS:
  `WKUIDelegate` has no gesture flag, so the app passes `user_gesture = true`
  and keeps `javaScriptCanOpenWindowsAutomatically = false`, which makes
  WebKit block opens the page starts without a gesture); both arguments are
  required. The core returns false, and opens nothing, for an open without a
  gesture and for an empty or `about:` URL (`about:blank`, `about:srcdoc`,
  `about:blank#blocked`, any case), so the app keeps no such rule. Any other verdict (open in the browser, hand off, ignore) is handled
  inside the core and returns false.
- `page_loaded(url)` after a page finished; only `https` URLs matter, the core
  ignores the rest (`about:` URLs, `data:`). The core remembers the origin of
  each https page, plus the `allowed_message_origins`, per session: at most 32
  distinct origins, keyed by origin (never by full URL), first seen first;
  origins past the cap are not tracked. The app keeps no visited set.
- `script_message(frame_url, body)`: pass the URL of the frame that posted.
  Prefer `frameInfo.securityOrigin` on iOS (scheme, host and port of the frame
  that posted; it cannot be changed by the page) over `frameInfo.request.url`.
  The core drops messages whose frame origin is outside
  `allowed_message_origins`.

Init scripts:

- iOS: every `WKUserScript` at document start with `forMainFrameOnly: false`,
  so they run in all frames (main and subframes) before the page's own scripts.
- Android: `WebViewCompat.addDocumentStartJavaScript(view, script,
  allowed_message_origins)` runs them at document start in every frame whose
  origin is allowed (not in frames of other origins). The same origin list goes
  to `addWebMessageListener`.

Android deviations from the contract:

- POST main-frame navigations (a form submit) do not reach
  `shouldOverrideUrlLoading` (the platform gives it GET navigations only), so
  `should_load` is not asked for them.
- `CookieManager` reads cookies per URL, not as a whole store. In
  `SignInWebView.cookies(done)` the app asks `done.urls()` (the origins the
  core tracks, see `page_loaded`), reads `CookieManager.getCookie(url)` for
  each (an empty header when none) and resolves
  `done.resolve_headers([CookieHeader(url, header)])`. The core parses the
  `a=b; c=d` headers (split on `;`, trim, split at the first `=`, drop empty
  names, first cookie of a (host, name) wins, domain = the URL host, name and value trimmed)
  and wipes the header buffers. These are the cookies whose path is `/` (or a
  parent path of it) for that origin. iOS, whose store returns whole cookies,
  keeps `done.resolve(cookies)`.
- Init scripts are added only for `allowed_message_origins`, as in "Init
  scripts" above, not for every frame. `webkit_bridge_script` is for WKWebView
  only: `addWebMessageListener` injects the `ipc` object itself, so Android
  does not add it.
- Failures: `EvalResult.fail(reason)` and `CookiesResult.fail(reason)` take a
  `WebFailure` (`NoView`, `Script`, `Store`, `Closed`), never free text.

Platform glue:

- iOS: a non-persistent `WKWebsiteDataStore`; `customUserAgent` from
  `user_agent`; `webkit_bridge_script` (the core's shim: it defines
  `window[message_handler].postMessage(b)` as
  `webkit.messageHandlers[message_handler].postMessage(b)`, the name
  JSON-encoded) followed by the init scripts, all `WKUserScript`s;
  the `WKScriptMessage` `frameInfo` gives the frame for `script_message`.
- Android: `WebViewCompat.addWebMessageListener(view, "ipc",
  allowed_message_origins, ...)` (its `sourceOrigin`/`isMainFrame` give the
  frame; pass the page URL of the frame when known, else the origin) and
  `addDocumentStartJavaScript` as above; `settings.userAgentString` from
  `user_agent`; `CookieManager` cleared before the sign-in and after it ends
  (success, failure, cancel).
- Secrets: cookie values, script results, page messages and URLs (a one-time
  login link passes through them) are never logged by the core and must not be
  logged by the apps.

A provider that lists several workspaces after sign-in ends the web run with
`on_pick(picker)`. The picker owns the web view from then on: the core hides it
before `on_pick` (the adder may show it again for a row that needs the user),
and it is released (`SignInWebView.done`) when the picker ends (`on_done`,
`on_failed`, `cancel`, or the user closing the view, which fails the picker).
`SignInSession.cancel()` or dropping the session after `on_pick` no longer tears
the view down.

The view's events exist only on `SignInSession` (`should_load`, `page_loaded`,
`script_message`, `new_window`, `web_closed`). Until the picker ends the app
keeps the `SignInService` and the `SignInSession` alive and keeps routing those
events through the session; the picker needs them for the cookie snapshot and
for noticing that the view closed. If the bridge ends first (the service was
dropped), the picker ends with one `on_failed("Sign-in was interrupted.")`.

## Workspace picker

`SignInListener.on_pick(picker: WorkspacePicker)` is a terminal callback like
`on_done`: the run is over and the app shows a list. All the logic (selection,
rules, text) is in the core; the app renders rows and forwards taps.

- `rows()`, `can_confirm()`, `can_skip()`, `confirm_label()`, `cancel_label()`,
  `skip_label()`, `refreshed()`: current state, readable from any thread. The
  app shows the skip button only while `can_skip()` is true (read it again
  after every `on_rows`); it never derives that from the rows. Text
  comes from core `i18n` ids in the session language at call time.
  `WorkspaceRowView` has `id`, `name`, `domain`, `initials`, `badges` (SSO, 2FA,
  signed out), `status` (nullable line, "Updated", "Signing in", "Already
  added", ...), `status_is_error`, `selected`, `enabled` and
  `add_state` (`AddStateView`).
- `start(listener: PickerListener)` begins the picker (refreshes the saved
  workspaces, reports rows). `PickerListener.on_rows(rows, can_confirm)` fires
  on `start()`, after every `toggle`, and whenever the adder or a refresh
  changes a row (progress, "Updated", failures); `can_confirm` is the state to
  enable the button with. Then exactly one terminal:
  `on_done(added: List<CandidateView>, refreshed: List<String>)` or
  `on_failed(text)` (nothing added, or the add itself failed). Nothing fires
  after `cancel()`.
- `toggle(id)` ticks or unticks a row (added or locked rows ignore it).
  `confirm()` adds the ticked rows; once an add left failed rows in view it
  closes with `on_done` (the button reads "Close"). `confirm()`, `toggle()` and
  `cancel()` never block.
- `skip()` gives up the one row that waits for the user (needs sign-in); the add
  run goes on and ends normally with what was added. `cancel()` aborts the
  whole picker with no further callback; workspaces already refreshed stay
  saved and the app learns their keys from `refreshed()`, which is complete once
  `cancel()` returned. A save still running then does not count: the provider
  stores nothing, or puts the old sign-in back. `cancel()` is idempotent, also
  after `confirm()` and after the terminal callback. Dropping the picker cancels
  it.
- Threading is as for `SignInSession`: callbacks arrive on the bridge thread
  (never inline in the app's own call). A callback may call `toggle`,
  `confirm`, `skip` and `cancel` (a command issued from inside a callback runs
  right after it returns; `cancel()` silences at once). The picker lets go of
  the app's listener after the terminal callback and after `cancel()`, so a
  listener that owns the picker is no cycle. A panic in the provider's add ends
  the picker with `on_failed` (the interrupted text).

## Workspace sessions

`ParlaCore.workspaces(keychain)` returns `Workspaces`, the saved workspaces of
the wired providers and their sessions (`Io` if its thread cannot start). Keep
one for the app's lifetime. The Rust side is `crates/mobile/ffi/src/session.rs`;
it names no provider (the registry in `src/providers.rs` hands over neutral
`ProviderFactory` objects). This slice keeps the workspace in memory; the
encrypted store and the sidebar snapshot come later.

- `Workspaces.list()` gives `WorkspaceEntry { key, provider, name, org,
  initials, status }`. `status` is `Expired` when the credential is missing or
  the session expired in this process, else `Ready`. It reads account files:
  call it off the main thread.
- `Workspaces.entry(key)` is the same `WorkspaceEntry` from the snapshot
  below, synchronously (memory only, main thread allowed), so an app can switch
  to a saved workspace without an async `list()`. `None` for a key the snapshot
  does not hold (not saved, or no `list()` or `open()` yet).
- The core keeps a snapshot of the saved workspaces (key, entry and the web
  origin of the saved account, `ProviderFactory::account_web_origin`): each
  `list()` replaces it wholesale and `open(key)` updates that key's row. It is
  bounded by the saved accounts, refreshed by no timer, and is what `tap` and
  `open_link` match links against, so call `list()` once at launch. It
  refreshes on `list()` and `open()` only: a workspace added, removed or
  expired elsewhere is seen at the next `list()`, and `entry(key)` keeps the
  row (status included) the last of those saw. A saved origin matches with its host in any case and a trailing
  slash (the link's team is compared as written); when two saved workspaces share an origin,
  the first in `list()` order answers (a running workspace's own origin wins
  over any saved one).
- `Workspaces.launch_key()` is the workspace to open at launch: the one kept by
  `prefer` while it is saved and signed in, else the one whose session was ready
  last while it is still saved, else the first saved one
  (`domain::launch_key`, the rule desktop uses; no "first ready"), or `None`
  without saved workspaces. The core records the key itself, in
  `last_workspace` in the data directory, the first time a `Session` reaches
  `on_ready`; a failed open is never recorded and apps call nothing to
  record. It survives restarts. It reads account files: call it off the main
  thread.
- `Workspaces.prefer(key)` keeps the workspace just added, in
  `preferred_workspace` in the data directory (the key only, never a token),
  until a `Session` of it reaches `on_ready`, or it is removed or signed out,
  or the person chooses something else: `FirstSyncList.skip` of that key, or
  `Workspaces.chose(key)` with another one (Android's switcher and links, iOS
  links). Both apps call `prefer` after a sign-in. `FirstSyncList` also drops
  it when that list finishes with a workspace ready and the preferred one
  failed in it; another session becoming ready does not.
- `Workspaces.open(key, listener)` returns a `Session` at once. `InvalidInput`
  for a malformed, unknown or unsaved key. Opening a key again silences the
  session that was open for it. `error_text(e)` is the line for a failed call.
- `Session`: `key()`, `first_sync()` (the screen as it stands), `retry()` (a
  failed start), `pause()` (background: the provider is suspended, which
  drops its realtime connection where it has one, and its state is kept; no
  callback until `resume()`), `resume()` (foreground: the provider reconnects
  and the state catches up through the reconnect path, with no new bootstrap;
  a failed start is retried from scratch) and `end()` (idempotent; named `end` because the Kotlin bindings already give every object `close()`; no callback arrives once
  it returns; dropping the session closes it).
- `SessionListener` callbacks always run on the bridge thread, never inline in
  a call, so a call made from a callback does not deadlock. `on_first_sync`
  while syncing, `on_ready` exactly once, `on_failed(SessionFailure { text,
  expired, can_retry })` (not terminal; `expired` means sign in again),
  `on_changed(kinds)` once per batch of realtime events with each
  `ChangeKind` (`Conversations`, `Members`, `Connection`, `Session`, `Sidebar`,
  `Presence`, `SidebarSettings`, `Timeline { conversation }`) once and no data:
  pull what the screen shows. `ChangeKind` is a data enum, so Swift gets
  `.timeline(conversation:)` and Kotlin a sealed class (`ChangeKind.Sidebar`,
  `ChangeKind.Timeline(conversation)`; the constants are no longer upper case).
  `timeline_affected(kinds, conversation)` says whether a batch changed that
  conversation's timeline, as `sidebar_affected` does for the sidebar (it is
  also true for `Members`, which carries the author names). `Sidebar` is a
  notification level or mute, or a live call, changing; `Presence` is someone
  becoming active or away. Stars arrive as `Conversations`, names as `Members`.
- `Session.sidebar(request)` returns the sidebar, built only from
  `domain::sidebar::sections`, so Swift and Kotlin apply no rules. The app
  keeps five view choices in `SidebarRequest { selected, pinned,
  dms_expanded, collapsed, now }` (`collapsed` is a list of `SidebarSectionKey`:
  `Starred`, `Unreads`, `Custom { id }`, `Channels`, `DirectMessages`; the
  core ignores `Unreads` there). The answer is `SidebarView { sections, next_expiry }`;
  each `SidebarSectionView { key, title, collapsed, collapsible, rows, more }`
  has its title already localised (or the user's own name for a custom
  section) and `more: Option<SidebarShowMore { hidden, expanded, label }>`
  for the capped direct-messages section (`label` is "Show more (3)" or
  "Show fewer"). Each `SidebarRowView { key, id, label, kind, unread, mentions,
  muted, level, presence, members, live_call, external, peer, status, accessibility_label, initials }` is ready to
  draw: `label` is localised (a person nobody could name reads as
  "Unknown", never an id), `kind` is `Channel | PrivateChannel | Direct |
  Group`, `level` is `Default | All | Mentions | Nothing`, `presence` is
  `Active | Away` for a direct message whose peer is watched, `live_call` is
  the people in a live call and `peer` is the direct message's user id.
  `status` is the peer's custom status as `Option<SidebarStatus { glyph,
  text, label }>`, from `domain::sidebar::StatusMark`: it is
  `None` without a unicode emoji or once the status ended at `now` (unix
  seconds, the request's `now`, or the system clock when it is `None`), so
  Swift and Kotlin never redo the emoji or expiry rule. `label` is the
  accessibility text. `initials` are a direct message peer's, for its avatar
  (empty for other kinds and unknown peers). `SidebarView.next_expiry` is the earliest end (unix
  seconds, `domain::sidebar::earliest_expiry` against the same `now`) among
  the statuses on show, `None` when none ends: the app waits once until then
  and pulls again, replacing that wait on every pull and dropping it while
  paused (iOS `SessionModel`); no repeating timer.
  `accessibility_label` is one localised phrase from the core (name, kind,
  then only what is true: unread, mentions, muted, presence, live call,
  shared, the status, a group's members): Swift and Kotlin read it as is.
  `Session.select(request, id)` returns the request after the user opens a
  conversation: `selected` is `id` and `pinned` is `id` when it was unread
  and not muted (so it stays in "Unreads" while open); opening the one
  already shown changes nothing. Keep the answer as the app's request (the
  rule is `domain::sidebar::select`, the desktop's too). `Session.next_unread(request)`, `Session.prev_unread(request)` and
  `Session.adjacent_conversation(request, forward)` return the id of the
  conversation to open from `request.selected`, over the rows `sidebar(request)`
  lists, or `None` when there is none to move to (the order is
  `domain::sidebar`'s, the desktop's too); call them off the main thread. The free function
  `sidebar_affected(kinds)` says whether an `on_changed` batch can change the
  sidebar (`Conversations`, `Members`, `Sidebar`, `Presence`): call it
  instead of copying the list.
  List identity uses `key` ("unreads/C2", "section:3/C2": the section plus
  the conversation), never `id`: a conversation can sit in two sections, so
  `id` repeats in one view. Counts (`mentions`, `members`, `live_call`,
  `hidden`) are signed 32-bit and saturate. `SidebarRequest` fields have
  defaults (none, false, empty), so a call may name only what it sets.
  `sidebar` holds the session's state lock while it builds the member index
  and sorts: call it off the main thread, as `list()` is called.
  `Session.watch_visible(conversation_ids)` is how the dots go live: pass the
  ids of every row on screen (the whole set each time; empty stops watching).
  The core turns them into people (`domain::direct_peers`: the peer of each
  direct message, never you; the desktop and web use the same function), runs
  `Input::WatchPresence` and tells the provider (`watch_presence`) only when
  the set changed and the provider has `presence_watch`; `on_changed(Presence)`
  follows as people go active or away. Calls are debounced like the desktop's
  (`domain::PRESENCE_DEBOUNCE`, 300 ms): each change of the set resets one
  one-shot timer on the session thread and the provider hears the set once it
  stops changing, so a scroll is one watch. No timer runs while nothing
  changes. It is a command to the session thread, so it never blocks: before
  the start finishes or while paused the latest set is held and applied (with
  no wait) once the start succeeds or on `resume()`; a pause drops a pending
  timer. Rows the core does not know yet are picked up when a batch of events
  changes conversations (the bridge does not load unknown conversations
  yet). Only `WatchPresence` is served from the reducer's provider calls for
  now; the
  other calls are still dropped.

  The bridge is the first host of `effects::Runner` (the desktop and web hosts
  have their own bookkeeping). The session keeps a `Runner` over an in-memory
  store that is never written (`Persist` is not served, so it stays empty),
  a `MarkReadQueue` that coalesces read markers per conversation, and an
  in-flight set polled by one more arm of the session loop (a `FuturesUnordered`,
  so there is no polling and no idle timer). Only history pages, older and
  newer pages, gap fills, read markers, sends and replies (`CallSend`,
  `CallReply`), typing (`SendTyping`) and the outbox retry (`RetryOutbox`: one
  one-shot sleep on the session loop, replaced by a newer effect, never
  repeating; it fires `Input::OutboxRetry`, so a send that failed on the
  network while online goes again without a resume) are run (a window pushed past its capacity
  comes back live through a newer fetch; `begin_effect` marks the fetches
  pending so a first page is never asked twice, and a failed older page lets
  load more ask again); every other effect is still dropped. The
  conversation calls are commands to the session thread and are ignored until
  `on_ready`:
  - `Session.open(conversation)` is `Input::Open`: it loads the first page,
    captures the New marker and marks the conversation read up to its latest
    known message whatever the focus (while paused, the request goes out on
    `resume`).
  - `Session.focus(conversation, at_bottom)` is `Input::Focus` with
    `window_active` true while resumed. Whether that marks the conversation
    read stays the core's rule (`unread::is_attentive`); a newest page that
    arrives under the focus is read too (`history_loaded` calls
    `maybe_mark_read`), so the app need not focus again.
    `Session.blur()` clears the focus.
  - `Session.load_older(conversation)` is `Input::LoadOlder`;
    `Session.retry_history(conversation)` is `Input::RetryHistory` after a
    failed first page.
  - `Session.timeline(TimelineRequest { conversation, now, tz })` returns the
    ready-to-draw `TimelineView { conversation, top, items, live, refresh_at, scroll_to }`
    (`now` in unix seconds, `tz` an IANA zone; an unknown zone reads as UTC and
    the last parsed zone is the only one kept). Pull it off the main thread when
    `timeline_affected(kinds, conversation)` says so and at `refresh_at`; that
    is the one deadline when a text next changes (a status ending, a relative
    time stepping on, midnight moving "Today"), so the app sets one timer and
    never polls. `items` run oldest first; each `TimelineItem { key, kind }`
    has a stable `key` (`d/<date>`, `new`, `c/<client id>`, `m/<ts>`; a sent
    message keeps its key when the server confirms it) to use as the list
    identity, and a kind `Day { label }`, `New { text }` or `Message { row }`.
    `top` is `TopEdgeView`: `None`, `Loading { text }`, `Failed { title, hint,
    retry }` (the retry button calls `Session.retry_history`), `Empty { text }`,
    `LoadOlder` and `LoadingOlder` (`Session.load_older`) and `Intro { title,
    line }` (the heading and the line under it: the channel's "start of
    #name", or the name and line of a direct message, group or self
    conversation; the avatar and buttons are the app's). An empty channel is an `Intro` too; other empty conversations are `Empty`. `TimelineView.header` is `ConversationHeader { kind, subtitle }` (the member count, or a person's presence; empty when unknown), `None` before the conversation is known. A
    `MessageRow` carries `ts`, `author`, `author_id`, `initials`, `time_text`,
    `grouped` (draw it without a header), `notice`, `broadcast`, `ephemeral`,
    `ephemeral_text` (the muted line under a private reply), `broadcast_context`
    (`{ root_ts, text }`: the line above a reply also sent to the channel),
    `mentions_me` (draw it on the mention ground), `edited`, `client_id` (outbox rows only), `delivery`
    (`Sent`, `Sending`, `Failed { text, note }`: `text` is "Not sent." and
    `note` the "may have been sent" warning after a quit, never the raw
    reason), `a11y_name`
    (one localised line for a screen reader), `blocks`, `files`, `reactions`
    and `thread`. `blocks` are the body from `domain::rich_view::flatten`:
    each `RunBlock { quote, card, color, kind }` has the depth of quotes and
    cards around it and a kind (`Text`, `Heading`, `CardTitle`, `Context`,
    `ListItem`, `CheckItem`, `Code`, `Divider`, `Field`, `TableRow`, `Image`,
    `Call`, `Fallback`); text kinds hold `TextRun`s with style flags (`bold`,
    `italic`, `strike`, `underline`, `code`, `subtle`) and a `target` (`Link`,
    `User`, `Broadcast`, `Group`, `Conversation`) for a tap. An `Image` block
    and a `FilePart { name, kind, kind_label, a11y_label, removed }` are placeholders:
    nothing is fetched until the media bridge exists. `ReactionView { emoji,
    count, mine, a11y_label }` (`a11y_label` is the line a screen reader says, also
    joined into `a11y_name`) and `ThreadSummaryView { root_ts, reply_count, text, latest,
    authors }` (only when the provider has threads) need no logic in the apps. The
    rules are `domain::timeline` and `domain::rich_view`, the desktop's too;
    the words come from the core catalog (`timeline-*`, `thread-replies`,
    `message-edited`, `message-not-sent`, `message-ephemeral`) and the mobile one (`mobile-timeline-*`). Zone names resolve against a bundled time zone
    database on the phones (an unknown name reads as UTC and is logged). The
    clock (12 or 24 hours) is read from the settings on each call; no change
    kind covers it, so pull the timeline again after the person changes it.
    `timeline_affected` is also true for `Members`. It is false for
    `Conversations`, which comes with every message anywhere; a renamed
    conversation named in a text shows at the next timeline change.
    Known gaps against the desktop timeline: status emoji next to a name, the
    bot or app tag, the external organisation label and rich call cards
    (calls are a line of text).
  - Taps. `TextRun.action_label` is the localised accessibility action name
    of a run a tap acts on ("Open link example.com", "Show Ana", "Open
    #general"; `mobile-timeline-action-*`), `None` for `@here`, a user group,
    a link the core refuses (`javascript:`) and plain text; the apps add it as the run's custom action and keep no rule
    of their own. `Workspaces.tap(key, target)` says what a tap on a run's
    `RunTarget` does, as a `TapAction`: `OpenUrl { url }` (hand it to the
    system: only `https`, `http` and `mailto` pass; `javascript:`, `file:` and
    the like give `None`), `OpenConversation { workspace, conversation,
    message }` (then `Session.focus_message` when `message` is set),
    `OpenThread { workspace, conversation, root, reply }` (ts values),
    `ShowPerson { workspace, user }` and `None`. A link to a message or thread
    of any saved workspace opens in the app (the rule is `domain::links`,
    shared with the desktop and run through each provider's `parse_permalink`;
    the workspace is matched by id, then by the web origin of its running
    provider, then by the saved account's origin, so a workspace that is not
    open, or whose credential expired, still matches); any other allowed link
    opens outside. `TapAction.workspace` may therefore name a saved workspace
    that is not open: the app switches to it (`Workspaces.entry(key)` gives its
    row), then applies the same action once that session is ready, never before
    `on_ready`. A newer tap replaces a pending one, a `None` entry means
    nothing happens, and an expired workspace lands on its sign-in-again
    state. A user opens their profile, a user group only when its id is a
    known member, `@here` does nothing, a conversation name opens the
    conversation whatever its id (as on the desktop, an id the loaded state
    does not know still opens). `Workspaces.open_link(url)` answers the same for an incoming
    `parla://` link or a provider app link (a workspace that is not saved gives
    `None`).
    Both are synchronous and read memory only (no store, no network), so the
    main thread may call them.
  - `Session.focus_message(conversation, ts)` shows a conversation at a
    message, as the desktop's `navigate` with a message does: the core sends
    `Input::OpenAt` (the conversation opens around the message, fetched when
    not loaded, keeping its New marker) and reports `Timeline`. The next
    `TimelineView.scroll_to { key, seq }` names the row to bring into view
    (`key` is a `TimelineItem.key`, built by the core, so the apps never build
    `m/<ts>`); it is `None` until the row is in `items`. `seq` is one more per
    `focus_message`, so a repeated jump to the same row scrolls again: scroll
    when `seq` is not the one handled (the counter is shared by every session of
    the `Workspaces`, so a reopened session never repeats a `seq`). The jump
    stays through repeated `focus` calls of the same conversation (the
    at-bottom changes) and ends at `blur` or at the `open` or `focus` of
    another conversation, so `focus_message` may be called before or after the
    screen's own `open` and `focus`. Before `on_ready` the call is ignored. A
    message outside the loaded window is fetched around: `scroll_to` is `None`
    until its row arrives, then a `Timeline` change follows. A message that is
    a reply in a thread and not broadcast to the channel is no row of the
    channel: open the thread instead (`TapAction::OpenThread`), and the
    channel's `scroll_to` stays `None`. The core seeds nothing from a store
    yet (the bridge keeps none). After `Session.end` (or a session that
    stopped), the workspace stays saved, so `tap` and `open_link` still
    resolve it (by id or its saved origin); only its live origin is forgotten.
    A workspace removed from the accounts stops matching at the next `list()`.
  - `pause()` focuses as inactive (nothing is marked read in the background,
    and round trips wait) and `resume()` as active; what changed meanwhile is
    reported on resume.
  - `on_changed` carries `Timeline { conversation }` for a first or older
    page, load more starting, a read marker, and a failed first or older page (it also carries
    `Conversations`, which the sidebar already pulls on). The
  sidebar settings are the defaults for now (the stored settings are PAR-133).
  The words come from the core
  catalog (`sidebar-*` ids, `sidebar-a11y-*` and `name-unknown`), shared with the desktop.
- Composer: the apps hold the text field and nothing else; the core owns the
  draft, the send rules and the texts. A composer is named by
  `ComposerRequest { conversation, thread }` (`thread` is the root's ts for a
  thread reply). Call these off the main thread: they read or write the store.
  - `Session.composer(request)` returns `ComposerView { draft, placeholder,
    can_send, also_send_label }` when the composer opens: `draft` is the unsaved text, else the
    saved draft, as plain text; `placeholder` is "Message #general" (the
    person's name in a direct message, `domain::placeholder_conversation`, the
    desktop's rule; "Write a message" without a name) or "Reply…" in a
    thread (`mobile-thread-placeholder`), from `mobile-composer-placeholder*`.
    `also_send_label` is `Some("Also send to #general")`
    (`mobile-thread-also-send`) only for a thread's composer: the label of the
    switch whose value is `send`'s `broadcast`.
  - `Session.set_draft(request, text)` is called on each change and returns
    `ComposerState { can_send }` (`domain::can_send`: not blank after a trim).
    The latest text is kept in memory per conversation and thread, with no
    timer and no store write. It tells the provider the user is typing
    (`Input::Typed`, throttled by the core) only when the text changed and is
    not blank.
  - `Session.leave_composer(request)` saves that text to the store. `pause()`
    and `end()` save every unsaved draft, and so does `Workspaces.open` of a key
    that is already open (the old session's drafts are saved before it closes). The save rule is
    `domain::draft_write`, the desktop's too: a blank text deletes the draft
    and an unchanged text keeps its edit time. The map of unsaved texts holds
    only the composers touched since the last save. The store is in memory
    until the persistent one lands, so drafts last as long as the `Workspaces`.
  - Unsent messages outlive their session the same way (`src/unsent.rs`). When a
    session closes (`end`, or `open` of the same key) its outbox passes to the
    workspace's next session of the same user (`Input::OutboxLoaded`): a failed
    message keeps its retry and a queued one goes out once the new session is
    connected. A send in flight is not cut: the closed session suspends its
    provider, waits for the answer and hands it over (`Input::SendFinished`;
    `WorkspaceState::adopt_sends` keeps the item `Sending` until then), so the
    message ends as sent once or as failed with Retry. Another user's sign-in
    drops them. An expired session's messages become drafts instead (above).
    In memory only: they are gone when the process ends.
  - `Session.send(request, text, broadcast)` returns `SendOutcome`. `Sent { client_id }`:
    the trimmed text, encoded by the provider's `ContentEncoder`, is an
    `Input::Send` (or `Input::Reply` with a `thread`) in the outbox with a new
    client id, shows at once in the timeline as `Sending` (`on_changed`
    `Timeline`) and goes out in order when the connection is up; the draft is
    cleared and deleted once the session took the message. `broadcast` also
    posts a thread reply to the conversation (`Input::Reply.broadcast`); it is
    ignored outside a thread. `/shrug [text]` is the text with a shrug after
    it, as on the desktop (`domain::expand_shrug`, shared). `Rejected { text }`:
    nothing was sent, the draft stays and `text` says why in the current
    language: a blank text, any other slash command (the bridge serves none
    of them yet, so every `/command`, and a bare `/`, reads "/name is not
    supported in Parla"), or a session that is not connected (not ready yet,
    or ended: "Not connected yet"). Call it after `on_ready`. A late
    `set_draft` with the text that was just sent is ignored, and a flush never
    runs between a send and its clear (one lock covers the unsaved text and
    the store writes), so a sent draft does not come back. Drafts are kept on
    the device only: they are not synced to the provider yet.
  - `MessageRow.client_id` is `Some` while a message is in the outbox (sending
    or failed) and is what the two calls below take. `Session.retry_send(client_id)`
    is `Input::Retry` (a failed send goes again) and
    `Session.discard_send(client_id)` is `Input::Discard` (it leaves the outbox
    and the timeline). A send that failed on the network stays queued and goes
    on the next connect, and one that failed on the network while online is
    retried after the core's backoff (`RetryOutbox`, above).
  - Android (`ComposerController`, shown under `TimelineScreen`): `composer` on
    open, `set_draft` on each change, `leave_composer` on Back, a switch and
    pause, `send(request, text, broadcast)` from the button or the IME action (`broadcast`
    is `false` in a conversation; in a thread it is the "also send" choice, only when
    `also_send_label` is given), and
    Retry and Discard on a failed row (`MessageRow.client_id`). The thread composer is
    the same controller with a `thread` root (see "Thread (Android)"). The strings are `mobile-composer-send`, `-retry` and `-discard`.
  - iOS (`ComposerModel`, see "Conversation (iOS)"): the same calls, from the
    send button and Command-Return, with Retry and Discard under a failed row.
- Demo workspace for screenshots: with the cargo feature `fixture`,
  `ParlaCore.fixture_workspaces()` returns a `Workspaces` whose one saved
  workspace, "Northwind" (`fake/northwind`), runs on the domain's
  `FakeProvider` with synthetic people and channels (unread, mentions, muted,
  shared, private, a group, a live call, a star, a status that ends
  in 3 hours, 25 direct messages so "Show more" appears). It also has
  timeline history, fixed in time: `C1` (general) holds 60 messages over two
  days (day dividers, "Load older", a "New" divider, a mention of you, an edit,
  reactions, a thread, files with one removed, a code block, a link, a quote,
  a notice), `C6` (roadmap) is empty, and `D0` (a direct message) is short, so
  its intro shows. It goes through the
  real `open`, first sync, `sidebar` and `select`, so nothing is re-implemented
  in the apps. `mise run mobile:ios` enables the feature for every profile but
  `mobile-release` (the App Store build, `ios-store`), and the Swift side is
  under `#if DEBUG` (`-ParlaStartRoute sidebar`, `SidebarFixture`). The UniFFI
  bindings are generated from the same library the app links, so a library
  without the feature has no such function and nothing refers to it. Android
  does the same: `mise run mobile:android` enables it for every profile but
  `mobile-release`, and only `src/debug` calls it (`demoWorkspaces`).
- `FirstSyncView { title, body, percent, percent_text, steps, phase, done,
  failed_text }` is built from `domain::first_sync`, the same steps and words as
  the desktop, except that the phone has no store step and words its own `body`:
  it keeps messages in memory only (restore both when the persistent store lands).
  `phase` is `Syncing`, `Failed` or `Ready` (an app assigns it, it
  derives nothing from `done` and `failed_text`), and each of `steps` is
  `{ kind, label, detail, state, state_text }` where `state_text` is "Waiting",
  "In progress" or "Done" in the current language. Failure text comes from
  `domain::error_text::provider_error`.
- `Workspaces.first_sync_list()` returns a `FirstSyncList`, the list of
  workspaces being set up (`domain::first_sync::FirstSyncList`, the one the
  desktop first-sync screen uses; sessions may run one after another or all at
  once). `add(candidates, refreshed_keys)` takes what a sign-in brought, keeps
  only the verified candidates, appends the new ones and returns whether it gave
  anything to set up (a new workspace, or the one `await_sign_in` waited for,
  which starts over). `track(session)` follows a session's progress, `skip(key)`
  counts a workspace as done but not ready (and skipped, so its failure is no
  longer shown) and `await_sign_in(key)` keeps the list while the user signs in
  again. `sign_in_again(key)` does the same for
  a saved workspace that is not a row yet (an expired one at launch): it adds
  the row, named as `Workspaces.list()` names it, then awaits it; it returns
  false for a key that is malformed or not saved. When the sign-in adds another
  account without refreshing the awaited key, `add` skips that row (done, not
  ready) instead of leaving it at no progress. When `add` (or the domain's
  `after_sign_in`) returns false, nothing changes and the list keeps awaiting. `view()` gives `FirstSyncListView {
  current, current_failed, others, next_text, ready_names, finished }`:
  `current` is the key of the first workspace not done; once every row is done
  it is the first row whose setup failed and was not skipped, so its Try again
  stays reachable, and `current_failed` says so. `others` are `{ key, name,
  status_text, done, failed }` rows; a failed row stays not done and marked
  `failed`, with the failure line as its `status_text`. `ready_names` are the
  workspaces that finished without a failure and `finished` is true once every
  row is done (a failure or a skip counts). No callbacks: read `view()` when a
  tracked session's callback arrives.
- Threads: one "parla-session" thread (a current-thread runtime and a
  `LocalSet`) plus a two-worker network runtime. Each start attempt has a 20 s
  one-shot bootstrap timeout; there is no polling and no idle timer.

## Tasks

```sh
mise run mobile:test     # cargo test -p ffi
mise run mobile:icons    # regenerate app icons from the desktop brand mark
mise run mobile:logo     # generate the Android logo drawables from assets/brand (needs Bun)
mise run mobile:tokens   # generate the Android Compose theme tokens from docs/design/parla.tokens.json (needs Bun)
mise run mobile:lottie   # sync the brand intro animation into both apps (needs Bun)
mise run mobile:check    # host build and both bindings, needs no SDKs
mise run mobile:ios      # XCFramework and Swift bindings
mise run mobile:android  # one .so per ABI and Kotlin bindings
mise run mobile:ios-project   # regenerate the Xcode project
mise run mobile:ios-app       # unsigned simulator build
mise run mobile:android-app   # Gradle assembleDebug and the JVM unit tests
mise run mobile:android-release  # release APK and AAB (signed with keystore env)
mise run mobile:ios-store     # archive + export IPA, upload with ASC_API_KEY_PATH
```

`mobile:ios-screenshots` and `mobile:android-screenshots` fill
`target/mobile/shots/<platform>/` (see Screenshots below).

`mobile:check` is the quick loop while adding API. It is the only task the
`bindings` CI job runs, and it fails before a slow runner starts if the bridge
or either generator regresses.

PR and development builds use the `mobile` Cargo profile (thin LTO). The store
and GitHub release artifacts use `mobile-release` (fat LTO, one codegen unit);
`mobile:android-release` and `mobile:ios-store` select it themselves.

## CI

The app workflows are path-scoped and independent:

- `.github/workflows/mobile-bindings.yml` runs only when the bridge or its
  shared settings/i18n inputs change (including the files they compile in:
  `assets/settings/default.json`, `assets/settings/initial_user_settings.jsonc`,
  `i18n/locales.toml`): `mobile:test`, `mobile:clippy` (clippy on `ffi`, warnings
  denied) plus both generators. `ios.yml` and `android.yml` share those filters.
- `.github/workflows/ios.yml` runs only for iOS changes and builds the
  XCFramework and simulator app.
- `.github/workflows/android.yml` runs only for Android changes and builds the
  four ABIs plus the debug APK.

Every tool comes from mise (Java, Gradle, XcodeGen, the Android command-line
tools and Rust); no `actions/setup-*` is involved. A change to `apps/ios` never
builds Android, and vice versa.

## Screenshots

`.github/workflows/mobile-screenshots.yml` renders the main screens of both apps,
in light and dark, from the demo workspace (the domain's fake provider; no
account, no secret). It runs only when started by hand:

```sh
gh workflow run mobile-screenshots.yml --ref <branch>                 # both apps
gh workflow run mobile-screenshots.yml --ref <branch> -f platform=android
gh run download <run-id> -D target/mobile/shots                       # the artifacts
```

`--ref` is the branch to render; it needs the workflow and its tasks, so merge
`main` into an older branch first. For before and after pictures, run it on
`main` and on the branch.

The artifacts are `mobile-screenshots-ios` and `mobile-screenshots-android`,
kept 7 days, one `<screen>-<light|dark>.png` each: `welcome`, `service`,
`signin` (the Parla server form), `sidebar`, `channel`, `thread`, `profile`,
`appearance` and, on iOS only, `picker`. The tasks are
`mise run mobile:ios-screenshots` (simulator) and
`mise run mobile:android-screenshots` (emulator, Linux with KVM).

Both reach a screen with a debug-only start route: `-ParlaStartRoute <route>`
on iOS (`StartRoute.swift`), `--es ParlaStartRoute <route>` on Android
(`StartRoute.kt`, read only by the debug source set). The Android debug core has
the `fixture` feature, like the iOS one; the store builds have neither.

## Releases

The apps are independent release-please packages with their own versions,
changelogs and tags:

| App | Package | Version | Changelog | Tag |
|---|---|---|---|---|
| iOS | `apps/ios` | `apps/ios/version.txt` | `apps/ios/CHANGELOG.md` | `ios-vX.Y.Z` |
| Android | `apps/android` | `apps/android/version.txt` | `apps/android/CHANGELOG.md` | `android-vX.Y.Z` |

`apps/ios`, `apps/android` and `crates/mobile` are excluded from the desktop release-please package,
so a mobile commit does not bump the desktop version.

release-please has no `additional-paths` option and assigns a commit to a
package only when it touches a file under that package's path, so the shared
bridge (`crates/mobile/ffi`, `crates/core/settings`, `crates/core/i18n` and the compiled-in
settings and locale files) is stamped into both apps: `apps/ios/bridge.sha256`
and `apps/android/bridge.sha256` hold one hash of the tracked bridge inputs. A
bridge change changes the hash, which touches both apps and releases them.
The `Stamps` workflow rewrites the stamps on main after a bridge change (one
signed commit as the CI GitHub App, typed after the commits that changed the
bridge so release-please releases for the right reason; see
`docs/server/releases.md`). A pull request does not edit or check them.
`mise run mobile:bridge-stamp` remains for the workflow and local inspection.

Neither app is in
`.release-please-manifest.json`: release-please treats them as new packages and
starts at `initial-version` 0.0.1 without a compare link. The `ios-v*` tag starts
`.github/workflows/ios-release.yml` and the `android-v*` tag starts
`.github/workflows/android-release.yml`, so each runs only when that app's
package released.
The iOS release attaches `ParlaFFI.xcframework.zip` and `ParlaKit.swift`; the
stable Android release attaches nothing, because the tag build is unsigned and an
unsigned APK/AAB is never published (the signed AAB goes to Google Play, see
Stores). Both workflows publish the release (`gh release edit --draft=false
--latest=false`) once their assets are uploaded, so a mobile release never stays
a draft and never becomes the repository's latest release. release-please
creates the tag with the private CI GitHub App's token (Contents and Pull
requests write), because a tag made with `GITHUB_TOKEN` starts no workflow
(pushing an `ios-v*` or `android-v*` tag by hand starts the release too; the
store environments' tag rules still gate signing). Release PRs now run CI on
every update, including `ios.yml` and `android.yml`. After publishing, the job
dispatches `pages.yml` on `main`.

## Stores

Mobile betas are off until the store accounts exist: a merge cuts no Android
tag and starts no iOS beta build. Setting the repository variable
`PARLA_MOBILE_BETAS` to `true` turns them back on. Then betas upload on their
own: `.github/workflows/beta.yml` runs on every merge to `main` that changes an
app's build inputs. iOS goes to TestFlight only
(`ios-beta.yml`, environment `beta-ios`, no tag or GitHub release). Android gets
an `android-vX.Y.Z-beta.N` tag whose build uploads the AAB to the Play track in
`PARLA_ANDROID_BETA_TRACK` (default `internal`) and attaches the signed APK to a
GitHub prerelease (`release-android` environment). Neither environment has its
secrets yet, so with the switch on the iOS job would end with a notice and the
Android draft and tag would be deleted: no mobile beta has been published. Details: CONTRIBUTING.md "Beta
channel".

Stable store publishing lives in the matching release workflow: dispatch **iOS
release** with `store: true`, or **Android release** with `store: true` and a
Play track. The store jobs use the `release-ios` and `release-android`
environments, which are where the store secrets go (none are set yet, so a store
dispatch cannot upload today) and admit only `ios-v*` and `android-v*` tags
(deployment tag rules, no required reviewers). The store jobs also run only when
`store` is set and the run's ref is such a tag, and they check out that ref, so
a branch dispatch never reaches an environment. Dispatch with `--ref <tag>`.

### Apple App Store / TestFlight

1. A paid Apple Developer team and an App Store Connect record for
   `com.justparla.parla`.
2. An App Store Connect API key with App Manager access, stored in the
   `release-ios` environment as `ASC_KEY_ID`, `ASC_ISSUER_ID`,
   `ASC_PRIVATE_KEY` (the `.p8` contents) and `APPLE_TEAM_ID`.
3. Dispatch **iOS release** on an `ios-v*` tag with `store: true`. It archives the Release build,
   exports an App Store IPA with automatic signing through the API key and
   uploads it to TestFlight with `altool`. The first build needs the App Store
   listing (screenshots, privacy answers, age rating) before it can be
   submitted; later builds appear in TestFlight automatically.

### Google Play

1. A Play Console app for `com.justparla.parla` and a service account with
   release permissions.
2. A release keystore, stored in the `release-android` environment as
   `ANDROID_KEYSTORE_BASE64`, `ANDROID_STORE_PASSWORD`,
   `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`, plus
   `GOOGLE_PLAY_SERVICE_ACCOUNT_JSON`.
3. Dispatch **Android release** on an `android-v*` tag with `store: true` and a track. It builds a
   signed AAB (`versionCode` is the minutes since the
   Unix epoch) and uploads it with the upload-google-play action. The first release also needs the Play store
   listing and a manual rollout.

### Not wired yet

Store listings, screenshots, privacy manifests, iOS distribution certificates
created outside Xcode and phased rollouts are still manual. The desktop app
already ships `.dmg`, `.deb` and AppImage through `release-build.yml`; the
mobile store jobs only cover the two native stores.

## Prerequisites

- **iOS:** Xcode 27.2+ with an iOS simulator runtime and Swift 6.4 (the app and package use Swift 6 language mode). `rustup target add` happens in
  the task; `mise` provides XcodeGen.
- **Android:** `mise install` provides JDK 25, Gradle 9.9.3 and the Android
  command-line tools. `mise run mobile:android-sdk` installs `platform-tools`,
  the platform, build-tools and NDK into the mise-owned SDK and sets
  `ANDROID_HOME`/`ANDROID_SDK_ROOT`. The package versions are the
  `ANDROID_NDK_VERSION`, `ANDROID_PLATFORM` and `ANDROID_BUILD_TOOLS` values in
  `mise.toml` `[env]`; override them there (or in the environment) when they
  need to move.

## Adding API

Add records and methods to `crates/mobile/ffi/src/lib.rs` with the UniFFI derives and
run `mise run mobile:check`. The next `mobile:ios` / `mobile:android` run
regenerates both bindings; the native shells import the generated types
directly. Keep the crate free of GPUI and provider crates: it must compile for
`aarch64-apple-ios`, `aarch64-linux-android`, `armv7-linux-androideabi`,
`x86_64-linux-android` and `i686-linux-android`.

The bridge currently exposes app metadata, the effective settings as JSON,
workspace layering (`<provider>/<id>`) and comment-preserving settings writes.
The store, provider transport and session loop come next; adding them here
keeps the native clients on the same model as the desktop app.

## Why a separate crate

`crates/mobile/ffi` depends on `settings` with `default-features = false`, which keeps
GPUI (and its platform window/audio stack) out of the mobile binary. It does not
depend on `store_sqlite`: SQLCipher's vendored OpenSSL is a separate
cross-compilation problem. The first mobile slice only needs the settings
contract; the store lands behind a feature once its OpenSSL build is verified on
both platforms.

### iOS glue

`apps/ios` implements the two foreign traits in `Services/`: `KeychainStore`
(generic passwords keyed by url, `AfterFirstUnlockThisDeviceOnly`, upsert
write, missing delete is fine, `errSecInteractionNotAllowed` is `locked`,
`errSecAuthFailed` and `errSecMissingEntitlement` are `denied`) and `SignInHost`
(`open_url` hops to the main thread and shows an `SFSafariViewController`
sheet, not `ASWebAuthenticationSession`, because the core waits for a loopback
redirect). The app holds one `SignInService`; `SignInModel` hops every callback
to the main actor, cancels on disappear or when the user closes the sheet, and
re-reads `options` and `form` after a locale change.

The web sign-in is two thin classes with no URL or provider logic.
`WebSignInBridge` implements the generated `SignInWebView`: each core call
hops to the main thread, `eval` wraps the script in `JSON.stringify`, `done()`
is idempotent and after it events are ignored (`should_load` answers false).
It forwards the view's events to the session (`should_load(url,
isMainFrame)` for every navigation, `new_window(url, userGesture)` loading in
place on true, `page_loaded`,
`script_message` with the frame's security origin, `web_closed` when the user
dismisses the sheet). `WKWebPage` is the `WKWebView` built from `web_setup()`
(data store, user agent, `webkit_bridge_script` plus init scripts at document
start in all frames, one message handler). Swift keeps no URL, frame or host
policy: every navigation action goes to `should_load` with
`targetFrame?.isMainFrame ?? false` and the answer is obeyed, a new window goes
to `new_window` with `userGesture = true` (`javaScriptCanOpenWindowsAutomatically`
stays false), failures are `WebFailure` codes and `SignInModel` checks
`can_run()` before `run`. `SheetCoordinator` shows the one
sheet and orders show and hide: a hide completes (it dismisses from the
presenting controller, so an in-app browser opened over the sheet goes too)
before the next show starts. `teardown` clears website data only for the
ephemeral store the page created. A web option has no form: `SignInModel`
calls `start_web` off the main thread when the user continues, and while a
web run is live closing the in-app browser (an outside link the core opened
over the sheet) does not cancel it.

The workspace picker (board IosPickWorkspaces) is `WorkspacePickerModel` plus
`WorkspacePickerView`, with no rules in Swift. `SignInModel` gets
`on_pick(picker)` on the bridge thread, hops to main, and moves to the
`picking` phase: it pushes the picker route and starts the picker. The
`PickerRelay` listener holds the model weakly and hops every callback to
main. The model seeds rows, labels, `can_confirm` and `can_skip` from the
picker before the first `on_rows`, reads the labels and `can_skip()` again
after every `on_rows`, and re-reads everything after a language change. Taps
forward to `toggle`, `confirm`, `skip` and `cancel`; leaving the screen
(Cancel or back) cancels. The sign-in session and, in a web run, its bridge
stay alive while the picker runs, and the screen going away does not cancel
the session. A terminal callback that was already queued on main when the user
cancelled still reaches the app: the added workspaces are recorded, but
nothing navigates (the picker route is gone). A failure after a cancel is
dropped. `on_done` goes where a finished run goes (the result screen);
`on_failed` shows the banner on the sign-in form. The `refreshed` keys are
unused until iOS has a workspace store to restart them in. Debug builds
accept `-ParlaStartRoute picker`, which opens the picker over a fixed fake
for screenshots.

The sidebar screen is `SessionModel` over the generated `SessionProtocol`. Which
workspace opens: after a sign-in or the picker's `on_done`, the one just added
(`CandidateView.key`, matched against `Workspaces.list()`, the first of them
that is Ready); at launch, the one `Workspaces.launch_key()` names (as on Android; an expired one offers "Sign in again"), and only when the user has not already navigated (`path.isEmpty`). `Workspaces.open` reads account files, so
the model runs it in `Task.detached` and binds the `SessionRelay` listener
afterwards (a `ready` that comes first is kept: binding pulls). The relay hops
every callback to the main actor (weak model, dropped after `end()`). Phase is
`opening | firstSync(FirstSyncView) | ready | failed(SessionFailure)`. A
failure after `ready` never replaces the sidebar: it is `banner`, with "Try
again" (`canRetry`) or, when `expired`, "Sign in again" (`mobile-session-sign-in-again`),
which routes back to the service screen; before `ready` the same failure fills
the screen. The sidebar keeps pulling meanwhile. On ready, and when
`sidebar_affected(kinds)` says an `on_changed` batch matters, it pulls
`session.sidebar(request)` again. Pulls coalesce: one in flight at most, and a
request that changes meanwhile (a fold, a tap, a change) pulls again with the
latest request when it ends; an older result is never shown. `sidebar()` and
`select()` lock the workspace state, so both run off the main thread. The only
view state is the request (selected row, pinned unread row, folded keys,
`dms_expanded`): a fold (only `collapsible` sections), a "show more" row (any
section's `more` toggles `dms_expanded`) or a row tap (`Session.select`, the
core's pin rule) changes it and pulls. The session ends when its route leaves
the stack (`RootView` compares the stack's sessions) or the model goes away (the
session's Drop ends it); `pause()` and `resume()` follow `scenePhase`
(background and active). `SidebarScreen` draws the sections as given: each row
reads `accessibility_label` as is (no Swift composition, and the `mobile-sidebar-*`
a11y ids are gone from the mobile catalog), shows `status` (emoji and text) beside the
label, and a muted row uses the `text.muted` colour for its label (4.5:1 or better on
both themes), never opacity. Sizes come from tokens: `mobile.tap-target` is the
smallest height of a row, section header and button; `mobile.sidebar.glyph-column`,
`badge-min` and `presence-dot` (the `layout.indicator-dot` size) scale with
Dynamic Type; the away ring is `mobile.border-width`; glyph and label share
`font.size.xl`. Presence is a filled dot (active) or a ring (away).
`-ParlaStartRoute sidebar` (debug) shows a fake `SessionProtocol` with every row
variant for screenshots.
