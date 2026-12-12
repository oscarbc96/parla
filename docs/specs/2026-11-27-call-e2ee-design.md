# Parla Server: end-to-end encryption of call media

- Status: **draft for owner review** (2026-11-27). Every choice is the
  author's proposal; §12 lists what the owner still has to decide.
- Settles what the server spec (`docs/specs/2026-11-20-server-design.md`,
  "S") asks of stage C-E in S§8.6.8. Where this document and S§8.6 differ,
  this one wins once approved, and S§8.6 keeps a pointer here.
- Wire protocol: `docs/providers/native/protocol.md` ("P"). The routes and
  frames of §6 go into P§9.5 as a new §9.5.3 when they are built.
- Client spec: `docs/specs/2026-11-12-design.md` ("C"), C§6.6 (live calls)
  and C§9 (budgets).

## 1. Intent

Owner rule (2026-11-27): calls are not released before media is encrypted
end to end. Today the relay of S§8.6.3 can read every audio and video
frame. After this work it cannot: frames are encrypted on the sender's
device and decrypted on the receivers' devices, with keys the server never
sees. The relay keeps forwarding, filtering and rate-controlling as before,
on the few clear fields it needs.

In scope: frame encryption, the group key, key distribution through the
server, identity and its checks, guests from a link, the relay, the desktop
client, rollout and tests.

Out of scope: call chat and notes (they are server data, P§9.40.7),
recording (there is none), mobile clients, and protection against traffic
analysis (who talks when, how much video).

## 2. Threat model

The adversary is the server: a malicious operator, or an attacker who owns
the host. Members' devices and the guest page code are trusted; a member
who is in the call may see its media, by definition.

| The server... | After this design |
|---|---|
| reads audio, video or screen content | No. Payloads are AEAD ciphertext under keys only the group's devices hold. |
| changes a frame or its metadata | No. Any change fails authentication and the frame is dropped. |
| replays an old frame | No. Receivers keep a replay window per sender key. |
| decrypts media from before someone joined, or after someone left | No. Every join and leave starts a new MLS epoch with fresh keys. |
| drops, delays or reorders packets | Yes. Any relay can. Clients show it as a bad connection. |
| sees who is in the call, when they speak, packet sizes and rates | Yes. Needed for forwarding and rate control (§4.2). |
| adds a ghost device to the group | Not silently. The device must appear in the MLS roster every client shows (§7.3). A fake device of a real member is caught only by the checks of §7. |
| sees the safety code | No. It is derived from the group's secrets. |
| forces a call without encryption | No. Clients have no unencrypted mode (§11.4). |

The server stays the authority on admission: who may join, who is removed.
End-to-end encryption does not replace that; it makes the server unable to
listen in, and makes an extra listener visible.

## 3. Building blocks and prior art

| Product | Frame encryption | Group key | Notes |
|---|---|---|---|
| Webex (zero-trust meetings) | SFrame | MLS | Cisco co-authored both standards. Checked in Webex's public documentation. |
| Jitsi Meet | AES-GCM over WebRTC encoded transforms | Per-sender keys over pairwise Olm sessions, ratcheted on join, replaced on leave; optional SAS emoji check | From Jitsi's public write-ups; not re-read for this document. |
| Signal group calls | Per-frame AEAD in RingRTC | Per-sender keys sent over the existing one-to-one Signal sessions, new key on leave | From Signal's public write-ups; not re-read. |
| Zoom E2EE | AES-256-GCM | A meeting key chosen by the meeting leader, sent to each participant over pairwise Curve25519; a "security code" to compare | From Zoom's 2020 white paper; not re-read. |
| videocall-rs upstream | AES-128-CBC with a fixed IV, no authentication, the whole `MediaPacket` encrypted | RSA key transport per peer | Rejected in S§8.6.8. Checked in its source (§8.1). |

The standards:

- **SFrame**, RFC 9605: a small header (key id and counter) in front of an
  AEAD ciphertext of one media frame, with a key schedule from a base key.
  Its §5.2 defines how to take base keys from MLS.
- **MLS**, RFC 9420: continuous group key agreement with a ratchet tree.
  Commits change the group and start a new epoch; an exporter gives each
  epoch's secrets to the application. Its architecture (RFC 9750) names a
  "delivery service" that orders commits and holds no keys, which is the
  server's role here.

The design follows Webex: SFrame frames keyed from MLS epochs. It is the
only one of the four that is a published standard end to end, it scales to
the 100-person cap, and two maintained Rust libraries exist for each half.

## 4. Frame encryption

### 4.1 Cipher suite

**Recommended: SFrame `AES_128_GCM_SHA256_128` (0x0004)**, paired with MLS
`MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519` (0x0001), the suite every
MLS library must implement.

| Option | Verdict |
|---|---|
| SFrame 0x0004, AES-128-GCM, 16-byte tag | **Chosen.** Hardware AES on every desktop CPU, constant-time software AES in wasm, available in `ring` and RustCrypto, matches MLS 0x0001. |
| SFrame 0x0005, AES-256-GCM, SHA-512 | Equally sound, slightly slower. Pairs with a 256-bit MLS suite (0x0005 or 0x0007, both on NIST curves) or a mixed pair. Open for the owner (§12, question 1). |
| SFrame 0x0001 to 0x0003, AES-CTR with a truncated HMAC | Shorter tags (4 to 10 bytes) save up to 12 bytes per packet. `ring` has no AES-CTR, and short tags weaken forgery resistance. Rejected. |
| ChaCha20-Poly1305 | Not an SFrame suite in RFC 9605. Rejected. |
| Upstream AES-CBC | No authentication, fixed IV. Rejected (S§8.6.8). |

### 4.2 What is encrypted and what stays clear

A media packet on the wire is a `PacketWrapper` (fields `packet_type`,
`user_id`, `data`, `session_id`) whose `data` is a serialised `MediaPacket`
(fields `media_type`, `user_id`, `data`, `frame_type`, `timestamp`,
`duration`, `audio_metadata`, `video_metadata`, `heartbeat_metadata`), in
`videocall-types` 9.0.0.

**Only `MediaPacket.data` is encrypted**: the Opus frame (with its
redundancy block when `audio_format` says RED) or the VP9 frame. Everything
else stays clear protobuf. Upstream encrypts the whole `MediaPacket`
instead; that hides the media type and makes the relay's filter, rights
and limits impossible, so the split differs from upstream on purpose.

| Field | Clear | Authenticated | Why the relay or the receiver needs it |
|---|---|---|---|
| `PacketWrapper.packet_type` | yes | no | The relay's filter (S§8.6.3) |
| `PacketWrapper.user_id`, `session_id` | yes | `user_id` yes (§4.3) | The relay stamps the true sender; receivers check it against the key id |
| `MediaPacket.media_type` | yes | yes | Rights (publish, screen), video-before-audio drops, limits |
| `MediaPacket.user_id` | yes | yes for media; it is the target of a keyframe request | Stamping, keyframe routing |
| `frame_type` (key or delta) | yes | yes | Keyframe flag for receivers' jitter buffers; readable to the relay |
| `timestamp`, `duration` | yes | yes | Playout |
| `audio_metadata`, `video_metadata` (sequence, codec, format) | yes | yes | Jitter buffers, decoder set-up |
| `heartbeat_metadata` (camera, mic, screen, speaking) | yes | yes (§4.6) | Video sender count; the speaking ring |
| `MediaPacket.data` | **no** | yes | The media |
| `DIAGNOSTICS` packets | yes | no | Receiver statistics for rate control; no content |
| `CONGESTION`, `SESSION_ASSIGNED`, `MEETING` | yes | no | Sent by the server only |
| `RTT` probes | yes | no | Answered by the server |
| `KEYFRAME_REQUEST` | yes | no | A forged one costs bitrate only, and the relay limits it to two a second |

What the server learns from the clear fields: who sends what kind of media,
when, how large, and who is speaking. The speaking flag is visible to the
server anyway from audio packet rates with discontinuous transmission; it
stays clear (§12, question 5).

### 4.3 Layout and authenticated data

`MediaPacket.data` becomes:

```
SFrame header (1 to 17 bytes) || AES-GCM ciphertext || 16-byte tag
```

The SFrame header is RFC 9605 §4.3 unchanged: a config byte, then the key
id (KID) and the counter (CTR) as short big-endian integers.

The authenticated data is the SFrame header followed by a fixed binary
encoding of the clear fields. Protobuf encoding is not canonical and the
relay re-encodes packets when it stamps them, so the metadata is never
taken as bytes off the wire; both sides rebuild it from the parsed fields:

| Bytes | Field |
|---|---|
| 8 | ASCII `parla-m1` (format and version) |
| 1 | `media_type` (protobuf enum value) |
| 1 | key frame: 1 when `frame_type` is `key`, else 0 |
| 8 | `timestamp`, IEEE 754 bits, big endian |
| 8 | `duration`, same |
| 8 | sequence of `audio_metadata` or `video_metadata`, else 0 |
| 1 | `video_metadata.codec`, else 0 |
| 1 + n | `audio_format`, length then UTF-8 (n at most 32) |
| 4 | audio channels and frames per packet, two u16 |
| 1 + n | sender `user_id`, length then bytes (n at most 128) |
| 4 | heartbeat flags (video, audio, screen, speaking), one byte each, else 0 |

Receivers check, before decrypting, that the MLS member named by the KID
has a credential whose identity is the stamped `PacketWrapper.user_id`
(§7.1). A member cannot send under someone else's key; the relay cannot
attribute one member's frames to another.

### 4.4 Keys per sender and per stream

Base keys come from MLS as RFC 9605 §5.2 says:

```
base_key = MLS-Exporter("SFrame 1.0 Base Key", "", 16)    once per epoch
KID      = (context << (S + E)) | (leaf_index << E) | (epoch mod 2^E)
```

- `S` is the smallest number of bits that holds the epoch's leaf count; `E`
  is **4** (16 epochs in flight, far more than needed).
- `context` is the stream: 0 audio, 1 video, 2 screen, 3 heartbeat, 4
  control (pointer and remote control events, media type 64, whose AAD
  media kind is 64; `docs/specs/2026-11-28-call-remote-control-design.md`
  section 5.1). Each
  stream of each sender in each epoch gets its own KID, hence its own key,
  salt and counter (RFC 9605 §4.4.2 derives both from the KID). Audio,
  video and screen encode on different threads; separate counters mean no
  shared state between them.
- The sender marks its own keys encrypt-only and others' decrypt-only, as
  RFC 9605 §4.4.1 requires.

### 4.5 Counter, nonce and replay

- CTR starts at 0 for each KID and goes up by one per frame. The nonce is
  the SFrame salt XOR the counter (RFC 9605 §4.4.3). A sender never reuses
  a counter: it refuses to encrypt past 2^48 frames of one KID, which a
  call does not reach (2^48 frames at 60 per second is over 100,000 years).
- A reconnect (WebTransport falling back to WebSocket, a new media session
  of the same device) keeps the counters: they belong to the device's
  group state, not to the connection.
- Receivers keep a sliding replay window of **256** counters per KID (the
  SRTP model, RFC 3711 §3.3.2): a counter seen before, or older than the
  window, is dropped. 256 covers 5 seconds of audio at 50 packets a second
  and 8 seconds of video at 30 frames a second, more than WebTransport
  reordering across streams.

### 4.6 Heartbeats

A heartbeat carries flags and no media. Its `data` gets an SFrame frame of
an empty plaintext under the heartbeat stream's key, so its flags are
authenticated (16 bytes of tag and a few of header, once a second). A
receiver ignores the flags of a heartbeat that fails. The relay reads the
same flags in clear for its video sender count; it cannot change what
receivers believe.

### 4.7 Overhead

About 20 bytes a packet (3 to 5 bytes of header, 16 of tag):

| Stream | Packets a second | Added |
|---|---|---|
| Audio, 20 ms frames | 50 | about 8 kbit/s per sender |
| Video, 30 fps | 30 | about 5 kbit/s per sender |
| Heartbeat | 1 | negligible |

The audio cost is a quarter of a 32 kbit/s Opus stream, and well inside the
2,500 kbit/s sender budget of S§8.6.9. The relay counts it against the
sender's bitrate like any other byte.

## 5. Group key agreement

### 5.1 MLS, not a sender-key scheme

**Recommended: MLS (RFC 9420)**, one MLS group per call, one leaf per
device (a member's device or a guest).

| Option | Verdict |
|---|---|
| **MLS** | **Chosen.** Forward secrecy and post-compromise security per epoch, a roster that every member agrees on (the tree hash is in the group context), an epoch authenticator for a safety code, commits of size O(log n) for the 100-person cap, test vectors, interoperable libraries, the scheme Webex ships with SFrame. |
| Sender keys over pairwise channels (Jitsi, Signal) | Each device picks a key and sends it to every other device over pairwise sessions. Simple, but needs the pairwise sessions first (Parla has none: X3DH or similar would be new work), costs O(n) messages per sender per change and O(n²) per call on each leave, and gives no shared view of the roster, so a ghost device can be shown to some members and hidden from others. Rejected. |
| A key chosen by one leader, sent pairwise (Zoom 2020) | The same pairwise problem, plus one device that must stay online and honest for the whole call. Rejected. |
| Keys from a key service the operator runs (Webex's standard tier, Google Workspace client-side encryption) | The operator is the adversary here. Rejected. |

### 5.2 The group

- **Group id**: 16 random bytes the server picks when the first device of a
  call asks to create the group (§6.2). It binds the keys to the call: a
  frame from another call or an older group of the same call never
  decrypts. A device that waits for a Welcome can claim a fresh id that
  replaces the group when it is orphaned (§6.2, §11.5).
- **Group context extension** `parla_call` (private-use type): the
  organisation id, the call id and the server's public URL. Every member
  checks it on joining, so the server cannot splice a device into another
  call's group.
- **Credentials**: MLS basic credentials. The identity is
  `<user_id>/<device_id>` for a member and `guest:<guest_id>` for a guest
  (§7).
- **Ratchet tree**: carried in the Welcome (the `ratchet_tree` extension).
  At 100 leaves it is about 30 KiB, inside the limits of §6.4.
- **Handshake messages** are MLS private messages. The server learns their
  group id, epoch and content type from the clear framing header (RFC 9420
  §6.3.2), which is all it needs to order them (§5.4), and nothing else.

### 5.3 Who commits

One device commits at a time; the server orders the rest.

- **The committer** is the member device (never a guest) with the lowest
  leaf index in the current epoch that is still on the call's roster.
  Every device computes the same answer from the same tree, with no
  election messages.
- It commits **Add** proposals for new key packages, batched: it waits up to
  **200 ms** after the first pending one, so a meeting where 30 people join
  at once costs a few commits, not 30. The wait exists only while a key
  package is pending; it is not an idle timer.
- It commits **Remove** at once, without batching, when the roster loses a
  device (left, removed by a moderator, guest removed, the twenty second
  departure of S§8.6.5, end of access).
- Each commit carries an update path, so every commit also refreshes the
  committer's own leaf.
- **Failover.** If a pending change is not committed within **3 seconds**,
  the next device in leaf order commits it, then the next after another 3
  seconds. The committer leaving is just a Remove committed by the next one.
- Every member device also re-keys its own leaf (an empty commit with a
  path) once an hour in a long call, so a device compromised mid-call stops
  being able to read after the next such commit (post-compromise security).

### 5.4 Ordering without keys

The server acts as the delivery service of RFC 9750 and holds no MLS
secret.

- A commit is posted with the epoch it was made in. The server accepts it
  only if that is the call's current epoch, then increments the epoch:
  a compare-and-set in memory, under the call's lock. A second commit for
  the same epoch gets `409` with the current epoch; its author drops its
  pending commit, applies the winning one, and proposes again if its change
  is still needed.
- The server delivers accepted commits in epoch order to every device in
  the group except the author. A device that sees an epoch gap fetches the
  missing commits (§6.3).
- A fork is impossible while the server is honest. A dishonest server that
  shows different commits to different devices splits the group; the split
  shows as a mismatch of the safety code (§7.4) and as frames that do not
  decrypt across the split.

### 5.5 Epoch transitions

Commits travel on the event socket; media travels through the relay. A
frame of the new epoch can arrive before the commit that makes it, and
frames of the old epoch keep arriving after it.

- A sender switches to the new epoch's keys as soon as it has applied the
  commit.
- A receiver holds frames whose epoch it does not have yet in a small queue
  per sender: at most **1 second** or **64 packets**, whichever comes first,
  and **16 MiB** in total across senders, dropped oldest first. That total is
  what bounds a hostile server, which could otherwise make the client hold
  128 senders x 64 frames x 1 MiB (~8 GiB). Only frames whose KID parses as a
  stream and a leaf other than this device's (under some index width up to 9,
  512 leaves, or the current epoch's plus one if larger: one commit can add or
  remove many leaves, so a held frame's epoch, the next one or the one before
  this device joined, can be several widths away) are held: the next epoch's roster is not
  known while its commit is in flight, so a leaf is not checked against it,
  and the byte cap is the real bound. They are decrypted when the commit
  arrives.
- A receiver keeps the previous epoch's decryption keys for **5 seconds**
  after moving to the next, then deletes them (RFC 9605 §5.2 bounds this by
  `2^E` epochs anyway). Late frames of the old epoch decrypt in that window.
- A joiner can decrypt from the epoch of its Welcome on, never before.
- A removed device keeps the old epoch's keys for at most those 5 seconds of
  other senders' late frames. With an honest server it gets none, since its
  media sessions are closed at once (S§8.6.5).
- On joining, a device sends a keyframe request to each video sender, as
  today, so it gets a picture without waiting for the next scheduled
  keyframe.

### 5.6 Large calls

At the 100-person cap the tree has 7 levels. A commit with a path is about
7 HPKE encryptions for the committer and one decryption for each receiver,
milliseconds on a desktop and in wasm. A Welcome for one joiner carries the
tree (about 30 KiB). The cost that grows is churn: every join and leave is
an epoch, and each epoch costs every sender four HKDF expansions (one per
stream). Batching (§5.3) keeps a burst of joins to a few epochs.

### 5.7 Library

**Recommended: `openmls`**, pinned to one exact version like
`videocall-types`.

| | `openmls` | `mls-rs` (AWS Labs) |
|---|---|---|
| Licence | MIT (passes both `deny.toml`) | Apache-2.0 OR MIT (passes) |
| Version on crates.io (2026-11-27) | 0.9.2 stable; 0.10.0-rc.1 on main (`call_crypto` now pins 0.10.0-rc.2) | 0.58.0 |
| wasm32 | `js` feature (randomness and time from the browser); an `openmls-wasm` crate in the repository with a CI size check (2 MB raw, 650 kB compressed) | Documented by the project; not checked here |
| Pure-Rust crypto | `openmls_rust_crypto` (MIT) | `mls-rs-crypto-rustcrypto` |
| RFC 9420 test vectors | In the repository, run in its CI; interop runs against `mls-rs` and `mlspp` | Yes |

Both are sound; `openmls` wins on documented browser support. The choice is
the owner's (§12, question 2).

For SFrame, **`sframe`** (sframe-rs, MIT/Apache-2.0, an RFC 9605
implementation forked from goto-opensource) with its `rust-crypto` backend
works in wasm and on the desktop. The desktop may use its `ring` backend
instead (ring is already in both lock files). Writing SFrame in-house is a
few hundred lines and remains the fallback if that crate stalls.

## 6. Key distribution through the server

### 6.1 Principles

- Key material travels on the **event socket** (members) and the **guest
  socket** (guests), never through the media relay. The relay keeps
  dropping `RSA_PUB_KEY` and `AES_KEY` packets.
- The server stores **nothing about a call's keys on disk**. It keeps in
  memory, per call: the group id, the current epoch, the last 16 accepted
  commits, and pending key packages until they are welcomed or 60 seconds
  pass. All of it goes when the call ends.
- **No pre-published key packages.** Every device that joins is online, so
  it sends a fresh key package with its join. Nobody is added offline, as
  in messaging, so the server needs no key package store.
- Long-lived and public only: each member device's **call identity key**
  (an Ed25519 public key) on its device record (§7.1).

### 6.2 Routes (P§9.5.3, capability `call_e2ee`)

Bearer routes for members, all under `/v1/workspaces/{w}`:

- `PUT /v1/devices/current/call-identity` with `{ public_key }` (32 bytes,
  base64url): `204`. Sets the device's call identity key once. Changing an
  existing key is `409`; a device that lost its key signs out and signs in
  again as a new device. `GET /v1/devices` and the call roster show the key.
- `POST /calls/{id}/join` (exists) gains `e2ee`:
  `{ suite, group_id, epoch, create }`. `suite` is `"mls1-0x0001+sframe-0x0004"`;
  `create` is true when no device has created the group yet.
- `POST /calls/{id}/e2ee/group` with `{ group_id }`: `204` when this device
  is the first and creates the group (epoch 0, alone in it), `409` when
  another device won the race; the loser sends a key package instead.
  With `{ group_id, replaces }` the device claims a fresh id for a group
  that no device can apply the commits of (the server took a commit made in
  epoch E that nobody applied, so every device waits for a Welcome). `204`
  only when the group is orphaned: `replaces` is the current id, `group_id`
  differs, and the caller and every other member device (an attendee does
  not count) except the author of the last accepted commit have a live
  pending key package; otherwise `409 { epoch }`. The group restarts at
  epoch 0 with the caller as creator; the roster and the other members'
  pending key packages stay and are sent again to the caller; the other
  member devices get `call_e2ee_group` and every admitted guest a fresh
  `admitted`. The server holds no MLS secret and cannot check a commit, so
  this rule is its only test; a repeated claim of the same id is `204`. An
  attendee cannot claim (`409`). The server also refuses a reset unless the
  group took no commit in the last 10 s and the claimant's pending key
  package has waited 10 s (a replaced package keeps its first arrival);
  expired packages are purged first and a device that commits loses its own
  pending package. The engine waits `RESET_AFTER` = 12 s.
- `POST /calls/{id}/e2ee/key-packages` with `{ key_package }`: `202`. The
  server checks that the device holds the call (a current participant with
  a valid join), that the key package's credential is this device's
  `<user_id>/<device_id>` and its signature key is the device's call
  identity key (a parse of the MLS key package, §6.5), and passes it to the
  member devices in the group as `call_e2ee_key_package`.
- `POST /calls/{id}/e2ee/commits` with `{ epoch, commit, welcome?,
  welcome_to? }`: `204` when accepted, `409 { epoch }` when the epoch moved
  on (§5.4). `welcome_to` lists the devices or guests the Welcome is for.
  Only a device in the group may commit.
- `GET /calls/{id}/e2ee/commits?after={epoch}`: the accepted commits after
  that epoch, from memory. `410` when they are older than the last 16; the
  device then joins again with a new key package (and is re-added after the
  committer removes its old leaf). The page carries `group_id`, so a device
  that missed `call_e2ee_group` learns the reset group from a fetch.

Frames, ephemeral (no `seq`, never replayed, R5 applies):

- `call_e2ee_key_package` (`call`, `device`, `user`, `key_package`), to the
  member devices in the group.
- `call_e2ee_commit` (`call`, `epoch`, `commit`), to every device in the
  group except its author.
- `call_e2ee_welcome` (`call`, `epoch`, `welcome`), to the devices named.
- `call_e2ee_group` (`call`, `group_id`), after a reset, to the member
  devices except the one that claimed the new group.

The `Call` object gains `roster: [{ user, device, identity_key }]`, every
device that holds media tickets for the call, guests as `guest:<id>` with
their per-call key. `call_updated` already carries the whole call, so a
roster change reaches everyone.

Event socket frames are addressed to devices. The server already knows
which socket belongs to which device (P§5.4), so this needs no new
connection.

### 6.3 Guests (extension of P§9.5.2)

The guest socket today sends nothing after the secret. It gains:

- Guest to server, once, after `waiting`: `{ "type": "key_package",
  key_package }`. The credential must be `guest:<guest_id>`; any other is
  `4003`.
- Server to guest: `e2ee_welcome` and `e2ee_commit`, as for members, and
  `admitted` gains the `e2ee` object of the join.
- A guest never commits and never sees other key packages.

The guest's key package is passed to the members only after a member admits
the guest; a denied guest is never added.

### 6.4 Limits

| Item | Limit |
|---|---|
| Key package | 4 KiB; one pending per device per call; a new one replaces it |
| Commit | 64 KiB |
| Welcome | 256 KiB |
| Commits per call | 10 a second, then `429` with `retry_after_s` |
| Key packages per device | 5 a minute per call |
| Commits kept in memory | the last 16 per call |
| Pending key packages | 60 seconds, then dropped |

### 6.5 What the server parses

Two small, bounded parsers, written by hand on the TLS presentation
language of RFC 9420 (no MLS library in the server):

- the clear framing header of an `MLSMessage` (version, wire format, group
  id, epoch, content type), to check the group id and order commits;
- the key package's leaf node credential and signature key, to bind it to
  the device or guest that sent it.

Anything that does not parse is `400`. The server checks no MLS signature
and no secret; clients do.

## 7. Identity and verification

### 7.1 Device identity

- Each member device makes an Ed25519 key pair on its first call and keeps
  the private key in the platform keychain next to its tokens (C§4.3; the
  development credentials file in debug builds). It registers the public
  key once (§6.2). The MLS leaf signs with it.
- The binding to the account is the server's word: the server says device
  `d` of user `u` has key `k`. That is all an account-based system can say
  without extra steps, and the defences below make lying visible.
- Each client pins, per `(user, device)`, the first key it sees (trust on
  first use). A different key later for the same device is a red warning on
  that participant ("Ada's device changed its key") and the client does not
  send media until the user accepts it.
- A device the client has never seen before shows as **new** on its
  participant row for that call.

### 7.2 Binding the roster into the group

- Every member device checks after every epoch that the MLS group's leaves
  and the call's `roster` are the same set of `(identity, key)`. A leaf
  with no roster entry is an **unknown device**: shown at once in the
  participant list with a warning, and removed by the committer after 5
  seconds. A roster entry without a leaf is "joining" until its Welcome.
- A client shows the number of encrypted devices per person ("Ada, 2
  devices") in the participant list, and its own user's devices in the
  call. A user who sees a device of theirs they do not know has found a
  ghost.

### 7.3 What a malicious server can still do

- Invent a device for a real member, register a key for it, put it on the
  roster and on the ticket list. Every participant then sees "Ada, 2
  devices" (or a new device) and Ada sees a device of hers she does not
  have. Nothing stops it cryptographically without cross-signing of a
  user's devices (§12, question 3).
- Invent a guest. The member who supposedly admitted it sees an admission
  they did not make; every participant sees the guest's name and "(guest)".
- Swap a guest's key package before the members see it (a guest has no
  prior identity). The safety code then differs between the guest's page
  and the members (§7.4).

### 7.4 Safety code (optional check)

- Derived from the MLS `epoch_authenticator` of the current epoch (RFC 9420
  §8.7): its first 40 bits shown as 8 emoji from a fixed list of 32, or as
  four groups of three digits.
- Every device in the group, including a guest page, shows the same code
  for the same epoch. Two people who read it to each other (in the call, by
  voice) know they share one group with no one in between.
- The code changes with every epoch, so the call header shows it with the
  epoch's start ("since Bea joined"). Comparing is optional; nothing waits
  on it.
- It proves one shared group, not that the group has no ghost. That is what
  §7.2 is for.

### 7.5 Guest identity

A guest page makes a fresh Ed25519 key pair for each call, held in memory
only and gone when the tab closes. Its credential is `guest:<guest_id>`.
The admitting member's client shows the guest's display name and a short
fingerprint of the key; the guest page shows the same fingerprint, so the
two can compare it if they want. After admission the guest is a normal
leaf, removed like anyone else.

Built in E-4 (2026-11-28): the fingerprint is `call_crypto::key_fingerprint`,
the first 80 bits of SHA-256 over the 32-byte public key as five groups of
four hex digits, the same function on both sides. A guest cannot learn the
organisation id but from the server, so of the `parla_call` extension it
checks the call id and the server URL (its own origin and path prefix)
only (`PendingJoin::join_as_guest`); members check all three, with the
organisation id and server URL as discovery names them (`organisation.id`,
`api_url`).

## 8. Guests: the browser page

### 8.1 The upstream library today

Checked in `security-union/videocall-rs`, `videocall-client/src` (main
branch, 2026-11-27):

- `crypto/aes.rs`: `Aes128State`, AES-128-CBC with PKCS#7 and one IV per
  peer for every frame; `encrypt` and `decrypt` pass data through when
  disabled.
- `crypto/rsa.rs` and `client/video_call_client.rs`: RSA public keys and
  AES keys exchanged as `RSA_PUB_KEY` and `AES_KEY` packets over the media
  connection.
- `encode/transform.rs` (`transform_video_chunk`,
  `transform_screen_chunk`) and `encode/microphone_encoder.rs`
  (`transform_audio_chunk`): after WebCodecs (video) or the Opus worklet
  (audio) produce a chunk, the whole serialised `MediaPacket` is encrypted
  into `PacketWrapper.data`.
- `decode/peer_decode_manager.rs`: `decode` decrypts `PacketWrapper.data`
  with the peer's AES state, then parses the `MediaPacket`.

### 8.2 The patch

A fork of the library at a pinned commit, with a short patch series that
could go upstream:

1. A `FrameCrypto` trait in `VideoCallClientOptions`: `seal(stream,
   &ClearFields, payload) -> data` and `open(sender, stream, &ClearFields,
   data) -> payload`, both synchronous. With none set the library behaves
   as today (so the patch is acceptable upstream).
2. `transform_video_chunk`, `transform_screen_chunk` and
   `transform_audio_chunk` call `seal` on the chunk bytes (after WebCodecs
   encode, after Opus and RED packing) and put the result in
   `MediaPacket.data`; the `MediaPacket` itself stays clear.
3. The heartbeat sender calls `seal` on an empty payload (§4.6).
4. `peer_decode_manager` parses the `MediaPacket` first, calls `open` on its
   `data`, and passes the plaintext to the decoder (before WebCodecs or
   NetEq decode). A failure counts and drops the frame.
5. The RSA and AES packet paths and the `rsa` dependency go (its timing
   advisory, RUSTSEC-2023-0071, is one reason S§8.6.8 rejects them).

MLS lives in the guest page's own code, not in the library: the page runs
`openmls` (feature `js`) and `sframe` in the same wasm module, drives the
guest socket frames of §6.3, and implements `FrameCrypto`.

### 8.3 Cost

| Item | Estimate |
|---|---|
| Library patch | 5 files touched, a few hundred lines, rebased at each upgrade of the pinned crates |
| Guest page E2EE code | MLS driver, key store, safety code UI: about 1,500 lines |
| Bundle size | up to 650 kB more, compressed (`openmls-wasm`'s own CI ceiling), plus `sframe` and AES-GCM |
| Processor | AES-GCM in constant-time software AES without AES-NI in wasm: an estimated 50 to 100 MB/s; a 9-sender call at 2.5 Mbit/s each is about 3 MB/s, a few per cent of one core. Measured in E-4; WebCrypto `SubtleCrypto` is the fallback, at the cost of one promise per frame |
| Maintenance | the fork follows upstream at each deliberate upgrade (S§8.6.2) |

This remains the largest cost of the owner's rule, as S§8.6.8 says.

## 9. The relay

The filter of S§8.6.3 (`apps/server/src/media/filter.rs`) checked against
the split of §4.2:

| Filter step | Reads | After E2EE |
|---|---|---|
| 1. Stamp `user_id`, `session_id` | `PacketWrapper`, `MediaPacket.user_id` | Unchanged; the stamped id is part of the authenticated data, and the sender wrote the same id |
| 2. Publish and screen rights | `media_type` | Unchanged, clear |
| 3. Server-only types dropped | `packet_type` | Unchanged |
| 4. Key-exchange packets dropped | `packet_type` | Unchanged; key material never uses the relay |
| 5. Keyframe requests, two a second | `media_type`, target `user_id` | Unchanged, clear |
| 6. RTT answered | `media_type` | Unchanged |
| 7. Size and rate limits | packet length | Unchanged; ciphertext is 20 bytes longer |
| Video sender count (hub) | heartbeat flags | Unchanged, clear |

The relay never reads `MediaPacket.data`; it re-encodes the `MediaPacket`
after stamping and copies `data` as bytes, so ciphertext passes untouched.
Two changes:

- With `call_e2ee` on, an `AUDIO`, `VIDEO`, `SCREEN` or `HEARTBEAT` packet
  whose `data` does not start with a well-formed SFrame header (config byte,
  lengths within the packet, at least a tag's worth of bytes after it) is
  dropped as `Dropped::Plain`. This keeps an old or broken client from
  sending readable media; it is not a defence against the server, which
  clients do not need (§11.4).
- The relay never needs to know keys, epochs or the KID layout.

## 10. Desktop client

### 10.1 Where encryption sits

The audio pipeline in `crates/desktop/calls/src/native/` (`pipeline.rs`) cleans and
Opus-encodes each 20 ms frame on the media thread and hands an
`EncodedFrame` to a `PacketOut` callback; received packets enter through
`push_packet` before the jitter buffer. The relay transport (being written
in parallel) turns frames into `MediaPacket`s.

```
send:    capture -> APM -> Opus (or VP9) -> [seal] -> MediaPacket -> PacketWrapper -> relay
receive: relay -> PacketWrapper -> MediaPacket -> [open] -> jitter buffer -> decoder -> playout
```

- `seal` runs in the packetiser, right after the encoder, on the thread
  that produced the frame (the media thread for audio, the video encoder
  thread for video and screen). Each stream owns its own sender key and
  counter (§4.4), so there is no lock between them.
- `open` runs in the receive path, after the `MediaPacket` is parsed and
  before the frame enters `JitterBuffer` (audio) or the `videocall-codecs`
  jitter buffer (video). Packets that fail are dropped and counted; the
  jitter buffer sees a loss, which it already conceals.
- MLS runs on the engine thread that owns the event socket, never on the
  media thread. After each epoch it publishes the new receive keys and the
  new send keys to the media threads through a single-slot swap (no
  queue, no lock on the hot path).

### 10.2 Crate

A new crate `call_crypto` next to `protocol/`, licensed Apache-2.0 OR MIT
like the protocol crate, so the desktop client and the guest page (built
for the server's bundle) share one implementation. No I/O, no clock of its
own (time comes in as an argument), builds for `wasm32-unknown-unknown`.
It holds: the KID layout, the authenticated data, the replay window, the
epoch key store, the safety code, and a thin wrapper over `openmls` for the
join, commit and Welcome flows.

### 10.3 Cost against C§9

| Budget | Cost of E2EE |
|---|---|
| `call.native`: idle + 40 MB, 6 % of one core, audio-only | AES-GCM with hardware AES runs at gigabytes a second; a 5-person audio call is 250 packets a second of 100 bytes, well under 0.1 % of a core. MLS state for 100 devices is a few hundred kilobytes. Commits cost milliseconds each, on join and leave only |
| Video (budget set in C-5) | 9 senders at 2.5 Mbit/s received is about 3 MB/s to decrypt: under 1 ms of processor time a second with hardware AES |
| Idle | No periodic timers. The 200 ms batching wait and the 3 s failover wait exist only while a change is pending, and the 5 s key retention is one deadline armed per epoch change; all of them end with the call |
| Memory after hang-up | Group state, keys and queues are dropped with the call; keys are zeroised (`zeroize`, already a dependency) |

These are estimates from published throughput; E-3 measures them with
`mise run test:perf` and the `call.native` scenario.

## 11. Rollout and testing

### 11.1 Stages

| Stage | Delivers |
|---|---|
| E-1 | **Built (2026-11-27)**, crate `call_crypto/` (`call_crypto`, client workspace only; the server workspace adds it in E-2 if it needs it). `call_crypto`: SFrame with the KID layout and authenticated data of §4, replay window, epoch store, safety code, the MLS wrapper. RFC 9605 test vectors, our own vectors (§11.2), `cargo deny` of the new crates in both workspaces, native and wasm builds |
| E-2 | Server: the routes, frames, roster and limits of §6, the two parsers of §6.5, the relay's `Dropped::Plain`, P§9.5.3, conformance checks. Both storage back ends are unaffected (nothing is stored). **Built 2026-11-27**: P§9.5.3, capability `call_e2ee`, the migration for the device key; see the plan's 2026-11-27 E-2 entry. |
| E-3 | Desktop client: audio first, then video and screen as C-5 lands; participant list, warnings and safety code UI; perf numbers. **Part one built (2026-11-28)**: frame encryption in `RelayCall` (`crates/desktop/calls/src/relay/e2ee.rs`) on `call_crypto`, the guest page's design: audio, camera, screen and heartbeats sealed in their packetisers (audio and heartbeats on the engine thread, camera and screen on their encoder threads), send keys handed over by a lock-free single-slot swap per stream, counters kept across reconnects; `KeyStore`, replay windows and the hold queue on the engine thread with one armed deadline; a frame that does not open is dropped and counted; a `KeySource` seam (`RelayCall::join_with_keys`, `keys_changed`), a test source only; off in the app (`FRAME_ENCRYPTION`) until key distribution lands. **Part two built (2026-11-28)**: the MLS driver (`crates/desktop/calls/src/relay/mls.rs`) over the provider's key delivery (`domain::CallKeyDelivery`, the native provider's routes and event socket frames), the device's call identity key in the account's secret store, trust on first use pinned in the workspace store, `FRAME_ENCRYPTION` on (no relay call without `call_e2ee`), the encrypted mark, Verify panel, warnings and failure states on the call bar; see the plan's 2026-11-28 E-3 part two entry |
| E-4 | Guest page: the library patch of §8.2, MLS in wasm, the same UI on the page; bundle size and processor numbers. **Part one built (2026-11-27)**: the §8.2 patch as patch files (`apps/call-guest/patches/`) over the published `videocall-client` 6.0.0 (§12 question 6, patch files), `rsa` gone; the page's `FrameCrypto` on `call_crypto` (metadata from the parsed fields, replay window, epoch store, hold queue) with a `KeySource`; off in the shipped page (`FRAME_ENCRYPTION`) until key distribution lands. **Part two built (2026-11-28)**: MLS in the page (`apps/call-guest/src/group.rs`): a fresh per-call guest identity, its key package on the guest socket after an encrypted `admitted`, Welcomes and commits into epochs for the frame keys, held frames released with one armed deadline, rejoin with a new key package on a gap or a reopened socket (no commits fetch for guests), frame encryption on exactly when `admitted` carries `e2ee`, the page ends with nothing sent if keys do not arrive in 30 s, an unknown suite is refused; the mark, Verify (safety code and the guest's key fingerprint) and the §11.5 states; an encrypted browser smoke test with an MLS member helper; bundle and processor numbers in the plan |
| E-5 | The interoperability test of §11.3 and the security review of S§8.6.11 extended with §11.5. Calls are released after E-5. **Interop part not built**: the `interop_member` example (`crates/providers/native/provider/examples/`) was never built and the `server:guest-page-interop` task is removed, so the desktop engine and the page have not been run against each other in a browser test. Both sides share `call_crypto` and its vectors (§11.2); the in-test member of the smoke stays `smoke_member` and a forged frame is a bit flip sent through the real relay; see the plan's 2026-11-28 E-5 entry. The in-test `call_crypto` client stays the existing smoke's `smoke_member`; a bit flip by a test relay is a forged frame sent through the real one; the security review is still to do |

### 11.2 Test vectors

- RFC 9605 Appendix C vectors for suite 0x0004: header encoding, key and
  salt derivation, encryption.
- Our own vectors in `crates/core/call_crypto/tests/vectors.json`: an MLS exporter
  output, the KIDs for given leaf, epoch and stream, the authenticated data
  for sample packets of each media type, ciphertexts, and the safety code
  of an epoch authenticator. The same file is checked by the native build
  and by `wasm-bindgen-test` in headless Chrome, so the desktop and the
  page cannot drift.
- `openmls` runs the RFC 9420 vectors in its own CI; we do not repeat them.

### 11.3 Interoperability test

A task outside the default gates (like S§8.6.12), run at every upgrade of
the pinned crates. One call through a real server with: the desktop client,
the guest page in headless Chrome, and an in-test client on `call_crypto`.
It checks that everyone decrypts everyone, a join and a leave rotate the
epoch, a removed participant stops decrypting, a frame with one bit flipped
by a test relay is dropped by every receiver, and all devices show the same
safety code. The existing upstream `videocall-cli` interop check of
S§8.6.12 cannot hold an encrypted call; it moves to a test-only relay
configuration with `Dropped::Plain` off, kept to catch wire format drift.

### 11.4 Downgrade prevention

- Capability `call_e2ee`. Once E-5 ships, a client joins a relay call only
  when the server advertises it and the join answer carries `e2ee`; a
  server without it shows "This server does not support encrypted calls"
  and the call does not start. There is no setting to turn E2EE off, on the
  client or the server.
- A client never sends unencrypted media and never plays media that did not
  decrypt. A plain packet from the relay is dropped, like a forged one.
- The suite string is checked: an unknown suite is refused, not downgraded.
  A future suite comes with a new string and both are listed while clients
  move.
- Calls through an external media server (approach A of S§8.6.1) are
  outside this design; whether they stay allowed is §12, question 8.

### 11.5 Failure modes

| Situation | What the person sees |
|---|---|
| Joined, Welcome not yet arrived | Own tile: "Securing call..."; capture runs, nothing is sent |
| A sender's frames do not decrypt yet (epoch in flight) | Nothing for up to 1 s (the hold queue), then the tile shows "Waiting for keys" with the person's name |
| Frames keep failing for 10 s | "Can't decrypt Bea's audio and video" with **Retry**, which re-fetches commits or rejoins the group |
| Every device waits and none gets a Welcome (an orphaned group) | After 12 s one device claims a new group (§6.2); everyone rejoins it automatically, a 10 to 12 s gap; if a live member blocks the claim, "Securing call..." ends as before after the join timeout |
| Own device fell behind (`410`) | Rejoins the group with a new key package, automatically; a 1 to 2 s gap |
| Unknown device in the group | A warning on the participant list naming it, until the committer removes it |
| A pinned key changed | A red warning on that person; media to the call is held until the user accepts |
| Safety codes differ | The user leaves the call; the help page says why |
| Server without `call_e2ee` | The call does not start, with the message of §11.4 |

### 11.6 Security review additions

To S§8.6.11: no media key, epoch secret or private identity key in logs,
crash reports or the store; keys zeroised on leave; nonce uniqueness across
reconnects; the replay window; the hold queue and key retention bounds; the
server's parsers fuzzed (`cargo fuzz` targets for the framing header and the
key package fields); the guest page's content security policy still allows
wasm and nothing more.

## 12. Owner decisions

Decided by the owner on 2026-11-28: every question below takes its
recommended answer, which is what the code does. (AES-128-GCM; `openmls`;
cross-signing later; the safety code behind "Verify"; the speaking flag
readable by the server; patch files for the browser library, the hook not
offered upstream for now; the public call identity key on the device record;
calls through an external media server refused; a server restart forces a
new group.)

1. **Suite strength.** AES-128-GCM (SFrame 0x0004, MLS 0x0001), as
   recommended, or AES-256-GCM (SFrame 0x0005 with a 256-bit MLS suite).
2. **MLS library.** `openmls` (recommended, MIT) or `mls-rs` (Apache-2.0 OR
   MIT). Both pass `cargo deny`; the choice is about browser support and
   maintenance.
3. **Cross-signing of a user's devices.** Without it, a malicious server can
   add a fake device of a real member, visible but not prevented (§7.3).
   Recommended: ship without it, with the visible roster and warnings, and
   design cross-signing as a later stage.
4. **Safety code.** Shown in the call header for everyone, or behind a
   "Verify" action. Recommended: behind "Verify", always one click away.
5. **Speaking flag in clear.** Keep it readable to the server (recommended:
   the server can infer it from packet rates anyway), or move it into the
   encrypted part and lose nothing on the server side but the hint.
6. **Guest library fork.** Hosted as a fork under the project's account at a
   pinned commit (recommended), or as patch files applied by the build task;
   and whether to offer the `FrameCrypto` hook upstream.
7. **Call identity key on the device record.** The only long-lived key data
   the server keeps (public). Accept, or keep keys per call only and lose
   trust on first use across calls.
8. **External media servers.** Once E2EE ships, calls through an external
   media server (S§8.6.1, A) have no end-to-end encryption. Refuse them
   (consistent with the owner rule) or allow them with a visible "not end
   to end encrypted" label.
9. **Server restart.** Group state is in memory only; a restart mid-call
   makes every device start a new group (a 1 to 2 s gap). Accept, as
   recommended, or persist the epoch and recent commits. Devices that were
   all waiting recover through the group reset of §6.2.

## 13. Sources

Checked at the source for this document:

- `videocall-types` 7.0.0 in the local cargo registry (generated protobuf
  code; the crate ships no `.proto` files): the fields and enums of §4.2.
- The relay, `apps/server/src/media/filter.rs` and `hub.rs`: §9.
- The desktop audio pipeline, `crates/desktop/calls/src/native/`: §10.
- `security-union/videocall-rs`, `videocall-client/src` on GitHub: §8.1.
- RFC 9605 (SFrame): header, suites, key derivation, the MLS section, the
  ratchet and replay guidance.
- `openmls` on GitHub (Cargo features, `book/src/user_manual/wasm.md`,
  `openmls-wasm/check-size.sh`, test vectors, interop workflow) and
  crates.io (licence and versions of `openmls`, `openmls_rust_crypto`,
  `mls-rs`, `sframe`).
- `sframe-rs` README (backends and wasm support).
- Webex documentation: zero-trust meetings use MLS and SFrame.

From public descriptions, not re-read for this document: Jitsi, Signal and
Zoom in §3; RFC 9420 section numbers and RFC 9750's delivery service; the
`mls-rs` wasm support; RUSTSEC-2023-0071. The performance numbers of §8.3
and §10.3 are estimates to be measured in E-3 and E-4.
