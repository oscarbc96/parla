# Sections fixtures

- `0001` to `0007`: redacted web-client captures (2026-12-11; `0007`, a move to
  last, 2026-12-12; synthetic ids are per capture), see
  `docs/providers/slack/web-client/sections.md`.
- `hand-built-list.json`: HAND-BUILT, shapes only, UNVERIFIED. The
  `users.channelSections.list` call was not captured (a direct call answered
  `invalid_auth`), so this body is assembled from the event shapes
  (`channel_section_upserted`) and the public shape of channel sections. It is
  deliberately shuffled (not in list order) and mixes system section types
  with `standard` ones. Replace it with a capture when one exists.
- `hand-built-list-starred.json`: HAND-BUILT like the list above (shapes only,
  UNVERIFIED, synthetic ids), with the `stars` section holding conversation ids.
