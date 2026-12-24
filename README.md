<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/logo-mark-dark.svg">
    <img src="assets/brand/logo-mark-light.svg" alt="Parla logo" width="96" height="96">
  </picture>
</p>

<h1 align="center">Parla</h1>

<p align="center">
  An open-source, low-resource desktop client for Slack, written in Rust.
  <br>
  macOS, Linux and Windows. One process, no browser engine for your messages, no telemetry.
</p>

<p align="center">
  <a href="https://oscarbc96.github.io/parla/"><strong>Website</strong></a> ·
  <a href="https://oscarbc96.github.io/parla/docs/">Docs</a> ·
  <a href="https://oscarbc96.github.io/parla/docs/install/">Install</a> ·
  <a href="https://oscarbc96.github.io/parla/docs/keymap/">Keymap</a> ·
  <a href="https://oscarbc96.github.io/parla/docs/troubleshooting/">Troubleshooting</a>
  <br>
  <a href="https://oscarbc96.github.io/parla/es/">Español</a> ·
  <a href="https://oscarbc96.github.io/parla/ca/">Català</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/conversation-dark.png">
    <img src="assets/screenshots/thread-light.png" alt="A busy channel in Parla, with the sidebar on the left and code, reactions and replies in the messages." width="820">
  </picture>
</p>

> **Unofficial.** Not created by, affiliated with, or supported by Slack
> Technologies, LLC. Use at your own risk.

**[Download](#download)** · **[Try it and tell us what breaks](#help-test-it)**

## How light is it

Parla and the official client, side by side on one Mac, signed in to the same
two workspaces:

| | Parla | Official client |
|---|---:|---:|
| Memory, left idle for 10 minutes | about 110 MB | about 620 MB |
| Memory, switching channels | about 80 MB | about 1 GB |
| Processes | 1 | 7 |
| App size on disk | 92 MB | 312 MB |

Measured on 2026-12-21 with a beta of 0.0.31 and version 4.51.180 of the official
client, on a Mac that was busy with other work and with Parla freshly started
for the switching row. Read it as an order of magnitude, not a benchmark. Calls
need more memory and are not in the table. The
[method, every number and the script](docs/perf/compare.md) are here, so you
can repeat it on your machine.

## What it does

- **Native speed.** Drawn on the GPU with
  [GPUI Fast](https://github.com/longbridge/gpui-fast) and
  [gpui-kit](https://github.com/longbridge/gpui-kit). Switching and search
  never wait on a browser engine.
- **Low memory.** One process, one UI thread, and an encrypted local cache
  whose size you set.
- **Many workspaces.** Every workspace stays signed in, with a switcher,
  per-workspace badges and one unified unreads view.
- **Keyboard first.** Quick switcher, command palette, jump to unread, and a
  JSONC keymap where every action has a stable name.
- **Calls, files and quiet notifications.** Live calls in the sidebar,
  in-place image and video previews, and per-conversation notification levels.
- **Themes.** JSON themes that hot reload. Override one token or a whole
  palette.
- **Local MCP server.** AI agents on the same machine can read your sessions,
  and write only after you confirm (by default). Off by default and local only.

<p align="center">
  <img src="assets/screenshots/search.png" alt="Search results in Parla." width="410">
  <img src="assets/screenshots/call.png" alt="A live call in Parla with a shared screen and four people." width="410">
</p>

See the [docs](https://oscarbc96.github.io/parla/docs/) for the full tour. The
people and messages in the pictures are made up.

## Status

In early development, with frequent releases. Expect rough edges, and keep the
official client installed for now. macOS is the supported platform. The Windows
and Linux builds are newer, some features are still macOS only, and they need
testers most. [Known limits and fixes](https://oscarbc96.github.io/parla/docs/troubleshooting/)
are in the docs.

## Download

Every release on
[GitHub Releases](https://github.com/oscarbc96/parla/releases) has:

- **macOS** 14 or later: one universal `.dmg` for Apple silicon and Intel,
  self-signed.
- **Linux** x86_64 and arm64: a `.deb` for Debian and Ubuntu, and an `AppImage`
  for other distributions. Not signed.
- **Windows** x86_64 and arm64: a `setup.exe` installer for your user. Not signed, so
  SmartScreen warns on the first run.

The first launch takes one extra step, because the builds are not signed by
Apple or Microsoft yet:

- **macOS 15 or later:** open Parla once, then go to System Settings > Privacy &
  Security and click **Open Anyway**. On macOS 14, Control-click Parla and choose
  **Open**.
- **Windows:** in the SmartScreen window, click **More info**, then
  **Run anyway**.
- **Debian 13, Ubuntu 24.04 or later:** `sudo apt install ./Parla-*.deb`.
- **AppImage:** `chmod +x Parla-*.AppImage`, then run it. It needs
  glibc 2.39 or newer.

Check the download [against its checksum](#checksums-and-installing) first.

## Help test it

Parla needs people who use it for a real working day. You do not have to write
code:

1. [Install it](#download) and use it next to the official client.
2. Something broke? [Report a bug](https://github.com/oscarbc96/parla/issues/new?template=bug_report.yml).
3. Something missing that sends you back to the official client?
   [Tell us in Discussions](https://github.com/oscarbc96/parla/discussions/new?category=ideas).
   That is the most useful thing you can send.

If you like where it is going, a star helps other people find it.

## Code signing policy

Parla is applying for free Windows code signing from SignPath Foundation.
Windows releases are not signed yet. Read the
[code signing policy](docs/CODE_SIGNING.md), also on the website in
[English](https://oscarbc96.github.io/parla/docs/code-signing/),
[Español](https://oscarbc96.github.io/parla/es/docs/code-signing/) and
[Català](https://oscarbc96.github.io/parla/ca/docs/code-signing/).

## Checksums and installing

`SHA256SUMS` in each release lists the checksums. The
[install guide](https://oscarbc96.github.io/parla/docs/install/) covers the
first launch on each system and building from source.

## How sign-in works

Parla signs in with **your own Slack web session**, the same approach
[emacs-slack](https://github.com/emacs-slack/emacs-slack) and
[wee-slack](https://github.com/wee-slack/wee-slack) use. You log in to Slack
once (in an embedded login window, or by pasting a token and cookie from your
browser), and the client then talks to Slack as your web browser does. There
is no Slack app to create and no admin approval step, and it works across any
number of your devices, with typing indicators, presence and unread counts.

**This uses endpoints Slack does not document, and a session token that is
your full account access.** Read the
[privacy notice](https://oscarbc96.github.io/parla/docs/privacy/) and
[sign-in guide](https://oscarbc96.github.io/parla/docs/sign-in/) before you
rely on it. It may break your employer's IT policy, and Slack may change how
its web client works and break sign-in at any time.

## Contributing

Bug reports and pull requests are welcome. Start with
[CONTRIBUTING.md](CONTRIBUTING.md). Report security issues privately, as
described in [SECURITY.md](SECURITY.md). Never paste tokens, cookies or
unredacted logs into an issue.

## Licence

[MPL-2.0](LICENSE). The plugin API and SDK are `Apache-2.0 OR MIT`
([LICENSE-APACHE](LICENSE-APACHE), [LICENSE-MIT](LICENSE-MIT)), and the docs
are `CC-BY-4.0` ([LICENSE-DOCS](LICENSE-DOCS)). Bundled assets and third-party
software are listed in [NOTICE](NOTICE); see [TRADEMARKS.md](TRADEMARKS.md)
for the trademark notice.
