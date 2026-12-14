# files

## Clips and uploads (provisional)

No capture yet; this is read from public sources and is provisional.
Clips carry `subtype` `slack_video` or `slack_audio` (not reliable
`mimetype`/`filetype`); video renditions are `mp4_low`, `mp4`, `hls`, with
`thumb_video`, `duration_ms`, `vtt`. The web client's own upload calls are
unconfirmed.
Parla maps `vtt` to the clip's captions (`VideoInfo.vtt`) and fetches it
with the host-checked `fetch_private`, capped at 1 MB while streaming.

## Files: info, upload, download (UNVERIFIED)

Implemented in `slack_api` from the public docs and synthetic fixtures
(`crates/providers/slack/api/tests/fixtures/files/`); no capture of the web
client was made. Treat every detail below as unverified until captured.

- `files.info` (`file`): response `{file: {...}}`. Thumbnails are
  `thumb_<N>` with `_w`/`_h` (stills, also for a GIF); an animated GIF large
  enough also has `thumb_<N>_gif`, the animated rendition of that size
  (mapped to `FileRef.animated`; a GIF without one plays from the original),
  and `deanimate_gif`, a still (unused); pdf `thumb_pdf*`; video `thumb_video*`, `mp4`,
  `mp4_low`, `hls`, `duration_ms`. `mode: "tombstone"` marks a deleted file.
  `shares.{public,private}.<channel>[].ts` gives the sharing message.
- Upload: `files.getUploadURLExternal` (`filename`, `length`) returns
  `upload_url` and `file_id`; the bytes are POSTed raw to `upload_url`
  without credentials; `files.completeUploadExternal` (`files` JSON
  `[{id,title}]`, `channel_id`, `thread_ts`, `initial_comment`) shares them in
  one message. Unknown: the web client's own body encoding and extra params.
- Snippets: a staged code snippet is an ordinary text file uploaded with
  `snippet_type` (the language id, e.g. `rust`) added to
  `files.getUploadURLExternal`, which the public docs list as the syntax type of
  the snippet (UNVERIFIED against the web client). The provider-neutral
  `Upload.filetype` carries it; the Slack provider passes it through unchanged.
  A snippet's `files.info` has `filetype`, `lines` and `preview` (the first
  lines). Parla maps `lines` (or, without it, the preview's lines plus
  `lines_more`) to the neutral `FileRef.lines` so the card can say when its
  preview is only part of the file; the language comes from the file name.
- Download: only `https` on the hosts accepted by `is_file_host`
  (`crates/providers/slack/api/src/files.rs`); cookie plus
  `Authorization: Bearer` is sent; at most 3 redirects, each re-checked,
  credentials dropped on a hop to another host. Whether the bearer header is
  needed is unconfirmed.
- Clips: `subtype` `slack_video` / `slack_audio` decides, never `mimetype`.

## files.delete (captured 2026-12-14)

Captured from the web client in a test workspace: upload a small text file
to a private test channel, then the file's "more actions" menu, "Delete
file", confirm. Kind: http, `POST /api/files.delete`.

- Body: `multipart/form-data` with fields `token`, `file` (the file id,
  required), and the web client's telemetry fields `_x_reason`
  (`delete_file_dialog`), `_x_mode` (`online`), `_x_app_name` (`client`),
  `_x_sonic` (`true`). Only `token` and `file` are needed by the public
  method; the `_x_*` fields and the query string (`_x_id`, `_x_gantry`,
  `slack_route`, `_x_version_ts`, `fp`, `_x_num_retries`, ...) are the web
  client's usual envelope (see boot/auth pages).
- Response (200): `{"ok": true}`, nothing else.
- Errors seen: none (success path only). The public method documents
  `file_not_found`, `cant_delete_file` and `file_deleted` (UNVERIFIED here).
- Rate-limit tier: not observed.
- Realtime follow-up: not captured (the already-open socket could not be
  hooked). The web client removed the file-only message from the channel with
  no tombstone shown; `file_deleted` (`file_id`, `event_ts`) and a
  `message_changed`/`message_deleted` are expected on the socket, UNVERIFIED.
  A later `files.info` returns `mode: "tombstone"` (see above).
- Fixture: `crates/providers/slack/api/tests/fixtures/files_delete/0001-files.delete.json`
  (redacted, `recon check` clean).
