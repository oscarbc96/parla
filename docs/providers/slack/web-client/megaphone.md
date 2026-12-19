# megaphone

Server-pushed notices ("megaphone" notifications). Parla reads one thing from
them: the warning that the session ends soon.

## `megaphone.notifications.list`

Kind `http` (tier 3 in Parla's limiter), read-only, authenticated like the other
calls (token and cookie). Parla sends no parameters beyond the usual auth. First
seen in the web client on 2026-12-13.

Response shape (field names only; `data` has not been seen):

| Field | Type | Optional | Notes |
| --- | --- | --- | --- |
| `ok` | bool | no | |
| `notifications` | object | yes | slot name to notice; slots seen: `message_input`, `sidebar_menu_header` |
| `notifications.<slot>.name` | string | no | the notice name |
| `notifications.<slot>.data` | object | yes | unseen; ignored |

Two names mean "the session is ending":

- `session_expiry_warning_banner_120`: within 2 hours.
- `session_expiry_warning_banner_15`: within 15 minutes (wins when both are present).

The web client gets no expiry timestamp anywhere else (not in prefs, profile,
`client.userBoot` or realtime), so this is the only signal.

### What Parla does

On every `Connected` (first connect and each reconnect), never on a timer, Parla
calls the method once (no retry). The newest answer becomes the neutral event
`SessionExpiresAt(Some(now + 120 min))` or `(Some(now + 15 min))`, or
`SessionExpiresAt(None)` when no such notice is present. Anything unreadable
(`notifications` missing, an array, wrong types) also gives `None`. A transport
failure sends nothing; an auth failure expires the session as for any call.
The app shows the "session ends soon" strip two hours before the deadline.

### Fixtures

`crates/providers/slack/api/tests/fixtures/megaphone/` holds `expiry_120.json`,
`expiry_15.json`, `none.json` and `garbage.json`. They are synthetic: the real
`data` object was never seen, so the fixtures invent an empty one, and they carry
no real ids. Replace them with a redacted capture when one exists.
