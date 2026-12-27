# Remote control and shared cursors in calls

Status: decided 2026-11-28 (owner asked for remote control during a screen
share, for support and pairing, and for a second cursor "like Miro"). Builds
on the calls design (relay calls, C-5 screen share) and the call E2EE design
(`docs/specs/2026-11-27-call-e2ee-design.md`, "D" below). Client slices, their
order and proposed amendments:
`docs/specs/2026-12-24-call-pill-pause-remote-control-plan.md`.

## 1. What people get

- **Cursors.** While someone shares their screen in a relay call, every
  member watching it can point at it: their pointer appears on the shared
  screen, with their name and a colour, for everyone watching and on the
  sharer's own display (a click-through overlay). Pointing moves nothing on
  the sharer's computer. This is the "second cursor": several people can
  point at once, as on a Miro board.
- **Remote control.** A viewer asks for control ("Request control" on the
  shared screen). The sharer sees "Alice wants to control your screen" with
  Allow and Deny. Once allowed, Alice's clicks, drags, scrolls and keys act
  on the sharer's computer, until either side stops it, the share ends or
  Alice leaves. One controller at a time.
- **Shared focus, two pointers.** While Alice controls, her pointer stays a
  separate cursor drawn on the overlay. Her moves do not move the sharer's
  system cursor; a click, drag or scroll of hers moves the system cursor to
  her point for that action and puts it back where the sharer left it. Keys
  go to whatever has focus. macOS has one system cursor, so during Alice's
  drag the sharer's own mouse is paused (section 4.3).

Not in this version: guests (the browser page neither points nor controls,
and never receives these packets), window shares (the app shares the main
display only), Windows and Linux (no capture there yet), annotations and
drawing, clipboard sync, file transfer.

## 2. Threat model

Remote control turns "can see my screen" into "can act as me", so:

1. **Consent per grant.** Nothing is injected without an explicit Allow from
   the sharer for that person, in this share. A grant never survives the
   share, the call, a leave or a rejoin; there is no "always allow".
2. **The sharer stays in charge.** Local input wins (section 4.3); a Stop
   button is always on screen while controlled (the overlay banner and the
   call bar); a global shortcut (default ⌃⌥⌘. , rebindable action
   `call::StopRemoteControl`) stops it from anywhere, also when the app is
   in the background.
3. **The server cannot read or forge it.** Pointer, request, grant and input
   events are sealed like media (SFrame under the call's MLS keys, D§4), in
   their own stream. The relay forwards them without reading them; a
   malicious server can drop or delay them (it can already cut the call) but
   cannot type on anyone's computer. The sender is authenticated by its KID
   (its MLS leaf), not by the relay's `user_id`; a receiver acts only on
   events whose sealed sender matches the authenticated leaf of the person
   it granted.
4. **Other members.** Everyone in the call holds the call keys, so another
   member could in principle decrypt input events addressed to the sharer.
   The relay unicasts input events to the sharer's sessions only (section
   5.2), and members already see the shared screen; typed secrets show on it
   anyway. The UI says so: "Everyone in the call can see what is typed".
5. **Permissions.** Injection needs the macOS Accessibility permission. The
   app asks for it only when the sharer first clicks Allow, explains why, and
   denies the request cleanly if it is missing.
6. **Abuse limits.** Rate limits on the relay and in the receiver; requests
   from one person at most once every 10 s (a denied request blocks that
   person's requests for 60 s); input events outside the shared display are
   dropped.

## 3. Events

All events are one message per packet in a small hand-written binary
encoding (no new dependency; the shapes are tiny): a version byte (1), an
event tag byte, then the fields in table order, integers little-endian,
strings as a u8 length and UTF-8 bytes. A receiver drops an unknown version
or tag. Coordinates are fractions of the shared frame, `x, y` in
`0..=65535` (u16), so they do not depend on either side's resolution.

| Event | From | To | Fields |
|---|---|---|---|
| `Pointer` | any member watching a share | everyone | `share` (sharer user id), `x`, `y`, `visible` |
| `Request` | viewer | sharer | `share` |
| `Cancel` | viewer | sharer | `share` |
| `Grant` | sharer | everyone | `to` (user id), `grant_id` (random u64) |
| `Deny` | sharer | requester | `to` |
| `Revoke` | sharer | everyone | `grant_id`, `reason` (`stopped`, `local_shortcut`, `share_ended`, `left`, `timeout`) |
| `Release` | controller | everyone | `grant_id` |
| `State` | sharer, once a second while sharing | everyone | `controller` (user id or none), `grant_id`, `accepting_requests`, `paused` |
| `Input` | controller | sharer | `grant_id`, `seq` (u32), one of `Move{x,y}`, `Down{button,x,y,clicks}`, `Up{button,x,y}`, `Scroll{dx,dy,x,y}`, `Key{down, code, mods}`, `Text{s}` (IME / dead keys, at most 64 chars) |

- `State` makes the state converge after loss or a late join: a viewer that
  missed `Grant` learns it from the next `State`; a controller whose
  `grant_id` is no longer the sharer's current one stops at once.
- `Key.code` is a platform-neutral key name (the GPUI keystroke key, e.g.
  `a`, `enter`, `left`, `f5`) and `mods` a bit set (shift, ctrl, alt,
  cmd, fn); the sharer maps it to a macOS virtual key code. Unknown names
  are dropped.
- `seq` orders input; the sharer drops an `Input` whose `seq` is not newer
  than the last one applied for that grant.
- `Pointer` is sent at most 30 times a second and only on change, plus one
  `visible: false` when the pointer leaves the shared screen. A move the
  limit holds back is kept (the newest only) and sent as soon as the limit
  allows, so the last position always arrives; the viewer arms that one
  deadline only while a move waits.
- `State.paused` is true while the sharer's own input pauses the controller
  (section 4.3); the sharer sends a `State` at once when a pause starts and
  when it ends, besides the once-a-second one.
- A controller who sends nothing (no `Input`, no `Pointer`) for 10 minutes
  loses the grant: the sharer sends `Revoke` with reason `timeout`, checked
  on its once-a-second `State` tick.

## 4. The sharer's computer (macOS)

### 4.1 Overlay

A borderless, transparent, click-through window (`ignoresMouseEvents`,
level above normal windows, all spaces, excluded from the screen capture
with ScreenCaptureKit's excluded windows so viewers do not see it twice)
covers the shared display. It draws each remote pointer (arrow, name label,
the member's colour from the call palette) and, while controlled, a banner
at the top centre: "Alice is controlling your screen · Stop (⌃⌥⌘.)".
Pointers fade after 3 s without movement.

### 4.2 Injection

`CGEventCreateMouseEvent` / `CGEventCreateScrollWheelEvent` /
`CGEventCreateKeyboardEvent` posted with `CGEventPost(kCGHIDEventTap)`,
tagged with a private `kCGEventSourceUserData` value so the app's own
local-input monitor can tell injected events from the sharer's. A click
warps the system cursor (`CGWarpMouseCursorPosition`) to the controller's
point, posts down/up, and warps back to the sharer's last local position;
a drag keeps it there until `Up` (or 2 s without input), then puts it back.
The 2 s rule is the engine's: with a button held and no `Input` for 2 s it
calls `release_all` (up for every held button, cursor back), checked on the
`State` tick and before the next `Input`, with no timer of its own.
`Text` posts keyboard events with `CGEventKeyboardSetUnicodeString`.

### 4.3 Local input wins

A listen-only event tap (or `NSEvent` global and local monitors) sees the
sharer's own mouse and keyboard (events without the injected tag). Any local
input pauses remote input for 750 ms: events arriving in that window are
dropped (not queued), so the two people never fight over the cursor; the
controller sees "Paused: Bob is using the mouse" (from `State.paused`).
The stop shortcut is
checked in the same monitor.

### 4.4 Mapping

The shared frame is the main display's capture; `x, y` map to the display's
bounds in global coordinates (points, `CGDisplayBounds`). Events outside are
dropped. If the display's size changes mid-share, the next frame carries it.

## 5. Relay and protocol

### 5.1 Packet

A media packet with `media_type` **64** (`CONTROL`, an extension value
outside upstream's enum; upstream clients drop unknown types) and an SFrame
frame in `data`, sealed under context **4** (`Stream::Control`, D§4.4 gains
it: "4 control"; the AAD media kind gains `control`). Plaintext is at most
512 bytes; the sealed `data` at most 600.

### 5.2 Relay rules (server)

- Forward only between members' sessions: never to or from guests (a guest's
  control packet is dropped as `NoRight`).
- `data` must be a well-formed SFrame frame (no plain control, ever).
- Size cap 1 KiB per packet; a per-sender bucket of 60 packets a second,
  burst 120 (pointer at 30/s plus input); over it, dropped.
- Unicast when the packet names a target: the media packet's `user_id`
  field carries the target user id, as for keyframe requests, and the relay
  delivers to that user's sessions in the call only (`Request`, `Cancel`,
  `Deny`, `Input`); without a target, to every member session.
- Capability `call_control`, advertised with `calls_relay` and
  `call_e2ee`; the protocol gets section 9.5.4 "Pointers and remote
  control" with this packet and the rule that receivers act only on
  authenticated senders. The server reads none of it.

## 6. The viewer

- The screen tile shows everyone's pointers (not one's own) with names.
- Moving over the shared screen sends `Pointer`; a "Point" toggle on the
  tile (on by default) stops sending.
- "Request control" on the tile's menu and as a button on hover; while
  pending: "Waiting for Bob…" with Cancel; denied: a toast.
- While controlling, the tile takes keyboard focus; mouse and key events on
  it become `Input`; Esc twice quickly or "Stop controlling" releases.
  App shortcuts that would act on the viewer's own Parla (⌘W, ⌘Q, ⌘Tab
  cannot be captured) are sent instead while the tile has focus, except
  ⌘Q and ⌘Tab, which stay local.

## 7. Settings

- `calls.remote_control.allow_requests` (default true): off, requests are
  denied automatically and the request button is hidden for others (the
  `State` flag `accepting_requests`).
- `calls.remote_control.show_pointers` (default true): off, pointers are not
  drawn on your overlay or tiles.
- Keymap action `call::StopRemoteControl`, default ⌃⌥⌘. .

## 8. Testing

- call_crypto: control stream KIDs, AAD kind, round trip.
- Server: relay rules (guests excluded, plain dropped, size, rate, unicast),
  capability, protocol types; conformance check P9.5.4 (control forwarded
  sealed between members, never to guests).
- Client engine: the control state machine against a fake relay (request,
  grant, deny, revoke on share end / leave / local shortcut, stale
  `grant_id`, `seq` ordering, rate limits, local-input pause), event
  encoding round trips.
- macOS: key mapping table tests; injection behind a trait with a recording
  fake; the overlay and injection checked by hand on real hardware (owner).
- UI: baselines for the tile with pointers, the request prompt, the
  controlled banner and the controlling state.
