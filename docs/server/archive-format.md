# Archive format (version 1)

A file or field missing from an archive is treated as absent data: the
archive still imports.

`parla-server export` writes a portable, versioned, self-describing archive of
an organisation; `parla-server import` reads it. The archive is either a
directory or, when the path ends in `.tar`, a plain (ustar) tar file. Nothing
in it is compressed or encrypted: compress and encrypt the file with the tools
you trust. Credentials (passwords, tokens, second factors, passkeys, session
data) are never exported.

## Commands

```
parla-server export <path> [--workspace ID] [--since TIME] [--no-files]
parla-server import <path> [--dry-run] [--map-users FILE] [--keep-roles] [--approve-link-domains] [--source LABEL]
parla-server import --format channel-json <dir or zip> [--dry-run]
```

- `export` takes one read transaction on the organisation database, so the
  archive is a consistent snapshot, and streams it: memory use does not grow
  with the organisation. It is safe while the server runs. An existing output
  path is refused. `--since` takes microseconds since the Unix epoch or an
  RFC 3339 time and keeps messages (with their reactions and pins) from then on.
  `--no-files` leaves out files, attachments and image emoji. A file that is
  gone from the file store, is damaged, or is sealed with a key the server no
  longer has is left out and counted as `missing_blobs` in the `scope` of the
  manifest. A file store that refuses a file or does not answer ends the export
  with an error and leaves no archive; so do a wrong S3 bucket
  (`NoSuchBucket`), a missing or unreadable blob folder, and a key provider
  that fails. An S3 store answers 404 for a missing object only to an account
  that may list the bucket (`s3:ListBucket`); without it the answer is 403,
  which ends the export. When an S3 store answers 404 with no error code, the
  file is counted as missing unless every file in the export is missing, which
  ends the export with an error.
- `import` needs the server stopped (it takes the data directory lock). The
  whole import is one transaction: it lands completely or not at all.
  `--dry-run` runs everything, reports, and rolls back.
- `--map-users FILE` is a JSON object mapping a source user (id, email or
  handle, lower case) to a local user (id or email).
- `--keep-roles` keeps the workspace roles of the archive, for accounts the
  import creates only; without it everyone is a plain member. An existing
  person's role is never raised.
- `--approve-link-domains` keeps the `approved` state of the archive's link
  domains; without it they arrive pending and an admin approves them again. A
  link domain is imported only for an account that is an app.
- `--source LABEL` names the id mapping (`archive:LABEL`). By default it is
  derived from the hash of the archive's manifest, never from a name the
  archive claims, so an archive cannot land on another import's mapping. Use
  the same label to import a later export of the same source again.

## Layout

```
manifest.json            written last; its absence means an incomplete export
workspaces.jsonl
users.jsonl
memberships.jsonl
conversations.jsonl
conversation_members.jsonl
files.jsonl
messages.jsonl
reactions.jsonl
pins.jsonl
emoji.jsonl
user_groups.jsonl
bookmarks.jsonl
documents.jsonl
document_revisions.jsonl
lists.jsonl
list_rows.jsonl
list_row_comments.jsonl
link_domains.jsonl
settings.jsonl
blobs/<sha256>           decrypted file bytes, named by their SHA-256
```

Each `.jsonl` file holds one JSON object per line (at most 4 MiB per line).
Unknown fields are ignored on import, so later minor versions can add fields.
Permalink ids (`uuid`) are kept on import unless another row here has them; workspace shares and CSV import
records are not archived.

### manifest.json

```json
{
  "format": "parla-archive",
  "version": 1,
  "created": 1790000000000000,
  "server_version": "0.0.0",
  "source": "o_...",
  "scope": { "workspace": null, "since": null, "no_files": false, "member_export": false, "public_only": false },
  "counts": { "messages": 1200 },
  "files": { "messages.jsonl": "<sha256 hex of the file>" },
  "blobs": 12,
  "blob_bytes": 345678
}
```

`public_only` is true for the export a workspace owner or admin takes over HTTP
(`POST /workspaces/{w}/exports`, protocol section 11): only the workspace's public
channels with their messages, reactions, pins, bookmarks, files, attached documents
and lists, plus members, groups and emoji; no private or direct conversation and no
organisation settings. In it a user row has no `preferences` and an empty `vips`,
its `workspace_fields` holds only the fields the workspace defines, its
`conversation_members` rows carry no read position, muting or notification
levels, and the ids of private
conversations are left out (`guest_conv` is null, group `default_conversations`
list public channels only, a message does not name a private `forwarded`
source). `parla-server export` always writes the full archive.

The organisation settings carry `default_language` (the language of the
server's pages and mail) and a member's `locale` is their own language for them;
both are imported. Sign-in records, the integration log and app grants (user
tokens) are never exported, so no address or token leaves the server in an
archive.

`source` is the exporting organisation's id; the import mapping is keyed by it.
`counts` and `files` are checked on import: a count that is too large (above
one billion), a count that does not match the file, or a hash that does not
match is an error. Blobs are verified by their name: a blob whose bytes do not
hash to its name is refused. A version above the one the server reads is
refused.

### Records

Times are microseconds since the Unix epoch; ids are the source's ids.

| File | Fields |
| --- | --- |
| workspaces | `id name created archived retention_days retention_public_days retention_private_days retention_direct_days retention_files_days` |
| users | `id handle email display_name real_name title pronouns tz locale is_bot org_role created workspace_fields vips pronunciation preferences` (`workspace_fields` maps a workspace id to the user's values of the typed profile fields there; each value belongs to one workspace and is imported only when that workspace defines the field; `pronunciation` is the profile field; `preferences` the user's synced preferences object, at most 16 KiB; `vips` is the user's do-not-disturb VIP list, user ids) |
| memberships | `workspace user role joined guest_kind guest_conv` (`guest_kind` is `multi` or `single`; `guest_conv` is the conversation of a single-conversation guest) |
| conversations | `id workspace kind name topic purpose created creator archived last_ts is_general posting is_default retention_days thread_replies calls_allowed broadcast posters` (`posters` is the allow list of the `list` posting rule: `{kind: "user" or "group", subject}`) |
| conversation_members | `conversation user joined last_read is_open is_muted notify_level push_level ignore_channel_mentions role` (`push_level` is `default`, `all`, `mentions` or `none`; `role` is `member` or `manager`) |
| files | `id workspace uploader name title mime size kind sha256 width height duration_ms created preview` |
| messages | `conversation ts uuid author kind content text thread_root broadcast edited files forwarded webhook` (`files` lists file ids; `forwarded` is `{conversation, ts}` of the source of a forward; `webhook` is `{id, name}` of the webhook that wrote the message, never its secret) |
| reactions | `conversation ts emoji user created` |
| pins | `conversation ts pinned_by pinned_at` |
| emoji | `workspace name file alias_for creator created` |
| user_groups | `id workspace handle name description disabled default_conversations members` (conversation and user ids) |
| bookmarks | `id conversation title url emoji position` |
| documents | `id workspace title conversation author created updated updated_by revision content body block_meta` (`block_meta` lists the id and revision of each block) |
| document_revisions | `document revision author created content block_meta ops client_op` |
| lists | `id workspace title conversation author created updated updated_by revision columns views uuid` |
| list_rows | `id list cells body revision created updated updated_by created_by card_order` (`card_order` is `[{view, group, pos}]`, the place of the card in a board view) |
| list_row_comments | `id list row author text created edited` |
| link_domains | `workspace bot domain state created` (the link domains an app registered; `bot` is a user id) |
| settings | `{scope: "org", settings}` and `{scope: "workspace", id, settings}`; the log epoch is left out. The workspace settings hold the profile field definitions and the suggested statuses |

A message is identified inside a conversation by its `ts`; threads are
`thread_root` values. Deleted messages and files are not exported.

Not exported: the email posting addresses of conversations (only a hash of
each address is stored and the address itself is shown once, so there is
nothing to carry over; make a new address after an import), document and list
shares, and document comments. The text the server read out of files for search
and the preview images clients attached to files are derived data and are not
exported; an import queues its files for reading again.

A member's own export (`POST /v1/me/export`) uses the same format and holds only
the member's profile, memberships, the conversations they are in (with only
their own membership), their messages, their reactions and the files they
uploaded.

## Import rules

- **Idempotent.** Every source id is recorded in the `import_map` table
  (`source`, `kind`, `source_id`, `local_id`), keyed by `archive:<source>`.
  Running the same import again finds what the first run created and adds
  nothing. Source ids are kept when free locally, otherwise new ids are made.
  Ids inside rich text are rewritten to the local ones.
- **Users** are matched by an explicit `--map-users` entry, then by email
  address, else created deactivated, with no credentials, and with the role
  `member` whatever the source said (unless `--keep-roles`, for new accounts).
  Nobody is added to a private or direct conversation that existed before the
  import. An administrator reactivates or invites
  them. Existing users are never changed.
- **Conversations**: a channel with the same name in the same workspace merges
  into the existing one. A `ts` already taken in the destination moves up to
  the next free microsecond; ordering and authorship are kept.
- **What a merge keeps.** Conversation managers, the posting rule's allow list and
  the thread replies flag come only with a conversation the import creates; a
  conversation that already existed keeps its own. A user group's description,
  disabled flag and default channels come with a group the import creates.
  The VIP list and the guest kind and conversation come with an account the
  import creates (the guest kind only when `--keep-roles` keeps the guest
  role). A guest never manages a conversation; a single-conversation guest
  stays one only when the conversation is in its own workspace and is the only
  one it is in there, else it becomes a guest of several conversations. A
  group's default channels must be in the group's workspace. Retention by
  conversation type and for files comes with a workspace the import creates;
  periods are kept within 1 to 36500 days (larger ones are set to 36500, zero
  or less means none). Documents, lists, list rows and their comments are
  added again (a conversation that already has a document keeps it); a record
  whose author or conversation is not in the archive is skipped and counted. A
  document or list may sit only in a conversation of its own workspace that the
  import created or in a public channel, never in a private channel, direct
  conversation or group that was already there. The limits of the API apply: a
  revision is at most 256 KiB, a list has at most 5000 rows of 20000 bytes,
  500 comments per row, 50 columns and 20 views, a workspace at most 5000
  documents and 1000 lists, and a comment's row must belong to its list.
- **Preferences** of an account the import creates must pass the checks of
  `PATCH /me/preferences` (valid keys and values, at most 64 keys and 16 KiB);
  an invalid document is dropped, the account is imported without it and the
  report lists a `warning` line naming the account.
- **Messages** dated more than an hour after the import are skipped and
  counted (they would push every later post of the conversation into the
  future). They are checked like posted ones: the content must parse and pass
  the same rules, the kind must be `user`, `webhook` or `system`, and
  interactive controls are dropped unless the author is a bot or a webhook;
  a record that fails is skipped and counted. **Blobs** are hashed from the
  archive's bytes and must match their declared hash, even if the store
  already holds a blob with that name.
- **Files** are stored again under the local key (encrypted at rest when
  encryption is on). A file the file store refuses (an error answer, no
  connection, no answer) is not a bad record: it ends the import, nothing is
  saved, and the error names the file id and its SHA-256. With S3, a file
  larger than the store copies in one request (5 GiB on S3) is refused this
  way every time; import it into a disk store or remove it from the archive.
- **Settings.** A workspace created by the import takes its settings from the
  archive; a workspace that already exists keeps its own. The organisation
  settings (`members_create_workspaces`, `allow_admin_tokens`) are applied only
  when the destination organisation had no users and no workspaces before the
  import, and never overwrite those of an existing one.
- **Forwards and webhooks.** A forwarded message points at the imported source
  (when the source is in the archive). A webhook message gets a local, revoked
  webhook that carries the name and no secret, so its author line is kept.
- **Derived data** is rebuilt: the search index (by its triggers), reply
  counters, mentions and the unread mention counters, conversation `last_ts`,
  direct-conversation keys. The event log is
  not imported; a new log epoch is started, which makes every client reset.
- **Validation.** Every record is checked; a bad record is skipped, counted and
  the first fifty reasons are printed.
- **Hostile archives.** A tar is extracted into a staging directory inside the
  data directory by a strict reader. It refuses: absolute paths, `..`,
  backslashes, links and special entries, names other than the ones above,
  duplicates, entries above 64 GiB, totals above 512 GiB, more than twenty
  million entries, malformed or oversized JSON lines, absurd counts. Files are
  created exclusively (never overwritten) with mode 0600. Nothing is written
  outside the data directory.

The administrator who started an export is told by email when it is ready, if
the server has a mailer: the mail holds a download link that works once, for
one hour.

## HTTP

Owners of the organisation and members start jobs; the scheduler runs them
(the request never waits).

| Request | Answer |
| --- | --- |
| `POST /v1/admin/exports` `{ workspace?, since?, no_files? }` | `202 { id, state: "queued" }`. Owners only, scope `admin`. |
| `GET /v1/admin/exports`, `GET /v1/admin/exports/{id}` | `{ exports: [...] }` and one export: `id scope state created finished size error`; `state` is `queued`, `running`, `done` or `failed`. |
| `POST /v1/admin/exports/{id}/link` | `{ url, expires_at, single_use }`: a link that works once, for ten minutes. |
| `POST /v1/me/export`, `GET /v1/me/exports`, `GET /v1/me/exports/{id}`, `POST /v1/me/exports/{id}/link` | The same for the caller's own data. |
| `GET /v1/exports/download/{secret}` | The `.tar`, no sign-in; the link is the credential. A second request, or one after expiry, is `404`. |

Limits: one running export per person; ten administrator exports and one
member export per 24 hours (`429 rate_limited`); a member archive may not
exceed 1 GiB and an administrator archive 256 GiB (the export then fails).
Finished archives live under `<data_dir>/exports` for seven days.

## Not exported

Open dialogs (modal views, the `forms` rows with their view id, stack, depth
and hash) are transient: they live ten minutes and never go into an archive,
like workflow runs and response handles. The definitions a bot or workflow
uses (controls inside messages, which are part of the message content) travel
with the message, so the new control kinds need no archive change: an import
checks them again with the same rules as a post, and the ids in a control
(`initial` of a picker) are mapped to the new ids like mentions are.
