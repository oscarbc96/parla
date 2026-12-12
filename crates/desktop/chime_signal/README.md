# chime_signal

Provider-neutral signalling for Chime-style meeting control websockets (spec
section 6.6, layer 3): the wire messages, the frame codec and a sans-IO state
machine. No sockets, threads or timers.

## Frames

`encode` prefixes `0x05`; `decode` accepts a `0x02` or `0x05` first byte,
rejects empty, oversized (over 1 MiB), unknown-prefix, malformed and
unknown-type input with an `Error`, and never panics.

## State machine

`Machine::handle(now, Input) -> Vec<Output>` is the whole API, plus
`next_deadline()`; the caller owns the socket and the clock. Inputs: `Opened`,
`Frame(bytes)`, `Tick`, `LocalOffer { sdp }`, `Subscribe(Subscription)`,
`SetVideoPaused { stream_ids, paused }`, `SetMuted(bool)`, `Leave`, `Closed`,
`ClosedNormally` (close code 1000 only: a clean `Left` once joined; 1001 and
every other code is `Closed`).
`LocalOffer { sdp }` is exactly
`Subscribe(Subscription { sdp, video_send: None, receive_stream_ids: vec![] })`.
Outputs: `Send(bytes)` to write to the socket, and `Event`s: `TurnCredentials`
(secrets in a zeroizing, redacted `Secret`), `RemoteAnswer` (the SDP answer,
the allocated send stream id and the track mappings), `Participants`, `Index`
(participant count, video sources, the stream ids paused at their source and
the at-capacity flag), `ResubscribeFailed` (a joined call survives it),
`Speaking`, `Error`, `AudioStatus` (the raw value, unexplained by the proto),
`Left`, `Failed`. `Tick` carries no payload: every input
takes the current `Instant` as the first argument of `handle`, so a deadline is
never judged against a stale time.

Sequence, as the Chime JS SDK does it (`DefaultSignalingClient`,
`SubscribeAndReceiveSubscribeAckTask`): `Opened` sends `JOIN` (protocol version
2, flag `HAS_STREAM_UPDATE`, `max_num_of_videos = 25`, random audio session id,
client details, `wants_compressed_sdp = false`); `JOIN_ACK` emits
`TurnCredentials`; `INDEX` emits `Index`; once the caller's subscribe is in (it
may arrive earlier and is held, and a later one replaces it) the machine sends
`SUBSCRIBE` (duplex `RX` like an audio-only Chime SDK client, `sdp_offer`,
`audio_host`, `audio_checkin = false`, one audio `send_streams` descriptor
labelled with our attendee id, `audio_muted`); `SUBSCRIBE_ACK` emits
`RemoteAnswer` and the state is `Joined`. `AUDIO_STREAM_ID_INFO` emits
`Participants` (the entries the frame carries; the caller merges deltas). The
join ack, the index and the subscribe ack each have 10 s, else `Failed`. Every
server `PING` is answered with a `PONG` of the same id; a client `PING` goes out
every 10 s from `Tick` as a keepalive. A frame that does not parse is dropped,
so a newer server cannot end a call with a frame type this proto lacks.

Video send: a `Subscription` with `video_send` turns `duplex` to `DUPLEX` and
adds a second `send_streams` entry after the audio one. The entry has
`media_type = VIDEO`, label `AmazonChimeExpressVideo`, stream id 2, group id 2,
our attendee id, the given bitrate and framerate, and its width and height when
non-zero. `receive_stream_ids` is sent as given, including an all-zero list; an
empty list is left out of the frame.

Video index: `Index` carries the INDEX sources whose media type is explicitly
VIDEO, in frame order. Like the SDK, when one attendee id appears with more
than one group id only the sources of its highest group id are kept.
`paused_at_source` is the frame's `paused_at_source_ids` and `at_capacity` is
its flag.

Resubscribe: a `Subscribe` while joined sends `SUBSCRIBE` at once. The state
stays `Joined` and a 10 s resubscribe deadline is armed. Its ack emits
`RemoteAnswer` like the first one. A missing ack on `Tick`, or an ack without
an SDP answer, emits `ResubscribeFailed` and the call stays joined.

Held subscribe: while a subscribe ack is pending (`AwaitSubscribeAck`, or a
resubscribe in flight) a later `Subscribe` is held, latest wins, and is sent
right after the ack. The output order is `RemoteAnswer`, then any due mute
frame, then the subscribe. A held subscribe is also sent after
`ResubscribeFailed`. A `Subscribe` before the socket opens, while leaving, left
or failed, is ignored.

Video pause: `SetVideoPaused { stream_ids, paused }` while joined sends a
`PAUSE` (paused) or `RESUME` frame with those stream ids. An empty list or any
other state is ignored.

Mute: `SetMuted` sends an `AUDIO_CONTROL` frame with `muted`, which is what the
SDK's `DefaultSignalingClient.mute` sends. Before the subscribe the value rides
in `audio_muted`; a change made while the subscribe ack is pending is sent
right after the ack.

Leave: `Leave` sends `LEAVE` and waits for `LEAVE_ACK` or the socket close,
then emits `Left` (after 2 s without either, the SDK's close timeout). A close
at any other time is `Failed`. A leave during a pending resubscribe still ends
in `Left` and never emits `ResubscribeFailed`.

The caller sleeps until `next_deadline()` and feeds `Tick`; there are no
internal timers and nothing to poll. `next_deadline()` is the earliest of the
current handshake, resubscribe, leave or ping deadline. The prost message of a
received join ack holds the TURN credentials as plain strings until it is
dropped inside `handle`; it is never stored or logged.

## Vendored protocol

`proto/SignalingProtocol.proto` is copied **unmodified** from the public
Apache-2.0 repository `aws/amazon-chime-sdk-js`, path
`protocol/SignalingProtocol.proto`, at upstream commit
`eb93c7d902f8952edf1b2b2abb83cb23d8802ccf` (fetched 2026-11-21). `LICENSE` is
that repository's Apache-2.0 text; see `NOTICE`. Update by re-fetching the file
and changing the commit above; never edit the proto by hand.

`build.rs` compiles it with `protox` (a pure Rust protobuf compiler) and
`prost-build`, so no `protoc` is needed. Versions are pinned exactly in the
workspace `Cargo.toml`: `prost` 0.14.6, `prost-build` 0.14.6, `protox` 0.10.0.
