# Licensing

What is under which licence, what ships inside the app, and how to check it.
The short version: the app is MPL-2.0, the plugin API and SDK are
Apache-2.0 OR MIT, the docs are CC-BY-4.0, all bundled third-party code is
permissive, and every bundled asset is original or carries its licence next to
it.

## Repository licence map

| What | Licence | Where it is stated |
| --- | --- | --- |
| App and host-side crates (`apps/desktop`, the app binary, plus the 27 crates under `crates/`) | `MPL-2.0` | `LICENSE`, each `Cargo.toml` (`license.workspace = true`) |
| Plugin API (`crates/plugins/parla_client_plugin_api`) | `Apache-2.0 OR MIT` | its `Cargo.toml`, `LICENSE-APACHE`, `LICENSE-MIT` |
| Plugin SDK (`plugins/client/sdk-rust`) | `Apache-2.0 OR MIT` | its `Cargo.toml`, `LICENSE-APACHE`, `LICENSE-MIT` |
| Example plugins (`plugins/client/examples/hello-command`, `plugins/client/examples/todo-check`) | `Apache-2.0 OR MIT` | its `Cargo.toml`, `LICENSE-APACHE`, `LICENSE-MIT` |
| Test-only plugin guests (`plugins/client/examples/test-guests/*`) | `MPL-2.0` | guest workspace `Cargo.toml` |
| Documentation (`docs/`, `site/content/docs/`, prose files) | `CC-BY-4.0` | `LICENSE-DOCS`, docs index, `NOTICE` |
| Original artwork, themes, keymaps, settings templates, screenshots | `MPL-2.0` | `NOTICE` |
| Notification sounds and ringtones | `CC0-1.0` | `assets/sounds/README.md`, `NOTICE` |
| Bundled JetBrains Mono (default code font) | `SIL OFL 1.1` | `assets/fonts/JetBrainsMono-OFL.txt` |
| Bundled test fonts | `SIL OFL 1.1` | licence text beside each font in `crates/desktop/ui_testing/fonts/` |
| Third-party crates and native libraries | permissive licences only | `deny.toml`, `NOTICE`, release `NOTICE` |

Both Cargo workspaces (`/` and `plugins/client/`) inherit `license = "MPL-2.0"`;
only the three permissive plugin crates override it. No crate is missing a
licence field.

## Bundled assets

| Path | What it is | Origin | Licence | Licence location |
| --- | --- | --- | --- | --- |
| `assets/brand/logo*.svg` | Parla logo | Original | MPL-2.0 | `NOTICE` |
| `assets/icons/app/*.png`, `Parla.icon`, `Assets.car` | App icons, and the macOS 26 icon bundle with its compiled catalog | Generated from the logo | MPL-2.0 | `NOTICE` |
| `assets/icons/tray/*` | Tray icons | Generated from the logo | MPL-2.0 | `NOTICE` |
| `assets/icons/ui/*.svg` | 106 line icons | Original, drawn for Parla | MPL-2.0 | `NOTICE` |
| `assets/themes/*.json` | Built-in themes | Original | MPL-2.0 | `NOTICE` |
| `assets/keymaps/*.json` | Default keymaps | Original, Zed file format | MPL-2.0 | `NOTICE` |
| `assets/settings/*` | Settings templates | Original | MPL-2.0 | `NOTICE` |
| `assets/sounds/*.wav` | Notification sounds and ringtones | Synthesised by `scripts/gen-sounds.ts` | CC0-1.0 | `assets/sounds/README.md` |
| `crates/desktop/ui_testing/fonts/*.ttf` | Noto Emoji subset | Upstream releases | OFL-1.1 | OFL text beside each family |
| `crates/desktop/ui_testing/baselines/**` | 398 app screenshots | Rendered from `FakeProvider` | MPL-2.0 | `NOTICE` |
| `site/public/favicon.svg` | Website icon | Parla logo | MPL-2.0 | `NOTICE` |
| `site/public/shots/*.webp` | Website screenshots | Rendered from the baselines | MPL-2.0 | `NOTICE` |
| `crates/core/domain/src/test_support/{solved.png,party.gif}` | Test emoji | Generated 32 px images | MPL-2.0 | `NOTICE` |
| `crates/providers/slack/markup/src/emoji_table.rs` | Emoji names generated from iamcal/emoji-data v16.0.0 | Upstream release | MIT | `crates/providers/slack/markup/EMOJI-DATA-LICENSE`, `NOTICE` |
| `crates/providers/*/tests/fixtures/**` | 259 API samples | Synthetic or redacted; no real accounts | MPL-2.0 | `NOTICE` |

The one third-party logo is
`crates/providers/slack/provider/assets/provider-logo.svg`, the Slack logo, a
trademark of Slack Technologies, LLC, used only to identify that service (see
`NOTICE`). No other Slack artwork, sound, font, icon, colour or screenshot is
bundled. The icon
and sound provenance is asserted by the commits that introduced them (the icon
set and the sound generator); the licensing check in `scripts/licensing.test.ts`
fails on a Slack path or name under `assets/` or `site/public/`.

## Site dependencies

`mise run deny:site` (CI's `deps-site` leg) runs `bun audit --audit-level=high`
in `site/` and checks every installed npm package, prod and dev, against the
same `deny.toml` allow list (`scripts/site-licenses.ts`). Packages outside it
are listed in `site/license-exceptions.json`, each with its exact licence and a
reason: BlueOak-1.0.0 helpers, the OFL-1.1 fonts, sharp's LGPL libvips (build
time only), and the dev-only Lighthouse tooling (FSL-1.1-Apache-2.0,
PSF-2.0).

## Rust dependencies

`cargo deny check` passes `advisories`, `bans`, `licenses` and `sources` for
the root workspace and for the `plugins/client/` workspace (the latter reads the root
`deny.toml`, which cargo-deny finds by walking up).

The root graph has 1,110 packages: 24 local crates and 1,086 from crates.io.
Every licence is in `deny.toml`'s allow list; no allow entry is unused by the
root graph.

| Licence family | Packages | Notes |
| --- | --- | --- |
| MIT / Apache-2.0 | 923 only, 1,003 include | The bulk of the graph |
| BSD-2-Clause, BSD-3-Clause, ISC, Zlib, 0BSD, BSL-1.0 | 35 only, 92 include | Permissive |
| Unicode-3.0 | 44 | ICU4X, `unicode-ident`, `unicode-properties`, `emojis`; attribution in `NOTICE` |
| MPL-2.0 | 7 external + 23 local | `cbindgen`, `cssparser`, `cssparser-macros`, `dtoa-short`, `dwrote`, `option-ext`, `selectors`; unmodified, source on crates.io |
| Unlicense | 14 | `Unlicense OR MIT` in practice |
| CC0-1.0 / MIT-0 / CDLA-Permissive-2.0 | 3 / 2 / 1 | `dunce`, `notify`, `aws-lc-sys`, `webpki-root-certs`; CDLA text in `NOTICE` |
| WTFPL, blessing | 1 | SQLCipher's bundled libtomcrypt only |

Two packages offer a copyleft option, and the permissive branch is used:
`self_cell` is `Apache-2.0 OR GPL-2.0-only`, and `r-efi` is
`MIT OR Apache-2.0 OR LGPL-2.1-or-later`. There is no GPL-only, AGPL or SSPL
dependency.

The app statically links four native libraries. Their versions are pinned by
the lockfile and their licences are recorded in `NOTICE`; `cargo about`
includes the licence texts in the bundled `NOTICE`.

| Native library | Crate | Licence |
| --- | --- | --- |
| AWS-LC (BoringSSL/OpenSSL heritage) | `aws-lc-sys` 0.47.0 | ISC and Apache-2.0 |
| OpenSSL 3.6.3 | `openssl-src` 300.6.1+3.6.3 | Apache-2.0 |
| SQLCipher 4.20.0, SQLite 3.54.1, libtomcrypt 1.18.2 | `sqlcipher-src` 420.0.0 | BSD-3-Clause, public domain, WTFPL/blessing |
| libopus 1.6.1 | `opusic-sys` 0.7.7 | BSD-3-Clause plus its patent licences |

Vendored source is covered by its own notice: the Chime signalling protobuf
in `crates/desktop/chime_signal` (Apache-2.0, `crates/desktop/chime_signal/NOTICE`) and the
gpui-ce text system in `crates/desktop/ui_testing` (Apache-2.0,
`crates/desktop/ui_testing/NOTICE`). `gpui-fast`, `gpui-fast-web` and
`gpui-fast-macos` are vendored from crates.io under `third_party/gpui` (Apache-2.0, the `LICENSE`
file in each crate, no upstream NOTICE); the build change is explained in
`third_party/gpui/README.md`. A Parla change to any of them is a patch in
`third_party/gpui/patches`, which states the modification as Apache-2.0 section
4(b) asks. The directory is not a workspace member and keeps its upstream
licence, not `MPL-2.0`.
`notify` 9.0.0 is vendored under `third_party/notify` (CC0-1.0,
`third_party/notify/notify/LICENSE-CC0`) with one patch in
`third_party/notify/patches`, explained in `third_party/notify/README.md`; it is
not a workspace member either and keeps its CC0-1.0 licence.
`gpui-base` 1.0.0 is vendored under `third_party/gpui-base` (Apache-2.0,
`third_party/gpui-base/gpui-base/LICENSE-APACHE`, no upstream NOTICE) with one
patch in `third_party/gpui-base/patches`, explained in
`third_party/gpui-base/README.md`; it is not a workspace member either and keeps
its Apache-2.0 licence.

## JavaScript dependencies

`site/` has 768 installed packages (`bun install --frozen-lockfile`). All are
permissive except the four build-only cases below, none of which is shipped in
the site output.

| Licence | Packages | Notes |
| --- | --- | --- |
| MIT | 641 | Includes Astro, React, Fumadocs, Tailwind, Turbo, TypeScript |
| ISC | 40 | Includes Lucide icons, which do appear in the built site |
| Apache-2.0 | 27 | Includes Lighthouse |
| BSD-2-Clause / BSD-3-Clause | 32 | |
| BlueOak-1.0.0 | 12 | |
| MPL-2.0 | 4 | `axe-core`, `lightningcss`, its darwin binary, `satori` |
| OFL-1.1 | 3 | `@fontsource/inter`, `@fontsource-variable/inter`, `@fontsource-variable/jetbrains-mono`; the built site serves these fonts |
| CC0-1.0, 0BSD, PSF-2.0, MIT OR CC0-1.0 | 7 | Permissive |
| FSL-1.1-Apache-2.0 | 1 | `sentry` CLI, dev-only through `@lhci/cli` -> Lighthouse; never run by the site build |
| LGPL-3.0-or-later | 1 | `@img/sharp-libvips-darwin-arm64`, build-only through `sharp`; not in the output |

The website's third-party content is therefore Inter and JetBrains Mono
(OFL-1.1) and Lucide icons (ISC), both named in `NOTICE`.

## How to check

```sh
# Rust: policy for both workspaces, then the licence inventory
mise exec -- cargo deny check
mise exec -- cargo deny list
(cd plugins && mise exec -- cargo deny check && mise exec -- cargo deny list)

# The bundled NOTICE: project notice plus generated crate licences
mise run release:notice        # writes target/release-assets/NOTICE

# JavaScript: install exactly the lockfile, then read every package.json
(cd site && bun install --frozen-lockfile)
# Then read `license` from each site/node_modules/**/package.json; a package
# without a permissive licence is a finding, not a silent pass.

# Repo guard: licence files, NOTICE coverage, asset provenance, Cargo fields
bun test scripts/licensing.test.ts
```

`deny.toml` and `about.toml` must stay in step: a new licence in the graph is
added to both (and documented here), and an allow entry no crate uses any more
is removed. `cargo deny check` warns about unused allowances.
