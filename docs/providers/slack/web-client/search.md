# search

## Message, file, people and channel search (UNVERIFIED)

Implemented in `slack_api` (`search.rs`) and `slack` (`search.rs`) from the
plan and synthetic fixtures (`crates/providers/slack/api/tests/fixtures/search/`);
no capture of the web client was made. Treat every detail below as unverified
until someone captures it with the `web-client-recon` skill and the fixtures are replaced.

- Calls: the `search.modules.<module>` family, `module` in `messages`,
  `files`, `people`, `channels`. Form fields: `module`, `query`, `count`,
  and `cursor` (omitted on the first page). Messages also send
  `highlight=true`, `sort=timestamp`, `sort_dir=desc`. Tier assumed T2.
- Sort: the provider's `search_sorts` capability lists only newest first,
  the order those fields ask for. No other `sort` or `sort_dir` value is
  documented, so Parla sends the same fields for every order the user picks
  (Most relevant, Oldest) and sorts the loaded hits itself, saying "Sorted
  within loaded results" while more pages exist.
- Messages response (shape seen once on a real account, then redacted into
  `messages_paged.json`): `ok`, `pagination: {total_count, page, per_page,
  page_count, first, last}`, `query`, `module`, `filters`, `items: [{iid, team,
  channel: {id, name, is_channel, ...}, messages: [{ts, user, iid, text,
  permalink, username, blocks, extracts, ...}]}]` (one message per item), and
  `filter_suggestions`. There is no cursor: paging is by number, the next
  page is `page + 1` while `page < page_count`, and a follow-up request sends
  it as the `page` form field (the `page` field itself is still unverified).
  A `pagination.next_cursor`, when present, still wins and goes out as
  `cursor`. With
  `highlight` the match in `text` sits between U+E000 and U+E001; Parla strips
  them and flattens markup (`slack_markup::plain_text`) for the snippet.
- `count` is clamped to 1..=100 (assumed server maximum). Hits with an empty channel id or ts are dropped.
- Files response (verified live 2026-12-15, web client Files browser): `ok`,
  `pagination {total_count, page, per_page, page_count, first, last}`, `query`,
  `filters {file_types: [string]}`, `ai_filters`, `manual_filters`, `module`,
  and `items`, FLAT file objects with no `file` wrapper, no channel and no
  message ts: `{id, created, timestamp, mimetype, filetype, pretty_type,
  user, user_team, editable, size, mode, is_external, external_type,
  is_public, public_url_shared, display_as_bot, username, name, title,
  url_private, url_private_download, media_display_type, thumb_*,
  original_w, original_h, permalink, permalink_public, ...}`. `user` is the
  uploader and `created` the upload time in epoch seconds. The parser also
  still reads the older synthetic wrapper `{file, channel?: {id}, user?, ts?}`
  (used by `files.json`); without `channel` the first `shares` channel is
  used.
- Files page (the workspace Files browser, `ChatProvider::list_files`,
  verified live 2026-12-15 on a test workspace): `search.modules.files` with
  `query` made only of operators, plus `sort=timestamp`, `sort_dir=desc`,
  `count=50`, `page=N` (1-based, omitted on the first page) and
  `search_context=desktop_files_browser`. An empty `query` fails with
  `no_query`, so the page always sends explicit `type:` operators, OR'd
  together. An unknown type operator is ignored (acts as no filter).
  `creator:<@U...>` filters by uploader. Verified type operators: `images`,
  `videos`, `audio`, `pdfs`, `snippets` (also matches canvases, lists and
  csv), `documents` (also matches canvases and PDFs), `spreadsheets` (csv),
  `presentations`, `canvases`, `lists`, `zips`, `emails`, `gdocs`. The 13
  together returned every file (38 of 38). The groups overlap, so Parla maps
  each hit to a `FileKind` and, when a kind was asked for, drops hits of
  another kind (a page can come back short or empty; the page's next number
  is kept so paging goes on). Kinds map to operators: all types (none), Image
  `type:images`, Video `type:videos`, Audio `type:audio`, Pdf `type:pdfs`,
  Snippet `type:snippets`, Other all 13 types with only the hits that map to
  Other kept (the server files code under `snippets` and the groups overlap,
  so asking for the eight non-snippet groups would lose code files; a page can
  come back short). Only `list_files` sends `sort`; message `search_files`
  sends none.
- People and channels responses: `items: [<user>]` / `items: [<conversation>]`,
  one page, no cursor.
  The people shape is not confirmed by a capture, so an answer without `items`,
  or with a person without an `id`, is a decode error that the app shows as a
  failed search; it is never read as "nobody matches".
- The quick switcher sends the people request too (`count=20`), once the typing
  has settled, not per key; the People tab sends `count=50`. The query is the
  typed text without a leading `@`. Whether the server matches full names,
  usernames, titles or accents is unverified.
- Query text: free text with `"` balanced (an unpaired last quote is dropped) and every word containing `:` quoted so it cannot act as an operator,
  `in:#name` or `in:<#C..>`, `from:@name` or `from:<@U..>` (the id form when
  the name has spaces or quotes, or is unknown; the provider currently always
  sends the id form), `to:@name` or `to:<@U..>` and `with:@name` or
  `with:<@U..>` (same forms as `from:`), `is:thread`, `before:YYYY-MM-DD`,
  `after:YYYY-MM-DD`, and `has:file|link|reaction|pin`. A free-text word
  starting with `-` (`-word`, `-"a phrase"`) is sent as typed, unquoted, and
  excludes messages containing it.
- Dates: the server reads `before:`/`after:` as days in the user's time zone;
  the local store reads them as whole UTC days. The two can differ by up to a
  day at the edges; not reconciled.
