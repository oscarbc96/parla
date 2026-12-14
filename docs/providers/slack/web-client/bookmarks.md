# Channel bookmarks

Captured live on 2026-12-13 in a test workspace (redacted, `recon:check` clean): add a
folder, add a link into it, edit the link, remove it. Fixtures:
`crates/providers/slack/api/tests/fixtures/bookmarks-web/` (HTTP) and
`crates/providers/slack/realtime/tests/fixtures/bookmarks-web/` (frames).

All calls are form POSTs with `token`, the tail `_x_reason`, `_x_mode=online`, `_x_app_name=client`, `_x_sonic=true`, and the query `slack_route=<team>`, `fp`. Errors seen: none. Note the id param is `channel` here, not `channel_id` as the
unverified synthetic fixtures in `fixtures/bookmarks/` assume.

## Methods

### chat.slugifyUrl and bookmarks.preview

Kind: http, read-only helpers the add dialog calls while the link is typed.
`chat.slugifyUrl`: `urls` (JSON array of URLs), `_x_reason=bookmark-beautify-proto`;
response `{ok, slugs}`, an object keyed by URL with `display_url`, `slug_type` (`link`).
`bookmarks.preview`: `link`, `channel`, `_x_reason=bookmarks-bar`; response
`{ok, preview: {title}}`. Fixtures `0003-chat.slugifyUrl.json`, `0004-bookmarks.preview.json`.

### bookmarks.add

Kind: http. Params: `channel` (required), `title`, `type` (`link` or `local_folder`),
`link` (links only), `parent_id` (to place it in a folder, optional).
`_x_reason` `bookmarks-add-api` (link) or `bookmarks-add-folder-api` (folder). Fixtures
`0005` (folder) and `0006` (link) `-bookmarks.add.json`.

### bookmarks.edit

Kind: http. Params: `channel`, `bookmark` (the id, both required), `title`, `link`,
`emoji` (empty string clears it). `_x_reason=bookmarks-edit-api`. Fixture
`0008-bookmarks.edit.json`. Same response shape as add.

### bookmarks.remove

Kind: http. Params: `channel`, `bookmark`, both required. `_x_reason=bookmarks-remove-api`.
Fixture `0009-bookmarks.remove.json`. Response `{ok}` only.

Add and edit answer `{ok, bookmark}`:

| Field | Type | Optional |
|---|---|---|
| `bookmark.id` | string (`Bk...`) | no |
| `bookmark.channel_id` | string | no |
| `bookmark.title`, `bookmark.link` | string | no |
| `bookmark.type` | string (`link`, `local_folder`) | no |
| `bookmark.parent_id`, `bookmark.rank` | string | no |
| `bookmark.emoji`, `bookmark.icon_url`, `bookmark.image_url`, `bookmark.entity_id` | string or null | no |
| `bookmark.date_created`, `bookmark.date_updated` (and the duplicates `date_create`, `date_update`) | number (s, 0 before an edit) | no |
| `bookmark.last_updated_by_user_id`, `bookmark.last_updated_by_team_id` | string | no |
| `bookmark.app_id`, `bookmark.app_action_id`, `bookmark.shortcut_id` | string | no |

## Frames

Fixtures in `crates/providers/slack/realtime/tests/fixtures/bookmarks-web/`.

| Event | Fields | Fixture |
|---|---|---|
| `bookmark_added` | `bookmark` (id), `bookmark_type`, `channel`, `date_created`, `date_updated`, `emoji`, `entity_id`, `icon_url`, `image_url`, `app_id`, `app_action_id`, `event_ts` | `ws-0006` (folder), `ws-0007` (link) |
| `bookmark_updated` | same as added, `date_updated` set | `ws-0012-bookmark_updated.json` |
| `bookmark_removed` | `bookmark`, `channel`, `ts`, `event_ts` | `ws-0016-bookmark_removed.json` |
| `channel_updated` | `channel`, `updates.properties.tabs[]` and `tabz[]` (canvas, list tabs), `who_can_manage_tabs` | `ws-0005-channel_updated.json` |

`bookmark_added` and `bookmark_updated` carry the bookmark's `title` and `link` (`ws-0007`,
`ws-0012`), `bookmark_removed` only its id. Parla still refetches the bar
(`bookmarks.list`, see [conversations](conversations.md)) rather than merging a frame.
A bookmark add also sends `channel_updated` with the channel tab list.
