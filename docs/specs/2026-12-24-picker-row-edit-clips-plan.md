# Full provider picker, editing in the message row, clip trim and camera + screen: split plan

Status: proposed 2026-12-24, waiting for approval. Nothing here is built. Ticket PAR-259
(design drift D1-01, D1-03, D1-06).

**Goal:** the provider picker has a filter, planned services and an "Add a
provider" card; a message is edited where it stands in the list; a recorded clip
can be trimmed; a clip can show the screen with the camera in a corner.

The features share no code. They become **four tickets**: picker (P), row edit
(E), clip trim (T) and camera + screen (C). T and C are separate because either
can ship alone and C carries the capture risk.

## What the code does today

Read at `f8000f836`, with the macOS baselines named below. Not run as an app.
Paths without a root are under `crates/desktop/`.

| Finding | State | Where |
| --- | --- | --- |
| D1-01 | Confirmed. The picker draws only the providers it can sign in to. The planned list already exists in core and only the mobile apps show it. | `components/src/onboarding.rs` (`ProviderCard`, `ProviderPage`), `crates/core/sign_in/src/lib.rs` (`PLANNED_SERVICES`), `crates/mobile/ffi/src/providers.rs`; baseline `onboarding_provider` |
| D1-03 | Confirmed. The row is tinted and says "Editing"; the text is edited in the composer. | `components/src/composer.rs` (`begin_edit`), `components/src/timeline.rs` (`set_editing`); baseline `composer_editing` |
| D1-06 | Confirmed. Review offers a caption, Retake, Discard and Send. A clip is audio, camera or screen, never two pictures. | `components/src/composer/recorder.rs` (`render_review`), `components/src/clip_recorder.rs` (`RecordKind`), `calls/src/clip/`; baseline `composer_clip_review` |

**Row editing was built once and removed on purpose.** #63 (2026-11-30) added
`InlineEditor`. #510 (PAR-036, 2026-12-11) moved editing to the composer at the
owner's request, "like writing a new message", for both the menu and the Up key.
The design decision of 2026-12-24 reverses that. `InlineEditor` and its host in
the timeline are still in the tree with no production caller.

## Decisions needed

| # | Question | Recommended | Otherwise |
| --- | --- | --- | --- |
| Q1 | Row editing reverses PAR-036. Does **Up** in an empty composer open the row too? | Yes. One way to edit; the later decision wins. | Up keeps the composer. Both edit modes stay, with their tests and docs. |
| Q2 | The board links "Add a provider" to a provider SDK. None exists: providers are compiled in. | Two links to pages that exist: **Plugins** and **Parla Server protocol** (a server anyone can write that Parla signs in to). No "SDK" wording. | Leave the card out until there is an SDK. |
| Q3 | The board draws seven planned services; core lists five. | Show core's five, the same list as the phones. | Name the other two; they are added to core and appear on the phones too. |
| Q4 | How exact is the start of a trimmed video? | To half a second. What the handles show is exactly what is sent. | To the frame, by encoding the whole clip again: slower and with a loss of quality. |

P2 waits for Q2 and Q3, E1 for Q1, T1 for Q4. P1, C1 and C2 wait for none of them.

## Order

```
PAR-232 (provider logos, #949) -> P1 filter -> P2 planned cards, add a provider
E1 shared edit core -> E2 timeline, pop-out, browser -> E3 thread panel -> E4 remove the composer mode
T1 cut a clip file -> T2 trim controls
C1 composed source -> C2 recorder choice
```

One PR per slice. The four tracks can run beside each other, with one exception:
T2 and C2 both change `composer/recorder.rs`, so the second one rebases. E1 to E4 also
touch `composer.rs`; do not run them beside other composer work.

Suggested priority: P, E, T, C. P is small and is the first thing a new person
sees. C needs hardware on two systems to verify.

## Ticket P: full provider picker

Depends on PAR-232, which changes the same card.

### P1. Filter

- A search field, "Filter providers", above the grid. `/` focuses it when no
  field has focus. It matches the name and the description, ignoring case
  and accents.
- Escape clears the text, then returns focus to the grid.
- `OnboardingEvent::ProviderChosen(usize)` is an index into all cards. The
  filter must keep that identity: the event never carries a position in the
  filtered grid.
- When the chosen card is filtered out, the first match is chosen. With no match the page
  says so and **Continue** is disabled.
- The browser app has one provider: no field there.

Files: `components/src/onboarding.rs`, `crates/core/i18n` or component catalogs
in every locale, `components/tests/onboarding.rs`,
`ui_testing/tests/visual_components.rs`, site `sign-in` docs (en, es, ca).

Acceptance:
- [ ] Test: with three cards, filtering to the third and pressing Enter emits
      `ProviderChosen(2)`.
- [ ] Test: `/` focuses the field, and types a slash when the field has focus.
- [ ] Test: no match disables Continue, and Enter does nothing.
- [ ] Test: arrows move through visible cards only; the match count is announced
      to screen readers.
- [ ] Baselines, light and dark: filtered, no match.
- [ ] Both hosts, first run and add workspace, show the field; the browser app
      does not.

### P2. Planned services and "Add a provider"

- Planned cards follow the real ones, from `PLANNED_SERVICES`, with a
  "Planned" chip and the name's initials. No third-party logos: PAR-232 allows a
  logo only for a provider that ships one in its own crate.
- A planned card is not a radio button, not a tab stop and cannot be chosen.
  Its state is in text, not only in colour. The filter finds it.
- A dashed "Add a provider" card comes last, with the links from Q2. It stays
  visible whatever the filter says.
- The page scrolls when the cards do not fit; Back and Continue stay in view.

Files: as P1, plus the card builders in `apps/desktop/src/root_view.rs` (two).

Acceptance:
- [ ] Test: clicking a planned card, or pressing Space or Enter near one, never
      emits `ProviderChosen`.
- [ ] Test: the cards equal `PLANNED_SERVICES`, in order, so desktop and phones
      cannot drift.
- [ ] Test: each link opens its page, and the docs link check covers both.
- [ ] Baselines, light and dark, at the smallest window size and with `en-XA`.
- [ ] Docs in en, es, ca say planned services cannot be used yet.

## Ticket E: edit inside the message row

### Design

**Do not revive `InlineEditor` as it is.** Since it was removed the composer's
edit mode gained what the old editor lacks: live formatting, the format toolbar,
mention, channel and emoji completion, the link card, custom emoji, plugin
checks before sending, and the round trip that keeps a message's formatting
(#720). Bringing back the plain field would lose all of that.

Extract the composer's editing input, with its completion, toolbar and
encode/decode, into one **edit core** used by the composer and the row. The row
version has no attachments, recorder, send later or draft.

| Case | Behaviour |
| --- | --- |
| Open | Menu **Edit**, `e` on a selected own message and Up (Q1) open the editor in the row, caret at the end. The row scrolls into view. |
| Save, cancel | Enter saves, Escape cancels, with **Save** and **Cancel** buttons. Escape closes an open completion list first. Focus then goes to the composer. |
| Draft | The composer is untouched and usable. The code that sets a draft aside during an edit goes away. |
| One edit per pane | Opening a second edit while the first has unsaved changes keeps the first and moves focus to it. |
| Scrolling | The editor's text, caret and undo survive the row leaving the viewport and new messages arriving. |
| Switching conversation or workspace | An unsaved edit is kept in memory for its message and is there on return. It is never written to disk. |
| Deleted elsewhere | The editor closes, and a notice offers the text to copy. |
| Edited elsewhere | The editor stays and says the message changed. Saving overwrites. |
| Save fails, or offline | The editor stays open with the text and the error. |
| Empty text | Save is disabled, as in the composer today. |
| Popups | Completion and link cards are anchored to the caret and stay inside the window, including on the top and bottom rows. |

Only the edited row is measured again when the editor grows; today's host
calls `remeasure_all`. Typing must not repaint other rows.

### E1. Shared edit core

A refactor with no visible change. Files: `components/src/composer.rs` and
its modules, `components/src/inline_editor.rs`.

Acceptance:
- [ ] Every composer test passes unchanged; no baseline changes.
- [ ] The core has its own tests: formatting round trip, completion, blank text,
      plugin check.
- [ ] `test:perf` within budget, numbers in the PR.

### E2. The timeline, pop-outs and the browser app

Files: `components/src/{timeline,message_row}.rs`,
`apps/desktop/src/root_view/chat_pane.rs`, `apps/desktop/src/popout.rs`,
`apps/web/src/shell/{message_actions,pane}.rs`, `ui_testing/src/stage.rs`,
catalogs, `messaging` docs.

Every test this slice breaks is rewritten here, so it lands green. They assert
that the menu or Up edits in the composer:

- `components/tests/composer.rs`: the tests that start from `EditLast` (with Q1
  "no" these stay as they are).
- `apps/desktop/tests/send_shows.rs`: `up_edits_the_last_message_in_the_composer`.
- `apps/web/tests/message_actions.rs`: Up, edit request, Escape and changing
  conversation during an edit.

Tests that call the composer's edit mode directly stay green, as threads still
use it. They move in E4.

Acceptance:
- [ ] The tests named above now assert editing in the row, none is deleted, and
      `mise run test` passes on this slice alone.
- [ ] A test per row of the table above, in the timeline.
- [ ] Test: a draft with an attachment is identical before, during and after an
      edit.
- [ ] Test: growing the editor by one line measures one row, and typing repaints
      no other row.
- [ ] Pop-out and browser tests: open, save, cancel.
- [ ] The editor has a role and a label, and Tab goes text, toolbar, Cancel,
      Save.
- [ ] Baselines, light and dark: editing (replaces `composer_editing`),
      completion open, save failed.
- [ ] `perf:suite` numbers for idle, scroll and scroll-input.

Until E3 lands, threads keep editing in the composer.

### E3. The thread panel

`components/src/thread_panel.rs` has its own list and rows and has never had an
inline host. The first message of a thread can be edited there too.

Rewritten here, for the same reason as in E2: `components/tests/thread_panel.rs`
(`up_in_the_thread_composer_edits_the_last_own_reply`) and
`apps/web/tests/threads.rs` (`escape_ends_a_composer_edit_before_the_thread`).

Acceptance:
- [ ] Both tests assert editing in the row, and `mise run test` passes on this
      slice alone.
- [ ] The E2 tests, in the thread panel, for a reply and the first message.
- [ ] Test: the channel and the open thread can each hold one edit.
- [ ] Desktop, pop-out and browser.

### E4. Remove the composer's edit mode

Only if Q1 is "yes". After E3 nothing reaches it. Remove `Composer::begin_edit`,
`ComposerEvent::SubmitEdit` and `EditingChanged`, the "Editing message" strip,
the draft set-aside, `InlineEditor` with its timeline host, and their strings.

Hosts to clean up: `apps/desktop/src/root_view/chat_pane.rs`,
`apps/desktop/src/popout.rs`, `apps/web/src/shell/pane.rs`,
`components/src/thread_panel.rs`, `ui_testing/src/stage.rs`.

Tests that call the edit mode directly move to the edit core, keeping what they
check (formatting, completion, external editor, no typing notice). All are in
`components/tests/`: `composer.rs`, `composer_extras.rs`, `composer_typing.rs`,
`composer_external_editor.rs`, `composer_live_format.rs`, `completion.rs`.

The scheduled message and reminder editors have their own `begin_edit`
(`scheduled_view.rs`, `reminders_view.rs`). They are unrelated and stay.

Acceptance:
- [ ] `rg -w "SubmitEdit|EditingChanged|InlineEditor|inline_editor|set_inline_editor" crates apps -g '*.rs'`
      finds nothing. The word match leaves out the "InlineEditors" board named in
      comments.
- [ ] `rg "fn begin_edit" crates/desktop/components/src/composer.rs crates/desktop/components/src/composer`
      finds nothing.
- [ ] No test in the six files is deleted without its check living on in the
      edit core's tests; the PR lists where each went.
- [ ] `docs/design/README.md` records the decision and that it replaces PAR-036.

## Ticket T: trim a clip

### Design

**What is cut off must not be in the file that is sent.** An MP4 edit list only
hides the ends: anyone can recover them. So the cut writes a new file that holds
only the chosen part.

| Option | Result |
| --- | --- |
| **A. Copy whole groups of frames (recommended)** | No new encode, no loss, fast. The start can only be a keyframe, so the start handle moves in keyframe steps. The end can be any frame, as every encoder is set up without B-frames (`calls/src/video/{vt,mf,openh264}.rs`, `vaapi/src/engine.rs`). |
| B. Encode only the first group again | Exact start, but one file with two encoder setups, which players handle unevenly. |
| C. Encode everything again | Exact start, slower, quality loss. |

Keyframes are requested every 2 s (`KEYFRAME_EVERY_US`), which is too coarse. T1
lowers it for clips to 500 ms and measures the cost in size and quality. If the
cost is too high, 1 s is the fallback, and Q4 is asked again.

The muxer (`calls/src/clip/mp4/`) only writes. T1 adds a reader for files Parla
itself recorded, not a general one: it refuses anything else. Audio clips on macOS are
AAC in `.m4a`, written by the system, so the system cuts them, with an export
that encodes again. That the export leaves nothing outside the range is unproven
and T1 must show it.

### T1. Cut a clip file

`calls::clip::trim(source, range, out)`, off the UI thread, no UI.

Files: `calls/src/clip/mp4/` (reader), `calls/src/clip/trim.rs` (new),
`calls/src/clip/m4a.rs`, `calls/src/clip/video/mod.rs`.

Acceptance:
- [ ] Test: record with the fake codecs, trim, read back; the kept samples are
      the same bytes and the first video sample is a keyframe.
- [ ] Test: no removed sample's bytes occur in the output, for `.mp4` and
      `.m4a`, and there is no edit list beyond the Opus pre-skip.
- [ ] Test: picture and sound start within 20 ms of each other.
- [ ] Test: damaged, truncated and foreign files give an error, never a panic or
      an unbounded allocation.
- [ ] Measured: file size at 2 s, 1 s and 500 ms keyframes, screen and
      camera; time to trim a five minute clip.
- [ ] A trimmed file plays in the system player on macOS, Windows and Linux.

### T2. Trim controls

- Review gains a bar with a start and an end handle over the clip's sound
  levels. The recorder already reports a level every 100 ms; review keeps them,
  thinned to the bar's width, so the list is bounded. No filmstrip in this version.
- The time chip shows the trimmed length. Play stays inside the selection. The
  shortest clip is 1 s.
- Handles are sliders for the keyboard and screen readers: arrows move one step,
  Shift and arrows five, Home and End to the limits. The value is read as a time.
- The cut runs on **Send**. If it fails the review stays, with the error and the
  original. Without a trim the recorded file is sent as it is.
- The upload owns the trimmed file and treats it as it treats a recording today:
  offline or after a failure it stays on its chip with Retry and Remove. The
  original is deleted once the trimmed file is complete.
- Parla can play a clip only on macOS today (`components/src/platform/`). On
  Windows and Linux the bar works without preview, and the docs say so.

Files: `components/src/clip_recorder.rs` (a range in `Upload`),
`components/src/composer/recorder.rs`, `apps/desktop/src/clip_recorder.rs`,
catalogs, `files` docs.

Acceptance:
- [ ] State table tests: trim then send, retake, discard, failed trim, failed
      upload and retry.
- [ ] Test: Send with untouched handles never calls `trim`.
- [ ] Test: playback stops at the end handle and starts again from the start one.
- [ ] Test: keyboard control and the values read out.
- [ ] Test: the original is gone after a trim, and neither file is left after
      the upload is accepted, removed or discarded.
- [ ] Baselines, light and dark: untrimmed, trimmed, failed.
- [ ] "Trimming is not available yet" leaves the docs in en, es, ca.

## Ticket C: camera + screen

### Design

Record one ordinary video: the screen, with the camera in a round bubble at the
bottom left. One file, one encoder, so every service and player handles it.

A new `VideoSource` opens both captures and composes them before the existing
encoder. Both already deliver I420 frames through `FrameTx`. `video/composite.rs`
is not a compositor, despite its name: it chooses between two encoders.

- The screen sets the size. The newest camera frame waits in a single slot.
- A still screen may send no frames (the systems report changes; C1 checks
  each), so a new camera frame also triggers one, over the last screen frame, at no more than the clip's frame rate. No timer.
- The bubble's corner is fixed in this version. Moving it is a later ticket.
- Two permissions: a refusal names the one that is missing and offers the other
  kind of clip.
- If the camera is lost while recording, the clip goes on without the bubble and
  says so. If the screen is lost, recording stops and goes to review.
- Parla's own windows stay out of the recording, as for a screen clip.
- Offered where both kinds are offered today: macOS and Windows. Linux clips
  offer the screen only, so not there.

### C1. Composed source

Files: `calls/src/video/capture/composed.rs` (new), `calls/src/video/send.rs`
(`VideoInput::camera_and_screen`), `calls/src/clip/video/mod.rs` (`ClipSource`).

Acceptance:
- [ ] Pixel tests with synthetic sources: bubble position, round edge, camera
      proportions, odd sizes, a screen smaller than usual.
- [ ] Test: a still screen with a moving camera gives moving frames, never above
      the frame rate.
- [ ] Test: camera lost, screen lost, either failing to open; both captures are
      released every time.
- [ ] No allocation per frame after the first ones.
- [ ] Measured on macOS and Windows against a screen clip: CPU, memory and
      dropped frames over five minutes. More than 5% dropped frames blocks C2.

### C2. The recorder's choice

- "Camera + screen" joins the kinds in the recorder, with an icon and a label.
- While recording, a small preview shows the camera, so the person can see
  themselves. `VideoClip` already has a preview hook with no caller.

Files: `components/src/clip_recorder.rs` (`RecordKind::CameraScreen`),
`components/src/composer/recorder.rs`, `apps/desktop/src/clip_recorder.rs`,
catalogs, `files` docs.

Acceptance:
- [ ] Tests: the kind appears only where the backend offers both; either
      permission refused; retake keeps the kind.
- [ ] The preview stops with the recording, and idle budgets hold.
- [ ] Baselines, light and dark: kinds, recording, each refusal.
- [ ] Recorded, sent and played back on a real Mac and a real Windows machine.
- [ ] Docs in en, es, ca, with the systems that have it.

## Risks

| Risk | Answer |
| --- | --- |
| The edit core refactor breaks the composer | E1 is alone in its PR and changes no test. |
| An editor in a virtual list loses text or focus | The editor belongs to the pane, not the row; E2 tests scroll it away and back. |
| Trimmed content leaks | T1 searches the output for the removed bytes. |
| Short keyframe steps make clips larger | T1 measures before T2 is built on it. |
| Composing on the CPU is too slow on a large screen | C1 has a stop line before any UI exists. |

## Not in this version

- A provider SDK, or providers loaded at run time.
- Logos for planned services.
- Editing attachments of a sent message; editing while offline.
- Cutting a part out of the middle, joining clips, a filmstrip.
- Moving or resizing the bubble; camera + screen on Linux; recording in the
  browser app; playing clips inside Parla on Windows and Linux.
