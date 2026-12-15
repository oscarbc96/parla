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

Reads only; the plugin never writes to Linear.
