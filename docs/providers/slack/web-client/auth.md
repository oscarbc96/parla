# auth

## `localConfig_v2` (localStorage of `app.slack.com`)

Shape as read by community extractors (wee-slack); **not yet confirmed on a live
sign-in**. Values
below are synthetic.

```json
{
  "teams": {
    "T0000001": {
      "id": "T0000001",
      "name": "Example Team",
      "url": "https://workspace1.slack.com/",
      "token": "{{TOKEN_A}}"
    },
    "E0000001": { "id": "E0000001", "name": "Example Org" }
  }
}
```

Entries whose id starts with `E` are org-level and are skipped. Only the
presence, count and field names of this blob may be logged, never the values.

## Desktop-app handoff after sign-in

Verified 2026-11-18 (recon, redacted). After a successful sign-in Slack sends
the webview to `https://<ws>.slack.com/ssb/redirect`, a page titled "Starting
<ws>" that tries `slack://` and offers "use Slack in the browser". The URL
carries only the workspace subdomain, no team id. Parla handles it in the
navigation handler (`webview/policy.rs`, `handoff`) while signing in:

- the navigation is not loaded and the capture (`run_capture_with`) loads
  `https://app.slack.com/client/<team id>` instead, so the capture finishes
  with no click;
- a `slack://<team id>/...` or `slack://...?team=<team id>` link carries the
  id, so it needs no lookup;
- for `ssb/redirect` the id is resolved from the subdomain with
  `signin.findWorkspaces` (below), called with the session cookie from the
  webview. If that fails the handoff page loads as it is, once per URL (no
  repeated lookups), so the user can still click through (the old behaviour).

## Signed-in workspaces (`signin.findWorkspaces`)

Verified 2026-11-18 against a redacted recon capture; fixture
`crates/providers/slack/api/tests/fixtures/signin-find-workspaces/0045-signin.findWorkspaces.json`.
`POST https://slack.com/api/signin.findWorkspaces`, multipart form, cookie
authenticated (the `d` cookie), **no token**, `Origin: https://slack.com`.
Form as the web client sends it on the sign-in page when a session exists:
`only_logged_in_teams=true`, `ssb_signin=false`,
`_x_reason=get_started_already_signed_into`, `_x_mode=online`. The workspace
chooser sends a different variant (`commingled_response=false`,
`_x_reason=get_started_workspaces`) that Parla does not use. Real responses of
the chooser variant carry per-team login links, so they are never kept as
fixtures.

Response keys: `ok`, `confirmed_email`, `current_orgs`, `current_teams[]`
(`email`, `teams[]`), `domain_enabled_teams`, `invited_teams`,
`has_valid_cookie`. Each team: `id`, `name`, `domain`, `url`
(`https://<domain>.slack.com/ssb/redirect`), `icon{image_*, image_default}`,
`sso_required`, `two_factor_required`, `is_logged_out`, `associated_user`.
Parla reads `id`, `name`, `domain`, `icon`, `sso_required`,
`two_factor_required`, `is_logged_out` (`slack_api::find_workspaces`, one
attempt, no retry); a team without an `id` is skipped, and ids are checked
before they go into a URL.

A workspace `url` (from `localConfig_v2`, a manual paste or the keychain) is used only when it is
`https`, has no credentials or port and its host is `slack.com` or `slack-gov.com` or a
subdomain of them; otherwise the entry is skipped (or the stored credentials are rejected), so
the token and cookie never go to another host.

## Session ready before capture

`webview/capture.rs` (`classify_url`, `run_capture_with`): as soon as the
cookie jar holds a `d` cookie on a sign-in page (`UrlKind::SessionPage`), a
ready client page (`UrlKind::ClientReady`), or a desktop handoff
(`UrlKind::DesktopHandoff`), `run_capture_with` returns
`CaptureState::SessionReady` with it so the provider can list the workspaces
first. A desktop handoff is still rewritten or shown as before so the flow can
continue if the listing fails. The workspace chooser is an in-page route; Parla
listens for route changes. Event driven, no polling.

`sign_in/mod.rs` (`run_window`): on `SessionReady` the provider calls
`signin.findWorkspaces` with that cookie. A non-empty list opens the native
picker at once (`sign_in/picker.rs`, `prepare_picker`): added rows are marked
`Updating...` and refreshed in the picker session in the background, one team
after another, with `capture_teams`. A failed lookup falls back to reading the
team on the current client page and saving it as before; if the page cannot be
read, or the lookup returns an empty list, the webview stays visible and the
capture loop keeps waiting.

## Signing in several workspaces in one webview

`webview/sequence.rs` (`capture_teams`): with the session cookie in the
webview, each chosen team id is loaded as `app.slack.com/client/<id>` and its
token is read from `localConfig_v2`. Driven by navigation events only (no
polling, no timers). A page that leaves the web client (SSO, two-factor,
signed out) yields `NeedsUser`: the UI shows the webview, then resumes
(`Start::Resume`) or skips the team.
A resumed capture that ends on the desktop-app handoff step (`/ssb/redirect` or
a `slack://` link, which is never loaded) loads the team's web client once, so
the capture finishes instead of waiting for a page that never comes.

The picker keeps the `Rc<LoginWebview>` alive and hidden with
`set_visible(false)` while captures run, shown again for a `NeedsUser` team,
and hidden after `Start::Resume`. Background refreshes skip `NeedsUser` teams
(the row becomes "Needs you" and can be added later) and report each outcome to
the picker so refreshed keys are reported on Add, Close and Cancel. Add queues
behind a running refresh because the URL handoff receiver and webview are
shared; nothing runs two captures at once. Each captured workspace is saved with
`save_reported`, the same path as a window sign-in without a list; the cookie is
held as a `Zeroizing` header and parsed again per save because
`SessionCookie` is not `Clone`. For a capture that already holds several
workspaces, the ones already in Parla are refreshed from that capture before the
picker opens for the new ones.

A window sign-in that shows no list saves by itself: `RefreshAllAdded` (every
listed workspace is in Parla already), `CaptureDirect` (one new workspace) and
`handle_done` (what the client page holds). All three, and a pasted sign-in
(`complete_manual`), use `save_reported` (`sign_in/finish.rs`), in a task that
outlives a cancelled run:

1. `auth.test` for every captured or pasted workspace. If the host stopped
   listening meanwhile, nothing is stored.
2. What is stored now is read. If it cannot be read (the store is locked or
   access was denied), the sign-in fails and nothing is written, because it could
   not be put back.
3. The new sign-ins are stored and each is reported as `RefreshOutcome::Updated`.
   A report that is refused, because the run was cancelled, puts back what was
   there: the old sign-in, or nothing for a new workspace or a damaged sign-in.

Steps 2 and 3 run for one sign-in at a time (`SAVING`), so a cancelled one that
ends late cannot undo a newer one. One cancelled while it waits stores nothing.
Signing out and removing a workspace take the same turn: they wait for a save
that has begun, its undo included, so the undo cannot bring back what they
delete.

## Workspace name, icon and organisation (`team.info`)

Unverified: `team.info` is written from the public method documentation and
tested against synthetic fixtures (`crates/providers/slack/api/tests/fixtures/team/`),
not a capture. Tier 3, called once per workspace start (no polling), best
effort: a failure never blocks the workspace from starting.

- `team.id`, `team.name`: the workspace.
- `team.icon.image_132` (falling back to smaller sizes): the icon. When
  `image_default` is `true` the team has no custom icon and none is used.
- `team.enterprise_id`, `team.enterprise_name`: present when the workspace
  belongs to an Enterprise Grid organisation; the rail groups by them. The
  Grid shape is hand-written from the public docs, not captured.

The result is cached in `accounts.json` (`enterprise_name`, `icon_url`; older
files without them still load).

## Removing a workspace

Each workspace has its own keychain item holding its token and a copy of the
session cookie, so deleting that item removes the session for that workspace
only and leaves every other one usable. Removal is refused while the
workspace has a live session. It deletes the keychain item first, without
reading it, so a damaged item goes too; then the local store file, WAL and key;
and drops the row from `accounts.json` last.

A keychain that refuses the delete (locked, denied) stops the removal there: the
item, the local store and the row all stay, the error is shown, and the workspace
starts again, so it can be removed again. "Remove all local data" goes on with
the other workspaces and reports the refusal at the end; the refused workspace
and the app's own data stay until it is run again.

On macOS the keychain refuses to delete an item that another build of the app
stored. There the removal then deletes the item by reference, which neither reads
it nor prompts, and only for that workspace's exact url. Only a removal does this:
signing in never deletes or replaces an item the keychain refuses, and neither
does **Sign out**.

Every step is safe to repeat (a missing keychain item counts as done), so a
failure part way is fixed by removing again. No API call is made (the server
session is not revoked). `accounts.json` is only changed through
`AccountIndex::update`, which serialises load, change and save.

The item is `parla://account/slack/<team id>`, named by
`settings::WorkspaceKey::keychain_url` like every provider's. Items under the
old name, `parla://workspace/<team id>`, are not migrated or read: at start
`slack_auth::remove_legacy_items` deletes the one of each account in
`accounts.json`, then writes the empty marker `legacy_credentials_removed` in
the data dir so it runs once.

## A stored sign-in that cannot be read

Before a new sign-in is saved, the stored one is read. There are two failures:

- **Damaged** (`AuthError::Damaged`): the payload is not valid JSON, lacks a
  field, or has a bad token, cookie or workspace URL, or the host says that the
  entry can never be read again (`KeychainError::Damaged`; Android, when the
  Keystore key is lost or the entry is corrupt). The new sign-in replaces it.
- **Anything else** (`AuthError::Keychain`): locked, access denied, a failing
  store, or a payload version this app does not know. Nothing is saved, so the
  stored sign-in is never overwritten.

Neither error carries any part of the payload.

## Chooser after the email code

After an email code (`signin.confirmCode`), Slack's chooser at
`app.slack.com/signin#/workspaces` lists the workspaces before any `d` cookie
exists: only the email-confirmation cookies (`ec`, `pec`) are set. The page
calls `signin.findWorkspaces` with `email` and `commingled_response=false`
(`_x_reason=get_started_workspaces`); each team carries a one-time
`magic_login_url`, and following it creates the `d` cookie for that team.
Parla's sign-in webview hooks the page's own `fetch` and `XMLHttpRequest` for
that answer (`webview/policy.rs`, `CHOOSER_HOOK_SCRIPT`), opens the native
picker from it, and opens each chosen team through its link. The links are
secrets: kept in memory only, never logged, each followed once.
