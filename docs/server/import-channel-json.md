# Importing a channel-json export

`parla-server import --format channel-json <dir or zip>` reads a generic chat
export that an administrator supplies: one folder per channel, one JSON file
per day, and two files at the top.

```
export/
  users.json
  channels.json
  general/2024-01-02.json
  general/2024-01-03.json
  secret/2024-01-03.json
```

Stop the server first: the import takes the data directory's lock. Add
`--dry-run` to see the report without changing anything (it runs the whole
import in a transaction and rolls it back). The import goes through the same
storage layer as the server, so it works on SQLite and on PostgreSQL alike: it
writes to the database the configuration names. A dry run into an organisation
that does not exist yet works on a throwaway database and leaves nothing
behind.

## Files

`users.json` is a list of people:

| Field | Meaning |
| --- | --- |
| `id` | Source id, used by the other files. |
| `name` | Handle. Lower-cased and made unique. |
| `real_name` | Display name (also read from `profile.real_name`). |
| `email` | Matches an existing account (case-insensitive) or is kept. |
| `deleted`, `is_bot` | Optional flags. |

`channels.json` is a list of channels: `id`, `name` (also the folder name),
`is_private`, `is_archived`, `topic` and `purpose` (text or `{ "value": ... }`),
`members` (source user ids), `created` (seconds). A folder with no entry
becomes a public channel of that name.

A day file is a list of messages (or `{ "messages": [...] }`):

| Field | Meaning |
| --- | --- |
| `ts` | `seconds.micros` as a string. Kept as the message time (microseconds). A clash gets the next free microsecond. |
| `user` | Source user id. Unknown ids create a deactivated placeholder person. |
| `text` | Text with the markup below. |
| `thread_ts` | `ts` of the thread parent. A missing parent leaves a normal message. |
| `subtype` | `thread_broadcast` and `me_message` are normal messages. `channel_join`, `channel_leave`, `channel_topic`, `channel_purpose`, `channel_name`, `channel_archive` and `channel_unarchive` become system notes. Any other subtype is skipped and counted in the report. |
| `edited` | Any object marks the message edited; `edited.ts` is its time. |
| `reactions` | `[{ "name": "tada", "users": ["U1"] }]`, stored as `:tada:`. |
| `files` | `[{ "name", "url" }]`. Files are never downloaded: each becomes a link at the end of the message. |

## Markup

`*bold*`, `_italic_`, `~strike~`, `` `code` ``, fenced code blocks, `> quote`
lines, `<https://example.org|label>` links (only `http`, `https`, `mailto`),
`<@ID>` person mentions, `<#ID|name>` channel mentions, `<!here>`,
`<!channel>`, `<!everyone>`, `:emoji:`, and the entities `&amp;`, `&lt;`,
`&gt;`. Anything else stays text.

## What happens

- People are matched by email, else created deactivated until invited, with
  no password or other credential. All join the first workspace.
- Every source id is recorded in `import_map` (source `channel-json`), so a
  second run adds nothing that already exists.
- The search index is kept by the normal triggers; reply counts and each
  channel's last message are set; members start with the history read.
- No events are written. The log gets a new epoch, so every client resets
  and fetches the new state.
- Over-large day files, malformed JSON, symbolic links, bad timestamps and
  unknown subtypes are skipped and counted, and so is a message dated more than
  an hour after the import (it would push every later post of the channel into
  the future). Limits: 64 MiB per file, 5 million messages, 1 million people,
  100 000 channels.
- A zip is unpacked into a temporary folder in the data directory (`.json`
  entries only, 4 GiB at most). A path with `..`, a leading `/` or a backslash
  refuses the whole archive. The folder is removed afterwards.
