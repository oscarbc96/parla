# Slack web-client notes

Everything Parla knows about the undocumented web-client endpoints and
websocket events, learned from the maintainer's own redacted traffic. Not affiliated
with Slack Technologies, LLC.

One page per area: [auth](auth.md), [boot](boot.md),
[conversations](conversations.md), [messages](messages.md), [people](people.md),
[realtime](realtime.md), [huddles](huddles.md), [files](files.md),
[sections](sections.md), [canvas](canvas.md), [lists](lists.md),
[channel settings](channel-settings.md), [threads](threads.md), [pins](pins.md),
[bookmarks](bookmarks.md), [saved items](saved.md) (Later, reminders as due dates, Guardados),
[stars](stars.md), [megaphone](megaphone.md), [drafts](drafts.md), [activity](activity.md), [interactivity](interactivity.md) (app buttons, forms, shortcuts). Removing a member, adding a
person to a DM ([conversations](conversations.md)) and the profile pane
([people](people.md)) have sections in those pages. The index of every method and event is the
[catalogue](catalogue.md).

## Page format

One `###` section per method or event, drafted by `recon extract` and then
edited by hand:

- Kind (`http` or `ws`) and the request params the web client sends, noting
  which are required.
- Response shape as a table: field path, type, optional, enum values seen
  (only for `type`, `subtype`, `error`).
- Errors seen, rate-limit tier if observed, and the fixture path.

Update the catalogue row in the same change. All fixtures and pages must pass
`mise run recon:check -- docs/providers`. The check also fails on any URL whose host is
not a placeholder (`example.com`, `example.test`, ...) and on long free-text fields
(title, footer, fallback, ...) that are not lorem ipsum. The redactor rewrites both.
On any `*.slack.com` host a `/t/<slug>` path keeps a workspace name and
`/login/<code>` or `/shared_invite/<code>` a secret: the slug becomes `workspaceN`
and the code `REDACTED`, and the check flags the originals. An ID counts wherever
no letter or digit touches it, so `key_<id>` and `<id>_<id>` are rewritten and flagged too.

## How to add a section

Follow the `web-client-recon` skill (`.agents/skills/web-client-recon/SKILL.md`).
