# One call surface, pause sharing and remote control: split plan

Status: proposed 2026-12-24, waiting for approval. Nothing here is built. Ticket PAR-258
(design drift D2-05, D2-06, D2-09).

**Goal:** while in a call the title bar pill is its only surface in the main
window; the sharer can pause a share; a viewer can point at and, with consent,
control a shared screen.

**Specs:** `2026-11-28-call-remote-control-design.md` (RC§ below, followed as
written except for the amendments in Part 2) and
`2026-11-27-call-e2ee-design.md` (D§).

**Dropped by decision:** annotate, and pop out of the shared screen. No slice
builds them.

## What the code does today

Read at `f8000f836`. Static reading, not run.

| Finding | State | Where |
| --- | --- | --- |
| D2-05 | Confirmed. One call shows in the full-width call bar (with an inline video stage when the call window is closed), the in-channel strip and a rail tile. The strip only hides **Join** when you are in the call here; the strip itself stays. | `apps/desktop/src/root_view.rs` (`sync_call_bar`, rail `actions.live_call`), `components/src/live_call_bar.rs` (`view`), `components/src/rail.rs` (`RailLiveCall`), hosts `root_view/chat_pane.rs`, `popout.rs`, `apps/web/src/shell/pane.rs` |
| D2-09 | Confirmed. A share can only start and stop. | `components/src/call_bar.rs` (`CallBarEvent`), `apps/desktop/src/call_manager.rs` (`NativeHandle`), `calls/src/video/send.rs` (`VideoSender`) |
| D2-06 | Confirmed, and larger than the finding says. The server side exists: the relay's control filter, `Stream::Control` and `MediaKind::Control` in `call_crypto`, the `call_control` capability and conformance checks P9.5.4. **The desktop has no relay call engine**, so there is no call remote control could run in. | `crates/server/media/src/filter.rs`, `crates/core/call_crypto/src/{kid,aad}.rs`, `crates/server/conformance/src/checks/control.rs`; missing: `crates/desktop/calls/src/relay/` |

On the last row: `docs/providers/native/desktop-client.md` says the
`calls::relay` modules are not in this tree. The table in D§11.1 (E-3) says they
are built. The tree and its git history agree with the first. The desktop
joins only `NativeCallJoin` calls; `domain::RelayCallJoin` is used by the
browser app alone, which sends microphone and camera but no screen.

## Decision needed

Remote control needs end-to-end encrypted relay calls on the desktop (RC§2.3).

| Option | Consequence |
| --- | --- |
| **A. Build the desktop relay engine first (recommended)** | Follows the spec. Two more slices (R0, R1) before remote control works, each useful alone: Parla Server calls run on the desktop. |
| B. Defer remote control until the relay engine is planned on its own | S1 to S3 land now; "build remote control now" waits. |
| C. Carry control over the current engine's calls | Rejected. No end-to-end encryption and no authenticated sender there, so the service could type on a person's computer. Breaks RC§2.3. |

S1, S2 and S3 do not depend on this answer.

## Order

```
PAR-226 (pill) -> S1 one call surface
S2 pause engine -> S3 pause controls
R0 relay engine -> R1 relay screen share -> R3 pointers -> R4 consent -> R5 injection -> R6 review and release
R2 codec and state machine ---------------^
```

One PR per slice, except R0 (an epic). S2 can start at once. S3 adds its control
to the pill panel if PAR-226 has landed; if not, PAR-226 takes that over. R2 can
run beside R0.

## Part 1: before remote control

### S1. One call surface (D2-05)

Depends on PAR-226, which replaces the call bar with the pill. Until the pill
covers every call, removing the rest would leave a call with no control.

- The in-channel strip draws nothing while you are in that call on this
  device, in the main window, pop-outs and the browser app. It stays, with
  **Join**, for people outside the call, and keeps its note for people who are
  in it on another device.
- Remove `RailLiveCall` and its strings. Its one job, going to the call's
  conversation from any workspace, moves to the pill panel (the title is a
  button).
- The pill must cover both kinds of call `CallManager::active` reports: the
  native one and the web view one.

Files: `components/src/live_call_bar.rs`, `components/src/rail.rs`,
`apps/desktop/src/{root_view,popout}.rs`, `apps/desktop/src/root_view/chat_pane.rs`,
`apps/web/src/shell/pane.rs`, the pill from PAR-226, catalogs, docs.

Acceptance:
- [ ] Component test: `view()` is `None` when `in_call_here`, `Some` with Join
      when not, `Some` with the note when in the call on another device.
- [ ] View test: in a native call and in a web view call, the main window has
      the pill and no strip, call bar or rail tile, also after switching
      workspace.
- [ ] View test: the pill panel's title opens the call's conversation in its
      workspace.
- [ ] Pop-out and browser tests: no strip in the call, strip before and after.
- [ ] `live_call_self_in` unchanged; in-call baselines updated, light and dark.
- [ ] Site docs in en, es, ca; `docs/design/README.md` row for CallInChannel.

### S2. Pause sharing: engine (D2-09)

Rule: **once `pause` returns, no frame that was not already handed to the
encoder is encoded or sent.** It fails closed.

- `VideoSender::set_paused(bool)`. The sender thread checks the flag right
  before `encode`, the authoritative gate; `FrameTx::send` also drops frames
  while paused so none queue up. Pausing empties the queue. `set_paused(true)`
  and the check before `encode` share one lock, held for the check only, so the
  caller never waits for the encoder.
- The thread keeps the last encoded frame (moved, not copied; one frame, freed
  with the share). While paused, a keyframe request encodes **that** frame
  again, so a late joiner sees the last picture and not a blank tile. Today a
  request takes effect only with the next captured frame, so it needs a new
  wake-up event; no timer.
- Resuming forces a keyframe on the next captured frame. A static screen may
  send no new frame (the macOS capture drops idle samples), so the newest frame
  dropped during the pause is kept in memory, and resuming encodes it at once.
  It is never sent while paused, and stopping the share frees it unsent.
- Capture stays open while paused: no new permission or system picker on
  resume, and the system's recording indicator stays on. The user text must not
  claim that capture stopped.
- The local preview freezes with the stream.
- A reconnect keeps the pause. A new share, or a new region or source confirmed
  by the sharer, starts live. Pause is refused until the share is `On`.
- Only the screen has pause. The camera keeps on and off.

Files: `crates/desktop/calls/src/video/send.rs`, `calls/src/native/call.rs`
(the share's child call), `apps/desktop/src/call_manager.rs` (`NativeHandle`).

Acceptance:
- [ ] Sender tests with a source that numbers its frames: after pause returns,
      no later number is encoded, with a full queue and an encode in progress.
- [ ] A keyframe request while paused yields exactly one IDR of the held frame.
- [ ] Resume on a static source yields an IDR of the current screen, also when
      it changed during the pause.
- [ ] Reconnect while paused sends only the held frame; stop while paused ends
      the share within the existing limit.
- [ ] A paused share whose screen is static causes no wake-ups in the sender.
      `mise run test:perf` numbers in the PR.
- [ ] **Unproven, check by hand in a real call:** the service keeps a paused
      share on stage for five minutes, and a person who joins meanwhile sees the
      held picture. If not, stop and bring the result back; do not add a
      keepalive without approval.

### S3. Pause sharing: controls (D2-09)

- The sharing pill in the call window gets **Pause** / **Resume** before
  **Stop**. Paused text: "Paused. Others see the last picture of {name}."
  The paused state uses an icon and the word, not colour alone.
- The same control in the pill panel (PAR-226) and the mini window. The region
  frame shows the paused state too.
- Action `call::TogglePauseShare`, bindable, no default shortcut.
- `CallBarEvent::TogglePauseShare`, `CallManager::toggle_pause_share`; the
  paused flag resets when the share ends.
- Viewers get no paused mark on the current engine: nothing in the call carries
  it. The docs say so.

Files: `components/src/{call_bar,call_mini}.rs` and the share pill,
`apps/desktop/src/{call_window,call_mini_window,call_manager}.rs`, catalogs,
keymap, docs. PAR-237 (own share preview) touches the same views: whichever
lands second shows the paused state in the preview.

Acceptance:
- [ ] View tests: real clicks on Pause, Resume and Stop reach the engine in
      every surface; the control is absent when not sharing and disabled while
      the share starts.
- [ ] Stop and share again starts unpaused.
- [ ] Label, tab stop and focus ring on the control.
- [ ] Baselines `call_share_presenting` paused (display and region) and the mini
      window, light and dark; `design-reviewer` pass.
- [ ] Catalogs and site docs (`calls.mdx`) in en, es, ca.

## Part 2: remote control

### Amendments to the 2026-11-28 spec

Proposed here, approved with this plan. The app has gained sharing features
since that spec. Events, wire format and relay rules do not change.

1. **Which shares.** The spec assumes the main display on macOS. Today any
   display, a window or a region can be shared, also from Windows and Linux.
   Version 1 offers pointers and control only for a **whole display shared from
   macOS**. For any other share `State.accepting_requests` is false and the
   viewer shows neither. Viewers can be on any desktop platform.
2. **Which display.** `x, y` map to the bounds of the *shared* display, not the
   main one (RC§4.4).
3. **Pause revokes.** Pausing the share releases every held button and key,
   sends `Revoke` with reason `stopped` and sets `accepting_requests` false.
   Resuming needs a new request. Nobody may act on a screen they cannot see.
4. **Parla's own windows.** "Hide Parla windows from the share" is on by
   default, so a controller could click a Parla window they do not see. Input
   that would land on a Parla window, and keys while Parla has the focus, are
   dropped. This also keeps a controller from changing the remote control
   settings or allowing someone else.
5. **Overlay.** Always excluded from capture, whatever the sharer chose for
   Parla's windows.

One gap to settle in R3: with `accepting_requests` false a viewer cannot tell
"no pointers here" from "requests are off". Pointers must stay possible when the
sharer only turned requests off, so R3 decides how a viewer learns that a share
takes no pointers, without a wire change if it can.

### R0. Desktop relay engine

An epic with a plan of its own; this only fixes its boundary. New
`crates/desktop/calls/src/relay/`, driven by `domain::RelayCallJoin` and
`CallKeyDelivery`: transport and reconnect, microphone and speaker, camera send
and receive, media sealed with `call_crypto`, keys from `native_call_member`.
The call manager shows it in the same surfaces as today's calls. No plain media
path.

Acceptance:
- [ ] Own plan approved, with its slices (at least: transport and audio, keys,
      video, app wiring and warnings).
- [ ] Desktop to desktop and desktop to browser calls through a real server
      with audio and camera; the checks of D§11.3 that apply pass.
- [ ] A frame that does not open is dropped and never played; no join without
      `call_e2ee`.
- [ ] Call perf budgets hold.
- [ ] D§11.1 (E-3) and `desktop-client.md` say what is really in the tree.

### R1. Screen share over the relay

Depends on R0. Send and receive a share as its own sealed stream, using the
existing capture, picker and `VideoSender`, with S2's pause.

Acceptance:
- [ ] Display, window and region shares reach a second desktop client sealed;
      the server's share limit gives a clear message.
- [ ] Pause and resume pass S2's tests on this path.
- [ ] A late joiner sees a paused and a live share.

### R2. Control events and state machine

No dependency. A pure module, `step(state, now, input) -> effects`, with no
socket, clock or window, like `native_call_member`. Holds the codec of RC§3 and
the rules for request, grant, revoke, release, timeouts, `seq`, rate limits,
local input pause, and amendments 1 and 3.

Acceptance:
- [ ] Round trip of every event; unknown version or tag, truncated, oversized
      (over 512 bytes plain) and non-UTF-8 input dropped without a panic.
- [ ] One test per rule of RC§2, RC§3 and RC§8's state machine list.
- [ ] A forged sender (authenticated leaf is not the granted person) and a
      stale `grant_id` never produce an inject effect.
- [ ] Share end, pause, leave, rejoin and a second request never leave a grant
      behind. One controller at a time.

### R3. Pointers

Depends on R1 and R2. Sealed control stream in the engine; pointers with names
on viewers' tiles; the macOS click-through overlay; the "Point" toggle;
`calls.remote_control.show_pointers`. No control yet: requests are not offered.

Acceptance:
- [ ] Two clients exchange pointers through a real server; at most 30 a second,
      the last position always arrives, no timer while nothing moves.
- [ ] Guests neither send nor receive them.
- [ ] The overlay takes no clicks and is not in the shared picture, with "Hide
      Parla windows" on and off (hand check).
- [ ] Baselines for the tile with pointers, light and dark.

### R4. Consent and the viewer's side

Depends on R3. Request, waiting, cancel, Allow, Deny, the banner with Stop, the
controlling state, focus capture on the tile,
`calls.remote_control.allow_requests`, the Accessibility prompt on the first
Allow. Injection is a recording fake behind a trait, so the feature stays
hidden in release builds until R6.

Acceptance:
- [ ] No path grants without a click on Allow for that person in this share; no
      "always allow".
- [ ] The prompt shows "Everyone in the call can see what is typed".
- [ ] Stop is visible in the overlay banner, the pill and the call window for as
      long as someone controls.
- [ ] Missing Accessibility permission denies the request and explains why.
- [ ] Esc twice and "Stop controlling" release; ⌘Q and ⌘Tab stay local.
- [ ] Baselines for the prompt, the banner and the controlling state; catalogs
      in en, es, ca.

### R5. Injection and staying in charge (macOS)

Depends on R4. `CGEvent` injection with its tag, key map, drag release after
2 s, local input wins for 750 ms, the global shortcut
`call::StopRemoteControl` (⌃⌥⌘.), amendments 2 and 4.

Acceptance:
- [ ] Key map table tests; the recording fake shows the exact events for click,
      drag, scroll, key and text.
- [ ] Stop, share end, disconnect and app quit release every held button and key.
- [ ] Local input drops remote input for 750 ms; nothing is queued.
- [ ] Input outside the shared display or on a Parla window is dropped.
- [ ] If the input monitor cannot start or dies, control ends: without it
      neither local priority nor the shortcut works.
- [ ] The monitor exists only while someone controls.
- [ ] Hand check on two Macs by the owner: second display, mixed scale factors,
      shortcut with Parla in the background.

### R6. Review and release

Depends on R5.

- [ ] Independent security review of R2 to R5 against RC§2, findings closed.
- [ ] Site docs in en, es, ca, with the permission, the limits (macOS sharer,
      whole display) and how to stop.
- [ ] The feature is shown in release builds.

Not planned here: sharing control from Windows or Linux, control of window and
region shares, guests, clipboard, file transfer.

## Review focus

1. **Pause race:** a frame popped just before the click must not leave after it.
   S2, first test.
2. **Blind control:** paused share, hidden Parla windows. R2 and R5.
3. **A call without a control:** S1 must not land before the pill covers web
   view calls.
4. **Stuck input:** a held key or button after a disconnect. R5.
