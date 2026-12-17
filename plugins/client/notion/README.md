# Notion

A Parla renderer that previews Notion page and database row links over the
Notion API. The plugin has a network grant for `api.notion.com` and
`www.notion.so`; it runs no local program. It uses your own internal
integration token, a secret setting (Settings, Plugins, Notion, Integration
token) kept in the system keychain through the host's `secrets` API. The API version is pinned (`Notion-Version: 2022-06-28`).

## What it shows

- Pages (`notion.so/<workspace>/<Title>-<id>`, `notion.so/<id>`, dashed ids):
  icon, title, when it was last edited and by whom (the name needs the user
  capability on the integration; without it only the time shows).
- Database rows (a page that lives in a database, also `?p=<id>` peek links):
  the title and up to four of the row's properties (status, select, people
  and date first, then the others such as multi-select, checkbox, number;
  alphabetical within a kind) as text chips.

Only a page shared with the integration can be read. A link to a page that is
not shared shows how to share it (Connections in the page's menu).

## Panels and writes

- **Sign-in** (the card's "Add token" button): explains the steps. Create an
  internal integration at notion.so/profile/integrations (the "Open Notion
  integrations" button), paste its token into Settings, share the pages, then
  press "Check token", which asks Notion whether it accepts the token. A
  rejected token (401) shows the panel again with the reason. There is no
  OAuth sign-in and no Sign out: clear the setting to remove the token.
- **Page** (the card's "Open panel" button): the page in full with its
  properties and body (paragraphs, headings, lists, to-dos, quotes, code and
  dividers as text, other blocks as a placeholder; the first 50 blocks only),
  Refresh, Open in Notion and a comment form.
- **Save to Notion** (a message's menu): opens the new row form with the
  message as the title (its first line) and details, a database picker (the
  databases shared with the integration) and, when the database has a URL
  property, the message link stored in it. It needs the `messages:read` grant.
- **`/notion [title]`** (a slash command): the same form from the text after
  the command, or from the text in the composer. After saving, the link to the
  new page goes into the composer when the host still has it; otherwise the
  panel shows the link.

Every write asks first: the first press shows a confirmation and sends
nothing; only the second press ("Post", "Save now") reaches Notion. Keep
editing goes back to the form with your text kept. Comments and rows are
written by the integration, not by you.

## Limits

No polling and no timers: a card is fetched when it is shown and the host
caches it for a minute. The plugin keeps only the names of the last 64 people
it looked up. A 429 shows Notion's `Retry-After`; nothing retries by itself.
Public `*.notion.site` links are not previewed: the host matches link patterns on
exact hosts, so a subdomain cannot be registered.
