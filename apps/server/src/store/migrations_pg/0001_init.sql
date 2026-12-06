-- min_binary: 1
-- The initial schema, PostgreSQL twin of migrations/0001_init.sql (server
-- design spec section 6). Ids are TEXT, times are BIGINT microseconds since
-- the Unix epoch, booleans are 0/1 integers as in SQLite, `rowid` is an
-- identity column where the store code uses it, and full-text search is
-- `tsvector` columns with GIN indexes kept by the trigger functions below.
-- Later schema changes are new numbered files after this one; never edit a
-- migration that has shipped. tests/schema_dump.rs pins the result.

CREATE FUNCTION search_fold(t text)
 RETURNS text
 LANGUAGE sql
 IMMUTABLE
AS $function$
  SELECT regexp_replace(
    translate(lower(t), 'áàâäãåāăąçćčďéèêëēėęěíìîïīįłñńňóòôöõøōőřśšťúùûüūůűųýÿźżž', 'aaaaaaaaacccdeeeeeeeeiiiiiilnnnoooooooorsstuuuuuuuuyyzzz'),
    '[\x01-\x2F\x3A-\x40\x5B-\x60\x7B-\x7F]+', ' ', 'g')
$function$;

CREATE FUNCTION search_clean(t text)
 RETURNS text
 LANGUAGE sql
 IMMUTABLE
AS $function$
  SELECT replace(replace(t, chr(2), ' '), chr(3), ' ')
$function$;

CREATE FUNCTION search_msg_index()
 RETURNS trigger
 LANGUAGE plpgsql
AS $function$
DECLARE new_id BIGINT;
BEGIN
  IF TG_OP IN ('UPDATE', 'DELETE') THEN
    DELETE FROM search_fts WHERE rowid IN
      (SELECT id FROM search_docs WHERE kind = 'm' AND conversation = OLD.conversation AND ts = OLD.ts);
    DELETE FROM search_docs WHERE kind = 'm' AND conversation = OLD.conversation AND ts = OLD.ts;
  END IF;
  IF TG_OP IN ('INSERT', 'UPDATE') AND NEW.deleted = 0
     AND NEW.kind IN ('user', 'webhook') AND NEW.text <> '' THEN
    INSERT INTO search_docs (kind, conversation, ts) VALUES ('m', NEW.conversation, NEW.ts)
      RETURNING id INTO new_id;
    INSERT INTO search_fts (rowid, body) VALUES (new_id, search_clean(NEW.text));
  END IF;
  RETURN NULL;
END $function$;

CREATE FUNCTION search_file_attach()
 RETURNS trigger
 LANGUAGE plpgsql
AS $function$
DECLARE new_id BIGINT; fname TEXT;
BEGIN
  PERFORM 1 FROM files WHERE id = NEW.file FOR UPDATE;
  SELECT name || ' ' || COALESCE(title, '') || ' ' ||
         COALESCE((SELECT transcript FROM file_clips WHERE file = files.id), '') || ' ' ||
         COALESCE((SELECT body FROM file_text WHERE file = files.id), '')
    INTO fname FROM files WHERE id = NEW.file AND deleted = 0;
  IF fname IS NOT NULL THEN
    -- Two messages attaching the same file at once: one document.
    INSERT INTO search_docs (kind, conversation, ts, file) VALUES ('f', '', 0, NEW.file)
      ON CONFLICT (kind, conversation, ts, file) DO NOTHING
      RETURNING id INTO new_id;
    IF new_id IS NOT NULL THEN
      INSERT INTO search_fts (rowid, body) VALUES (new_id, search_clean(fname));
    END IF;
  END IF;
  RETURN NULL;
END $function$;

CREATE FUNCTION search_file_detach()
 RETURNS trigger
 LANGUAGE plpgsql
AS $function$
BEGIN
  PERFORM 1 FROM files WHERE id = OLD.file FOR UPDATE;
  IF NOT EXISTS (SELECT 1 FROM message_files WHERE file = OLD.file) THEN
    DELETE FROM search_fts WHERE rowid IN
      (SELECT id FROM search_docs WHERE kind = 'f' AND file = OLD.file);
    DELETE FROM search_docs WHERE kind = 'f' AND file = OLD.file;
  END IF;
  RETURN NULL;
END $function$;

CREATE FUNCTION search_file_deleted()
 RETURNS trigger
 LANGUAGE plpgsql
AS $function$
BEGIN
  DELETE FROM search_fts WHERE rowid IN
    (SELECT id FROM search_docs WHERE kind = 'f' AND file = NEW.id);
  DELETE FROM search_docs WHERE kind = 'f' AND file = NEW.id;
  RETURN NULL;
END $function$;

CREATE TABLE org (
  id text NOT NULL,
  name text NOT NULL,
  icon_file text,
  created bigint NOT NULL,
  settings_json text DEFAULT '{}'::text NOT NULL,
  CONSTRAINT org_pkey PRIMARY KEY (id)
);

CREATE TABLE workspaces (
  id text NOT NULL,
  name text NOT NULL,
  icon_file text,
  created bigint NOT NULL,
  archived bigint DEFAULT 0 NOT NULL,
  head_seq bigint DEFAULT 0 NOT NULL,
  settings_json text DEFAULT '{}'::text NOT NULL,
  retention_days bigint,
  primary_owner text,
  retention_public_days bigint,
  retention_private_days bigint,
  retention_direct_days bigint,
  retention_files_days bigint,
  deleted_at bigint,
  deleted_by text,
  CONSTRAINT workspaces_pkey PRIMARY KEY (id)
);

CREATE TABLE users (
  id text NOT NULL,
  handle text NOT NULL,
  email text,
  display_name text DEFAULT ''::text NOT NULL,
  real_name text,
  avatar_file text,
  title text,
  pronouns text,
  tz text,
  locale text,
  is_bot bigint DEFAULT 0 NOT NULL,
  org_role text DEFAULT 'member'::text NOT NULL,
  deactivated bigint DEFAULT 0 NOT NULL,
  created bigint NOT NULL,
  fields_json text DEFAULT '{}'::text NOT NULL,
  presence_setting text DEFAULT 'auto'::text NOT NULL,
  phone text,
  pending_email text,
  fields_text text DEFAULT ''::text NOT NULL,
  pronunciation text,
  CONSTRAINT users_pkey PRIMARY KEY (id),
  CONSTRAINT users_handle_key UNIQUE (handle),
  CONSTRAINT users_email_key UNIQUE (email)
);

CREATE TABLE credentials (
  "user" text NOT NULL,
  kind text NOT NULL,
  data text NOT NULL,
  created bigint NOT NULL,
  rowid bigint NOT NULL GENERATED ALWAYS AS IDENTITY,
  CONSTRAINT credentials_user_fkey FOREIGN KEY ("user") REFERENCES users(id)
);
CREATE INDEX credentials_user ON credentials USING btree ("user", kind);
CREATE UNIQUE INDEX credentials_rowid ON credentials USING btree (rowid);

CREATE TABLE devices (
  id text NOT NULL,
  "user" text NOT NULL,
  name text DEFAULT ''::text NOT NULL,
  kind text DEFAULT ''::text NOT NULL,
  created bigint NOT NULL,
  last_seen bigint,
  revoked bigint DEFAULT 0 NOT NULL,
  call_identity text,
  CONSTRAINT devices_pkey PRIMARY KEY (id),
  CONSTRAINT devices_user_fkey FOREIGN KEY ("user") REFERENCES users(id)
);
CREATE INDEX devices_user ON devices USING btree ("user");

CREATE TABLE tokens (
  hash text NOT NULL,
  device text NOT NULL,
  kind text NOT NULL,
  scope text DEFAULT ''::text NOT NULL,
  expires bigint,
  rotated_from text,
  used bigint DEFAULT 0 NOT NULL,
  created bigint DEFAULT 0 NOT NULL,
  CONSTRAINT tokens_pkey PRIMARY KEY (hash),
  CONSTRAINT tokens_device_fkey FOREIGN KEY (device) REFERENCES devices(id)
);
CREATE INDEX tokens_device ON tokens USING btree (device);
CREATE INDEX tokens_expires ON tokens USING btree (expires);

CREATE TABLE oauth_codes (
  hash text NOT NULL,
  "user" text NOT NULL,
  challenge text NOT NULL,
  redirect text NOT NULL,
  expires bigint NOT NULL,
  client text DEFAULT ''::text NOT NULL,
  scope text DEFAULT ''::text NOT NULL,
  used bigint DEFAULT 0 NOT NULL,
  device text,
  created bigint DEFAULT 0 NOT NULL,
  method text DEFAULT ''::text NOT NULL,
  user_scopes text DEFAULT ''::text NOT NULL,
  CONSTRAINT oauth_codes_pkey PRIMARY KEY (hash),
  CONSTRAINT oauth_codes_user_fkey FOREIGN KEY ("user") REFERENCES users(id)
);
CREATE INDEX oauth_codes_expires ON oauth_codes USING btree (expires);

CREATE TABLE memberships (
  workspace text NOT NULL,
  "user" text NOT NULL,
  role text DEFAULT 'member'::text NOT NULL,
  joined bigint NOT NULL,
  expires bigint,
  guest_kind text DEFAULT 'multi'::text NOT NULL,
  guest_conv text,
  CONSTRAINT memberships_pkey PRIMARY KEY (workspace, "user"),
  CONSTRAINT memberships_workspace_fkey FOREIGN KEY (workspace) REFERENCES workspaces(id),
  CONSTRAINT memberships_user_fkey FOREIGN KEY ("user") REFERENCES users(id)
);
CREATE INDEX memberships_user ON memberships USING btree ("user");
CREATE INDEX memberships_workspace ON memberships USING btree (workspace, "user");

CREATE TABLE groups (
  id text NOT NULL,
  workspace text NOT NULL,
  name text NOT NULL,
  "position" bigint DEFAULT 0 NOT NULL,
  CONSTRAINT groups_pkey PRIMARY KEY (id),
  CONSTRAINT groups_workspace_fkey FOREIGN KEY (workspace) REFERENCES workspaces(id)
);
CREATE INDEX groups_workspace ON groups USING btree (workspace);

CREATE TABLE conversations (
  id text NOT NULL,
  workspace text NOT NULL,
  kind text NOT NULL,
  name text,
  topic text DEFAULT ''::text NOT NULL,
  purpose text DEFAULT ''::text NOT NULL,
  group_id text,
  created bigint NOT NULL,
  creator text,
  archived bigint DEFAULT 0 NOT NULL,
  last_ts bigint DEFAULT 0 NOT NULL,
  direct_key text,
  is_general bigint DEFAULT 0 NOT NULL,
  posting text DEFAULT 'everyone'::text NOT NULL,
  is_default bigint DEFAULT 0 NOT NULL,
  retention_days bigint,
  thread_replies bigint DEFAULT 0 NOT NULL,
  calls_allowed bigint DEFAULT 1 NOT NULL,
  broadcast text DEFAULT 'everyone'::text NOT NULL,
  CONSTRAINT conversations_pkey PRIMARY KEY (id),
  CONSTRAINT conversations_direct_key_key UNIQUE (direct_key),
  CONSTRAINT conversations_workspace_fkey FOREIGN KEY (workspace) REFERENCES workspaces(id),
  CONSTRAINT conversations_group_id_fkey FOREIGN KEY (group_id) REFERENCES groups(id),
  CONSTRAINT conversations_creator_fkey FOREIGN KEY (creator) REFERENCES users(id)
);
CREATE INDEX conversations_workspace ON conversations USING btree (workspace, kind);
CREATE UNIQUE INDEX conversations_name ON conversations USING btree (workspace, lower(name)) WHERE ((kind = ANY (ARRAY['channel'::text, 'private'::text])) AND (name IS NOT NULL));
CREATE UNIQUE INDEX conversations_general ON conversations USING btree (workspace) WHERE (is_general = 1);

CREATE TABLE conversation_members (
  conversation text NOT NULL,
  "user" text NOT NULL,
  joined bigint NOT NULL,
  last_read bigint DEFAULT 0 NOT NULL,
  mentions bigint DEFAULT 0 NOT NULL,
  is_open bigint DEFAULT 1 NOT NULL,
  is_muted bigint DEFAULT 0 NOT NULL,
  notify_level text DEFAULT 'default'::text NOT NULL,
  role text DEFAULT 'member'::text NOT NULL,
  ignore_broadcasts bigint DEFAULT 0 NOT NULL,
  push_level text DEFAULT 'default'::text NOT NULL,
  CONSTRAINT conversation_members_pkey PRIMARY KEY (conversation, "user"),
  CONSTRAINT conversation_members_conversation_fkey FOREIGN KEY (conversation) REFERENCES conversations(id),
  CONSTRAINT conversation_members_user_fkey FOREIGN KEY ("user") REFERENCES users(id)
);
CREATE INDEX conversation_members_user ON conversation_members USING btree ("user");

CREATE TABLE messages (
  conversation text NOT NULL,
  ts bigint NOT NULL,
  uuid text NOT NULL,
  author text,
  kind text DEFAULT '"user"'::text NOT NULL,
  content_json text,
  text text DEFAULT ''::text NOT NULL,
  thread_root bigint,
  broadcast bigint DEFAULT 0 NOT NULL,
  edited bigint,
  deleted bigint DEFAULT 0 NOT NULL,
  client_msg_id text,
  reply_count bigint DEFAULT 0 NOT NULL,
  latest_reply bigint,
  webhook text,
  fwd_conversation text,
  fwd_ts bigint,
  announced text,
  override_name text,
  override_icon text,
  metadata text,
  CONSTRAINT messages_pkey PRIMARY KEY (conversation, ts),
  CONSTRAINT messages_uuid_key UNIQUE (uuid),
  CONSTRAINT messages_conversation_fkey FOREIGN KEY (conversation) REFERENCES conversations(id),
  CONSTRAINT messages_author_fkey FOREIGN KEY (author) REFERENCES users(id)
);
CREATE INDEX messages_thread ON messages USING btree (conversation, thread_root, ts);

CREATE TABLE message_mentions (
  conversation text NOT NULL,
  ts bigint NOT NULL,
  "user" text NOT NULL,
  CONSTRAINT message_mentions_pkey PRIMARY KEY (conversation, ts, "user")
);
CREATE INDEX message_mentions_user ON message_mentions USING btree ("user");
CREATE INDEX message_mentions_user_conv ON message_mentions USING btree ("user", conversation, ts);

CREATE TABLE reactions (
  conversation text NOT NULL,
  ts bigint NOT NULL,
  emoji text NOT NULL,
  "user" text NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT reactions_pkey PRIMARY KEY (conversation, ts, emoji, "user")
);

CREATE TABLE thread_followers (
  conversation text NOT NULL,
  root_ts bigint NOT NULL,
  "user" text NOT NULL,
  last_read bigint DEFAULT 0 NOT NULL,
  following bigint DEFAULT 1 NOT NULL,
  CONSTRAINT thread_followers_pkey PRIMARY KEY (conversation, root_ts, "user")
);
CREATE INDEX thread_followers_user ON thread_followers USING btree ("user");

CREATE TABLE files (
  id text NOT NULL,
  uploader text,
  name text NOT NULL,
  title text,
  mime text DEFAULT 'application/octet-stream'::text NOT NULL,
  size bigint DEFAULT 0 NOT NULL,
  kind text DEFAULT 'file'::text NOT NULL,
  blob_key text,
  sha256 text,
  width bigint,
  height bigint,
  duration_ms bigint,
  state text DEFAULT 'pending'::text NOT NULL,
  created bigint NOT NULL,
  deleted bigint DEFAULT 0 NOT NULL,
  workspace text,
  preview text,
  idem_key text,
  idem_hash text,
  CONSTRAINT files_pkey PRIMARY KEY (id),
  CONSTRAINT files_uploader_fkey FOREIGN KEY (uploader) REFERENCES users(id)
);
CREATE UNIQUE INDEX files_idem ON files USING btree (uploader, idem_key) WHERE (idem_key IS NOT NULL);
CREATE INDEX files_state ON files USING btree (state, created);
CREATE INDEX files_sha ON files USING btree (sha256) WHERE (sha256 IS NOT NULL);
CREATE INDEX files_workspace ON files USING btree (workspace);

CREATE TABLE message_files (
  conversation text NOT NULL,
  ts bigint NOT NULL,
  file text NOT NULL,
  "position" bigint DEFAULT 0 NOT NULL,
  CONSTRAINT message_files_pkey PRIMARY KEY (conversation, ts, file),
  CONSTRAINT message_files_file_fkey FOREIGN KEY (file) REFERENCES files(id)
);
CREATE INDEX message_files_file ON message_files USING btree (file);

CREATE TABLE pins (
  conversation text NOT NULL,
  ts bigint NOT NULL,
  pinned_by text NOT NULL,
  pinned_at bigint NOT NULL,
  CONSTRAINT pins_pkey PRIMARY KEY (conversation, ts)
);
CREATE INDEX pins_listing ON pins USING btree (conversation, pinned_at DESC, ts DESC);

CREATE TABLE bookmarks (
  id text NOT NULL,
  conversation text NOT NULL,
  title text NOT NULL,
  url text NOT NULL,
  emoji text,
  "position" bigint DEFAULT 0 NOT NULL,
  folder text,
  CONSTRAINT bookmarks_pkey PRIMARY KEY (id),
  CONSTRAINT bookmarks_conversation_fkey FOREIGN KEY (conversation) REFERENCES conversations(id)
);
CREATE INDEX bookmarks_conversation ON bookmarks USING btree (conversation);
CREATE INDEX bookmarks_order ON bookmarks USING btree (conversation, "position");

CREATE TABLE saved (
  "user" text NOT NULL,
  conversation text NOT NULL,
  ts bigint NOT NULL,
  saved_at bigint NOT NULL,
  due bigint,
  state text DEFAULT 'open'::text NOT NULL,
  CONSTRAINT saved_pkey PRIMARY KEY ("user", conversation, ts)
);
CREATE INDEX saved_listing ON saved USING btree ("user", saved_at DESC, conversation, ts);

CREATE TABLE scheduled (
  id text NOT NULL,
  "user" text NOT NULL,
  conversation text NOT NULL,
  thread_root bigint,
  content_json text NOT NULL,
  post_at bigint NOT NULL,
  workspace text DEFAULT ''::text NOT NULL,
  text text DEFAULT ''::text NOT NULL,
  broadcast bigint DEFAULT 0 NOT NULL,
  files_json text DEFAULT '[]'::text NOT NULL,
  failure text,
  created bigint DEFAULT 0 NOT NULL,
  CONSTRAINT scheduled_pkey PRIMARY KEY (id)
);
CREATE INDEX scheduled_due ON scheduled USING btree (post_at);
CREATE INDEX scheduled_user ON scheduled USING btree ("user", post_at);

CREATE TABLE reminders (
  id text NOT NULL,
  creator text NOT NULL,
  "user" text NOT NULL,
  text text NOT NULL,
  at bigint NOT NULL,
  recurrence text,
  complete bigint DEFAULT 0 NOT NULL,
  conversation text,
  ts bigint,
  workspace text DEFAULT ''::text NOT NULL,
  fired_at bigint,
  target_conversation text,
  CONSTRAINT reminders_pkey PRIMARY KEY (id)
);
CREATE INDEX reminders_due ON reminders USING btree (at) WHERE (complete = 0);
CREATE INDEX reminders_user ON reminders USING btree ("user", at);
CREATE INDEX reminders_creator ON reminders USING btree (creator);

CREATE TABLE emoji (
  workspace text NOT NULL,
  name text NOT NULL,
  file text,
  alias_for text,
  creator text,
  created bigint DEFAULT 0 NOT NULL,
  CONSTRAINT emoji_pkey PRIMARY KEY (workspace, name),
  CONSTRAINT emoji_workspace_fkey FOREIGN KEY (workspace) REFERENCES workspaces(id)
);
CREATE INDEX emoji_file ON emoji USING btree (file) WHERE (file IS NOT NULL);

CREATE TABLE user_groups (
  id text NOT NULL,
  workspace text NOT NULL,
  handle text NOT NULL,
  name text NOT NULL,
  description text DEFAULT ''::text NOT NULL,
  disabled bigint DEFAULT 0 NOT NULL,
  CONSTRAINT user_groups_pkey PRIMARY KEY (id),
  CONSTRAINT user_groups_workspace_handle_key UNIQUE (workspace, handle),
  CONSTRAINT user_groups_workspace_fkey FOREIGN KEY (workspace) REFERENCES workspaces(id)
);

CREATE TABLE user_group_members (
  "group" text NOT NULL,
  "user" text NOT NULL,
  CONSTRAINT user_group_members_pkey PRIMARY KEY ("group", "user"),
  CONSTRAINT user_group_members_group_fkey FOREIGN KEY ("group") REFERENCES user_groups(id),
  CONSTRAINT user_group_members_user_fkey FOREIGN KEY ("user") REFERENCES users(id)
);

CREATE TABLE status (
  "user" text NOT NULL,
  emoji text DEFAULT ''::text NOT NULL,
  text text DEFAULT ''::text NOT NULL,
  expires bigint,
  CONSTRAINT status_pkey PRIMARY KEY ("user"),
  CONSTRAINT status_user_fkey FOREIGN KEY ("user") REFERENCES users(id)
);
CREATE INDEX status_expires ON status USING btree (expires) WHERE (expires IS NOT NULL);

CREATE TABLE dnd (
  "user" text NOT NULL,
  snooze_until bigint,
  schedule_json text,
  allow_notify_anyway bigint DEFAULT 1 NOT NULL,
  snooze_started bigint,
  CONSTRAINT dnd_pkey PRIMARY KEY ("user"),
  CONSTRAINT dnd_user_fkey FOREIGN KEY ("user") REFERENCES users(id)
);

CREATE TABLE invites (
  id text NOT NULL,
  workspace text NOT NULL,
  email text,
  role text DEFAULT 'member'::text NOT NULL,
  token_hash text NOT NULL,
  expires bigint NOT NULL,
  used_by text,
  max_uses bigint DEFAULT 1 NOT NULL,
  uses bigint DEFAULT 0 NOT NULL,
  revoked bigint DEFAULT 0 NOT NULL,
  created_by text,
  created bigint DEFAULT 0 NOT NULL,
  conversations_json text DEFAULT '[]'::text NOT NULL,
  guest_kind text DEFAULT 'multi'::text NOT NULL,
  resent bigint DEFAULT 0 NOT NULL,
  lifetime bigint,
  message text,
  guest_expires bigint,
  CONSTRAINT invites_pkey PRIMARY KEY (id),
  CONSTRAINT invites_token_hash_key UNIQUE (token_hash),
  CONSTRAINT invites_workspace_fkey FOREIGN KEY (workspace) REFERENCES workspaces(id)
);

CREATE TABLE webhooks (
  id text NOT NULL,
  conversation text NOT NULL,
  name text NOT NULL,
  secret_hash text NOT NULL,
  can_broadcast bigint DEFAULT 0 NOT NULL,
  created_by text,
  created bigint DEFAULT 0 NOT NULL,
  avatar_file text,
  last_used bigint,
  revoked bigint DEFAULT 0 NOT NULL,
  CONSTRAINT webhooks_pkey PRIMARY KEY (id),
  CONSTRAINT webhooks_conversation_fkey FOREIGN KEY (conversation) REFERENCES conversations(id)
);

CREATE TABLE events (
  workspace text NOT NULL,
  seq bigint NOT NULL,
  conversation text,
  audience text NOT NULL,
  type text NOT NULL,
  payload_json text NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT events_pkey PRIMARY KEY (workspace, seq),
  CONSTRAINT events_workspace_fkey FOREIGN KEY (workspace) REFERENCES workspaces(id)
);

CREATE TABLE idempotency (
  "user" text NOT NULL,
  key text NOT NULL,
  request_hash text NOT NULL,
  response_json text NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT idempotency_pkey PRIMARY KEY ("user", key)
);
CREATE INDEX idempotency_created ON idempotency USING btree (created);

CREATE TABLE jobs (
  id text NOT NULL,
  kind text NOT NULL,
  due bigint NOT NULL,
  payload_json text DEFAULT '{}'::text NOT NULL,
  lease_owner text,
  lease_until bigint,
  attempts bigint DEFAULT 0 NOT NULL,
  dedupe_key text,
  last_error text,
  held_user text,
  CONSTRAINT jobs_pkey PRIMARY KEY (id)
);
CREATE INDEX jobs_due ON jobs USING btree (due);
CREATE UNIQUE INDEX jobs_dedupe ON jobs USING btree (dedupe_key) WHERE (dedupe_key IS NOT NULL);
CREATE INDEX jobs_held_user ON jobs USING btree (held_user);

CREATE TABLE upload_tokens (
  hash text NOT NULL,
  file text NOT NULL,
  expires bigint NOT NULL,
  CONSTRAINT upload_tokens_pkey PRIMARY KEY (hash)
);
CREATE INDEX upload_tokens_expires ON upload_tokens USING btree (expires);

CREATE TABLE file_thumbs (
  sha256 text NOT NULL,
  width bigint NOT NULL,
  thumb_key text NOT NULL,
  out_w bigint NOT NULL,
  out_h bigint NOT NULL,
  mime text NOT NULL,
  CONSTRAINT file_thumbs_pkey PRIMARY KEY (sha256, width)
);
CREATE INDEX file_thumbs_key ON file_thumbs USING btree (thumb_key);

CREATE TABLE blob_gc (
  key text NOT NULL,
  CONSTRAINT blob_gc_pkey PRIMARY KEY (key)
);

CREATE TABLE file_config (
  id bigint NOT NULL,
  "json" text NOT NULL,
  CONSTRAINT file_config_pkey PRIMARY KEY (id),
  CONSTRAINT file_config_id_check CHECK ((id = 1))
);

CREATE TABLE search_docs (
  id bigserial NOT NULL,
  kind text NOT NULL,
  conversation text NOT NULL,
  ts bigint NOT NULL,
  file text DEFAULT ''::text NOT NULL,
  CONSTRAINT search_docs_pkey PRIMARY KEY (id)
);
CREATE UNIQUE INDEX search_docs_key ON search_docs USING btree (kind, conversation, ts, file);
CREATE INDEX search_docs_file ON search_docs USING btree (file) WHERE (file <> ''::text);

CREATE TABLE search_fts (
  rowid bigint NOT NULL,
  body text NOT NULL,
  tsv tsvector GENERATED ALWAYS AS (to_tsvector('simple'::regconfig, search_fold(body))) STORED,
  CONSTRAINT search_fts_pkey PRIMARY KEY (rowid)
);
CREATE INDEX search_fts_tsv ON search_fts USING gin (tsv);

CREATE TABLE web_sessions (
  id_hash text NOT NULL,
  csrf text NOT NULL,
  "user" text,
  stage text NOT NULL,
  authz_json text,
  extra_json text,
  created bigint NOT NULL,
  expires bigint NOT NULL,
  addr text,
  rowid bigint NOT NULL GENERATED ALWAYS AS IDENTITY,
  CONSTRAINT web_sessions_pkey PRIMARY KEY (id_hash),
  CONSTRAINT web_sessions_user_fkey FOREIGN KEY ("user") REFERENCES users(id)
);
CREATE INDEX web_sessions_expires ON web_sessions USING btree (expires);
CREATE INDEX web_sessions_user ON web_sessions USING btree ("user");
CREATE INDEX web_sessions_addr ON web_sessions USING btree (addr) WHERE (addr IS NOT NULL);

CREATE TABLE auth_tokens (
  hash text NOT NULL,
  kind text NOT NULL,
  "user" text,
  payload text DEFAULT ''::text NOT NULL,
  expires bigint NOT NULL,
  rowid bigint NOT NULL GENERATED ALWAYS AS IDENTITY,
  CONSTRAINT auth_tokens_pkey PRIMARY KEY (hash)
);
CREATE INDEX auth_tokens_expires ON auth_tokens USING btree (expires);

CREATE TABLE auth_settings (
  key text NOT NULL,
  value text NOT NULL,
  CONSTRAINT auth_settings_pkey PRIMARY KEY (key)
);

CREATE TABLE pats (
  id text NOT NULL,
  "user" text NOT NULL,
  name text NOT NULL,
  prefix text NOT NULL,
  hash text NOT NULL,
  scopes text NOT NULL,
  expires bigint,
  created bigint NOT NULL,
  last_used bigint,
  revoked bigint DEFAULT 0 NOT NULL,
  CONSTRAINT pats_pkey PRIMARY KEY (id),
  CONSTRAINT pats_hash_key UNIQUE (hash),
  CONSTRAINT pats_user_fkey FOREIGN KEY ("user") REFERENCES users(id)
);
CREATE INDEX pats_user ON pats USING btree ("user");

CREATE TABLE link_cards (
  conversation text NOT NULL,
  ts bigint NOT NULL,
  url text NOT NULL,
  pos bigint NOT NULL,
  card_json text,
  hidden bigint DEFAULT 0 NOT NULL,
  fetched bigint NOT NULL,
  app_bot text,
  CONSTRAINT link_cards_pkey PRIMARY KEY (conversation, ts, url)
);

CREATE TABLE preview_settings (
  workspace text NOT NULL,
  enabled bigint NOT NULL,
  CONSTRAINT preview_settings_pkey PRIMARY KEY (workspace)
);

CREATE TABLE preview_images (
  sha256 text NOT NULL,
  mime text NOT NULL,
  size bigint NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT preview_images_pkey PRIMARY KEY (sha256)
);

CREATE TABLE enc_keys (
  id bigint NOT NULL,
  wrapped bytea NOT NULL,
  master_id text NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT enc_keys_pkey PRIMARY KEY (id)
);

CREATE TABLE user_settings (
  workspace text NOT NULL,
  "user" text NOT NULL,
  key text NOT NULL,
  value_json text NOT NULL,
  CONSTRAINT user_settings_pkey PRIMARY KEY (workspace, "user", key)
);
CREATE INDEX user_settings_value ON user_settings USING btree (key, value_json);

CREATE TABLE drafts (
  id text NOT NULL,
  workspace text NOT NULL,
  "user" text NOT NULL,
  conversation text NOT NULL,
  thread_root bigint DEFAULT 0 NOT NULL,
  content_json text,
  text text DEFAULT ''::text NOT NULL,
  files_json text DEFAULT '[]'::text NOT NULL,
  revision bigint NOT NULL,
  updated bigint NOT NULL,
  CONSTRAINT drafts_pkey PRIMARY KEY ("user", conversation, thread_root),
  CONSTRAINT drafts_id_key UNIQUE (id)
);
CREATE INDEX drafts_listing ON drafts USING btree ("user", workspace, updated DESC, id DESC);
CREATE INDEX drafts_conversation ON drafts USING btree (conversation);

CREATE TABLE stars (
  workspace text NOT NULL,
  "user" text NOT NULL,
  conversation text NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT stars_pkey PRIMARY KEY ("user", conversation)
);
CREATE INDEX stars_conversation ON stars USING btree (conversation);

CREATE TABLE sections (
  id text NOT NULL,
  workspace text NOT NULL,
  "user" text NOT NULL,
  name text NOT NULL,
  emoji text,
  collapsed bigint DEFAULT 0 NOT NULL,
  "position" bigint NOT NULL,
  CONSTRAINT sections_pkey PRIMARY KEY (id)
);
CREATE INDEX sections_user ON sections USING btree ("user", workspace, "position");

CREATE TABLE section_items (
  "user" text NOT NULL,
  section text NOT NULL,
  conversation text NOT NULL,
  "position" bigint NOT NULL,
  CONSTRAINT section_items_pkey PRIMARY KEY ("user", conversation)
);
CREATE INDEX section_items_section ON section_items USING btree (section, "position");
CREATE INDEX section_items_conversation ON section_items USING btree (conversation);

CREATE TABLE calls (
  id text NOT NULL,
  workspace text NOT NULL,
  conversation text NOT NULL,
  created_by text NOT NULL,
  name text,
  room text NOT NULL,
  is_direct bigint DEFAULT 0 NOT NULL,
  started bigint NOT NULL,
  ended bigint,
  outcome text,
  message_ts bigint,
  kind text DEFAULT 'meeting'::text NOT NULL,
  qa bigint DEFAULT 0 NOT NULL,
  CONSTRAINT calls_pkey PRIMARY KEY (id)
);
CREATE UNIQUE INDEX calls_active ON calls USING btree (conversation) WHERE (ended IS NULL);
CREATE INDEX calls_workspace ON calls USING btree (workspace, ended);

CREATE TABLE call_participants (
  call text NOT NULL,
  "user" text NOT NULL,
  joined bigint NOT NULL,
  "left" bigint,
  muted bigint DEFAULT 0 NOT NULL,
  camera bigint DEFAULT 0 NOT NULL,
  screen bigint DEFAULT 0 NOT NULL,
  hand bigint DEFAULT 0 NOT NULL,
  flags_at bigint DEFAULT 0 NOT NULL,
  hand_ts bigint DEFAULT 0 NOT NULL,
  CONSTRAINT call_participants_pkey PRIMARY KEY (call, "user")
);
CREATE INDEX call_participants_user ON call_participants USING btree ("user") WHERE ("left" IS NULL);

CREATE TABLE call_rings (
  call text NOT NULL,
  "user" text NOT NULL,
  state text NOT NULL,
  invited_by text,
  rings bigint DEFAULT 1 NOT NULL,
  CONSTRAINT call_rings_pkey PRIMARY KEY (call, "user")
);

CREATE TABLE email_pending (
  workspace text NOT NULL,
  "user" text NOT NULL,
  conversation text NOT NULL,
  ts bigint NOT NULL,
  kind text NOT NULL,
  CONSTRAINT email_pending_pkey PRIMARY KEY ("user", conversation, ts)
);

CREATE TABLE bots (
  id text NOT NULL,
  workspace text NOT NULL,
  owner text NOT NULL,
  description text DEFAULT ''::text NOT NULL,
  avatar_file text,
  created bigint NOT NULL,
  deleted bigint DEFAULT 0 NOT NULL,
  CONSTRAINT bots_pkey PRIMARY KEY (id)
);
CREATE INDEX bots_workspace ON bots USING btree (workspace, deleted, created, id);

CREATE TABLE commands (
  workspace text NOT NULL,
  name text NOT NULL,
  bot text NOT NULL,
  description text NOT NULL,
  usage text DEFAULT ''::text NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT commands_pkey PRIMARY KEY (workspace, name)
);
CREATE INDEX commands_bot ON commands USING btree (bot);

CREATE TABLE subscriptions (
  id text NOT NULL,
  workspace text NOT NULL,
  bot text NOT NULL,
  url text NOT NULL,
  secret text NOT NULL,
  events text NOT NULL,
  state text DEFAULT 'active'::text NOT NULL,
  failures bigint DEFAULT 0 NOT NULL,
  dropped bigint DEFAULT 0 NOT NULL,
  created bigint NOT NULL,
  include_bots bigint DEFAULT 0 NOT NULL,
  CONSTRAINT subscriptions_pkey PRIMARY KEY (id)
);
CREATE INDEX subscriptions_bot ON subscriptions USING btree (bot);
CREATE INDEX subscriptions_active ON subscriptions USING btree (workspace, state);

CREATE TABLE sub_deliveries (
  id text NOT NULL,
  subscription text NOT NULL,
  kind text NOT NULL,
  payload_json text NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT sub_deliveries_pkey PRIMARY KEY (id)
);
CREATE INDEX sub_deliveries_sub ON sub_deliveries USING btree (subscription);

CREATE TABLE response_handles (
  hash text NOT NULL,
  workspace text NOT NULL,
  bot text NOT NULL,
  kind text NOT NULL,
  "user" text NOT NULL,
  conversation text NOT NULL,
  thread_root bigint DEFAULT 0 NOT NULL,
  message_ts bigint DEFAULT 0 NOT NULL,
  expires bigint NOT NULL,
  uses_left bigint NOT NULL,
  CONSTRAINT response_handles_pkey PRIMARY KEY (hash)
);
CREATE INDEX response_handles_expires ON response_handles USING btree (expires);

CREATE TABLE auto_replies (
  id text NOT NULL,
  workspace text NOT NULL,
  phrase text NOT NULL,
  phrase_lc text NOT NULL,
  reply text NOT NULL,
  created_by text NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT auto_replies_pkey PRIMARY KEY (id)
);
CREATE UNIQUE INDEX auto_replies_phrase ON auto_replies USING btree (workspace, phrase_lc);

CREATE TABLE auto_assistants (
  workspace text NOT NULL,
  "user" text NOT NULL,
  CONSTRAINT auto_assistants_pkey PRIMARY KEY (workspace)
);

CREATE TABLE documents (
  id text NOT NULL,
  workspace text NOT NULL,
  title text NOT NULL,
  conversation text,
  author text NOT NULL,
  created bigint NOT NULL,
  updated bigint NOT NULL,
  updated_by text NOT NULL,
  revision bigint NOT NULL,
  content_json text NOT NULL,
  body text DEFAULT ''::text NOT NULL,
  size bigint NOT NULL,
  rowid bigint NOT NULL GENERATED ALWAYS AS IDENTITY,
  block_meta text DEFAULT ''::text NOT NULL,
  uuid text,
  edit_mode text DEFAULT 'members'::text NOT NULL,
  share_by text DEFAULT 'author'::text NOT NULL,
  CONSTRAINT documents_pkey PRIMARY KEY (id)
);
CREATE UNIQUE INDEX documents_channel ON documents USING btree (conversation) WHERE (conversation IS NOT NULL);
CREATE INDEX documents_author ON documents USING btree (workspace, author, updated DESC, id DESC);
CREATE INDEX documents_updated ON documents USING btree (workspace, updated DESC, id DESC);
CREATE UNIQUE INDEX documents_rowid ON documents USING btree (rowid);
CREATE UNIQUE INDEX documents_uuid ON documents USING btree (uuid);

CREATE TABLE document_revisions (
  document text NOT NULL,
  revision bigint NOT NULL,
  author text NOT NULL,
  created bigint NOT NULL,
  content_json text NOT NULL,
  size bigint NOT NULL,
  block_meta text DEFAULT ''::text NOT NULL,
  ops_json text DEFAULT ''::text NOT NULL,
  client_op text DEFAULT ''::text NOT NULL,
  CONSTRAINT document_revisions_pkey PRIMARY KEY (document, revision)
);

CREATE TABLE document_shares (
  id text NOT NULL,
  document text NOT NULL,
  "user" text,
  conversation text,
  permission text NOT NULL,
  created bigint NOT NULL,
  everyone bigint DEFAULT 0 NOT NULL,
  CONSTRAINT document_shares_pkey PRIMARY KEY (id)
);
CREATE UNIQUE INDEX document_shares_user ON document_shares USING btree (document, "user") WHERE ("user" IS NOT NULL);
CREATE UNIQUE INDEX document_shares_conversation ON document_shares USING btree (document, conversation) WHERE (conversation IS NOT NULL);
CREATE INDEX document_shares_target_user ON document_shares USING btree ("user") WHERE ("user" IS NOT NULL);
CREATE INDEX document_shares_target_conv ON document_shares USING btree (conversation) WHERE (conversation IS NOT NULL);
CREATE UNIQUE INDEX document_shares_everyone ON document_shares USING btree (document) WHERE (everyone = 1);

CREATE TABLE documents_fts (
  rowid bigint NOT NULL,
  title text NOT NULL,
  body text NOT NULL,
  tsv tsvector GENERATED ALWAYS AS ((setweight(to_tsvector('simple'::regconfig, search_fold(title)), 'A'::"char") || setweight(to_tsvector('simple'::regconfig, search_fold(body)), 'B'::"char"))) STORED,
  CONSTRAINT documents_fts_pkey PRIMARY KEY (rowid)
);
CREATE INDEX documents_fts_tsv ON documents_fts USING gin (tsv);

CREATE TABLE import_map (
  source text NOT NULL,
  kind text NOT NULL,
  source_id text NOT NULL,
  local_id text NOT NULL,
  CONSTRAINT import_map_pkey PRIMARY KEY (source, kind, source_id)
);
CREATE INDEX import_map_local ON import_map USING btree (local_id);

CREATE TABLE export_jobs (
  id text NOT NULL,
  requester text NOT NULL,
  scope text NOT NULL,
  options_json text DEFAULT '{}'::text NOT NULL,
  state text DEFAULT 'queued'::text NOT NULL,
  created bigint NOT NULL,
  finished bigint,
  path text,
  size bigint,
  error text,
  link_hash text,
  link_expires bigint,
  schedule text,
  CONSTRAINT export_jobs_pkey PRIMARY KEY (id)
);
CREATE INDEX export_jobs_requester ON export_jobs USING btree (requester, created);
CREATE INDEX export_jobs_schedule ON export_jobs USING btree (schedule);

CREATE TABLE passkeys (
  id text NOT NULL,
  "user" text NOT NULL,
  name text DEFAULT ''::text NOT NULL,
  alg bigint NOT NULL,
  public_key bytea NOT NULL,
  sign_count bigint DEFAULT 0 NOT NULL,
  user_verified bigint DEFAULT 0 NOT NULL,
  created bigint NOT NULL,
  last_used bigint,
  CONSTRAINT passkeys_pkey PRIMARY KEY (id)
);
CREATE INDEX passkeys_user ON passkeys USING btree ("user");

CREATE TABLE document_comments (
  seq bigserial NOT NULL,
  id text NOT NULL,
  document text NOT NULL,
  author text NOT NULL,
  text text NOT NULL,
  created bigint NOT NULL,
  edited bigint,
  resolved_by text,
  resolved_at bigint,
  mentions_json text DEFAULT '[]'::text NOT NULL,
  CONSTRAINT document_comments_pkey PRIMARY KEY (seq),
  CONSTRAINT document_comments_id_key UNIQUE (id)
);
CREATE INDEX document_comments_document ON document_comments USING btree (document, seq);

CREATE TABLE activity (
  seq bigserial NOT NULL,
  id text NOT NULL,
  workspace text NOT NULL,
  "user" text NOT NULL,
  type text NOT NULL,
  conversation text NOT NULL,
  ts bigint DEFAULT 0 NOT NULL,
  thread_root bigint,
  actor text,
  detail text,
  created bigint NOT NULL,
  is_read bigint DEFAULT 0 NOT NULL,
  document text,
  comment text,
  list text,
  list_row text,
  reminder text,
  CONSTRAINT activity_pkey PRIMARY KEY (seq),
  CONSTRAINT activity_id_key UNIQUE (id)
);
CREATE INDEX activity_user ON activity USING btree ("user", seq);
CREATE INDEX activity_document ON activity USING btree (document) WHERE (document IS NOT NULL);

CREATE TABLE push_devices (
  id text NOT NULL,
  workspace text NOT NULL,
  "user" text NOT NULL,
  platform text NOT NULL,
  token_hash text NOT NULL,
  token text NOT NULL,
  app_id text NOT NULL,
  locale text,
  device_class text NOT NULL,
  created bigint NOT NULL,
  session text,
  CONSTRAINT push_devices_pkey PRIMARY KEY (id),
  CONSTRAINT push_devices_user_token_hash_key UNIQUE ("user", token_hash)
);

CREATE TABLE invite_requests (
  id text NOT NULL,
  workspace text NOT NULL,
  requester text NOT NULL,
  email text NOT NULL,
  reason text DEFAULT ''::text NOT NULL,
  channels_json text DEFAULT '[]'::text NOT NULL,
  state text DEFAULT 'pending'::text NOT NULL,
  created bigint NOT NULL,
  decided_by text,
  decided_at bigint,
  note text,
  invite_id text,
  CONSTRAINT invite_requests_pkey PRIMARY KEY (id)
);
CREATE INDEX invite_requests_ws ON invite_requests USING btree (workspace, state, created);

CREATE TABLE file_clips (
  file text NOT NULL,
  duration_ms bigint NOT NULL,
  poster text,
  waveform text,
  transcript text,
  CONSTRAINT file_clips_pkey PRIMARY KEY (file)
);

CREATE TABLE file_snippets (
  file text NOT NULL,
  language text,
  CONSTRAINT file_snippets_pkey PRIMARY KEY (file)
);

CREATE TABLE public_links (
  token text NOT NULL,
  file text NOT NULL,
  workspace text NOT NULL,
  created bigint NOT NULL,
  created_by text NOT NULL,
  CONSTRAINT public_links_pkey PRIMARY KEY (token),
  CONSTRAINT public_links_file_key UNIQUE (file)
);

CREATE TABLE polls (
  id text NOT NULL,
  workspace text NOT NULL,
  conversation text NOT NULL,
  ts bigint NOT NULL,
  author text NOT NULL,
  question text NOT NULL,
  multiple bigint NOT NULL,
  anonymous bigint NOT NULL,
  closes_at bigint,
  closed bigint DEFAULT 0 NOT NULL,
  closed_at bigint,
  CONSTRAINT polls_pkey PRIMARY KEY (id)
);
CREATE UNIQUE INDEX polls_message ON polls USING btree (conversation, ts);

CREATE TABLE poll_options (
  poll text NOT NULL,
  id text NOT NULL,
  "position" bigint NOT NULL,
  text text NOT NULL,
  CONSTRAINT poll_options_pkey PRIMARY KEY (poll, id)
);

CREATE TABLE poll_votes (
  poll text NOT NULL,
  "user" text NOT NULL,
  option text NOT NULL,
  CONSTRAINT poll_votes_pkey PRIMARY KEY (poll, "user", option)
);
CREATE INDEX poll_votes_option ON poll_votes USING btree (poll, option);

CREATE TABLE lists (
  id text NOT NULL,
  workspace text NOT NULL,
  title text NOT NULL,
  conversation text,
  author text NOT NULL,
  created bigint NOT NULL,
  updated bigint NOT NULL,
  updated_by text NOT NULL,
  revision bigint NOT NULL,
  columns_json text NOT NULL,
  views_json text NOT NULL,
  row_count bigint DEFAULT 0 NOT NULL,
  rowid bigint NOT NULL GENERATED ALWAYS AS IDENTITY,
  uuid text,
  CONSTRAINT lists_pkey PRIMARY KEY (id)
);
CREATE INDEX lists_updated ON lists USING btree (workspace, updated DESC, id DESC);
CREATE INDEX lists_conversation ON lists USING btree (conversation) WHERE (conversation IS NOT NULL);
CREATE UNIQUE INDEX lists_rowid ON lists USING btree (rowid);
CREATE UNIQUE INDEX lists_uuid ON lists USING btree (uuid);

CREATE TABLE list_rows (
  id text NOT NULL,
  list text NOT NULL,
  cells_json text NOT NULL,
  body text DEFAULT ''::text NOT NULL,
  revision bigint NOT NULL,
  created bigint NOT NULL,
  updated bigint NOT NULL,
  updated_by text NOT NULL,
  rowid bigint NOT NULL GENERATED ALWAYS AS IDENTITY,
  due_notified text,
  created_by text,
  CONSTRAINT list_rows_pkey PRIMARY KEY (id)
);
CREATE INDEX list_rows_list ON list_rows USING btree (list);
CREATE UNIQUE INDEX list_rows_rowid ON list_rows USING btree (rowid);

CREATE TABLE list_shares (
  id text NOT NULL,
  list text NOT NULL,
  "user" text,
  conversation text,
  permission text NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT list_shares_pkey PRIMARY KEY (id)
);
CREATE UNIQUE INDEX list_shares_user ON list_shares USING btree (list, "user") WHERE ("user" IS NOT NULL);
CREATE UNIQUE INDEX list_shares_conversation ON list_shares USING btree (list, conversation) WHERE (conversation IS NOT NULL);
CREATE INDEX list_shares_target_conv ON list_shares USING btree (conversation) WHERE (conversation IS NOT NULL);

CREATE TABLE lists_fts (
  rowid bigint NOT NULL,
  title text NOT NULL,
  tsv tsvector GENERATED ALWAYS AS (to_tsvector('simple'::regconfig, search_fold(title))) STORED,
  CONSTRAINT lists_fts_pkey PRIMARY KEY (rowid)
);
CREATE INDEX lists_fts_tsv ON lists_fts USING gin (tsv);

CREATE TABLE list_rows_fts (
  rowid bigint NOT NULL,
  body text NOT NULL,
  tsv tsvector GENERATED ALWAYS AS (to_tsvector('simple'::regconfig, search_fold(body))) STORED,
  CONSTRAINT list_rows_fts_pkey PRIMARY KEY (rowid)
);
CREATE INDEX list_rows_fts_tsv ON list_rows_fts USING gin (tsv);

CREATE TABLE templates (
  id text NOT NULL,
  workspace text NOT NULL,
  kind text NOT NULL,
  name text NOT NULL,
  spec_json text NOT NULL,
  created_by text NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT templates_pkey PRIMARY KEY (id)
);
CREATE INDEX templates_workspace ON templates USING btree (workspace, kind);

CREATE TABLE call_notes (
  call text NOT NULL,
  document text NOT NULL,
  CONSTRAINT call_notes_pkey PRIMARY KEY (call)
);
CREATE UNIQUE INDEX call_notes_document ON call_notes USING btree (document);

CREATE TABLE bookmark_folders (
  id text NOT NULL,
  conversation text NOT NULL,
  name text NOT NULL,
  "position" bigint DEFAULT 0 NOT NULL,
  CONSTRAINT bookmark_folders_pkey PRIMARY KEY (id)
);
CREATE INDEX bookmark_folders_conversation ON bookmark_folders USING btree (conversation);

CREATE TABLE analytics_daily (
  workspace text NOT NULL,
  day bigint NOT NULL,
  public_msgs bigint DEFAULT 0 NOT NULL,
  private_msgs bigint DEFAULT 0 NOT NULL,
  direct_msgs bigint DEFAULT 0 NOT NULL,
  files bigint DEFAULT 0 NOT NULL,
  bytes bigint DEFAULT 0 NOT NULL,
  CONSTRAINT analytics_daily_pkey PRIMARY KEY (workspace, day)
);

CREATE TABLE analytics_conv (
  workspace text NOT NULL,
  day bigint NOT NULL,
  conversation text NOT NULL,
  msgs bigint NOT NULL,
  CONSTRAINT analytics_conv_pkey PRIMARY KEY (workspace, day, conversation)
);

CREATE TABLE analytics_members (
  workspace text NOT NULL,
  day bigint NOT NULL,
  "user" text NOT NULL,
  msgs bigint NOT NULL,
  CONSTRAINT analytics_members_pkey PRIMARY KEY (workspace, day, "user")
);

CREATE TABLE workflows (
  id text NOT NULL,
  workspace text NOT NULL,
  name text NOT NULL,
  description text DEFAULT ''::text NOT NULL,
  owner text NOT NULL,
  state text DEFAULT 'draft'::text NOT NULL,
  reason text,
  version bigint DEFAULT 1 NOT NULL,
  allow_automated bigint DEFAULT 0 NOT NULL,
  definition_json text NOT NULL,
  trigger_kind text NOT NULL,
  trigger_conv text DEFAULT ''::text NOT NULL,
  webhook_hash text,
  created bigint NOT NULL,
  updated bigint NOT NULL,
  CONSTRAINT workflows_pkey PRIMARY KEY (id)
);
CREATE INDEX workflows_ws ON workflows USING btree (workspace, created, id);
CREATE INDEX workflows_trigger ON workflows USING btree (workspace, state, trigger_kind, trigger_conv);
CREATE INDEX workflows_owner ON workflows USING btree (owner);
CREATE UNIQUE INDEX workflows_hook ON workflows USING btree (webhook_hash) WHERE (webhook_hash IS NOT NULL);

CREATE TABLE workflow_versions (
  workflow text NOT NULL,
  version bigint NOT NULL,
  author text NOT NULL,
  created bigint NOT NULL,
  definition_json text NOT NULL,
  CONSTRAINT workflow_versions_pkey PRIMARY KEY (workflow, version)
);

CREATE TABLE workflow_runs (
  id text NOT NULL,
  workflow text NOT NULL,
  workspace text NOT NULL,
  version bigint NOT NULL,
  actor text DEFAULT ''::text NOT NULL,
  status text NOT NULL,
  trigger_json text NOT NULL,
  vars_json text NOT NULL,
  depth bigint DEFAULT 0 NOT NULL,
  steps_json text DEFAULT '[]'::text NOT NULL,
  step_index bigint DEFAULT 0 NOT NULL,
  started bigint NOT NULL,
  finished bigint,
  CONSTRAINT workflow_runs_pkey PRIMARY KEY (id)
);
CREATE INDEX workflow_runs_wf ON workflow_runs USING btree (workflow, started DESC, id DESC);
CREATE INDEX workflow_runs_actor ON workflow_runs USING btree (actor, started);

CREATE TABLE workflow_posts (
  conversation text NOT NULL,
  ts bigint NOT NULL,
  depth bigint NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT workflow_posts_pkey PRIMARY KEY (conversation, ts)
);

CREATE TABLE workflow_bots (
  workspace text NOT NULL,
  "user" text NOT NULL,
  CONSTRAINT workflow_bots_pkey PRIMARY KEY (workspace)
);

CREATE TABLE forms (
  hash text NOT NULL,
  workspace text NOT NULL,
  "user" text NOT NULL,
  kind text NOT NULL,
  target text NOT NULL,
  conversation text DEFAULT ''::text NOT NULL,
  title text NOT NULL,
  fields_json text NOT NULL,
  submit_label text DEFAULT ''::text NOT NULL,
  meta_json text DEFAULT '{}'::text NOT NULL,
  state text DEFAULT 'open'::text NOT NULL,
  expires bigint NOT NULL,
  created bigint NOT NULL,
  view_id text DEFAULT ''::text NOT NULL,
  stack_id text DEFAULT ''::text NOT NULL,
  depth bigint DEFAULT 1 NOT NULL,
  view_hash text DEFAULT ''::text NOT NULL,
  CONSTRAINT forms_pkey PRIMARY KEY (hash)
);
CREATE INDEX forms_expires ON forms USING btree (expires);
CREATE INDEX forms_view ON forms USING btree (view_id);
CREATE INDEX forms_stack ON forms USING btree (stack_id, state);
CREATE UNIQUE INDEX forms_live_view ON forms USING btree (view_id) WHERE ((view_id <> ''::text) AND (state = ANY (ARRAY['open'::text, 'submitted'::text])));

CREATE TABLE bot_shortcuts (
  workspace text NOT NULL,
  bot text NOT NULL,
  id text NOT NULL,
  kind text NOT NULL,
  name text NOT NULL,
  description text DEFAULT ''::text NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT bot_shortcuts_pkey PRIMARY KEY (bot, id)
);
CREATE INDEX bot_shortcuts_ws ON bot_shortcuts USING btree (workspace, created);

CREATE TABLE bot_homes (
  bot text NOT NULL,
  "user" text NOT NULL,
  content_json text NOT NULL,
  updated bigint NOT NULL,
  CONSTRAINT bot_homes_pkey PRIMARY KEY (bot, "user")
);

CREATE TABLE integration_clients (
  id text NOT NULL,
  workspace text NOT NULL,
  name text NOT NULL,
  description text DEFAULT ''::text NOT NULL,
  redirect_uris text NOT NULL,
  scopes text NOT NULL,
  secret_hash text NOT NULL,
  created_by text NOT NULL,
  created bigint NOT NULL,
  user_scopes text DEFAULT ''::text NOT NULL,
  approved bigint DEFAULT 0 NOT NULL,
  CONSTRAINT integration_clients_pkey PRIMARY KEY (id)
);
CREATE INDEX integration_clients_ws ON integration_clients USING btree (workspace, created);

CREATE TABLE integrations (
  id text NOT NULL,
  workspace text NOT NULL,
  client text NOT NULL,
  bot text NOT NULL,
  scopes text NOT NULL,
  installed_by text NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT integrations_pkey PRIMARY KEY (id)
);
CREATE UNIQUE INDEX integrations_client ON integrations USING btree (client, workspace);

CREATE TABLE auth_state (
  kind text NOT NULL,
  id text NOT NULL,
  value text NOT NULL,
  expires bigint NOT NULL,
  CONSTRAINT auth_state_pkey PRIMARY KEY (kind, id)
);
CREATE INDEX auth_state_expires ON auth_state USING btree (expires);

CREATE TABLE auth_throttle (
  id text NOT NULL,
  fails bigint NOT NULL,
  locked_until bigint NOT NULL,
  last_at bigint NOT NULL,
  provisional bigint NOT NULL,
  prov_at bigint NOT NULL,
  CONSTRAINT auth_throttle_pkey PRIMARY KEY (id)
);
CREATE INDEX auth_throttle_last ON auth_throttle USING btree (last_at);

CREATE TABLE list_row_comments (
  seq bigserial NOT NULL,
  id text NOT NULL,
  list text NOT NULL,
  row_id text NOT NULL,
  author text NOT NULL,
  text text NOT NULL,
  created bigint NOT NULL,
  edited bigint,
  content_json text,
  CONSTRAINT list_row_comments_pkey PRIMARY KEY (seq),
  CONSTRAINT list_row_comments_id_key UNIQUE (id)
);
CREATE INDEX list_row_comments_row ON list_row_comments USING btree (row_id, seq);
CREATE INDEX list_row_comments_list ON list_row_comments USING btree (list);

CREATE TABLE email_addresses (
  id text NOT NULL,
  workspace text NOT NULL,
  conversation text NOT NULL,
  created_by text NOT NULL,
  secret_hash text NOT NULL,
  allow_bulk bigint DEFAULT 0 NOT NULL,
  disabled bigint DEFAULT 0 NOT NULL,
  revoked bigint DEFAULT 0 NOT NULL,
  created bigint NOT NULL,
  last_used bigint,
  CONSTRAINT email_addresses_pkey PRIMARY KEY (id),
  CONSTRAINT email_addresses_secret_hash_key UNIQUE (secret_hash)
);
CREATE UNIQUE INDEX email_addresses_live ON email_addresses USING btree (conversation, created_by) WHERE (revoked = 0);
CREATE INDEX email_addresses_workspace ON email_addresses USING btree (workspace, created_by);

CREATE TABLE email_post_seen (
  address text NOT NULL,
  message_id text NOT NULL,
  seen bigint NOT NULL,
  CONSTRAINT email_post_seen_pkey PRIMARY KEY (address, message_id)
);

CREATE TABLE conversation_posters (
  conversation text NOT NULL,
  kind text NOT NULL,
  subject text NOT NULL,
  CONSTRAINT conversation_posters_pkey PRIMARY KEY (conversation, kind, subject)
);

CREATE TABLE user_group_channels (
  "group" text NOT NULL,
  conversation text NOT NULL,
  CONSTRAINT user_group_channels_pkey PRIMARY KEY ("group", conversation)
);
CREATE INDEX user_group_channels_conversation ON user_group_channels USING btree (conversation);

CREATE TABLE dnd_vips (
  "user" text NOT NULL,
  vip text NOT NULL,
  CONSTRAINT dnd_vips_pkey PRIMARY KEY ("user", vip)
);

CREATE TABLE notified_anyway (
  conversation text NOT NULL,
  ts bigint NOT NULL,
  CONSTRAINT notified_anyway_pkey PRIMARY KEY (conversation, ts)
);

CREATE TABLE user_security (
  "user" text NOT NULL,
  force_reset bigint DEFAULT 0 NOT NULL,
  CONSTRAINT user_security_pkey PRIMARY KEY ("user")
);

CREATE TABLE integration_requests (
  id text NOT NULL,
  workspace text NOT NULL,
  requester text NOT NULL,
  client text NOT NULL,
  scopes text NOT NULL,
  reason text DEFAULT ''::text NOT NULL,
  state text DEFAULT 'pending'::text NOT NULL,
  created bigint NOT NULL,
  decided_by text,
  decided_at bigint,
  note text,
  installation text,
  CONSTRAINT integration_requests_pkey PRIMARY KEY (id)
);
CREATE INDEX integration_requests_workspace ON integration_requests USING btree (workspace, state, created);
CREATE INDEX integration_requests_requester ON integration_requests USING btree (requester, created);

CREATE TABLE document_mentions (
  document text NOT NULL,
  source text NOT NULL,
  "user" text NOT NULL,
  CONSTRAINT document_mentions_pkey PRIMARY KEY (document, source, "user")
);

CREATE TABLE link_domains (
  workspace text NOT NULL,
  bot text NOT NULL,
  domain text NOT NULL,
  state text NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT link_domains_pkey PRIMARY KEY (workspace, bot, domain)
);
CREATE INDEX link_domains_bot ON link_domains USING btree (bot);

CREATE TABLE notify_anyway_windows (
  sender text NOT NULL,
  recipient text NOT NULL,
  window_end bigint NOT NULL,
  CONSTRAINT notify_anyway_windows_pkey PRIMARY KEY (sender, recipient)
);

CREATE TABLE file_text (
  file text NOT NULL,
  state text NOT NULL,
  body text DEFAULT ''::text NOT NULL,
  excerpt text,
  pages bigint,
  indexed bigint NOT NULL,
  tries bigint DEFAULT 0 NOT NULL,
  CONSTRAINT file_text_pkey PRIMARY KEY (file)
);

CREATE TABLE file_previews (
  file text NOT NULL,
  blob_key text NOT NULL,
  mime text NOT NULL,
  width bigint NOT NULL,
  height bigint NOT NULL,
  size bigint NOT NULL,
  CONSTRAINT file_previews_pkey PRIMARY KEY (file)
);
CREATE INDEX file_previews_blob ON file_previews USING btree (blob_key);

CREATE TABLE user_prefs (
  "user" text NOT NULL,
  doc_json text NOT NULL,
  updated bigint NOT NULL,
  CONSTRAINT user_prefs_pkey PRIMARY KEY ("user")
);

CREATE TABLE sign_in_records (
  id text NOT NULL,
  "user" text NOT NULL,
  at bigint NOT NULL,
  address text DEFAULT ''::text NOT NULL,
  device text DEFAULT ''::text NOT NULL,
  method text DEFAULT ''::text NOT NULL,
  CONSTRAINT sign_in_records_pkey PRIMARY KEY (id)
);
CREATE INDEX sign_in_records_user ON sign_in_records USING btree ("user", at);
CREATE INDEX sign_in_records_at ON sign_in_records USING btree (at);

CREATE TABLE integration_log (
  id text NOT NULL,
  workspace text NOT NULL,
  at bigint NOT NULL,
  actor text NOT NULL,
  kind text NOT NULL,
  target_kind text NOT NULL,
  target_id text NOT NULL,
  target_name text DEFAULT ''::text NOT NULL,
  CONSTRAINT integration_log_pkey PRIMARY KEY (id)
);
CREATE INDEX integration_log_ws ON integration_log USING btree (workspace, at);

CREATE TABLE app_grants (
  id text NOT NULL,
  workspace text NOT NULL,
  client text NOT NULL,
  "user" text NOT NULL,
  scopes text NOT NULL,
  token_hash text NOT NULL,
  created bigint NOT NULL,
  last_used bigint,
  revoked bigint DEFAULT 0 NOT NULL,
  CONSTRAINT app_grants_pkey PRIMARY KEY (id),
  CONSTRAINT app_grants_token_hash_key UNIQUE (token_hash)
);
CREATE INDEX app_grants_user ON app_grants USING btree ("user");
CREATE INDEX app_grants_ws ON app_grants USING btree (workspace, client);

CREATE TABLE wf_channels (
  owner text NOT NULL,
  at bigint NOT NULL
);
CREATE INDEX wf_channels_owner ON wf_channels USING btree (owner, at);

CREATE TABLE user_field_values (
  workspace text NOT NULL,
  "user" text NOT NULL,
  field text NOT NULL,
  value text NOT NULL,
  folded text NOT NULL,
  CONSTRAINT user_field_values_pkey PRIMARY KEY (workspace, "user", field)
);

CREATE TABLE deleted_memberships (
  workspace text NOT NULL,
  "user" text NOT NULL,
  role text NOT NULL,
  joined bigint NOT NULL,
  expires bigint,
  guest_kind text DEFAULT 'multi'::text NOT NULL,
  guest_conv text,
  CONSTRAINT deleted_memberships_pkey PRIMARY KEY (workspace, "user")
);

CREATE TABLE device_activity (
  device text NOT NULL,
  "user" text NOT NULL,
  active bigint NOT NULL,
  CONSTRAINT device_activity_pkey PRIMARY KEY (device)
);
CREATE INDEX device_activity_user ON device_activity USING btree ("user");

CREATE TABLE list_row_follows (
  workspace text NOT NULL,
  list text NOT NULL,
  row_id text NOT NULL,
  "user" text NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT list_row_follows_pkey PRIMARY KEY (row_id, "user")
);
CREATE INDEX list_row_follows_user ON list_row_follows USING btree ("user", workspace);
CREATE INDEX list_row_follows_list ON list_row_follows USING btree (list);

CREATE TABLE workflow_app_steps (
  workspace text NOT NULL,
  bot text NOT NULL,
  name text NOT NULL,
  description text DEFAULT ''::text NOT NULL,
  inputs_json text NOT NULL,
  outputs_json text NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT workflow_app_steps_pkey PRIMARY KEY (workspace, bot, name)
);

CREATE TABLE workflow_waits (
  id text NOT NULL,
  workspace text NOT NULL,
  run text NOT NULL,
  step_index bigint NOT NULL,
  kind text NOT NULL,
  bot text,
  conversation text,
  ts bigint,
  actions_json text,
  state text DEFAULT 'waiting'::text NOT NULL,
  deadline bigint NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT workflow_waits_pkey PRIMARY KEY (id)
);
CREATE INDEX workflow_waits_run ON workflow_waits USING btree (run);
CREATE INDEX workflow_waits_message ON workflow_waits USING btree (conversation, ts);
CREATE INDEX workflow_waits_bot ON workflow_waits USING btree (bot);

CREATE TABLE export_schedules (
  id text NOT NULL,
  workspace text NOT NULL,
  creator text NOT NULL,
  frequency text NOT NULL,
  no_files bigint DEFAULT 0 NOT NULL,
  keep bigint NOT NULL,
  next_run bigint NOT NULL,
  created bigint NOT NULL,
  CONSTRAINT export_schedules_pkey PRIMARY KEY (id)
);
CREATE INDEX export_schedules_workspace ON export_schedules USING btree (workspace);

CREATE TABLE document_editors (
  document text NOT NULL,
  "user" text NOT NULL,
  CONSTRAINT document_editors_pkey PRIMARY KEY (document, "user")
);

CREATE TABLE list_card_order (
  list text NOT NULL,
  view_id text NOT NULL,
  group_key text NOT NULL,
  row_id text NOT NULL,
  pos bigint NOT NULL,
  CONSTRAINT list_card_order_pkey PRIMARY KEY (list, view_id, row_id)
);
CREATE INDEX list_card_order_row ON list_card_order USING btree (row_id);

CREATE TABLE list_imports (
  id text NOT NULL,
  workspace text NOT NULL,
  creator text NOT NULL,
  state text NOT NULL,
  spec_json text NOT NULL,
  list text,
  row_count bigint DEFAULT 0 NOT NULL,
  error text,
  created bigint NOT NULL,
  finished bigint,
  CONSTRAINT list_imports_pkey PRIMARY KEY (id)
);
CREATE INDEX list_imports_workspace ON list_imports USING btree (workspace);

CREATE TABLE call_guest_links (
  id text NOT NULL,
  call text NOT NULL,
  code_hash text NOT NULL,
  creator text NOT NULL,
  created bigint NOT NULL,
  expires bigint NOT NULL,
  uses bigint DEFAULT 0 NOT NULL,
  max_uses bigint NOT NULL,
  revoked bigint DEFAULT 0 NOT NULL,
  lobby bigint DEFAULT 1 NOT NULL,
  CONSTRAINT call_guest_links_pkey PRIMARY KEY (id),
  CONSTRAINT call_guest_links_code_hash_key UNIQUE (code_hash)
);
CREATE INDEX call_guest_links_call ON call_guest_links USING btree (call);

CREATE TABLE call_guests (
  id text NOT NULL,
  call text NOT NULL,
  link text NOT NULL,
  display_name text NOT NULL,
  secret_hash text NOT NULL,
  state text NOT NULL,
  admitted_by text,
  created bigint NOT NULL,
  hand bigint DEFAULT 0 NOT NULL,
  hand_ts bigint DEFAULT 0 NOT NULL,
  flags_at bigint DEFAULT 0 NOT NULL,
  CONSTRAINT call_guests_pkey PRIMARY KEY (id),
  CONSTRAINT call_guests_secret_hash_key UNIQUE (secret_hash)
);
CREATE INDEX call_guests_call ON call_guests USING btree (call, state);

CREATE TABLE call_roles (
  call text NOT NULL,
  "user" text NOT NULL,
  role text NOT NULL,
  CONSTRAINT call_roles_pkey PRIMARY KEY (call, "user")
);

CREATE TABLE call_questions (
  id text NOT NULL,
  call text NOT NULL,
  author text NOT NULL,
  anonymous bigint DEFAULT 0 NOT NULL,
  text text NOT NULL,
  ts bigint NOT NULL,
  state text DEFAULT 'open'::text NOT NULL,
  CONSTRAINT call_questions_pkey PRIMARY KEY (id)
);
CREATE INDEX call_questions_call ON call_questions USING btree (call, ts);

CREATE TABLE call_question_votes (
  call text NOT NULL,
  question text NOT NULL,
  "user" text NOT NULL,
  CONSTRAINT call_question_votes_pkey PRIMARY KEY (question, "user")
);
CREATE INDEX call_question_votes_call ON call_question_votes USING btree (call);

CREATE TRIGGER search_msg_insert AFTER INSERT ON messages FOR EACH ROW EXECUTE FUNCTION search_msg_index();
CREATE TRIGGER search_msg_update AFTER UPDATE OF text, deleted ON messages FOR EACH ROW EXECUTE FUNCTION search_msg_index();
CREATE TRIGGER search_msg_delete AFTER DELETE ON messages FOR EACH ROW EXECUTE FUNCTION search_msg_index();
CREATE TRIGGER search_file_attach AFTER INSERT ON message_files FOR EACH ROW EXECUTE FUNCTION search_file_attach();
CREATE TRIGGER search_file_detach AFTER DELETE ON message_files FOR EACH ROW EXECUTE FUNCTION search_file_detach();
CREATE TRIGGER search_file_deleted AFTER UPDATE OF deleted ON files FOR EACH ROW WHEN ((new.deleted = 1)) EXECUTE FUNCTION search_file_deleted();
