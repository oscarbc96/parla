-- min_binary: 1
-- The initial schema (server design spec section 6). One database is one
-- organisation: no table carries an organisation id. Ids are TEXT (type
-- prefix plus UUIDv7), times are INTEGER microseconds since the Unix epoch.
-- Later schema changes are new numbered files after this one; never edit a
-- migration that has shipped. tests/schema_dump.rs pins the result on both
-- back ends; migrations_pg/0001_init.sql is the PostgreSQL twin.

CREATE TABLE org (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  icon_file TEXT,
  created INTEGER NOT NULL,
  settings_json TEXT NOT NULL DEFAULT '{}'
);

CREATE TABLE workspaces (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  icon_file TEXT,
  created INTEGER NOT NULL,
  archived INTEGER NOT NULL DEFAULT 0,
  head_seq INTEGER NOT NULL DEFAULT 0,
  settings_json TEXT NOT NULL DEFAULT '{}',
  retention_days INTEGER,
  primary_owner TEXT,
  retention_public_days INTEGER,
  retention_private_days INTEGER,
  retention_direct_days INTEGER,
  retention_files_days INTEGER,
  deleted_at INTEGER,
  deleted_by TEXT
);

CREATE TABLE users (
  id TEXT PRIMARY KEY,
  handle TEXT NOT NULL UNIQUE,
  email TEXT UNIQUE,
  display_name TEXT NOT NULL DEFAULT '',
  real_name TEXT,
  avatar_file TEXT,
  title TEXT,
  pronouns TEXT,
  tz TEXT,
  locale TEXT,
  is_bot INTEGER NOT NULL DEFAULT 0,
  org_role TEXT NOT NULL DEFAULT 'member',
  deactivated INTEGER NOT NULL DEFAULT 0,
  created INTEGER NOT NULL,
  fields_json TEXT NOT NULL DEFAULT '{}',
  presence_setting TEXT NOT NULL DEFAULT 'auto',
  phone TEXT,
  pending_email TEXT,
  fields_text TEXT NOT NULL DEFAULT '',
  pronunciation TEXT
);

CREATE TABLE credentials (
  user TEXT NOT NULL REFERENCES users(id),
  kind TEXT NOT NULL,
  data TEXT NOT NULL,
  created INTEGER NOT NULL
);
CREATE INDEX credentials_user ON credentials(user, kind);

CREATE TABLE devices (
  id TEXT PRIMARY KEY,
  user TEXT NOT NULL REFERENCES users(id),
  name TEXT NOT NULL DEFAULT '',
  kind TEXT NOT NULL DEFAULT '',
  created INTEGER NOT NULL,
  last_seen INTEGER,
  revoked INTEGER NOT NULL DEFAULT 0,
  call_identity TEXT
);
CREATE INDEX devices_user ON devices(user);

CREATE TABLE tokens (
  hash TEXT PRIMARY KEY,
  device TEXT NOT NULL REFERENCES devices(id),
  kind TEXT NOT NULL,
  scope TEXT NOT NULL DEFAULT '',
  expires INTEGER,
  rotated_from TEXT,
  used INTEGER NOT NULL DEFAULT 0,
  created INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX tokens_device ON tokens(device);
CREATE INDEX tokens_expires ON tokens(expires);

CREATE TABLE oauth_codes (
  hash TEXT PRIMARY KEY,
  user TEXT NOT NULL REFERENCES users(id),
  challenge TEXT NOT NULL,
  redirect TEXT NOT NULL,
  expires INTEGER NOT NULL,
  client TEXT NOT NULL DEFAULT '',
  scope TEXT NOT NULL DEFAULT '',
  used INTEGER NOT NULL DEFAULT 0,
  device TEXT,
  created INTEGER NOT NULL DEFAULT 0,
  method TEXT NOT NULL DEFAULT '',
  user_scopes TEXT NOT NULL DEFAULT ''
);
CREATE INDEX oauth_codes_expires ON oauth_codes(expires);

CREATE TABLE memberships (
  workspace TEXT NOT NULL REFERENCES workspaces(id),
  user TEXT NOT NULL REFERENCES users(id),
  role TEXT NOT NULL DEFAULT 'member',
  joined INTEGER NOT NULL,
  expires INTEGER,
  guest_kind TEXT NOT NULL DEFAULT 'multi',
  guest_conv TEXT,
  PRIMARY KEY (workspace, user)
);
CREATE INDEX memberships_user ON memberships(user);
CREATE INDEX memberships_workspace ON memberships(workspace, user);

CREATE TABLE groups (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL REFERENCES workspaces(id),
  name TEXT NOT NULL,
  position INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX groups_workspace ON groups(workspace);

CREATE TABLE conversations (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL REFERENCES workspaces(id),
  kind TEXT NOT NULL,
  name TEXT,
  topic TEXT NOT NULL DEFAULT '',
  purpose TEXT NOT NULL DEFAULT '',
  group_id TEXT REFERENCES groups(id),
  created INTEGER NOT NULL,
  creator TEXT REFERENCES users(id),
  archived INTEGER NOT NULL DEFAULT 0,
  last_ts INTEGER NOT NULL DEFAULT 0,
  direct_key TEXT UNIQUE,
  is_general INTEGER NOT NULL DEFAULT 0,
  posting TEXT NOT NULL DEFAULT 'everyone',
  is_default INTEGER NOT NULL DEFAULT 0,
  retention_days INTEGER,
  thread_replies INTEGER NOT NULL DEFAULT 0,
  calls_allowed INTEGER NOT NULL DEFAULT 1,
  broadcast TEXT NOT NULL DEFAULT 'everyone'
);
CREATE INDEX conversations_workspace ON conversations(workspace, kind);
CREATE UNIQUE INDEX conversations_name
  ON conversations(workspace, lower(name))
  WHERE kind IN ('channel', 'private') AND name IS NOT NULL;
CREATE UNIQUE INDEX conversations_general ON conversations(workspace) WHERE is_general = 1;

CREATE TABLE conversation_members (
  conversation TEXT NOT NULL REFERENCES conversations(id),
  user TEXT NOT NULL REFERENCES users(id),
  joined INTEGER NOT NULL,
  last_read INTEGER NOT NULL DEFAULT 0,
  mentions INTEGER NOT NULL DEFAULT 0,
  is_open INTEGER NOT NULL DEFAULT 1,
  is_muted INTEGER NOT NULL DEFAULT 0,
  notify_level TEXT NOT NULL DEFAULT 'default',
  role TEXT NOT NULL DEFAULT 'member',
  ignore_broadcasts INTEGER NOT NULL DEFAULT 0,
  push_level TEXT NOT NULL DEFAULT 'default',
  PRIMARY KEY (conversation, user)
);
CREATE INDEX conversation_members_user ON conversation_members(user);

CREATE TABLE messages (
  conversation TEXT NOT NULL REFERENCES conversations(id),
  ts INTEGER NOT NULL,
  uuid TEXT NOT NULL UNIQUE,
  author TEXT REFERENCES users(id),
  kind TEXT NOT NULL DEFAULT 'user',
  content_json TEXT,
  text TEXT NOT NULL DEFAULT '',
  thread_root INTEGER,
  broadcast INTEGER NOT NULL DEFAULT 0,
  edited INTEGER,
  deleted INTEGER NOT NULL DEFAULT 0,
  client_msg_id TEXT,
  reply_count INTEGER NOT NULL DEFAULT 0,
  latest_reply INTEGER,
  webhook TEXT,
  fwd_conversation TEXT,
  fwd_ts INTEGER,
  announced TEXT,
  override_name TEXT,
  override_icon TEXT,
  metadata TEXT,
  PRIMARY KEY (conversation, ts)
);
CREATE INDEX messages_thread ON messages(conversation, thread_root, ts);

CREATE TABLE message_mentions (
  conversation TEXT NOT NULL,
  ts INTEGER NOT NULL,
  user TEXT NOT NULL,
  PRIMARY KEY (conversation, ts, user)
);
CREATE INDEX message_mentions_user ON message_mentions(user);
CREATE INDEX message_mentions_user_conv ON message_mentions(user, conversation, ts);

CREATE TABLE reactions (
  conversation TEXT NOT NULL,
  ts INTEGER NOT NULL,
  emoji TEXT NOT NULL,
  user TEXT NOT NULL,
  created INTEGER NOT NULL,
  PRIMARY KEY (conversation, ts, emoji, user)
);

CREATE TABLE thread_followers (
  conversation TEXT NOT NULL,
  root_ts INTEGER NOT NULL,
  user TEXT NOT NULL,
  last_read INTEGER NOT NULL DEFAULT 0,
  following INTEGER NOT NULL DEFAULT 1,
  PRIMARY KEY (conversation, root_ts, user)
);
CREATE INDEX thread_followers_user ON thread_followers(user);

CREATE TABLE files (
  id TEXT PRIMARY KEY,
  uploader TEXT REFERENCES users(id),
  name TEXT NOT NULL,
  title TEXT,
  mime TEXT NOT NULL DEFAULT 'application/octet-stream',
  size INTEGER NOT NULL DEFAULT 0,
  kind TEXT NOT NULL DEFAULT 'file',
  blob_key TEXT,
  sha256 TEXT,
  width INTEGER,
  height INTEGER,
  duration_ms INTEGER,
  state TEXT NOT NULL DEFAULT 'pending',
  created INTEGER NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0,
  workspace TEXT,
  preview TEXT,
  idem_key TEXT,
  idem_hash TEXT
);
CREATE UNIQUE INDEX files_idem ON files(uploader, idem_key) WHERE idem_key IS NOT NULL;
CREATE INDEX files_state ON files(state, created);
CREATE INDEX files_sha ON files(sha256) WHERE sha256 IS NOT NULL;
CREATE INDEX files_workspace ON files(workspace);

CREATE TABLE message_files (
  conversation TEXT NOT NULL,
  ts INTEGER NOT NULL,
  file TEXT NOT NULL REFERENCES files(id),
  position INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (conversation, ts, file)
);
CREATE INDEX message_files_file ON message_files(file);

CREATE TABLE pins (
  conversation TEXT NOT NULL,
  ts INTEGER NOT NULL,
  pinned_by TEXT NOT NULL,
  pinned_at INTEGER NOT NULL,
  PRIMARY KEY (conversation, ts)
);
CREATE INDEX pins_listing ON pins(conversation, pinned_at DESC, ts DESC);

CREATE TABLE bookmarks (
  id TEXT PRIMARY KEY,
  conversation TEXT NOT NULL REFERENCES conversations(id),
  title TEXT NOT NULL,
  url TEXT NOT NULL,
  emoji TEXT,
  position INTEGER NOT NULL DEFAULT 0,
  folder TEXT
);
CREATE INDEX bookmarks_conversation ON bookmarks(conversation);
CREATE INDEX bookmarks_order ON bookmarks(conversation, position);

CREATE TABLE saved (
  user TEXT NOT NULL,
  conversation TEXT NOT NULL,
  ts INTEGER NOT NULL,
  saved_at INTEGER NOT NULL,
  due INTEGER,
  state TEXT NOT NULL DEFAULT 'open',
  PRIMARY KEY (user, conversation, ts)
);
CREATE INDEX saved_listing ON saved(user, saved_at DESC, conversation, ts);

CREATE TABLE scheduled (
  id TEXT PRIMARY KEY,
  user TEXT NOT NULL,
  conversation TEXT NOT NULL,
  thread_root INTEGER,
  content_json TEXT NOT NULL,
  post_at INTEGER NOT NULL,
  workspace TEXT NOT NULL DEFAULT '',
  text TEXT NOT NULL DEFAULT '',
  broadcast INTEGER NOT NULL DEFAULT 0,
  files_json TEXT NOT NULL DEFAULT '[]',
  failure TEXT,
  created INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX scheduled_due ON scheduled(post_at);
CREATE INDEX scheduled_user ON scheduled(user, post_at);

CREATE TABLE reminders (
  id TEXT PRIMARY KEY,
  creator TEXT NOT NULL,
  user TEXT NOT NULL,
  text TEXT NOT NULL,
  at INTEGER NOT NULL,
  recurrence TEXT,
  complete INTEGER NOT NULL DEFAULT 0,
  conversation TEXT,
  ts INTEGER,
  workspace TEXT NOT NULL DEFAULT '',
  fired_at INTEGER,
  target_conversation TEXT
);
CREATE INDEX reminders_due ON reminders(at) WHERE complete = 0;
CREATE INDEX reminders_user ON reminders(user, at);
CREATE INDEX reminders_creator ON reminders(creator);

CREATE TABLE emoji (
  workspace TEXT NOT NULL REFERENCES workspaces(id),
  name TEXT NOT NULL,
  file TEXT,
  alias_for TEXT,
  creator TEXT,
  created INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (workspace, name)
);
CREATE INDEX emoji_file ON emoji(file) WHERE file IS NOT NULL;

CREATE TABLE user_groups (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL REFERENCES workspaces(id),
  handle TEXT NOT NULL,
  name TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  disabled INTEGER NOT NULL DEFAULT 0,
  UNIQUE (workspace, handle)
);

CREATE TABLE user_group_members (
  "group" TEXT NOT NULL REFERENCES user_groups(id),
  user TEXT NOT NULL REFERENCES users(id),
  PRIMARY KEY ("group", user)
);

CREATE TABLE status (
  user TEXT PRIMARY KEY REFERENCES users(id),
  emoji TEXT NOT NULL DEFAULT '',
  text TEXT NOT NULL DEFAULT '',
  expires INTEGER
);
CREATE INDEX status_expires ON status(expires) WHERE expires IS NOT NULL;

CREATE TABLE dnd (
  user TEXT PRIMARY KEY REFERENCES users(id),
  snooze_until INTEGER,
  schedule_json TEXT,
  allow_notify_anyway INTEGER NOT NULL DEFAULT 1,
  snooze_started INTEGER
);

CREATE TABLE invites (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL REFERENCES workspaces(id),
  email TEXT,
  role TEXT NOT NULL DEFAULT 'member',
  token_hash TEXT NOT NULL UNIQUE,
  expires INTEGER NOT NULL,
  used_by TEXT,
  max_uses INTEGER NOT NULL DEFAULT 1,
  uses INTEGER NOT NULL DEFAULT 0,
  revoked INTEGER NOT NULL DEFAULT 0,
  created_by TEXT,
  created INTEGER NOT NULL DEFAULT 0,
  conversations_json TEXT NOT NULL DEFAULT '[]',
  guest_kind TEXT NOT NULL DEFAULT 'multi',
  resent INTEGER NOT NULL DEFAULT 0,
  lifetime INTEGER,
  message TEXT,
  guest_expires INTEGER
);

CREATE TABLE webhooks (
  id TEXT PRIMARY KEY,
  conversation TEXT NOT NULL REFERENCES conversations(id),
  name TEXT NOT NULL,
  secret_hash TEXT NOT NULL,
  can_broadcast INTEGER NOT NULL DEFAULT 0,
  created_by TEXT,
  created INTEGER NOT NULL DEFAULT 0,
  avatar_file TEXT,
  last_used INTEGER,
  revoked INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE events (
  workspace TEXT NOT NULL REFERENCES workspaces(id),
  seq INTEGER NOT NULL,
  conversation TEXT,
  audience TEXT NOT NULL,
  type TEXT NOT NULL,
  payload_json TEXT NOT NULL,
  created INTEGER NOT NULL,
  PRIMARY KEY (workspace, seq)
);

CREATE TABLE idempotency (
  user TEXT NOT NULL,
  key TEXT NOT NULL,
  request_hash TEXT NOT NULL,
  response_json TEXT NOT NULL,
  created INTEGER NOT NULL,
  PRIMARY KEY (user, key)
);
CREATE INDEX idempotency_created ON idempotency(created);

CREATE TABLE jobs (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  due INTEGER NOT NULL,
  payload_json TEXT NOT NULL DEFAULT '{}',
  lease_owner TEXT,
  lease_until INTEGER,
  attempts INTEGER NOT NULL DEFAULT 0,
  dedupe_key TEXT,
  last_error TEXT,
  held_user TEXT
);
CREATE INDEX jobs_due ON jobs(due);
CREATE UNIQUE INDEX jobs_dedupe ON jobs(dedupe_key) WHERE dedupe_key IS NOT NULL;
CREATE INDEX jobs_held_user ON jobs(held_user);

CREATE TABLE upload_tokens (
  hash TEXT PRIMARY KEY,
  file TEXT NOT NULL,
  expires INTEGER NOT NULL
);
CREATE INDEX upload_tokens_expires ON upload_tokens(expires);

CREATE TABLE file_thumbs (
  sha256 TEXT NOT NULL,
  width INTEGER NOT NULL,
  thumb_key TEXT NOT NULL,
  out_w INTEGER NOT NULL,
  out_h INTEGER NOT NULL,
  mime TEXT NOT NULL,
  PRIMARY KEY (sha256, width)
);
CREATE INDEX file_thumbs_key ON file_thumbs(thumb_key);

CREATE TABLE blob_gc (key TEXT PRIMARY KEY);

CREATE TABLE file_config (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  json TEXT NOT NULL
);

CREATE TABLE search_docs (
  id INTEGER PRIMARY KEY,
  kind TEXT NOT NULL,
  conversation TEXT NOT NULL,
  ts INTEGER NOT NULL,
  file TEXT NOT NULL DEFAULT ''
);
CREATE UNIQUE INDEX search_docs_key ON search_docs(kind, conversation, ts, file);
CREATE INDEX search_docs_file ON search_docs(file) WHERE file <> '';

CREATE VIRTUAL TABLE search_fts USING fts5(
  body,
  tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TABLE web_sessions (
  id_hash TEXT PRIMARY KEY,
  csrf TEXT NOT NULL,
  user TEXT REFERENCES users(id),
  stage TEXT NOT NULL,
  authz_json TEXT,
  extra_json TEXT,
  created INTEGER NOT NULL,
  expires INTEGER NOT NULL,
  addr TEXT
);
CREATE INDEX web_sessions_expires ON web_sessions(expires);
CREATE INDEX web_sessions_user ON web_sessions(user);
CREATE INDEX web_sessions_addr ON web_sessions(addr) WHERE addr IS NOT NULL;

CREATE TABLE auth_tokens (
  hash TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  user TEXT,
  payload TEXT NOT NULL DEFAULT '',
  expires INTEGER NOT NULL
);
CREATE INDEX auth_tokens_expires ON auth_tokens(expires);

CREATE TABLE auth_settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE pats (
  id TEXT PRIMARY KEY,
  user TEXT NOT NULL REFERENCES users(id),
  name TEXT NOT NULL,
  prefix TEXT NOT NULL,
  hash TEXT NOT NULL UNIQUE,
  scopes TEXT NOT NULL,
  expires INTEGER,
  created INTEGER NOT NULL,
  last_used INTEGER,
  revoked INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX pats_user ON pats(user);

CREATE TABLE link_cards (
  conversation TEXT NOT NULL,
  ts INTEGER NOT NULL,
  url TEXT NOT NULL,
  pos INTEGER NOT NULL,
  card_json TEXT,
  hidden INTEGER NOT NULL DEFAULT 0,
  fetched INTEGER NOT NULL,
  app_bot TEXT,
  PRIMARY KEY (conversation, ts, url)
);

CREATE TABLE preview_settings (
  workspace TEXT PRIMARY KEY,
  enabled INTEGER NOT NULL
);

CREATE TABLE preview_images (
  sha256 TEXT PRIMARY KEY,
  mime TEXT NOT NULL,
  size INTEGER NOT NULL,
  created INTEGER NOT NULL
);

CREATE TABLE enc_keys (
  id INTEGER PRIMARY KEY,
  wrapped BLOB NOT NULL,
  master_id TEXT NOT NULL,
  created INTEGER NOT NULL
);

CREATE TABLE user_settings (
  workspace TEXT NOT NULL,
  user TEXT NOT NULL,
  key TEXT NOT NULL,
  value_json TEXT NOT NULL,
  PRIMARY KEY (workspace, user, key)
);
CREATE INDEX user_settings_value ON user_settings(key, value_json);

CREATE TABLE drafts (
  id TEXT NOT NULL UNIQUE,
  workspace TEXT NOT NULL,
  user TEXT NOT NULL,
  conversation TEXT NOT NULL,
  thread_root INTEGER NOT NULL DEFAULT 0,
  content_json TEXT,
  text TEXT NOT NULL DEFAULT '',
  files_json TEXT NOT NULL DEFAULT '[]',
  revision INTEGER NOT NULL,
  updated INTEGER NOT NULL,
  PRIMARY KEY (user, conversation, thread_root)
);
CREATE INDEX drafts_listing ON drafts(user, workspace, updated DESC, id DESC);
CREATE INDEX drafts_conversation ON drafts(conversation);

CREATE TABLE stars (
  workspace TEXT NOT NULL,
  user TEXT NOT NULL,
  conversation TEXT NOT NULL,
  created INTEGER NOT NULL,
  PRIMARY KEY (user, conversation)
);
CREATE INDEX stars_conversation ON stars(conversation);

CREATE TABLE sections (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  user TEXT NOT NULL,
  name TEXT NOT NULL,
  emoji TEXT,
  collapsed INTEGER NOT NULL DEFAULT 0,
  position INTEGER NOT NULL
);
CREATE INDEX sections_user ON sections(user, workspace, position);

CREATE TABLE section_items (
  user TEXT NOT NULL,
  section TEXT NOT NULL,
  conversation TEXT NOT NULL,
  position INTEGER NOT NULL,
  PRIMARY KEY (user, conversation)
);
CREATE INDEX section_items_section ON section_items(section, position);
CREATE INDEX section_items_conversation ON section_items(conversation);

CREATE TABLE calls (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  conversation TEXT NOT NULL,
  created_by TEXT NOT NULL,
  name TEXT,
  room TEXT NOT NULL,
  is_direct INTEGER NOT NULL DEFAULT 0,
  started INTEGER NOT NULL,
  ended INTEGER,
  outcome TEXT,
  message_ts INTEGER,
  kind TEXT NOT NULL DEFAULT 'meeting',
  qa INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX calls_active ON calls(conversation) WHERE ended IS NULL;
CREATE INDEX calls_workspace ON calls(workspace, ended);

CREATE TABLE call_participants (
  call TEXT NOT NULL,
  user TEXT NOT NULL,
  joined INTEGER NOT NULL,
  left INTEGER,
  muted INTEGER NOT NULL DEFAULT 0,
  camera INTEGER NOT NULL DEFAULT 0,
  screen INTEGER NOT NULL DEFAULT 0,
  hand INTEGER NOT NULL DEFAULT 0,
  flags_at INTEGER NOT NULL DEFAULT 0,
  hand_ts INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (call, user)
);
CREATE INDEX call_participants_user ON call_participants(user) WHERE left IS NULL;

CREATE TABLE call_rings (
  call TEXT NOT NULL,
  user TEXT NOT NULL,
  state TEXT NOT NULL,
  invited_by TEXT,
  rings INTEGER NOT NULL DEFAULT 1,
  PRIMARY KEY (call, user)
);

CREATE TABLE email_pending (
  workspace TEXT NOT NULL,
  user TEXT NOT NULL,
  conversation TEXT NOT NULL,
  ts INTEGER NOT NULL,
  kind TEXT NOT NULL,
  PRIMARY KEY (user, conversation, ts)
);

CREATE TABLE bots (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  owner TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  avatar_file TEXT,
  created INTEGER NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX bots_workspace ON bots(workspace, deleted, created, id);

CREATE TABLE commands (
  workspace TEXT NOT NULL,
  name TEXT NOT NULL,
  bot TEXT NOT NULL,
  description TEXT NOT NULL,
  usage TEXT NOT NULL DEFAULT '',
  created INTEGER NOT NULL,
  PRIMARY KEY (workspace, name)
);
CREATE INDEX commands_bot ON commands(bot);

CREATE TABLE subscriptions (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  bot TEXT NOT NULL,
  url TEXT NOT NULL,
  secret TEXT NOT NULL,
  events TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'active',
  failures INTEGER NOT NULL DEFAULT 0,
  dropped INTEGER NOT NULL DEFAULT 0,
  created INTEGER NOT NULL,
  include_bots INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX subscriptions_bot ON subscriptions(bot);
CREATE INDEX subscriptions_active ON subscriptions(workspace, state);

CREATE TABLE sub_deliveries (
  id TEXT PRIMARY KEY,
  subscription TEXT NOT NULL,
  kind TEXT NOT NULL,
  payload_json TEXT NOT NULL,
  created INTEGER NOT NULL
);
CREATE INDEX sub_deliveries_sub ON sub_deliveries(subscription);

CREATE TABLE response_handles (
  hash TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  bot TEXT NOT NULL,
  kind TEXT NOT NULL,
  user TEXT NOT NULL,
  conversation TEXT NOT NULL,
  thread_root INTEGER NOT NULL DEFAULT 0,
  message_ts INTEGER NOT NULL DEFAULT 0,
  expires INTEGER NOT NULL,
  uses_left INTEGER NOT NULL
);
CREATE INDEX response_handles_expires ON response_handles(expires);

CREATE TABLE auto_replies (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  phrase TEXT NOT NULL,
  phrase_lc TEXT NOT NULL,
  reply TEXT NOT NULL,
  created_by TEXT NOT NULL,
  created INTEGER NOT NULL
);
CREATE UNIQUE INDEX auto_replies_phrase ON auto_replies(workspace, phrase_lc);

CREATE TABLE auto_assistants (
  workspace TEXT PRIMARY KEY,
  user TEXT NOT NULL
);

CREATE TABLE documents (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  title TEXT NOT NULL,
  conversation TEXT,
  author TEXT NOT NULL,
  created INTEGER NOT NULL,
  updated INTEGER NOT NULL,
  updated_by TEXT NOT NULL,
  revision INTEGER NOT NULL,
  content_json TEXT NOT NULL,
  body TEXT NOT NULL DEFAULT '',
  size INTEGER NOT NULL,
  block_meta TEXT NOT NULL DEFAULT '',
  uuid TEXT,
  edit_mode TEXT NOT NULL DEFAULT 'members',
  share_by TEXT NOT NULL DEFAULT 'author'
);
CREATE UNIQUE INDEX documents_channel ON documents(conversation) WHERE conversation IS NOT NULL;
CREATE INDEX documents_author ON documents(workspace, author, updated DESC, id DESC);
CREATE INDEX documents_updated ON documents(workspace, updated DESC, id DESC);
CREATE UNIQUE INDEX documents_uuid ON documents(uuid);

CREATE TABLE document_revisions (
  document TEXT NOT NULL,
  revision INTEGER NOT NULL,
  author TEXT NOT NULL,
  created INTEGER NOT NULL,
  content_json TEXT NOT NULL,
  size INTEGER NOT NULL,
  block_meta TEXT NOT NULL DEFAULT '',
  ops_json TEXT NOT NULL DEFAULT '',
  client_op TEXT NOT NULL DEFAULT '',
  PRIMARY KEY (document, revision)
);

CREATE TABLE document_shares (
  id TEXT PRIMARY KEY,
  document TEXT NOT NULL,
  user TEXT,
  conversation TEXT,
  permission TEXT NOT NULL,
  created INTEGER NOT NULL,
  everyone INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX document_shares_user ON document_shares(document, user) WHERE user IS NOT NULL;
CREATE UNIQUE INDEX document_shares_conversation ON document_shares(document, conversation) WHERE conversation IS NOT NULL;
CREATE INDEX document_shares_target_user ON document_shares(user) WHERE user IS NOT NULL;
CREATE INDEX document_shares_target_conv ON document_shares(conversation) WHERE conversation IS NOT NULL;
CREATE UNIQUE INDEX document_shares_everyone ON document_shares(document) WHERE everyone = 1;

CREATE VIRTUAL TABLE documents_fts USING fts5(
  title,
  body,
  tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TABLE import_map (
  source TEXT NOT NULL,
  kind TEXT NOT NULL,
  source_id TEXT NOT NULL,
  local_id TEXT NOT NULL,
  PRIMARY KEY (source, kind, source_id)
);
CREATE INDEX import_map_local ON import_map(local_id);

CREATE TABLE export_jobs (
  id TEXT PRIMARY KEY,
  requester TEXT NOT NULL,
  scope TEXT NOT NULL,
  options_json TEXT NOT NULL DEFAULT '{}',
  state TEXT NOT NULL DEFAULT 'queued',
  created INTEGER NOT NULL,
  finished INTEGER,
  path TEXT,
  size INTEGER,
  error TEXT,
  link_hash TEXT,
  link_expires INTEGER,
  schedule TEXT
);
CREATE INDEX export_jobs_requester ON export_jobs(requester, created);
CREATE INDEX export_jobs_schedule ON export_jobs(schedule);

CREATE TABLE passkeys (
  id TEXT PRIMARY KEY,
  user TEXT NOT NULL,
  name TEXT NOT NULL DEFAULT '',
  alg INTEGER NOT NULL,
  public_key BLOB NOT NULL,
  sign_count INTEGER NOT NULL DEFAULT 0,
  user_verified INTEGER NOT NULL DEFAULT 0,
  created INTEGER NOT NULL,
  last_used INTEGER
);
CREATE INDEX passkeys_user ON passkeys(user);

CREATE TABLE document_comments (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  id TEXT NOT NULL UNIQUE,
  document TEXT NOT NULL,
  author TEXT NOT NULL,
  text TEXT NOT NULL,
  created INTEGER NOT NULL,
  edited INTEGER,
  resolved_by TEXT,
  resolved_at INTEGER,
  mentions_json TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX document_comments_document ON document_comments(document, seq);

CREATE TABLE activity (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  id TEXT NOT NULL UNIQUE,
  workspace TEXT NOT NULL,
  user TEXT NOT NULL,
  type TEXT NOT NULL,
  conversation TEXT NOT NULL,
  ts INTEGER NOT NULL DEFAULT 0,
  thread_root INTEGER,
  actor TEXT,
  detail TEXT,
  created INTEGER NOT NULL,
  is_read INTEGER NOT NULL DEFAULT 0,
  document TEXT,
  comment TEXT,
  list TEXT,
  list_row TEXT,
  reminder TEXT
);
CREATE INDEX activity_user ON activity(user, seq);
CREATE INDEX activity_document ON activity(document) WHERE document IS NOT NULL;

CREATE TABLE push_devices (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  user TEXT NOT NULL,
  platform TEXT NOT NULL,
  token_hash TEXT NOT NULL,
  token TEXT NOT NULL,
  app_id TEXT NOT NULL,
  locale TEXT,
  device_class TEXT NOT NULL,
  created INTEGER NOT NULL,
  session TEXT,
  UNIQUE (user, token_hash)
);

CREATE TABLE invite_requests (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  requester TEXT NOT NULL,
  email TEXT NOT NULL,
  reason TEXT NOT NULL DEFAULT '',
  channels_json TEXT NOT NULL DEFAULT '[]',
  state TEXT NOT NULL DEFAULT 'pending',
  created INTEGER NOT NULL,
  decided_by TEXT,
  decided_at INTEGER,
  note TEXT,
  invite_id TEXT
);
CREATE INDEX invite_requests_ws ON invite_requests(workspace, state, created);

CREATE TABLE file_clips (
  file TEXT PRIMARY KEY,
  duration_ms INTEGER NOT NULL,
  poster TEXT,
  waveform TEXT,
  transcript TEXT
);

CREATE TABLE file_snippets (
  file TEXT PRIMARY KEY,
  language TEXT
);

CREATE TABLE public_links (
  token TEXT PRIMARY KEY,
  file TEXT NOT NULL UNIQUE,
  workspace TEXT NOT NULL,
  created INTEGER NOT NULL,
  created_by TEXT NOT NULL
);

CREATE TABLE polls (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  conversation TEXT NOT NULL,
  ts INTEGER NOT NULL,
  author TEXT NOT NULL,
  question TEXT NOT NULL,
  multiple INTEGER NOT NULL,
  anonymous INTEGER NOT NULL,
  closes_at INTEGER,
  closed INTEGER NOT NULL DEFAULT 0,
  closed_at INTEGER
);
CREATE UNIQUE INDEX polls_message ON polls(conversation, ts);

CREATE TABLE poll_options (
  poll TEXT NOT NULL,
  id TEXT NOT NULL,
  position INTEGER NOT NULL,
  text TEXT NOT NULL,
  PRIMARY KEY (poll, id)
);

CREATE TABLE poll_votes (
  poll TEXT NOT NULL,
  user TEXT NOT NULL,
  option TEXT NOT NULL,
  PRIMARY KEY (poll, user, option)
);
CREATE INDEX poll_votes_option ON poll_votes(poll, option);

CREATE TABLE lists (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  title TEXT NOT NULL,
  conversation TEXT,
  author TEXT NOT NULL,
  created INTEGER NOT NULL,
  updated INTEGER NOT NULL,
  updated_by TEXT NOT NULL,
  revision INTEGER NOT NULL,
  columns_json TEXT NOT NULL,
  views_json TEXT NOT NULL,
  row_count INTEGER NOT NULL DEFAULT 0,
  uuid TEXT
);
CREATE INDEX lists_updated ON lists(workspace, updated DESC, id DESC);
CREATE INDEX lists_conversation ON lists(conversation) WHERE conversation IS NOT NULL;
CREATE UNIQUE INDEX lists_uuid ON lists(uuid);

CREATE TABLE list_rows (
  id TEXT PRIMARY KEY,
  list TEXT NOT NULL,
  cells_json TEXT NOT NULL,
  body TEXT NOT NULL DEFAULT '',
  revision INTEGER NOT NULL,
  created INTEGER NOT NULL,
  updated INTEGER NOT NULL,
  updated_by TEXT NOT NULL,
  due_notified TEXT,
  created_by TEXT
);
CREATE INDEX list_rows_list ON list_rows(list);

CREATE TABLE list_shares (
  id TEXT PRIMARY KEY,
  list TEXT NOT NULL,
  user TEXT,
  conversation TEXT,
  permission TEXT NOT NULL,
  created INTEGER NOT NULL
);
CREATE UNIQUE INDEX list_shares_user ON list_shares(list, user) WHERE user IS NOT NULL;
CREATE UNIQUE INDEX list_shares_conversation ON list_shares(list, conversation) WHERE conversation IS NOT NULL;
CREATE INDEX list_shares_target_conv ON list_shares(conversation) WHERE conversation IS NOT NULL;

CREATE VIRTUAL TABLE lists_fts USING fts5(title, tokenize = 'unicode61 remove_diacritics 2');

CREATE VIRTUAL TABLE list_rows_fts USING fts5(body, tokenize = 'unicode61 remove_diacritics 2');

CREATE TABLE templates (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  kind TEXT NOT NULL,
  name TEXT NOT NULL,
  spec_json TEXT NOT NULL,
  created_by TEXT NOT NULL,
  created INTEGER NOT NULL
);
CREATE INDEX templates_workspace ON templates(workspace, kind);

CREATE TABLE call_notes (
  call TEXT PRIMARY KEY,
  document TEXT NOT NULL
);
CREATE UNIQUE INDEX call_notes_document ON call_notes(document);

CREATE TABLE bookmark_folders (
  id TEXT PRIMARY KEY,
  conversation TEXT NOT NULL,
  name TEXT NOT NULL,
  position INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX bookmark_folders_conversation ON bookmark_folders(conversation);

CREATE TABLE analytics_daily (
  workspace TEXT NOT NULL,
  day INTEGER NOT NULL,
  public_msgs INTEGER NOT NULL DEFAULT 0,
  private_msgs INTEGER NOT NULL DEFAULT 0,
  direct_msgs INTEGER NOT NULL DEFAULT 0,
  files INTEGER NOT NULL DEFAULT 0,
  bytes INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (workspace, day)
);

CREATE TABLE analytics_conv (
  workspace TEXT NOT NULL,
  day INTEGER NOT NULL,
  conversation TEXT NOT NULL,
  msgs INTEGER NOT NULL,
  PRIMARY KEY (workspace, day, conversation)
);

CREATE TABLE analytics_members (
  workspace TEXT NOT NULL,
  day INTEGER NOT NULL,
  user TEXT NOT NULL,
  msgs INTEGER NOT NULL,
  PRIMARY KEY (workspace, day, user)
);

CREATE TABLE workflows (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  name TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  owner TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'draft',
  reason TEXT,
  version INTEGER NOT NULL DEFAULT 1,
  allow_automated INTEGER NOT NULL DEFAULT 0,
  definition_json TEXT NOT NULL,
  trigger_kind TEXT NOT NULL,
  trigger_conv TEXT NOT NULL DEFAULT '',
  webhook_hash TEXT,
  created INTEGER NOT NULL,
  updated INTEGER NOT NULL
);
CREATE INDEX workflows_ws ON workflows(workspace, created, id);
CREATE INDEX workflows_trigger ON workflows(workspace, state, trigger_kind, trigger_conv);
CREATE INDEX workflows_owner ON workflows(owner);
CREATE UNIQUE INDEX workflows_hook ON workflows(webhook_hash) WHERE webhook_hash IS NOT NULL;

CREATE TABLE workflow_versions (
  workflow TEXT NOT NULL,
  version INTEGER NOT NULL,
  author TEXT NOT NULL,
  created INTEGER NOT NULL,
  definition_json TEXT NOT NULL,
  PRIMARY KEY (workflow, version)
);

CREATE TABLE workflow_runs (
  id TEXT PRIMARY KEY,
  workflow TEXT NOT NULL,
  workspace TEXT NOT NULL,
  version INTEGER NOT NULL,
  actor TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL,
  trigger_json TEXT NOT NULL,
  vars_json TEXT NOT NULL,
  depth INTEGER NOT NULL DEFAULT 0,
  steps_json TEXT NOT NULL DEFAULT '[]',
  step_index INTEGER NOT NULL DEFAULT 0,
  started INTEGER NOT NULL,
  finished INTEGER
);
CREATE INDEX workflow_runs_wf ON workflow_runs(workflow, started DESC, id DESC);
CREATE INDEX workflow_runs_actor ON workflow_runs(actor, started);

CREATE TABLE workflow_posts (
  conversation TEXT NOT NULL,
  ts INTEGER NOT NULL,
  depth INTEGER NOT NULL,
  created INTEGER NOT NULL,
  PRIMARY KEY (conversation, ts)
);

CREATE TABLE workflow_bots (
  workspace TEXT PRIMARY KEY,
  user TEXT NOT NULL
);

CREATE TABLE forms (
  hash TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  user TEXT NOT NULL,
  kind TEXT NOT NULL,
  target TEXT NOT NULL,
  conversation TEXT NOT NULL DEFAULT '',
  title TEXT NOT NULL,
  fields_json TEXT NOT NULL,
  submit_label TEXT NOT NULL DEFAULT '',
  meta_json TEXT NOT NULL DEFAULT '{}',
  state TEXT NOT NULL DEFAULT 'open',
  expires INTEGER NOT NULL,
  created INTEGER NOT NULL,
  view_id TEXT NOT NULL DEFAULT '',
  stack_id TEXT NOT NULL DEFAULT '',
  depth INTEGER NOT NULL DEFAULT 1,
  view_hash TEXT NOT NULL DEFAULT ''
);
CREATE INDEX forms_expires ON forms(expires);
CREATE INDEX forms_view ON forms(view_id);
CREATE INDEX forms_stack ON forms(stack_id, state);
CREATE UNIQUE INDEX forms_live_view ON forms(view_id)
  WHERE view_id <> '' AND state IN ('open', 'submitted');

CREATE TABLE bot_shortcuts (
  workspace TEXT NOT NULL,
  bot TEXT NOT NULL,
  id TEXT NOT NULL,
  kind TEXT NOT NULL,
  name TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  created INTEGER NOT NULL,
  PRIMARY KEY (bot, id)
);
CREATE INDEX bot_shortcuts_ws ON bot_shortcuts(workspace, created);

CREATE TABLE bot_homes (
  bot TEXT NOT NULL,
  user TEXT NOT NULL,
  content_json TEXT NOT NULL,
  updated INTEGER NOT NULL,
  PRIMARY KEY (bot, user)
);

CREATE TABLE integration_clients (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  name TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  redirect_uris TEXT NOT NULL,
  scopes TEXT NOT NULL,
  secret_hash TEXT NOT NULL,
  created_by TEXT NOT NULL,
  created INTEGER NOT NULL,
  user_scopes TEXT NOT NULL DEFAULT '',
  approved INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX integration_clients_ws ON integration_clients(workspace, created);

CREATE TABLE integrations (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  client TEXT NOT NULL,
  bot TEXT NOT NULL,
  scopes TEXT NOT NULL,
  installed_by TEXT NOT NULL,
  created INTEGER NOT NULL
);
CREATE UNIQUE INDEX integrations_client ON integrations(client, workspace);

CREATE TABLE auth_state (
  kind TEXT NOT NULL,
  id TEXT NOT NULL,
  value TEXT NOT NULL,
  expires INTEGER NOT NULL,
  PRIMARY KEY (kind, id)
);
CREATE INDEX auth_state_expires ON auth_state(expires);

CREATE TABLE auth_throttle (
  id TEXT PRIMARY KEY,
  fails INTEGER NOT NULL,
  locked_until INTEGER NOT NULL,
  last_at INTEGER NOT NULL,
  provisional INTEGER NOT NULL,
  prov_at INTEGER NOT NULL
);
CREATE INDEX auth_throttle_last ON auth_throttle(last_at);

CREATE TABLE list_row_comments (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  id TEXT NOT NULL UNIQUE,
  list TEXT NOT NULL,
  row_id TEXT NOT NULL,
  author TEXT NOT NULL,
  text TEXT NOT NULL,
  created INTEGER NOT NULL,
  edited INTEGER,
  content_json TEXT
);
CREATE INDEX list_row_comments_row ON list_row_comments(row_id, seq);
CREATE INDEX list_row_comments_list ON list_row_comments(list);

CREATE TABLE email_addresses (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  conversation TEXT NOT NULL,
  created_by TEXT NOT NULL,
  secret_hash TEXT NOT NULL UNIQUE,
  allow_bulk INTEGER NOT NULL DEFAULT 0,
  disabled INTEGER NOT NULL DEFAULT 0,
  revoked INTEGER NOT NULL DEFAULT 0,
  created INTEGER NOT NULL,
  last_used INTEGER
);
CREATE UNIQUE INDEX email_addresses_live ON email_addresses(conversation, created_by) WHERE revoked = 0;
CREATE INDEX email_addresses_workspace ON email_addresses(workspace, created_by);

CREATE TABLE email_post_seen (
  address TEXT NOT NULL,
  message_id TEXT NOT NULL,
  seen INTEGER NOT NULL,
  PRIMARY KEY (address, message_id)
);

CREATE TABLE conversation_posters (
  conversation TEXT NOT NULL,
  kind TEXT NOT NULL,
  subject TEXT NOT NULL,
  PRIMARY KEY (conversation, kind, subject)
);

CREATE TABLE user_group_channels (
  "group" TEXT NOT NULL,
  conversation TEXT NOT NULL,
  PRIMARY KEY ("group", conversation)
);
CREATE INDEX user_group_channels_conversation ON user_group_channels(conversation);

CREATE TABLE dnd_vips (
  user TEXT NOT NULL,
  vip TEXT NOT NULL,
  PRIMARY KEY (user, vip)
);

CREATE TABLE notified_anyway (
  conversation TEXT NOT NULL,
  ts INTEGER NOT NULL,
  PRIMARY KEY (conversation, ts)
);

CREATE TABLE user_security (
  user TEXT PRIMARY KEY,
  force_reset INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE integration_requests (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  requester TEXT NOT NULL,
  client TEXT NOT NULL,
  scopes TEXT NOT NULL,
  reason TEXT NOT NULL DEFAULT '',
  state TEXT NOT NULL DEFAULT 'pending',
  created INTEGER NOT NULL,
  decided_by TEXT,
  decided_at INTEGER,
  note TEXT,
  installation TEXT
);
CREATE INDEX integration_requests_workspace ON integration_requests(workspace, state, created);
CREATE INDEX integration_requests_requester ON integration_requests(requester, created);

CREATE TABLE document_mentions (
  document TEXT NOT NULL,
  source TEXT NOT NULL,
  user TEXT NOT NULL,
  PRIMARY KEY (document, source, user)
);

CREATE TABLE link_domains (
  workspace TEXT NOT NULL,
  bot TEXT NOT NULL,
  domain TEXT NOT NULL,
  state TEXT NOT NULL,
  created INTEGER NOT NULL,
  PRIMARY KEY (workspace, bot, domain)
);
CREATE INDEX link_domains_bot ON link_domains(bot);

CREATE TABLE notify_anyway_windows (
  sender TEXT NOT NULL,
  recipient TEXT NOT NULL,
  window_end INTEGER NOT NULL,
  PRIMARY KEY (sender, recipient)
);

CREATE TABLE file_text (
  file TEXT PRIMARY KEY,
  state TEXT NOT NULL,
  body TEXT NOT NULL DEFAULT '',
  excerpt TEXT,
  pages INTEGER,
  indexed INTEGER NOT NULL,
  tries INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE file_previews (
  file TEXT PRIMARY KEY,
  blob_key TEXT NOT NULL,
  mime TEXT NOT NULL,
  width INTEGER NOT NULL,
  height INTEGER NOT NULL,
  size INTEGER NOT NULL
);
CREATE INDEX file_previews_blob ON file_previews(blob_key);

CREATE TABLE user_prefs (
  user TEXT PRIMARY KEY,
  doc_json TEXT NOT NULL,
  updated INTEGER NOT NULL
);

CREATE TABLE sign_in_records (
  id TEXT PRIMARY KEY,
  user TEXT NOT NULL,
  at INTEGER NOT NULL,
  address TEXT NOT NULL DEFAULT '',
  device TEXT NOT NULL DEFAULT '',
  method TEXT NOT NULL DEFAULT ''
);
CREATE INDEX sign_in_records_user ON sign_in_records(user, at);
CREATE INDEX sign_in_records_at ON sign_in_records(at);

CREATE TABLE integration_log (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  at INTEGER NOT NULL,
  actor TEXT NOT NULL,
  kind TEXT NOT NULL,
  target_kind TEXT NOT NULL,
  target_id TEXT NOT NULL,
  target_name TEXT NOT NULL DEFAULT ''
);
CREATE INDEX integration_log_ws ON integration_log(workspace, at);

CREATE TABLE app_grants (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  client TEXT NOT NULL,
  user TEXT NOT NULL,
  scopes TEXT NOT NULL,
  token_hash TEXT NOT NULL UNIQUE,
  created INTEGER NOT NULL,
  last_used INTEGER,
  revoked INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX app_grants_user ON app_grants(user);
CREATE INDEX app_grants_ws ON app_grants(workspace, client);

CREATE TABLE wf_channels (
  owner TEXT NOT NULL,
  at INTEGER NOT NULL
);
CREATE INDEX wf_channels_owner ON wf_channels(owner, at);

CREATE TABLE user_field_values (
  workspace TEXT NOT NULL,
  user TEXT NOT NULL,
  field TEXT NOT NULL,
  value TEXT NOT NULL,
  folded TEXT NOT NULL,
  PRIMARY KEY (workspace, user, field)
);

CREATE TABLE deleted_memberships (
  workspace TEXT NOT NULL,
  user TEXT NOT NULL,
  role TEXT NOT NULL,
  joined INTEGER NOT NULL,
  expires INTEGER,
  guest_kind TEXT NOT NULL DEFAULT 'multi',
  guest_conv TEXT,
  PRIMARY KEY (workspace, user)
);

CREATE TABLE device_activity (
  device TEXT PRIMARY KEY,
  user TEXT NOT NULL,
  active INTEGER NOT NULL
);
CREATE INDEX device_activity_user ON device_activity(user);

CREATE TABLE list_row_follows (
  workspace TEXT NOT NULL,
  list TEXT NOT NULL,
  row_id TEXT NOT NULL,
  user TEXT NOT NULL,
  created INTEGER NOT NULL,
  PRIMARY KEY (row_id, user)
);
CREATE INDEX list_row_follows_user ON list_row_follows(user, workspace);
CREATE INDEX list_row_follows_list ON list_row_follows(list);

CREATE TABLE workflow_app_steps (
  workspace TEXT NOT NULL,
  bot TEXT NOT NULL,
  name TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  inputs_json TEXT NOT NULL,
  outputs_json TEXT NOT NULL,
  created INTEGER NOT NULL,
  PRIMARY KEY (workspace, bot, name)
);

CREATE TABLE workflow_waits (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  run TEXT NOT NULL,
  step_index INTEGER NOT NULL,
  kind TEXT NOT NULL,
  bot TEXT,
  conversation TEXT,
  ts INTEGER,
  actions_json TEXT,
  state TEXT NOT NULL DEFAULT 'waiting',
  deadline INTEGER NOT NULL,
  created INTEGER NOT NULL
);
CREATE INDEX workflow_waits_run ON workflow_waits(run);
CREATE INDEX workflow_waits_message ON workflow_waits(conversation, ts);
CREATE INDEX workflow_waits_bot ON workflow_waits(bot);

CREATE TABLE export_schedules (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  creator TEXT NOT NULL,
  frequency TEXT NOT NULL,
  no_files INTEGER NOT NULL DEFAULT 0,
  keep INTEGER NOT NULL,
  next_run INTEGER NOT NULL,
  created INTEGER NOT NULL
);
CREATE INDEX export_schedules_workspace ON export_schedules(workspace);

CREATE TABLE document_editors (
  document TEXT NOT NULL,
  user TEXT NOT NULL,
  PRIMARY KEY (document, user)
);

CREATE TABLE list_card_order (
  list TEXT NOT NULL,
  view_id TEXT NOT NULL,
  group_key TEXT NOT NULL,
  row_id TEXT NOT NULL,
  pos INTEGER NOT NULL,
  PRIMARY KEY (list, view_id, row_id)
);
CREATE INDEX list_card_order_row ON list_card_order(row_id);

CREATE TABLE list_imports (
  id TEXT PRIMARY KEY,
  workspace TEXT NOT NULL,
  creator TEXT NOT NULL,
  state TEXT NOT NULL,
  spec_json TEXT NOT NULL,
  list TEXT,
  row_count INTEGER NOT NULL DEFAULT 0,
  error TEXT,
  created INTEGER NOT NULL,
  finished INTEGER
);
CREATE INDEX list_imports_workspace ON list_imports(workspace);

CREATE TABLE call_guest_links (
  id TEXT PRIMARY KEY,
  call TEXT NOT NULL,
  code_hash TEXT NOT NULL UNIQUE,
  creator TEXT NOT NULL,
  created INTEGER NOT NULL,
  expires INTEGER NOT NULL,
  uses INTEGER NOT NULL DEFAULT 0,
  max_uses INTEGER NOT NULL,
  revoked INTEGER NOT NULL DEFAULT 0,
  lobby INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX call_guest_links_call ON call_guest_links(call);

CREATE TABLE call_guests (
  id TEXT PRIMARY KEY,
  call TEXT NOT NULL,
  link TEXT NOT NULL,
  display_name TEXT NOT NULL,
  secret_hash TEXT NOT NULL UNIQUE,
  state TEXT NOT NULL,
  admitted_by TEXT,
  created INTEGER NOT NULL,
  hand INTEGER NOT NULL DEFAULT 0,
  hand_ts INTEGER NOT NULL DEFAULT 0,
  flags_at INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX call_guests_call ON call_guests(call, state);

CREATE TABLE call_roles (
  call TEXT NOT NULL,
  user TEXT NOT NULL,
  role TEXT NOT NULL,
  PRIMARY KEY (call, user)
);

CREATE TABLE call_questions (
  id TEXT PRIMARY KEY,
  call TEXT NOT NULL,
  author TEXT NOT NULL,
  anonymous INTEGER NOT NULL DEFAULT 0,
  text TEXT NOT NULL,
  ts INTEGER NOT NULL,
  state TEXT NOT NULL DEFAULT 'open'
);
CREATE INDEX call_questions_call ON call_questions(call, ts);

CREATE TABLE call_question_votes (
  call TEXT NOT NULL,
  question TEXT NOT NULL,
  user TEXT NOT NULL,
  PRIMARY KEY (question, user)
);
CREATE INDEX call_question_votes_call ON call_question_votes(call);

CREATE TRIGGER search_msg_insert AFTER INSERT ON messages
WHEN NEW.deleted = 0 AND NEW.kind IN ('user', 'webhook') AND NEW.text <> ''
BEGIN
  INSERT INTO search_docs (kind, conversation, ts) VALUES ('m', NEW.conversation, NEW.ts);
  INSERT INTO search_fts (rowid, body)
    VALUES (last_insert_rowid(), replace(replace(NEW.text, char(2), ' '), char(3), ' '));
END;

CREATE TRIGGER search_msg_update AFTER UPDATE OF text, deleted ON messages
BEGIN
  DELETE FROM search_fts WHERE rowid IN
    (SELECT id FROM search_docs WHERE kind = 'm' AND conversation = OLD.conversation AND ts = OLD.ts);
  DELETE FROM search_docs WHERE kind = 'm' AND conversation = OLD.conversation AND ts = OLD.ts;
  INSERT INTO search_docs (kind, conversation, ts)
    SELECT 'm', NEW.conversation, NEW.ts
    WHERE NEW.deleted = 0 AND NEW.kind IN ('user', 'webhook') AND NEW.text <> '';
  INSERT INTO search_fts (rowid, body)
    SELECT last_insert_rowid(), replace(replace(NEW.text, char(2), ' '), char(3), ' ')
    WHERE NEW.deleted = 0 AND NEW.kind IN ('user', 'webhook') AND NEW.text <> '';
END;

CREATE TRIGGER search_msg_delete AFTER DELETE ON messages
BEGIN
  DELETE FROM search_fts WHERE rowid IN
    (SELECT id FROM search_docs WHERE kind = 'm' AND conversation = OLD.conversation AND ts = OLD.ts);
  DELETE FROM search_docs WHERE kind = 'm' AND conversation = OLD.conversation AND ts = OLD.ts;
END;

CREATE TRIGGER search_file_deleted AFTER UPDATE OF deleted ON files
WHEN NEW.deleted = 1
BEGIN
  DELETE FROM search_fts WHERE rowid IN
    (SELECT id FROM search_docs WHERE kind = 'f' AND file = NEW.id);
  DELETE FROM search_docs WHERE kind = 'f' AND file = NEW.id;
END;

CREATE TRIGGER search_file_attach AFTER INSERT ON message_files
WHEN NOT EXISTS (SELECT 1 FROM search_docs WHERE kind = 'f' AND file = NEW.file)
BEGIN
  INSERT INTO search_docs (kind, conversation, ts, file)
    SELECT 'f', '', 0, NEW.file FROM files WHERE id = NEW.file AND deleted = 0;
  INSERT INTO search_fts (rowid, body)
    SELECT last_insert_rowid(),
           replace(replace(name || ' ' || COALESCE(title, '') || ' ' ||
             COALESCE((SELECT transcript FROM file_clips WHERE file = files.id), '') || ' ' ||
             COALESCE((SELECT body FROM file_text WHERE file = files.id), ''), char(2), ' '), char(3), ' ')
    FROM files WHERE id = NEW.file AND deleted = 0;
END;

CREATE TRIGGER search_file_detach AFTER DELETE ON message_files
WHEN NOT EXISTS (SELECT 1 FROM message_files WHERE file = OLD.file)
BEGIN
  DELETE FROM search_fts WHERE rowid IN
    (SELECT id FROM search_docs WHERE kind = 'f' AND file = OLD.file);
  DELETE FROM search_docs WHERE kind = 'f' AND file = OLD.file;
END;
