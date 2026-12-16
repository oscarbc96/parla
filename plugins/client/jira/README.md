# Jira

A Parla renderer and side panel that previews Jira Cloud issue links
(`https://<site>.atlassian.net/browse/PROJ-123`) over Jira's REST API v3. The
plugin has a network grant for `*.atlassian.net` (and `id.atlassian.com`, only
so the token button can open that page in your browser); it runs no local
program. Sign-in is an email and an API token set in Settings.

## What it shows

- The preview card: issue key, summary, status as a badge (grey for to do,
  blue for in progress, green for done), type, priority, assignee, labels and
  the comment count, with **Open panel** and **Open in browser** buttons.
- The issue panel: the same header, who reported it, when it was created and
  updated, the labels and the description as plain text (Jira's rich text is
  flattened; lists keep their dashes), with **Refresh** and **Open in
  browser**.
- Clear states for no sign-in, a rejected token (401), an account that may no
  see the issue (403), an issue that does not exist (404), being offline, rate
  limits and answers too large to show. Each says what happened and offers
  Retry, Sign in or the browser.

The **Auto-expand previews** setting (on by default) turns the card into a
one-line **Preview** button that loads the issue only when pressed.

## Sign in

Sign-in lives in the plugin's Settings page (Settings, Plugins, Jira): **Jira
site** (`acme.atlassian.net` or the full address, reduced to the host, must end
in `.atlassian.net`), **Atlassian email** and **API token** (a secret setting,
kept in the system keychain and read through the host's `secrets` API). The
sign-in panel (opened by **Sign in** on a card) explains the steps, has a
button that opens <https://id.atlassian.com/manage-profile/security/api-tokens>
and **Check sign-in**, which calls `GET /rest/api/3/myself` with
`Authorization: Basic base64(email:token)` and shows the account. Nothing is
typed in a panel and the token is never drawn. Changing any of the three
settings empties the cache. OAuth sign-in is not part of this version.

## Writes

Every write has a confirmation step (**Post** or **Move now**, and **Keep
editing**) and sends nothing before it. A success is a toast and the panel
loaded again; a refusal shows Jira's first error message and keeps the text.
The confirmation draws the values as read-only text and the plugin sends the
values it froze then, never what the confirming submit carries. The panel keeps
its description and comments within a byte budget (oldest comments first, with
an "earlier comments" note) so the view stays under the host's size limit.

- **Comment**: `POST /rest/api/3/issue/{key}/comment` with an ADF body.
- **Move**: `GET .../transitions` only when the control opens, then
  `POST .../transitions` with `{"transition":{"id":..}}`.
- **Create issue**: the `create` panel, opened by the **Create Jira issue**
  message action (summary from the first line, description from the text and
  the message link, project from any Jira link in the message) or by
  `/jira <summary>`. Projects come from `GET /rest/api/3/project/search`
  (at most 50; a project key can be typed), issue types from
  `GET /rest/api/3/issue/createmeta/{project}/issuetypes`, then
  `POST /rest/api/3/issue`.

## One site at a time

Every request is built from the site you signed in to, never from a link. A
link to another Jira site gets a **Sign in to {site}** card and no request is
made, so the token is never sent to a host you did not sign in to. Changing the site in Settings
changes the one site.

## The API it calls

All requests are HTTPS requests to your site. Reads:

- `/rest/api/3/myself`, when you press **Check sign-in**.
- `/rest/api/3/issue/{key}?fields=summary,status,assignee,priority,issuetype,reporter,created,updated,labels,description,comment`
  for a card or the panel.

The issue key is checked (`[A-Z][A-Z0-9_]+-[0-9]+`) before it enters a path.
The card follows the host's view limits; a tree that does not fit becomes a
short note.

## No polling, bounded cache

Nothing polls and no timer is armed. A card loads when it is drawn, the panel
when it is opened, and Refresh or Retry load again. GETs send `If-None-Match`
when Jira gave an ETag and reuse the stored body on a 304. The cache lives in
memory, holds at most 32 entries and 1 MB (a body over 256 KB is never kept),
belongs to one sign-in and is emptied when the sign-in changes or is removed.

## Strings

The plugin's own catalog is `i18n/en.ftl`, `es.ftl` and `ca.ftl`; the hos
resolves keys from it in the app's language.

## Tests

The unit tests in `src/tests.rs` run against the SDK's fake host with
invented JSON in `tests/fixtures/`. They cover link and site parsing, the auth
header, the refusal of other sites, every card state,
the cache bounds, the settings-based sign-in, the confirmation gating of
every write, comments, moves and the create flow.

## Licence

`Apache-2.0 OR MIT`, like the other official plugins.
