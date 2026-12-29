# Connecting from the desktop app

How the Parla desktop app signs in to a self-hosted Parla server (provider
`native`). The protocol side is `protocol.md` section 5; this page is the
app side.

## Steps

1. Start the server and note its address (for example `127.0.0.1:8085`, or
   `chat.example.org`). A loopback address may be plain `http`; every other
   address is `https`.
2. Open Parla and choose "Add workspace" (or the sign-in screen on first start).
3. Pick "Sign in to a Parla server" and type the server address.
4. The system browser opens the server's own sign-in page. Enter your email,
   password and, if the server asks, the code of your second factor there.
   Parla never sees any of it. When the page says you are signed in, go back to
   Parla.
5. The workspace opens. If you belong to several workspaces on that server,
   the first one is added.

## What the app keeps

- `<data_dir>/native_accounts.json` (mode 0600): server address, workspace id
  and name, user id. No secret.
- The access and refresh tokens, one item per workspace: in the keychain
  (`parla://account/native/{workspace}`) in a release build, in
  `<data_dir>/development_credentials.json` (mode 0600, unencrypted) in a debug
  build, like the other providers' secrets. Tokens are never logged.
- The refresh token rotates on every use; the app writes the new one back
  after each renewal. If that write fails the session keeps working until the
  app restarts, then you sign in again.

## Presence

While you use the app (key presses, mouse moves, the window coming to the
front) it sends the `active` frame of protocol section 10.4, at most once per
30 seconds. Nothing runs while you do nothing.

## Files

With capability `files` the client sends files (the three-step upload of protocol
section 9.2: create, `PUT` the bytes, complete) and reads them back through the
file's own address, with the token sent to the server's host only. The browser
app shows and downloads files with the same capability; it does not attach yet.
With the same capability the uploader can delete a file (`DELETE /workspaces/{w}/files/{id}`);
the message then shows the file as deleted.

## Calls

When the server's own media relay is on (capability `calls_relay`), joining a
call runs its audio in the app, with no call window: the app starts or joins
the conversation's call (`POST /conversations/{c}/calls`), connects to the
first transport of the answer that works (WebTransport, given two seconds,
then WebSocket), sends the ticket as the first message and then exchanges
the relay's packets (protocol section 9.5). Audio is Opus, 48 kHz mono,
20 ms frames, packaged as the upstream browser library packages it, so a
guest in the browser and the app hear each other. A heartbeat says whether
the microphone is on and whether you are speaking (every five seconds and at
once on a change). If the connection drops, the app asks for a new join (new
tickets) and reconnects within fifteen seconds, inside the server's twenty
second rule; a close with an application code (the call ended, you were
removed, a limit) ends the call without a reconnect. Leaving closes the
connection and posts `leave`. Media is end-to-end encrypted (SFrame over MLS,
protocol section 9.5.3).

### What exists for encrypted calls

The relay call itself, with its `calls::relay` modules, is not in this tree yet, so
nothing below that names them is built. What is built, and where:

- `crates/core/call_crypto` (`call_crypto`): the MLS group, the SFrame keys
  and the committer rules, shared by every client and the server.
- `crates/providers/native/provider/src/e2ee.rs`: the device's call identity key,
  the `KeyRouter` that turns the event socket's key frames into
  `domain::CallKeyEvent`s, and `Delivery`, the `domain::CallKeyDelivery` over
  the group, key package and commit routes. It only carries bytes.
  The browser client (`native_web`) keeps that key in the tab's session
  storage, beside its refresh token (`WebCallKeys`, its own storage namespace
  apart from the tokens), and wipes it with the tokens.
- `crates/providers/native/call_guest` (`native_call_guest`): the guest's side of
  the group, for the browser guest page.
- `crates/providers/native/call_member` (`native_call_member`): the signed-in
  member's side, as a pure state machine, `step(state, now, input) -> effects`,
  with no socket, timer or clock of its own (it compiles for
  `wasm32-unknown-unknown`, `mise run web:check`). It creates or joins the group,
  applies commits, fetches the ones it missed and joins again with a new key
  package when they are gone (the server keeps sixteen), and acts as the
  committer when it is first in order among the devices still on the roster:
  adds batched 200 ms after the first key package, removes at once, an unknown
  leaf removed after five seconds, failover to the next device every three
  seconds, and an hourly re-key of its own leaf. A leaf whose credential is no
  Parla identity counts as an unknown device and goes the same way. Every
  request has an exit: failed requests are retried with a doubling wait (a
  minute at most, the server's `retry_after_s` when it gives one), a refusal
  that cannot change (`400`, `403`, `404`, `413`) ends in `Failed`, a join with
  no Welcome gives up after 30 seconds, and the key packages it sends follow the
  server's own bucket (five, then one every twelve seconds, one kept for a
  person's Retry). A device keeps its other key packages out after one
  Welcome: the committer may still add a resent package (replacing its leaf),
  and a removal while one is out sends it back to joining, ending in `Removed`
  only when no Welcome comes. A Welcome that names a key package but does not
  open (at most three) leaves the join able to take a real one. Retry redoes
  the group claim when no group is known, and from `Failed` with no key
  package left says when it can try (`TooManyRejoins { retry_at }`); a join
  that is waiting is left alone. The driver installs every `Keys` effect and
  drops its frame keys on `ClearKeys`, which comes whenever the device holds
  keys and is no longer `Active` (rejoining, removed, failed, left); that
  reset must let a newer epoch install again (`FrameKeys::reset`, not the
  terminal `clear`). A commit the server accepts but no device can
  apply orphans the group (ticket PAR-021). A device that is still `Joining`
  after `RESET_AFTER` (12 s; the server wants 10 s of quiet and a key package that waited 10 s) claims a fresh random group id with `replaces` set
  to the current one, once per join. The server accepts it only when the group
  is orphaned (every other non-guest device but the last commit's author has a
  live key package) and answers 204, or 409 with the epoch when it was taken or
  moved (a webinar attendee always gets 409; a refused claim drops the key packages the engine kept, a transient failure posts the same claim again with the usual back-off until the join times out). A commits page names the current group id, and a page that names another group than the device holds (it missed `call_e2ee_group`) resets it like the frame; a `Joining` device fetches once per resync to learn it. The server sends `call_e2ee_group` to the other devices and re-delivers
  the pending key packages to the claimant, which the engine keeps while its
  claim is out. The driver gets `NewGroup` and restarts its frame keys
  (`FrameKeys::restart`, which also drops the epoch floor because the new
  group's epochs begin at 0; `clear` still wins). Its `wire` module
  maps the protocol's key frames and bodies, and the HTTP answers, to its
  inputs.
- Webinars (`Config::webinar`, the person's `Seat`: `Stage` or `Audience`). The
  roster is the stage only, so the stage adds a device that is not on it when the
  server vouches for its identity key, and keeps the audience's leaves by the
  attendee list: `call_audience` makes it fetch the list, and a leaf that neither
  the roster nor a list asked for since names is removed after `AUDIENCE_GRACE`
  (0.5 s). The list names people, not devices, so an older device of an attendee
  who is still listed stays until they leave. An attendee's engine is passive: it
  follows commits and opens frames, is handed no sending key, and never commits,
  re-keys or resets. `call_role` changes the seat. A promotion re-keys the leaf
  at once and gives sending keys of that fresh epoch; a demotion is
  `StopSending`. This is what a well behaved client does. What an attendee may
  not do is refused by the server (relay rights per role, `403` for a commit):
  `crates/server/http/tests/calls_webinar_members.rs` tries it with a tampered
  attendee. The desktop app does not drive this yet.
- `call_role` is sent once and is not replayed, so the provider's signal stream
  (`provider/src/signals.rs`) reads the role from `GET /calls/{id}`
  (`webinar.roles`; who is not in it is an attendee) after the event socket came
  back or a role frame was dropped, and hands it on as a role signal with no
  `by`. One read per gap, no polling. A read has 10 s; a failed one is tried
  again with the socket's backoff (1 s, doubling to 60 s) until it is answered
  or a live `call_role` says the role. After three failures, or at once when the
  server refuses the read, the person counts as an attendee, so the microphone
  and camera are off while the role is unknown.
- The member driver seam. `native_call_member::port` is the IO-free adapter a
  host puts around the engine: `Host` is what the host tells it (the HTTP
  answers as `status` and body, event socket frames, wake, retry, leave) and
  `Action` is what the host does, in order (`Request`, `ResetKeys`,
  `InstallKeys`, `Wake`, `Notice`). A `Keys` effect followed by a `ClearKeys`
  in one batch is dropped, so a stale epoch is never installed. `wire` maps the
  HTTP answers (a `409` carries the server's epoch in `detail.epoch`) to the
  engine's inputs and failures. The provider's `Delivery` uses the same
  mapping, so a taken claim and a lost commit race carry the server's real
  epoch, and a failed key request is a `domain::KeyFailure` (transient,
  rate limited with the server's wait, or permanent) instead of a bare error.
- The browser app drives it in the call module (`apps/web/call/src/web/member.rs`,
  export `memberStart(cfg, host)`). The host (the app) keeps the access token and
  makes every request; the module only sees JSON bodies and `{ status, body }`
  answers (`claimGroup`, `sendKeyPackage`, `sendCommit`, `commitsAfter`,
  and in a webinar `audience`, the attendee list),
  asks `rejoin` for fresh media transports (their tickets are single use) and
  reports a JSON state through `onState`. The device key crosses once, as 32
  bytes zeroed after the copy. Keys go to `FrameKeys::install` and the packets
  it releases to `deliver_media`; `ClearKeys` is `FrameKeys::reset`. The module is
  glue: every decision is `native_call_member::driver` (IO-free, tested on the
  host in `tests/driver.rs`). Each host request has a deadline (20 s) and then
  counts as a dropped connection, so a promise that never settles cannot hold the
  engine's in-flight state; a `rejoin` that never answers fails the media link,
  which Retry leaves. Rejoins are spaced (at once, then 2 s, 4 s) and the count
  starts over only after the media stayed up 30 s; after three the link fails.
  Retry goes to what failed: the media reconnects alone, the engine gets
  `Host::Retry` only when it is failed, removed, or active with keys that did not install
  (it joins the group again for a new Welcome). After `leave` every call is a
  no-op. The host is called (`onState`, `setMedia`) only from a task of its own,
  so it may call `leave` or `setMic` from them; `retry_at_ms` in the state is an
  absolute time (ms since 1970). Timers: one wake-up for the driver (the engine's
  deadline, a request's, the rejoin's), the frame keys' one deadline, the connect
  wait and, only while the media is up, the one second tick; all end on `leave`,
  and nothing runs while idle. Mic and camera only (no screen
  share); remote video paints into canvases placed by `layout(rects)`. It needs
  no `SharedArrayBuffer`, so no cross-origin isolation headers. In a webinar
  `cfg.role` is the role at the join, and the app passes on what the event
  socket says with `setRole(role)` (`call_role`) and `audienceChanged()`
  (`call_audience`). An attendee's state is `attendee`; the module then has no
  microphone or camera to turn on, and both stay off after a promotion.

The app side of that module is `apps/web/src/call_module.rs` (the `CallPort`,
loaded lazily through `globalThis.parlaCall.load()`, which `boot.js` builds
from the `parla-call-js` and `parla-call-wasm` metas that `build.sh` fills)
and the pure mapping in `call_bridge.rs`: the host callbacks answer from the
provider's `CallKeyDelivery`, `rejoin` from `relay_call_join`, the module's
state becomes `CallReport`s and a callback of an old `CallId` is ignored. A
module that cannot load reports `Unavailable`; the session then opens the
provider's `huddle_url` in a new tab, or fails the call. The video is a
`.call-stage` element the port adds and removes on leave. It is not an overlay:
while there are tiles the app reserves a row between the timeline and the
composer (height from `layout.video-tile`, or `layout.video-strip-height` below
`layout.video-narrow-width`), tells the port that row's rectangle from painting
(`CallPort::place_stage`, once per change) and the port puts the stage on it
through CSS custom properties. The stage is `role="group"` and each tile is
named for its person (`describe_stage`); the tiles are one row, letterboxed.
The `/app/` policy gains the relay's WebTransport origin (the operator's
address reduced to https scheme, host and port) and nothing else (no `blob:`
script, no `mediastream:`: streams are attached as objects).

### Webinars

With capability `call_webinars` (protocol section 9.5.5; design doc
`docs/specs/2026-11-29-call-webinars-design.md`) a channel's call can be a
webinar: hosts and panelists on a stage, attendees in an audience.

- Starting is the same `POST /conversations/{c}/calls` with a `webinar`
  object (`start_webinar`); joining a conversation whose call is a webinar
  is the ordinary join (`relay_call_join`). The join answer's `role`
  (`host`, `panelist`, `attendee`; a meeting says `panelist`) is the
  engine's starting role, and `Call.kind` tells a webinar from a meeting.
- Routes, next to the call routes: `PUT /calls/{id}/roles/{user}`
  (`set_call_role`), `GET /calls/{id}/attendees` (`call_attendees`, a page
  of 100; the key delivery reads every page of 200 for the stage's
  encryption check), `POST` and `GET /calls/{id}/questions`,
  `PUT` and `DELETE .../questions/{q}/vote`, `PATCH` and `DELETE
  .../questions/{q}` (`post_call_question`, `call_questions`,
  `vote_call_question`, `set_call_question_state`, `delete_call_question`),
  the hand through `PUT /calls/{id}/state` with `hand` (`set_call_hand`,
  under the same 550 ms spacing as the other flags) and `POST
  /calls/{id}/reactions` (`send_call_reaction`). A host removes someone
  with `DELETE /calls/{id}/participants/{user}` (a guest:
  `.../guests/{g}`; `remove_call_participant`) and makes the webinar's
  guest link with `POST /calls/{id}/guest-links` and `{ "lobby": false }`
  (`call_guest_link`), so guests go straight into the audience.
- A huddle (`call_started`, `call_updated` and the call list) carries
  `Huddle::webinar` from the call's `kind` and `webinar` (the audience
  count, raised hands, `qa` and the hosts), read from the frame's JSON:
  the channel then shows "Webinar in progress" with Join.
- The event socket's `call_role`, `call_audience`, `call_hand`,
  `call_question`, `call_question_votes` and `call_reactions` frames go to
  the running call (the same router as the key frames, by call id) and
  arrive as `CallEvent::Role`, `Audience`, `Hand`, `Question`,
  `QuestionVotes` and `Reactions`. A `call_role` for someone else is
  ignored. A `call_audience` also tells the stage's key handling to look at
  the audience again.
- An attendee opens no microphone, makes no encoder and sends no heartbeat,
  camera, screen or control packet; it receives and decodes. A promotion
  opens the microphone muted and allows the camera and the screen; a
  demotion stops every capture and drops this person's tracks. A
  microphone handed over while an attendee is kept for the next promotion.
- Encryption: attendees are passive members of the call's one MLS group
  (they send a key package, apply commits and never commit). The stage
  takes an attendee's key package only when its key is the
  `identity_key` the server put in the `call_e2ee_key_package` frame. The
  committer is the stage device with the smallest device id in the group;
  another stage device commits a change pending for five seconds. A commit
  adds at most 50 packages and removes every leaver, one a second at most.
  An attendee's leaf stays while the attendee list names them; one it no
  longer names goes half a second after that list, if the person is not on
  the stage by then. Nobody's status lists the audience.

## Transport seams (desktop and browser)

The `native` crate does not name tokio or a socket library in its shared
code. Two traits carry what differs between a desktop build and a browser
build:

- `Runtime`: `spawn` a task and `sleep` a duration. The desktop impl is the
  tokio `Handle` (so `NativeFactory::new(handle, ..)` is unchanged); the
  browser impl (crate `native_web`) uses `spawn_local` and `setTimeout`.
- `EventSocket`: open the event socket for a URL and an access token, giving
  a `SocketStream` (`next`, `send_text`, `send_ping`). The desktop impl is
  tokio-tungstenite and sends the token as an `Authorization` header (unchanged).
  The browser impl is a `WebSocket` that sends `{ "type": "auth", "token": ".." }`
  as its first frame (server capability `events_auth_frame`); the token never
  appears in the URL and the frame is wiped after it is sent. `connect` holds
  until the server's first frame (`hello`) or a close, so close codes 4001
  (token expired) and 4003 (bad token) surface as `SocketError::Unauthorized`
  and take the normal renewal path; no answer in 15 s is a failed attempt. A
  page cannot send a ping frame, so `send_ping` sends the protocol's `ping` as
  a text frame and the server answers with a text `pong`.

`Transport { rt, socket }` bundles them; `with_transport` constructors take it.
Timing uses `web_time::Instant`. The cargo feature `desktop` (default) holds
the file-backed accounts, the loopback browser sign-in, tokio-tungstenite and
the GPUI sign-in screen; `--no-default-features` builds for
`wasm32-unknown-unknown` (`mise run web:check`).

`native_web` also provides the browser sign-in: a full-page redirect with PKCE
(state and verifier wait in `sessionStorage` across the redirect), the redirect
URI `{origin}/app/callback/`, client id `parla-web` (a constant until the
server's discovery names `auth.web_client_id`), scope `chat`, device kind
`web`. Only the refresh token lives in `sessionStorage`; the access token stays
in memory, so a reload renews it. Signing out revokes the refresh token at the
issuer's revocation endpoint (RFC 7009), then clears the tab; an unreachable
server is logged and does not keep the person signed in.

Open: `Api`, discovery and the token calls still go through reqwest, which on
wasm follows redirects. The `native_web` request type with `redirect: "error"`
exists but is not wired into them yet; that lands with the web app (phase 1.3).

## Not done

Choosing among several workspaces of one server, and revoking the device at the
server on sign-out.

When the sign-in page (the metadata's `authorization_endpoint`) is on another
host than the typed address, `run` ends with `SignInResult::ConfirmHost` on
every client: nothing opens until the person continues, and the desktop
opens its loopback listener only then. The issuer's own host does not count.
Hosts are compared and shown as the URL parser gives them (lower case,
punycode), without scheme, port or path (`auth::other_host`). On iOS and
Android `crates/mobile/ffi` holds the answer and asks the app with
`on_confirm_host` (`docs/mobile.md`, "Sign-in bridge").

## Calls media (video)

> Status: most of this section describes code that is not in this tree. There
> is no relay call, no VP9 or libvpx decoder (`vpx.rs`, `mise run
> deps:libvpx`), no videocall-rs crate and no `video` feature. The video
> pipeline in `crates/desktop/calls/src/video` is H.264, with camera and
> screen capture, and is not connected to the relay.

The native huddle video pipeline (server spec stage C-5) lives in
`crates/desktop/calls/src/video`; the relay call that carries it (stage C-5c, below) is
described by the protocol, but this tree has no `calls::relay` module yet: the calls
crate holds the session state machine, the audio pipeline and the video pipeline, and
the relay wiring is not in it. It pins the
videocall-rs wire crate exactly (`videocall-types = 9.0.0`, as the server
does), so the desktop client, the relay and the guest page agree on
`PacketWrapper` and `MediaPacket`.

- Encoding is `videocall-codecs` 0.1.18's pure-Rust VP9 encoder, the default
  backend of upstream's own native client. Its output is the profile-0 subset
  the guest page's WebCodecs decoder takes.
- Decoding is libvpx 1.17.0 through `env-libvpx-sys` 5.1.3, the bindings
  upstream's `videocall-codecs` uses, driven synchronously by
  `crates/desktop/calls/src/video/vpx.rs`. Upstream's own `NativeDecoder` was rejected
  for this: it owns a worker thread, prints a line per frame and reports
  frames only through a callback, so the pipeline could not get a frame back
  from the call that decoded it. The wrapper makes the same libvpx calls
  (`vpx_codec_dec_init_ver`, `vpx_codec_decode`, `vpx_codec_get_frame`,
  `vpx_codec_destroy`) in one function, checks a packet's advertised size with
  `vpx_codec_peek_stream_info` against a memory budget before libvpx allocates
  for it, and rebuilds the context after an error.
- libvpx itself is not vendored in the workspace: `mise run deps:libvpx`
  downloads the pinned release tarball
  (`libvpx-1.17.0.tar.gz`, sha256
  `7f98aae5c52c46e85b7b26feabcab9b1554605e771bd1df1d6e6a00ee22fa8ed`),
  verifies the hash, configures it (`--disable-examples --disable-tools
  --disable-docs --disable-unit-tests --enable-vp9 --enable-pic
  --enable-static --disable-shared`) and installs the static library into
  `~/.cache/parla/libvpx-1.17.0-<os>-<arch>`, outside the repo. A second run
  is a no-op. On macOS the task patches libvpx's configure, because upstream
  sends Darwin targets down its iOS path (iPhoneOS SDK, iOS objects that refuse
  to link into a macOS app); NEON intrinsics stay enabled. On x86_64 without
  nasm or yasm it builds libvpx's C-only generic target instead. Licence:
  BSD-3-Clause plus the WebM codecs' PATENTS grant; `cargo deny check` passes.
- The crate reads `VPX_LIB_DIR`, `VPX_INCLUDE_DIR`, `VPX_STATIC=1` and
  `VPX_VERSION`. `scripts/libvpx-env.sh` (sourced from `mise.toml`'s `[env]`)
  exports them only when the cache prefix exists, so a machine that never
  builds video is unaffected. Outside mise, source that script before `cargo`.
- `videocall-rate-control` 0.1.0 supplies the bitrate ladder; the pipeline
  steps one rung down on the relay's `CONGESTION` packet and one rung up per
  climb interval, within the configured maximum.
- The module and its media dependencies (`videocall-codecs`,
  `env-libvpx-sys`, `videocall-rate-control`) are behind the `calls` crate's
  `video` feature, off by default: `cargo build -p parla` needs no libvpx.
  `mise run test:video` builds the library when missing, then runs
  `cargo nextest run -p calls --features video`. `videocall-types` and
  `protobuf` stay unconditional because the audio coder shares them.

Camera and screen capture live in `crates/desktop/calls/src/video/capture` (same
`video` feature; the camera is macOS and Linux, other systems get
`VideoError::Unsupported` for it):

- Camera: AVFoundation (`AVCaptureSession`, `AVCaptureDeviceInput`,
  `AVCaptureVideoDataOutput`) through `objc2-av-foundation`. Devices are
  listed with their `uniqueID` (stable across launches) and name, the system
  default first. Opening picks the device format closest to the requested
  size that reaches the frame rate, sets the frame duration from that
  format's own range, and asks the output for NV12 (video range) at the
  format's even size; frames are converted to I420 and stamped with the
  sample's presentation time (the capture clock) in microseconds.
- Camera on Linux: the xdg-desktop-portal Camera portal (ashpd) grants a
  PipeWire remote; Parla walks the registry for `media.role == "Camera"`
  nodes, reads YUY2, NV12 and I420 formats, opens an Input stream with a fixed
  format and converts to I420. Without a portal (no service on the bus, or
  `IsCameraPresent` fails) it connects to the default PipeWire socket. The
  frame rate sent is the requested one (lowered to what the format reaches),
  not the camera's own. A camera exposed twice (v4l2 and libcamera) is listed
  once, and a node without formats falls back to its output ports.
- Screen: ScreenCaptureKit (`SCShareableContent`, `SCContentFilter`,
  `SCStream`) through `objc2-screen-capture-kit`, macOS 12.3 or later. A
  whole display (Parla's own windows excluded unless asked) or one window,
  at the screen profile's 10 fps, scaled by the system into 1920x1080 with
  the aspect kept and never scaled up. The stream delivers BGRA, converted
  here to BT.601 I420, the matrix the rest of the pipeline assumes.
- Opening never blocks the caller: `CameraSource::begin` and
  `ScreenSource::begin` return a pending handle and open on their own thread
  (the audio pipeline's begin/pending split), so a hung camera or the
  permission prompt holds only that thread. `start` attaches the frame
  queue and asks the device to run asynchronously; dropping the source
  detaches it and stops the device on its own queue.
- Device unplugged (`AVCaptureDeviceWasDisconnectedNotification`), a session
  runtime error and a stream that stopped arrive as `CaptureEvent`s.
- Permissions: camera through `AVCaptureDevice` authorization
  (granted, denied, restricted, not determined; the open asks when not
  determined), screen through `CGPreflightScreenCaptureAccess` /
  `CGRequestScreenCaptureAccess`. A refusal fails the open with
  `VideoError::PermissionDenied`, distinct from a device error. The camera
  needs `NSCameraUsageDescription` (already in the app's `Info.plist`);
  screen recording has no usage-description key, macOS shows its own prompt.
- Real time: the capture callbacks run on per-source serial queues, allocate
  one frame buffer, convert and hand the frame to the pipeline's bounded,
  drop-oldest queue; late camera frames are discarded by AVFoundation and
  ScreenCaptureKit holds at most three frames.

In a relay call (C-5c):

- Turning the camera or the screen on first sends `PUT /calls/{id}/state`
  (`set_call_media`); a `409` is shown as "the call has as many cameras on
  as it takes" (or screen shares) and nothing is sent. Only then does the
  engine open the source and its encoder; off stops it and clears the flag.
  The server drops a flag change within 500 ms of the previous one without
  a signal, so the provider sends them one at a time, each at least 550 ms
  after the last (a quick on and off still reaches the server).
- Each of the camera and the screen is an encode-only pipeline; one receive
  pipeline owns every remote stream's decoder, so each inbound `VIDEO` or
  `SCREEN` packet has one owner. Frames go out one per packet on WebTransport
  one-way streams (WebSocket messages on the fallback), a frame over the
  relay's 1 MiB packet limit is dropped and the encoder steps down.
- A lost frame asks its sender for a keyframe (`KEYFRAME_REQUEST`, target in
  the media packet's `user_id`, at most one every 550 ms to stay under the
  relay's two a second); a request for us, a new participant or a new
  connection forces a keyframe.
- Heartbeats carry `video_enabled` and `screen_enabled`. `CONGESTION` steps
  the video encoders down first; audio steps down only when no video is sent
  or every encoder is at its lowest rung. The relay's per-sender limit is
  split: 48 kbit/s kept for audio, the rest to the camera or the screen, or
  two fifths and three fifths when both run.
- Decoded frames reach the window through one latest-frame slot per tile
  (`calls::frames`), only for the tiles the window shows: a newer frame
  replaces an unread one, one coalesced wake-up per batch, no timer.
  On macOS the frame stays YUV: the window paints a full range BT.601 NV12
  `CVPixelBuffer` (`calls::video::PixelSurface`) as a surface and the GPU's
  shader, which knows only that layout, converts it. VideoToolbox decodes to
  the range the stream has, and `SurfacePool` brings the samples to that
  layout, BT.709 streams included, in one loop the compiler vectorises.
  VideoToolbox could deliver full range itself, but on a busy virtual Mac its
  converter held up single frames until the receive queue overflowed. The
  self view copies its I420 frame into a pooled buffer of the same kind.
  Elsewhere, or when no buffer can be made, `I420Frame::to_bgra` converts on the CPU in a loop the compiler
  vectorises; the window turns that buffer into the tile's image without a
  copy and drops the image it replaced from the sprite atlas. An image that
  was never painted (the window is covered) is freed at once: it has no
  texture, and no paint may come to drop it.
- The app's `video` feature (`parla/video`, passing through to
  `calls/video`) is off by default; without it a call offers no camera or
  screen buttons. `call_manager::video_source` is the one place the app
  picks what a camera or screen sends: on macOS and Windows the default camera at the
  camera profile (Windows: a Media Foundation source reader on its own capture
  thread, NV12, YUY2 or I420 converted to I420, MJPG decoded by the reader;
  a Windows camera privacy refusal is `PermissionDenied`) and the main display (`CGMainDisplayID`, Parla's windows
  left out); elsewhere the synthetic test pattern. The source opens on the
  engine's open thread (`VideoInput` carries an opener that returns the
  source and its frame size), so the encoder is made for what the device
  delivers.
- A refused permission (`VideoError::PermissionDenied`) is
  `LocalVideoState::Denied`, shown on the button as a refusal that says
  where to allow it; for the screen it adds that macOS applies the grant
  after Parla restarts. A capture that stops on its own (camera unplugged,
  stream error) stops the encoder and is shown as "could not be turned
  on".
