# Excalidraw whiteboards

A Parla plugin that recognises Excalidraw links in messages, makes new live
drawing rooms and shows a preview of shared drawings.

This plugin is not made by, affiliated with or endorsed by Excalidraw. It
uses the Excalidraw name only to say which service it works with, and it
ships no Excalidraw logo.

## Credits

[Excalidraw](https://github.com/excalidraw/excalidraw) is MIT licensed
(Copyright (c) 2020 Excalidraw). The link formats, the share-link encoding and
the room link generation in this plugin follow its source
(`packages/excalidraw/data/encode.ts`, `packages/excalidraw/data/encryption.ts`
and `excalidraw-app/data/index.ts`).

## What it does

- Excalidraw links in messages become cards: `https://excalidraw.com/#json=...`
  (a shared drawing, with a thumbnail when it can be fetched) and
  `https://excalidraw.com/#room=...` (a live whiteboard). Each card has **Open
  in panel** and **Open in window** (only where the app has an embedded web
  view, today macOS) and **Open in browser**.
- `/excalidraw` puts a new live-room link in the composer (you press Send) and
  opens it in the panel where that is available. The room id and key are made
  locally; no request is sent.

## What leaves the machine

- For a `#json=` link the plugin asks `json.excalidraw.com` for the encrypted
  drawing by its id, decrypts it here and draws the thumbnail. The key after
  the comma stays in the link and is never sent or logged. If the request or
  the decryption fails the card simply has no thumbnail. A scene over 512 KiB
  of JSON is not previewed: the guest runs on an interpreter under a 5 s render
  deadline.
- The whiteboard itself is a web view of `excalidraw.com`, drawn by the app;
  the plugin never sees the page.
- A `#room=` card makes no request.

## What is in this crate

- `link`: parses `#json=` (shared snapshot) and `#room=` (live room) links,
  for excalidraw.com or a self-hosted origin.
- `room`: makes a new live-room link locally from random bytes, like
  Excalidraw's own `generateCollaborationLinkData`. No network.
- `scene`: decrypts and reads a shared snapshot (AES-128-GCM, deflate).
- `thumb`: draws a small, script-free SVG preview of a scene.
- `cards`, `strings` and `lib`: the card trees, the catalog strings and the
  plugin export.

The icon is a generic whiteboard glyph; the plugin ships no Excalidraw logo.
