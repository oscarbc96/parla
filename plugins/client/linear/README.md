# Linear

A Parla renderer that previews linear.app links over Linear's GraphQL API. The
plugin has a network grant for `api.linear.app` and `linear.app`; it runs no
local program. It uses your own personal API key, kept in the system keychain
through the host's `secrets` API.

## What it shows

- Issues (`linear.app/<workspace>/issue/ENG-123`): identifier, title, status,
  assignee, priority and labels.
- Projects (`linear.app/<workspace>/project/<name>-<id>`): name, status,
  progress, lead and target date.
- Cycles (`linear.app/<workspace>/team/ENG/cycle/12`): number, dates and
  progress.

## Panels and writes

- **Sign-in** (the card's "Sign in" button): paste a personal API key from
  linear.app/settings/account/security. The key is checked with Linear before
  it is kept, and Sign out deletes it. It is never logged or shown again.
- **Issue** (the issue card's "Open panel" button): the issue in full with its
  latest comments, and Refresh, Open in browser, Comment, Change status and
  Change assignee.
- **Create Linear issue** (a message's menu): opens the new issue form with
  the first line of the message as the title and the message plus its link as
  the description. It needs the `messages:read` grant.

Every write asks first: the first press shows a confirmation and sends
nothing; only the second press ("Post", "Confirm", "Create now") reaches
Linear. Keep editing goes back to the form with your text kept.
