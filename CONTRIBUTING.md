# Contributing to Parla

Not created by, affiliated with, or supported by Slack Technologies, LLC.

Read `AGENTS.md` first. It has the project rules in short form, and
`docs/design/` holds the design system.

## CLA

Contributions need a signed CLA (`CLA.md`). CLA Assistant asks you to sign once on
your first pull request. Code under another licence must keep its header and be listed in `NOTICE`.
Never copy code from GPL-licensed projects such as Zed.

## Workflow: local green is the gate

1. `mise install` then `hk install --mise` (once per clone).
2. Work on a short-lived branch, test first (write the failing test, see it fail,
   make it pass).
3. `mise run build`, `mise run lint` and `mise run test` must pass locally;
   `mise run gates` runs the whole list (also clippy, visual, perf tests, i18n,
   site translations, repo tests) and writes `target/gates/summary.md` for the
   PR (`--quick` for the first four). For hot paths run `mise run perf:suite`
   and paste `target/perf/suite.md` into the Performance section;
   `mise run perf:ab` builds the merge base and your checkout, each into a
   folder of its own under `target/perf-ab/` whatever `CARGO_TARGET_DIR` says
   (both are removed afterwards, so each run builds both from scratch), runs
   the two binaries in turn (base, head, base, head) with the same arguments
   and writes a before/after table with each side's min to max and both binary
   checksums to `target/perf/ab.md` (flags more than 10% worse, past a
   per-metric absolute floor, or over budget; medians from noisy runs only are
   not judged). Metrics and scenarios only one side has are listed as not
   compared, and one only your checkout has is still flagged over budget (a
   scenario one side does not know is measured on the other only). It
   stops with an error when both binaries are the same although the sources
   differ, when nothing could be compared, when a scenario reports no metrics,
   when neither side knows a scenario, or when `--runs` is not a positive whole
   number. `mise run test:affected` runs nextest
   for only the changed crates and their dependents. Set `PARLA_SCCACHE=1`
   (with `sccache` installed) to opt in to sccache as the rustc wrapper; it
   is off by default. `mise run check:windows` compile-checks and lints the
   Windows-only code (`settings`, `mcp`) for `x86_64-pc-windows-msvc` from any
   host; run it when you touch `cfg(windows)` code. `mise run web:check`
   checks the crates the web client shares (`protocol`,
   `call_crypto`, `domain`, `store`, `effects`, `settings`, `i18n`, `themes`,
   `write_confirm`, `components`) for `wasm32-unknown-unknown`; run it when
   you touch them. Use `web_time::Instant` instead of `std::time::Instant`,
   and keep OS code behind the `settings/fs` and `components/native` default
   features. The hk
   pre-commit and pre-push hooks enforce this.
   Tools are pinned to exact versions in `mise.toml`, and Renovate proposes
   their bumps. Task code has one home: `mise.toml` holds one-line tasks (one
   command, plus `depends`, `env` and `description`); shell logic is a file
   task in `mise-tasks/<group>/<name>` (`<group>:<name>`, executable, with a
   `#MISE description="..."` header); `scripts/` holds the Bun tools and their
   tests (`mise run test:repo` enforces the layout). Before a push, a check compares your commits and diff with a
   private list of terms kept outside the repo (`$PARLA_DENYLIST` or
   `~/.config/parla/denylist.txt`, one term per line); it prints counts only
   and is skipped when no list exists.
4. Open a pull request with `.github/pull_request_template.md` filled in
   (the `pr-template` check enforces it; `mise run lint:pr-body` runs it
   locally): summary, plan task, type, screenshots and the visual-diff
   report for UI changes, perf numbers for hot paths,
   tests, docs, checks run, security. Outside
   contributors are merged after the maintainer's review; the maintainer
   self-merges features once they are green locally (squash merge, signed
   commits).
5. CI re-runs the checks on Linux, macOS and Windows (see "CI" below);
   `mise run check:windows` covers the Windows-only code locally. A red run
   is fixed forward.

Small fixes and docs may go straight to `main` for the maintainer.

### CI

`ci.yml` maps the diff to the parts of the repo it touches and runs only
those jobs; `ci-ok` is the one required check. A push to main (already
verified by its pull request) runs only the jobs that save caches (`test`,
`web-build`, `site`), not `lint`, `deps`, `ui`, `web-check` or
`web-test-browser` (`lean` in `scripts/changes.ts`); the nightly run (02:23
UTC) and a manual dispatch run everything. A release-please pull request that
changes only versions and changelogs runs the Linux legs alone, no macOS or
Windows (`version_only` in `scripts/changes.ts`; any other changed line runs
every OS). A new push to a pull request cancels its previous run; runs on
`main`, tags and the nightly are never cancelled. The Rust jobs are matrices
(`scripts/repo-config.test.ts` asserts their shape):

| Job | Runners | Runs |
| --- | --- | --- |
| `test` | `ubuntu-latest` | `mise run clippy`, then the whole suite (`mise run test -- --profile ci`) |
| `test` | `macos-latest` | `mise run clippy`, then only the crates with macOS-only code (`--profile ci-macos`, whose `default-filter` in `.config/nextest.toml` lists them), then `mise run test:visual` and `mise run test:e2e` (Metal) |
| `test` | `windows-latest` | `mise run clippy`, then only the crates with code gated on Windows or Unix (`--profile ci-windows`, listed the same way) |
| `web-check` | `ubuntu-latest` | `mise run web:check`: `cargo check` of the shared crates for `wasm32-unknown-unknown`, then `mise run web:call-clippy`: clippy with warnings denied on the call module (`apps/web/call`) |
| `web-test-browser` | `ubuntu-latest` | `mise run web:test-browser`: the browser-side crates' `wasm-bindgen-test` tests (today `native_web`, the real `sessionStorage`) in headless Chrome |
| `ui` | `ubuntu-latest`, `windows-latest` | `mise run test:visual` and `mise run test:e2e` on lavapipe, Windows in two halves (macOS runs them inside `test`: its runners are scarce, and one job compiles the tree once) |
| `deps` (`rust` leg) | `ubuntu-latest` | `cargo deny check` (`mise run deny:rust`), when a `Cargo.toml`, `Cargo.lock` or `deny.toml` changes |
| `deps` (`site` leg) | `ubuntu-latest` | `mise run deny:site`: `bun audit --audit-level=high` and every npm license (prod and dev) against `deny.toml`'s allowlist, when `site/bun.lock`, `site/package.json`, `site/license-exceptions.json`, `scripts/site-licenses.ts` or `deny.toml` changes |

Jobs show as `test-<os>`, `ui-<os>` (`ui-windows-latest-1` and `-2`), `deps-<leg>`, `web-check` and `web-test-browser`; a manual
dispatch runs every leg (a push to `main` runs the lean set above). `test`, `ui` and the
`Visual baselines` workflow build dependencies at `opt-level = 1`
(`test-build` in `.github/actions/setup`): the visual tests spend their time in dependencies. `mise run deny` runs both `deps` legs locally.
A site package whose license is outside the allowlist goes in
`site/license-exceptions.json` with its exact license string and a reason
(a trailing `*` covers a family of platform packages).

`ci.yml` does not package the app. A pull request that changes a packaging
input (`apps/desktop/macos/`, `assets/icons/app/`, `mise-tasks/release/`,
`.github/actions/`, the app's own manifest and build script, the release
workflows) runs `release-build.yml` instead. On a pull request it builds,
packages and self-signs the macOS arm64 app only. Add the `release-build-full`
label to build everything, as a `desktop-v*` tag and a manual dispatch do:
every macOS variant, and the Linux and Windows packages for x86_64 and arm64,
each on a native runner (`ubuntu-24.04` and `ubuntu-24.04-arm`, `windows-2025`
and `windows-11-arm`), with one release Cargo cache per target
(`release-<target>`). Adding any other label starts no work. A `preflight` job
checks the tag, the version and the plugin index key first, so a bad tag starts
no macOS or Windows runner. `publish` runs only on a tag. A Linux or Windows
package that did not build is left out of the release, and the `all-platforms`
job then fails the run and names it. The arm64 Linux job adds 16 GB of swap,
because the fat LTO link does not fit in that runner's memory.

The root `Cargo.toml`, `Cargo.lock` and `mise.toml` do not start
`release-build.yml`, `ios.yml` or `android.yml` on a pull request (`ios.yml`
and `android.yml` still run them on a push to `main`). CI builds the debug
profile on Linux, macOS and Windows, but a dependency, toolchain or
release-profile change is first built with the release profile, on the x86_64
macOS, arm64 Linux and arm64 Windows targets, and as the iOS and Android apps,
only after merge: the apps on the push to `main`, the desktop on the release
tag or a manual `Release build` dispatch. A pull request that changes any of
them should dispatch `Release build` by hand on its branch
(`gh workflow run release-build.yml --ref <branch>`) before merging.

A crate that gains `target_os = "macos"` code must join the `ci-macos`
filter, and one that gains `cfg(windows)`, `cfg(unix)` (or `cfg!`,
`cfg_attr`) or `target_os = "windows"` code the `ci-windows` filter; the repo
test fails otherwise, so no test runs on no runner. Code that differs on
Windows without a cfg (path separators, drive letters) is tested only where
its crate is in the filter.

Caches (`.github/actions/setup`): only `main` saves the Cargo cache, one entry
per OS for the debug builds (the `test` job saves it under the key `rust`; the Linux `ui` job and the
`Visual baselines` workflow restore it with `rust-cache-save: "false"`), and
one for the release build, macOS arm64 only (`release-aarch64-apple-darwin`; the
other release targets use `rust-cache: "false"`, since six entries would fill
the 10 GB repo quota and evict the mobile entries). After a
build input changes (`Cargo.lock`, a `Cargo.toml`, the Rust pin in
`mise.toml`, Cargo config, the setup action), dispatch `release-build.yml` on
`main` before tagging a release, so the tag restores the warm arm64 cache
instead of building fat LTO from cold (`macos-build` allows 90 minutes for a
cold build). The server workspace (`apps/server`, its own `Cargo.lock`) has its
own entry, keyed by that lock (`rust-cache-server`, used by `server.yml`), and
the browser app's three CI jobs (`web-check`, `web-test-browser`, `web-build`)
share one `web-build` entry that only `web-build` saves, and the setup action's
`rust-cache-plugins: "false"` leaves the client plugin workspaces out of them;
the release workflows build the browser app in `web-dist.yml`, which restores
that entry without saving. GitHub evicts the least recently
used entries past the 10 GB repo quota.

Debugging what the app shows: `mise run app:shot -- --fixture` launches Parla on
the synthetic fixture and saves a PNG of its window under `target/shots/`
(macOS; see `.agents/skills/app-screenshot/SKILL.md`). For product screenshots,
`--env PARLA_FIXTURE=demo` opens a small English workspace of an invented company
instead. Screenshots of a real
account may hold private data: keep them local, never commit or attach them.

The README pictures come from that demo workspace: `mise run readme:shots`
(macOS with a GUI session) captures them into `assets/screenshots`, and
`mise run readme:check-shots` (a commit hook) fails when the demo workspace or
the built-in theme changed since, or an image is missing or over 150 KB. After
a visible layout change, run `readme:shots` again.

Mobile screenshots come from CI, on demand:
`gh workflow run mobile-screenshots.yml --ref <branch>` renders both apps'
main screens, light and dark, from the demo workspace, as artifacts
([docs/mobile.md](docs/mobile.md#screenshots)).

## Vendored GPUI Fast

`gpui-fast`, `gpui-fast-web` and `gpui-fast-macos` live in `third_party/gpui`, unpacked from their
crates.io packages, so Parla can patch them. The root `Cargo.toml` excludes the
directory from the workspace and points `[patch.crates-io]` at all three; the
`=` pins and the lockfile versions are unchanged. A patch is a numbered file in
`third_party/gpui/patches/<crate>/` (`NNNN-name.patch`, applied in order with
`git apply -p1`). Never edit a vendored file without
adding its patch, and keep the diff small: every bump replays it.

To bump the pin:

1. Run `mise run vendor:gpui -- <version>`. It downloads the crates from
   crates.io, checks their sha256 against the crates.io index, replaces the
   copies, applies the patches and rewrites `third_party/gpui/UPSTREAM.toml`.
   Fix any rejected hunk, or drop a patch upstream now ships.
2. Set the `=` pins in `Cargo.toml` (and `gpui_wgpu` in `ui_testing`) to the new
   version and run `cargo update` for the gpui crates; the vendored crates must
   stay without a `source` in `Cargo.lock`.
3. Run `mise run test:repo` (hashes, pins and lockfile agree) and
   `mise run vendor:gpui -- --check` (the pristine files still match crates.io).

Commit the pristine import apart from the patches where the history allows it.
Repo linters skip `third_party/`; the licence is the upstream Apache-2.0
(`docs/licensing.md`).

## Vendored notify

`notify` 9.0.0 lives in `third_party/notify` with one patch (its FSEvents
thread waits without a timeout, so an idle watcher never wakes the app); the
root `Cargo.toml` pins `=9.0.0` and points `[patch.crates-io]` at it, and
Renovate leaves it alone. Bump it by hand as `third_party/notify/README.md`
describes.

## Vendored gpui-base

`gpui-base` 1.0.0 lives in `third_party/gpui-base` with one patch (`ashpd` 0.14
instead of 0.13, so the lockfile holds no zbus with RUSTSEC-2026-0724); the root
`Cargo.toml` pins `=1.0.0` and points `[patch.crates-io]` at it. The copy goes
away with the next GPUI Fast bump: `third_party/gpui-base/README.md` says how.

## Browser app (preview)

`apps/web` is the browser app (GPUI on wasm32), served by Parla Server at
`/app/`. `mise run web:build` builds the content-hashed dist in
`apps/web/dist` (gitignored; needs the `wasm32-unknown-unknown` target, and
`wasm-bindgen` and `binaryen` come from mise). `mise run web:serve` builds it
and runs Parla Server with `--features web-client` on `127.0.0.1:8085`; open
http://127.0.0.1:8085/app/. `web:build`, and so `web:serve`, needs network
on the first run: it fetches the pinned upstream videocall client (a GitHub
fetch and its crates.io package, into the gitignored `apps/web/call/.upstream`)
for the call module; later runs reuse it. Re-run it after a change: the server embeds the dist
when it compiles. `mise run web:check` checks the shared crates for wasm32.
`mise run web:test-browser` runs the browser-side crates' `wasm-bindgen-test`
tests in headless Chrome (needs Chrome; chromedriver of its major version comes
from `PATH`, `CHROMEDRIVER=<path>` or mise; `CHROME=<path>` picks the browser).
The runner stops one test binary after `WASM_BINDGEN_TEST_TIMEOUT` seconds in
all (120 here) and reports that as "Failed to detect test as having been run",
whether a test hung or the suite was only slow.
A browser test sets `wasm_bindgen_test_configure!(run_in_browser)` and lives in
a `cfg(target_arch = "wasm32")` module of the crate's `tests/it.rs`.

`apps/web/call` is the call module (package `parla_web_call`): the browser videocall
glue on the shared guest logic (`crates/providers/native/call_guest`), built by the same
`mise run web:build` into `apps/web/dist/call` (content-hashed assets, three upstream
workers and the microphone encoder worklet), a separate wasm file the GPUI app never
links. It is its own cargo workspace, outside the root one, with its own `Cargo.lock` and
`deny.toml`, because its `[patch.crates-io]` points at the upstream `videocall-client`
the build script fetches at a pinned tag and patches (`apps/web/call/patches`) into
`apps/web/call/.upstream` (gitignored). Run `mise run web:call-prepare` once before a
plain cargo command in `apps/web/call` (`cargo check --target wasm32-unknown-unknown`).
`mise run web:call-clippy` prepares it and lints the module with warnings denied, as CI does.
A crate that is a path dependency of more than one cargo workspace (today `protocol`,
`call_crypto`, `native_call_guest`, `native_call_member`) has a fixed `version = "0.0.0"`
instead of `version.workspace = true`: they are never published, and a desktop release then
bumps only the root `Cargo.lock` (its release-please entry skips `0.0.0` packages), never the
server or call-module lock. A new shared crate needs no release-please entry; `scripts/release-please.test.ts`
derives the shared crates from the lockfiles and fails if one carries another version.
The build needs network the first time, runs `cargo deny` for the module and the workers,
and fails over the `web.call.*` ceilings in `apps/web/tests/perf_budget.toml`.
The server serves the guest call page from this module (it embeds `apps/web/dist`, call module included, with its feature `web-client`).

Screenshots of the browser app (evidence for UI changes in `apps/web`): run
`mise run web:build`, then `mise run web:shots`. It writes PNGs to
`target/web-shots/` (never commit them): `sign-in-*` and `unsupported-*`, and
from a fixture server `signed-in-*` (channel list, history and composer) and `signed-in-composer-*`
(a typed message), each in light and dark at 1280x800.
The fixture server is a local Parla Server binary (`PARLA_SERVER_BIN`, else
`apps/server/target/{debug,release}/parla-server`; build one in `apps/server`
once, the `web-client` feature is not needed) started on a free loopback port
with an empty data directory under `target/web-shots/` and a minimal environment (no `PARLA_SERVER_*` from your shell) and two dev tokens, so it seeds its demo
workspace (alice, bob, carol; `general`, `random`, `leads`). The script adds a
few messages to `general` through the API, then seeds the tab's
`sessionStorage` over the browser protocol the way the app stores a session
(no form, no extra server route) and opens `general`. Chrome serves the
`apps/web/dist` you built for `/app/`, so the shots show your build, not what
the server binary embedded. The script waits for the loader to leave, the
channel history to load and the canvas to stop changing, and fails on an app
panic. Message times are the run's clock; layout and text are otherwise the
same from run to run. `WEB_SHOTS_DEBUG=1` prints the page's console and
requests. The script starts its own headless Chrome with
`--disable-features=LocalNetworkAccessChecks,BlockInsecurePrivateNetworkRequests`:
the page and the fixture server are both loopback, and Chrome would otherwise
block the app's event socket. The flags apply to that Chrome only.

## Translations

Parla speaks English (the source), Spanish and Catalan, in the app and on the
docs site. The owner and contributors who read the language write the
translations. Every change that adds or edits user-facing text updates every
locale in the same PR: an English message in a crate's `i18n/en.ftl` also goes
into `es.ftl` and `ca.ftl`, and an English docs page also goes into its
`*.es.mdx` and `*.ca.mdx` files. Use `t!` in code, never a literal.

A large crate splits its catalog per component, one file per area:
`crates/<crate>/i18n/en.composer.ftl`, `en.timeline.ftl`, ... (and the same
for `es` and `ca`). The whole locale is still one catalog at run time, and
`mise run i18n:check` compares every component file together. Keep a small
crate in one `<code>.ftl`. The check finds every `i18n/` folder with `en.ftl`
or any `en.<component>.ftl` (the app's `apps/desktop/i18n` included). A crate
that reads another crate's catalog through a local `t!` forwarding to its
namespace (the settings window and `plugins` read the app's `parla`) has its ids
checked and counted as uses.

The client plugins carry their own text under
`plugins/client/<id>/i18n/<code>.ftl`. The client resolves those keys through
`client_plugin_host::i18n`, so a plugin's strings never live in a client
catalog. When a string belongs to a plugin, put it in that plugin; when it is
client chrome (install dialog, capability rows, plugin page), put it in the
client crate that draws it.

A machine-drafted translation is allowed only while it is marked
`i18n-draft` (`# i18n-draft` before the Fluent message, `// i18n-draft` in a
site string table, `{/* i18n-draft */}` in MDX). Drafts live on a branch until
someone who reads the language reviews them and removes the marker; the check
fails while any draft is left, so drafts never reach `main` or a release.

To add a locale, with `<code>` a language tag such as `fr`:

1. Add the entry to `i18n/locales.toml` (the one list of locales) and mirror it
   in `site/src/i18n/config.json`.
2. Add `crates/**/i18n/<code>.ftl` and `apps/desktop/i18n/<code>.ftl` (or one `<code>.<component>.ftl` per
   component file) next to every English catalog, and
   `plugins/client/*/i18n/<code>.ftl` for the client plugins.
3. Add `apps/desktop/macos/<code>.lproj/InfoPlist.strings`.
4. Add `site/src/i18n/<code>.ts` with the same keys as `en.ts`.
5. Add `site/content/docs/*.<code>.mdx` for every English page and
   `meta.<code>.json`.
6. Run `mise run i18n:check` and `mise run site:check-translations`. They list
   any file still missing; nothing else names a locale.

Run `mise run i18n:check` before every commit that touches text. The hk
pre-commit hook and CI run it too.

## Official plugins

The app carries no plugin code and no plugin packages. The official GIPHY,
KLIPY, GitHub, Linear and Notion plugins are built, packaged and released on their own
(`client-plugin-<id>-vX.Y.Z`, see "Plugin releases"). The app embeds only
their manifests and finds each package in the signed plugin index on the
`client-plugins-index` release: `index.json` and `index.json.minisig`,
verified against the public keys baked in at build time from the repository
variable `PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY` (several keys separated by
`;`, for a rotation). The trusted comment must carry the index's own
`sequence`, and the app never takes an index with a lower sequence than the
one it cached. For each plugin it picks the newest entry whose plugin API it
supports, whose `min_app` it meets and that is not blocked, downloads the
package from that entry's release tag, checks its SHA-256 and checks that the
package's `plugin.toml` names the entry's id, version and API.

The app fetches the index at launch only when an official plugin is installed
(or waits for a compatible version), when Settings > Plugins opens and when an
install starts; it never polls. The last good index is cached in the data
directory under `plugin-index/` and used offline. A build without the
variable has no index: official plugins show as not available, and installed
ones keep working.

A debug build does not need a release or the key. `mise run client-plugins:build`
builds the components and `mise run client-plugins:package` writes
`target/plugins/packages/<id>-<version>.parlaclientplugin` plus a local
`index.json`; run
`PARLA_OFFICIAL_CLIENT_PLUGINS_DIR=target/plugins/packages mise run run` to install
from those packages, unsigned, instead of the published index; the checksum
and the manifest are still verified. Release builds ignore the variable.

## UI tests

Three layers, all on `FakeProvider`, none needing a display:

- View tests: plain unit tests on components.
- Visual (golden image): `mise run test:visual` renders offscreen and compares
  with the PNG baselines in `crates/desktop/ui_testing/baselines/<os>/`.
- End to end: `mise run test:e2e`.

A failing visual test writes `target/visual/<os>/` (expected, actual and diff
images plus `report.md` and `report.html`). CI stores no artifacts: the `ui` job prints the
report into its job summary. Run `mise run test:visual:update` only when
the change is meant to alter pixels, then review the PNG diff before
committing. CI renders macOS (Metal), and Linux and Windows with wgpu on
Mesa's software Vulkan driver (lavapipe): `apt` on Linux, and on Windows the
setup action's pinned, checksummed lavapipe from mesa-dist-win with LunarG's
Vulkan loader. Linux and Windows baselines cannot be rendered on a Mac: run
the `Visual baselines` workflow with `os: ubuntu-latest` or
`os: windows-latest` (`gh workflow run visual-baselines.yml -f ref=<branch>
-f os=windows-latest`), download its `baselines-<run id>-Linux` or
`baselines-<run id>-Windows` artifact and commit the PNGs.

For PR evidence, run `mise run test:visual:shots` before and after the change:
it renders every `FakeProvider` scenario, light and dark, to
`target/visual/<os>/shots`. Attach those images and the `test:visual` report;
GitHub shows the diff of changed baselines. If nothing renders differently, add
a `UI-Unchanged: <reason>` line. Write the PR body from the template and check
it with `mise run lint:pr-body -- --body-file <file> --title "<title>" --base
origin/main`.

The site's screenshots (`site/public/shots`) are rendered from baselines listed
in `scripts/site-shots.config.json`: run `mise run site:shots` when one of them
changes (`mise run site:check-shots`, part of `mise run lint`, fails otherwise).

## Releases

The desktop app and each official plugin release independently: each is its own
release-please component (`release-please-config.json`, with
`separate-pull-requests`), with its own Release PR, changelog, tag and
environment, and it releases only when a commit touches its own files.

| Component | Path | Tag | Changelog | Environment |
| --- | --- | --- | --- | --- |
| `desktop` | `.` (excludes `plugins/`) | `desktop-vX.Y.Z` | `CHANGELOG.md` | `release-desktop` |
| `client-plugin-giphy` | `plugins/client/giphy` | `client-plugin-giphy-vX.Y.Z` | `plugins/client/giphy/CHANGELOG.md` | `release-client-plugin-giphy` |
| `client-plugin-klipy` | `plugins/client/klipy` | `client-plugin-klipy-vX.Y.Z` | `plugins/client/klipy/CHANGELOG.md` | `release-client-plugin-klipy` |
| `client-plugin-github` | `plugins/client/github` | `client-plugin-github-vX.Y.Z` | `plugins/client/github/CHANGELOG.md` | `release-client-plugin-github` |
| `client-plugin-linear` | `plugins/client/linear` | `client-plugin-linear-vX.Y.Z` | `plugins/client/linear/CHANGELOG.md` | `release-client-plugin-linear` |
| `client-plugin-jira` | `plugins/client/jira` | `client-plugin-jira-vX.Y.Z` | `plugins/client/jira/CHANGELOG.md` | `release-client-plugin-jira` |
| `client-plugin-excalidraw` | `plugins/client/excalidraw` | `client-plugin-excalidraw-vX.Y.Z` | `plugins/client/excalidraw/CHANGELOG.md` | `release-client-plugin-excalidraw` |
| `client-plugin-notion` | `plugins/client/notion` | `client-plugin-notion-vX.Y.Z` | `plugins/client/notion/CHANGELOG.md` | `release-client-plugin-notion` |
| `server` | `apps/server` | `server-vX.Y.Z` | `apps/server/CHANGELOG.md` | `release-server` |
| `web` | `apps/web` | `web-vX.Y.Z` | `apps/web/CHANGELOG.md` | `release-web` |

Each environment admits only its own tag pattern. The SDK and the examples
under `plugins/client/` are not released: a change there releases nothing. A plugin
has its own version in its `Cargo.toml` and `plugin.toml` (not the workspace
version); its Release PR bumps both and its `plugins/client/Cargo.lock` entry.

A commit counts for a component when it touches one of these paths. release-please
reads only paths under the component's folder, so code outside it counts through a
stamp file there (see "Release input stamps" below).

| Component | Paths that count |
| --- | --- |
| `desktop` | every path outside the `exclude-paths` of `.` in `release-please-config.json` (among them `plugins/`, `apps/server`, `apps/web`, `apps/ios`, `apps/android`, `crates/server` and `crates/mobile`) |
| `client-plugin-giphy` | `plugins/client/giphy` |
| `client-plugin-klipy` | `plugins/client/klipy` |
| `client-plugin-github` | `plugins/client/github` |
| `client-plugin-linear` | `plugins/client/linear` |
| `client-plugin-jira` | `plugins/client/jira` |
| `client-plugin-excalidraw` | `plugins/client/excalidraw` |
| `client-plugin-notion` | `plugins/client/notion` |
| `server` | `apps/server`; `crates/server/*`, `crates/core/protocol` and `crates/core/call_crypto` through `apps/server/inputs.sha256` |
| `web` | `apps/web`; what the browser app builds from outside it through `apps/web/inputs.sha256` |
| `ios` | `apps/ios`; the mobile bridge (`crates/mobile/ffi`, its path dependencies and the files they include) through `apps/ios/bridge.sha256` |
| `android` | `apps/android`; the mobile bridge (`crates/mobile/ffi`, its path dependencies and the files they include) through `apps/android/bridge.sha256` |

The stamps are written twice a day, so a release PR can lag behind `main`: run
`Stamps` (`gh workflow run stamps.yml`) and wait for its commit before merging a
release PR of `server`, `web`, `ios` or `android`, then let release-please update
the release PR. `docs`, `revert`, `chore` and `refactor` changes add no stamp
commit on their own. If `main` moves during a run, the run stays green but its
summary lists commits that did not land: run it again.

Every release is a patch release (`"versioning": "always-bump-patch"` in
`release-please-config.json`): a `feat` or a breaking `!` commit bumps
`X.Y.Z` to `X.Y.Z+1`, never the minor. Every component stays on 0.0.x, except
`client-plugin-klipy`, which shipped 0.1.1 and continues on 0.1.x (owner
decision, `scripts/release-please.test.ts` checks both). A `Release-As: X.Y.Z`
commit footer still overrides this, but only for the components whose files that
commit touches; a per-package `"release-as"` in the config beats a footer and
must go once that version ships.

### Docs freeze

A release that starts a new line freezes its docs by itself: the `Docs freeze`
workflow (`.github/workflows/docs-freeze.yml`, `scripts/docs-freeze.ts`) runs on
a push to `main` that changes `.release-please-manifest.json` or
`PROTOCOL_VERSION`, and opens one pull request per line with the snapshot under
`site/content/versions/<section>/<id>/` and the `versions.json` entry. It never
merges: review the snapshot and squash merge. A component starts a line when its
version becomes a plain `X.Y.0`; patch releases and pre-releases freeze nothing.
Sections: `.` is `desktop`, `apps/server` is `server`, `apps/ios` and
`apps/android` are `mobile` (the line is the higher `X.Y` of the two apps),
`plugins/client/*` are `plugins` (the line is the highest `X.Y` across all
client plugins), and a `PROTOCOL_VERSION` bump freezes `protocol` at the new
number. `apps/web` has no section of its own: its page belongs to Desktop, which
follows the desktop line. The snapshot is taken from the Release PR merge
commit, the one release-please tags. A line already listed is skipped; to redo
one (a patch release changed its docs, or a run failed) start the workflow by
hand with `workflow_dispatch` and the `section`, `id` and `ref` inputs, and
`refresh` ticked to replace an existing snapshot.

When a Release PR merges, `release.yml` tags the commit, creates a draft
release. release-please runs with the private CI GitHub App's token, not
`GITHUB_TOKEN` (which starts no workflow from a tag or release it creates), so
each tag starts only the workflow of what released, by its own `push: tags`
trigger: `release-build.yml` on `desktop-v*` and `release-client-plugin.yml` on
`client-plugin-*-v*` (once per plugin tag; no workflow or task names a plugin,
the official plugins are the directories under `plugins/client/` with a
`plugin.toml`). A manual dispatch on a tag reruns a release, and pushing a
matching tag by hand starts that release too (the environments' tag rules still
gate the signing secrets). Each publish job publishes with `GITHUB_TOKEN`, then
a separate `pages` job (`needs: publish`, only `actions: write`) dispatches `pages.yml` on `main` (a `release` event would run Pages on the tag,
which the `github-pages` environment refuses). Because the app, not
`GITHUB_TOKEN`, pushes the release branches, CI and the path-filtered
workflows (including the iOS and server release workflows' `pull_request`
runs) now run on every update of a release PR. The CI app
(`PARLA_CI_APP_ID` variable; `PARLA_CI_APP_PRIVATE_KEY`, a secret of the
`ci-app` environment, which admits only `main`) must have
Contents write and Pull requests write on the repository; only `release.yml`
and `stamps.yml` use its key, each token is limited to the `parla` repository,
only `release.yml` may ask for pull requests, and
`scripts/repo-config.test.ts` ("app token scoping") enforces that.

A new official plugin needs its package in `release-please-config.json` and
`.release-please-manifest.json` (component `client-plugin-<id>`;
`scripts/release-components.test.ts` fails without them) and one manual
step: create the GitHub environment `release-client-plugin-<id>` with the tag
rule `client-plugin-<id>-v*` and the secret
`PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY`. A plugin release
checks its version (`mise run release:version-check -- client-plugin-<id>-vX.Y.Z`
checks its crate, `plugin.toml` and lock entry), tests and packs only that
plugin (`PARLA_CLIENT_PLUGIN=<id> mise run client-plugins:test` and `client-plugins:package`),
signs the package with minisign and `PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY`
(`mise run release:client-plugin-sign`), attests it and publishes the release with
its changelog section as notes, never as latest.

A separate `update-index` job then adds the release to the signed plugin
index: `index.json` and `index.json.minisig` on the permanent release
`client-plugins-index` (never latest), signed with the same key and the
trusted comment `parla-client-plugin-index <sequence>`
(`mise run release:client-plugin-index -- client-plugin-<id>-vX.Y.Z`). The task
fetches the current index and verifies it against
`PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY`, keeps the newest entry per plugin and
api line (it never lowers a version), raises `sequence` by one, signs and
uploads it, then reads it back. The job's concurrency group
`client-plugins-index` (never cancelled in progress) runs one index update at
a time across plugins; if the read-back shows another writer, the task retries
from the fetch, up to five times, then fails. GitHub drops a pending run when
a third one queues, so each run also adds any published plugin release newer
than what the index holds: a cancelled or failed update heals on the next
plugin release. The app installs official plugins only from this index, so
publish a plugin release before a desktop app release that offers it ships.

Every upload sets `generated_at` to now and `expires` to 30 days later
(`EXPIRES_DAYS` in `scripts/client-plugin-index.ts`); an index written before
`expires` existed still parses, and gets one on its next write. The workflow
`client-plugin-index.yml` keeps it fresh and edits the block list. It runs only
on `main`, in the GitHub environment `client-plugins-index` (create it with a
`main`-only branch rule and the secret `PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY`;
the repository variable `PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY` is shared), and
in the same concurrency group `client-plugins-index` as the update job, so two
writers never race:

- **Re-sign**: every Monday 05:17 UTC (or dispatch `resign`;
  `mise run release:client-plugin-index-resign`) it signs the current index
  unchanged, with `sequence` + 1 and a new `generated_at` and `expires`.
- **Block**: dispatch `block` with the plugin `id`, an optional `version`
  (empty: every version), a `reason`, an optional `advisory` (https URL) and
  `malicious` (`mise run release:client-plugin-index-block -- <id> [--version V]
  --reason R [--advisory URL] [--malicious]`). Each `blocked` entry is
  `{ id, version?, reason, advisory?, malicious? }`; a block for the same id and
  version replaces the old one. An empty reason or a non-https advisory is
  refused.
- **Unblock**: dispatch `unblock` with `id` and the same `version` the block
  had (`mise run release:client-plugin-index-unblock -- <id> [--version V]`);
  an id and version with no block is an error.

The environment must exist, with its secret, before the first run. GitHub
cancels a queued run of the shared concurrency group when a newer one queues,
so after a `block` or `unblock` dispatch confirm the run finished (the Actions
run, or the new `sequence`) and dispatch it again if it was cancelled. All
three tasks refuse to run without `PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY`.
Versions must be Rust semver (no leading zeros, no `+build`).

Each action verifies the current index's signature before it writes, raises
`sequence` by one, signs, uploads and reads it back, retrying like the update.
Run locally, the tasks need `PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY_FILE` and
`PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY` (and `gh`, minisign).

### Beta channel

Every merge to `main` that can change an app cuts a beta of it
(`.github/workflows/beta.yml`, `scripts/release-beta.ts`). Desktop, Android and
iOS follow an allowlist of build inputs: the crates the app links, its assets,
the workspace manifests and its release or mobile tasks. Tests, benches, visual
baselines, `*.test.ts`, Markdown, licences, `scripts/`, CI and release config,
docs and the site never count, and `mise.toml` counts only when a build tool of
that app changed (`rust`, the packaging tools, Java, the Android SDK, Gradle,
XcodeGen). A reviewed crate list (`DESKTOP_CRATES`, `FFI_CRATES`) has a test
that fails when a newly linked crate is not listed. The desktop package's
release-please `exclude-paths` follow the same rule, so a Release PR opens only
for a real app change. A merge that touches nothing an app builds from, and the
Release PR's own merge commit, cuts nothing. A running beta is never
cancelled (a macOS build takes up to 80 minutes); while one runs, only the
newest waiting merge is kept.

Mobile betas are off until the store accounts exist. By default a merge cuts no
Android tag and starts no iOS beta build: `beta.yml`'s `detect` job drops
`android` and `ios`, so no job starts for them. To turn both back on, set the
repository variable `PARLA_MOBILE_BETAS` to `true` (unset or any other value
means off); no code change is needed. Android changes are then compared with the
last Android beta tag, or, if there is none, with that push alone, like iOS. So
the first beta comes with the first merge that changes the app's build inputs
after the switch is on. Stable releases (`android-v*`, `ios-v*` tags) and the
mobile CI checks do not depend on the switch. The Android and iOS entries below
describe what happens with it on.

- Version and tag: `desktop-vX.Y.Z-beta.N`. X.Y.Z is the version of the open
  desktop Release PR (its title), else the manifest version plus a patch bump;
  N is the highest existing beta number for that X.Y.Z plus one
  (`mise run release:beta-plan`).
- The tagged commit is the merge commit's tree plus one signed commit that only
  sets the version in `Cargo.toml` and `Cargo.lock` (the files release-please
  bumps, `mise run release:beta-version`). It lives on a temporary branch
  `beta/<tag>` that the job deletes; `main` is never pushed to. The job
  (`mise run release:beta`, environment `ci-app`, the CI app token with
  Contents write) tags that commit, so the app-pushed tag starts
  `release-build.yml` like a stable tag, then creates the draft prerelease with
  the commit subjects since the previous beta (else the last stable tag) as
  notes. `release-build.yml` signs, notarizes and publishes it as a prerelease,
  never latest; one beta builds at a time, and a burst of beta tags builds the
running one plus the newest.
- The `release-desktop` environment keeps its tag rule `desktop-v*`, which
  already admits `desktop-vX.Y.Z-beta.N`; do not widen it.
- Pruning: after each beta the job keeps the newest 10 betas by version and
  deletes older beta releases with their tags, beta tags left without a
  release, and draft betas whose build was superseded, that is every
  `release-build.yml` run of the tag finished without success
  (`mise run release:beta-prune`). Stable tags and releases are never
  touched.
- release-please ignores betas: it reads `.release-please-manifest.json`, not
  tags or prereleases, so a beta never moves a stable version.
- Android: a beta is cut like the other components', only when Android's build
  inputs changed since its last beta (`apps/android`, plus the shared mobile
  inputs `MOBILE_SHARED` in `scripts/release-beta.ts`: `crates/mobile`,
  `crates/core/settings`, `crates/core/i18n`, `assets/settings`,
  `i18n/locales.toml`, `Cargo.toml`, `Cargo.lock`, `mise-tasks/mobile`). The tag
  `android-vX.Y.Z-beta.N` starts `android-release.yml`, whose `android-beta`
  job runs in the `release-android` environment (its tag rule `android-v*`
  admits beta tags) and builds the signed APK and AAB with the beta version as
  the Android versionName. It uploads the AAB to the Play track in the
  `PARLA_ANDROID_BETA_TRACK` variable (default `internal`), and `publish`
  (no secrets) attaches the APK as `parla-android-<version>.apk` to the
  prerelease. Without the `release-android` secrets the beta is dropped (draft
  and tag deleted) with a notice. The `beta-android` environment is no longer
  used.
- iOS: a beta is cut only when iOS's build inputs changed (`apps/ios` plus the
  same shared inputs), and goes to TestFlight only (`ios-beta.yml`, environment
  `beta-ios`: branch rule `main`; secrets `APPLE_TEAM_ID`, `ASC_KEY_ID`,
  `ASC_ISSUER_ID`, `ASC_PRIVATE_KEY`). There is no tag and no GitHub
  prerelease: an XCFramework or IPA attached to GitHub cannot be installed on a
  device, only TestFlight can. With a secret missing the job ends with a notice
  and succeeds. The iOS beta uploads under the next patch of
  `apps/ios/version.txt` as its short version, since TestFlight rejects a build
  under an already approved one.
- Neither mobile beta waits for a desktop beta. Stable and beta store builds
  number from the minutes since the Unix epoch (`PARLA_BUILD_NUMBER`), so the
  Play versionCode and the iOS build number grow across both.

#### Betas of the other components

The server, the web app, Android and the client plugins (github, giphy, klipy, linear, jira, notion)
cut betas the same way, tagged `<component>-vX.Y.Z-beta.N` (plugins:
`client-plugin-<id>-vX.Y.Z-beta.N`) and published as prereleases, never latest.
iOS has no tag: see its entry above.

- Change detection: a component's beta is cut only when its own files changed
  since its last beta; unchanged components are skipped, so a merge that
  touches one component builds one.
- Concurrency: a running beta build is never cancelled. Plugin betas build
  side by side; desktop, server and web betas build one at a time and only the
  newest pending build waits. Pruning is per component: each keeps its newest
  10 betas and drops dead drafts.
- Assets: the server ships `parla-server-<v>-<target>.tar.gz` (Linux x86_64 and
  aarch64) and `SHA256SUMS`, with no container image; the web app
  `parla-web-<v>.tar.gz`; each plugin `<id>-<v>.parlaclientplugin` and its
  `.minisig`.
- Plugin betas are listed in the signed plugin index's `prereleases` map (the
  newest 10 per plugin), never in `plugins`: old apps ignore that key, so the
  stable in-app install never offers a beta. The desktop Beta update channel
  is unchanged.
- A component whose secrets are missing ends its job with a notice and
  succeeds.
- release-please ignores all betas, and the site's Downloads page lists the
  latest beta of each component.

`v0.0.7` is the last release tagged `vX.Y.Z`. release-please finds each
component's previous release by its tag (`<component>-v<manifest version>`),
so the v0.0.7 commit also carries `desktop-v0.0.7` and
`client-plugin-<id>-v0.1.0` for the plugins that started at 0.1.0; there is no
`last-release-sha`. The in-app updater, `mise run release:version-check` and the release workflows
accept only `desktop-v` tags for the desktop app, so apps at 0.0.7 or older do not
offer the first `desktop-v` release; install it by hand once. The site lists
both tag forms by version (`v0.0.8`) and never lists plugin releases.

`release-build.yml` packages each macOS variant (arm64, x86_64, universal) in
one `macos-package` matrix job. On a `desktop-v` tag it runs in the
`release-desktop` environment and signs, notarizes and update-signs the dmg;
anywhere else it has no environment and no secrets, signs with a throwaway
self-signed certificate and uploads the dmg as `release-unsigned-dmg-<variant>`.

Release builds on a version tag pick one signing mode (`mise run
release:signing-mode`, printed in the `macos-package` job summary):

- **developer-id** when `MACOS_DEVELOPER_ID_P12` and
  `MACOS_DEVELOPER_ID_PASSWORD` are set (it wins over self-signed). The app and
  the dmg are signed with the "Developer ID Application: <name> (<TEAMID>)"
  identity, then notarized by Apple and stapled (`mise run release:notarize`),
  so they open with no Gatekeeper prompt. It also needs the notary API key
  (`NOTARY_KEY_P8`, `NOTARY_KEY_ID`, `NOTARY_ISSUER`); a partial configuration
  fails the job.
- **self-signed** when `MACOS_SELF_SIGNED_P12` and `MACOS_SELF_SIGNED_PASSWORD`
  are set.
- **adhoc** when neither is.

Parla Server (`apps/server`, with `crates/server/*`) is
a separate Cargo workspace with its own version in `apps/server/version.txt`
(release-please bumps it with the Release PR; it is not in
`.release-please-manifest.json` until the first release, which starts at
0.0.1). release-please cannot watch paths outside a package, so
`apps/server/inputs.sha256` stamps the git-tracked contents of the server's
path dependencies (`crates/core/protocol`, `crates/core/call_crypto`,
`crates/server/*`): a change to one of them rewrites the stamp, so the change touches `apps/server` and releases it. A pull request
never edits or checks a stamp (see "Release input stamps" in the browser app paragraph below). `release-server.yml` starts on
the `server-v*` tag (and on a pull request only when it changes a packaging input: the workflow, `web-dist.yml`, the setup action, `mise-tasks/server/release*`, `release-please-config.json`; `server.yml` and CI build the sources); it builds Linux x86_64 and arm64
and publishes with `--draft=false --latest=false`, so the server never becomes
the "latest" release the desktop updater reads (it ignores `server-v*` tags).

The browser app (`apps/web`) works the same way, with `web-vX.Y.Z` and its version
in `apps/web/version.txt`. `apps/web/inputs.sha256` stamps what the wasm build
compiles outside `apps/web`, derived from `cargo metadata` (the workspace crates
`parla_web` depends on, their locked third-party crates, the path dependencies of
`apps/web/call`, assets, tokens, the build script), so a change to a shared crate releases it. `release-web.yml` starts on the
`web-v*` tag (the `release-web` environment admits only `web-v*`): it builds with
`mise run web:build`, packs `parla-web-<version>.tar.gz` (`mise run web:release`, with the call
module's upstream licence texts),
and publishes it with its SBOM (the app's and the call module's crates), `SHA256SUMS` and attestations, never as latest.
The stamp only lets release-please see the change: a release is still cut only for
a releasable commit type (the visible `changelog-sections` of
`release-please-config.json`: `feat`, `fix`, `perf`, `docs`, `revert`, or any
breaking commit), so a `chore(deps)` or `refactor` touching an input releases
nothing by itself. The first web
release PR must merge only after the PR that adds `release-web.yml`.

**Release input stamps.** The stamps (`apps/web/inputs.sha256`, `apps/server/inputs.sha256`,
`apps/ios/bridge.sha256`, `apps/android/bridge.sha256`) are written by the
`Stamps` workflow on main, never by a pull request: do not run
`mise run web:stamp`, `server:stamp` or `mobile:bridge-stamp` for a PR (they
remain for the workflow and for local inspection), do not commit a stamp edit
(`mise run lint:stamps`, part of `mise run lint` and CI, fails a PR that touches one). This includes Renovate bumps. Twice a day (04:37 and
16:37 UTC), and on manual dispatch, the workflow recomputes the stamps and, per component whose stamp changed
and whose inputs saw a releasable change (`feat`, `fix`, `perf` or breaking)
since its last stamp commit, makes one signed commit as the CI GitHub App (`createCommitOnBranch`). The commit
is a Conventional Commit scoped to the component (`fix(web): ...`) with the
strongest type among the commits that changed its inputs since the last
restamp commit the workflow wrote (breaking, then `feat`, `fix`, `perf`,
`revert`, the other visible types), with every
commit listed in the body and each further releasable one added as a
`BEGIN_NESTED_COMMIT` block, so release-please releases the component for the
right reason and the changelog keeps one line per change. Commits that already
touch the component's own directory are not repeated. A push of only stamp
files runs none of the heavy CI jobs and, being queued apart, never replaces a
pending real run. If main moves on during a run, the run ends and the next one
redoes it. Until a run, a stamp lags main: a Release PR merged in between ships
the newest shared code without listing it, and the next run lists it in a
further release, so dispatch `Stamps` first (`gh workflow run stamps.yml`).
Chore, refactor, test, ci, docs and revert changes to shared code add no stamp
commit on their own; the next stamp commit lists them. A change touching only the root `Cargo.toml`, `Cargo.lock`
or `mise.toml` adds no stamp commit and never cuts a web release by itself. To
release it deliberately, land a
releasable commit (`fix(web): ...`, `feat(web): ...`) that changes a file under
`apps/web`, as for any other change to that component; release-please then
releases it. iOS and Android are restamped separately. A PR that still
carries a stamp edit from before: restore the file from main
(`git checkout origin/main -- <stamp files>`), which `lint:stamps` tells you too.

macOS does not trust a self-signed or ad hoc signature: users approve the first
open. On macOS 15 or later that means opening Parla once, then System Settings >
Privacy & Security, scrolling to Security and clicking **Open Anyway** next to
the Parla message, then confirming and entering the password. On macOS 14,
Control-click (right-click) Parla in Applications and choose **Open**, then
**Open** again. It is only needed the first time.

### Release signing with a Developer ID

Needs a paid Apple Developer Program membership. All five secrets live in the
tag-only `release-desktop` environment; never commit the files below or put them in the
repository.

1. **Certificate.** In the Apple Developer portal (Certificates, Identifiers &
   Profiles) create a **Developer ID Application** certificate from a
   certificate signing request made in Keychain Access, then install it. In
   Keychain Access, My Certificates, select "Developer ID Application: <name>
   (<TEAMID>)" with its private key, choose File > Export Items and save it as
   `.p12` with a strong password.
2. **Notary API key.** In App Store Connect, Users and Access, Integrations,
   App Store Connect API, create a team key with the **Developer** role.
   Download `AuthKey_<KEYID>.p8` (it downloads once), and note the key ID and
   the issuer ID shown above the key list.
3. **Secrets.**

   ```sh
   base64 -i DeveloperID.p12 | tr -d '\n' | gh secret set MACOS_DEVELOPER_ID_P12 --env release-desktop
   gh secret set MACOS_DEVELOPER_ID_PASSWORD --env release-desktop   # paste the .p12 password
   gh secret set NOTARY_KEY_P8 --env release-desktop < AuthKey_<KEYID>.p8
   gh secret set NOTARY_KEY_ID --env release-desktop --body "<KEYID>"
   gh secret set NOTARY_ISSUER --env release-desktop --body "<issuer-id>"
   ```

   Then delete the local `.p12` and `.p8` copies, or keep them offline.

On a tag, the `macos-package` job then imports the certificate into a temporary keychain, with
Apple's Developer ID G2 intermediate so codesign can build the chain even when
the `.p12` holds only the leaf. `release:keychain` downloads it from
<https://www.apple.com/certificateauthority/DeveloperIDG2CA.cer> and fails the
job unless its SHA-256 is
`f16cd3c54c7f83cea4bf1a3e6a0819c8aaa8e4a1528fd144715f350643d2df3a` (valid
until 2031-09-17; update the pin in the task and here if Apple reissues it). It
signs the app inside-out with the hardened runtime, a timestamp and
`apps/desktop/macos/Parla.entitlements`, notarizes the zipped app and staples
it, builds and signs the dmg, notarizes and staples the dmg, and only then
writes the update signature. Both are stapled so the app a user copies out of
the dmg (or the in-app updater installs) carries its own ticket and opens
offline. `release:verify` checks that `spctl` reports "Notarized Developer ID"
for the dmg and the app and that `codesign -dv` shows the Team ID. An
"Invalid" notarization fails the job and prints Apple's notary log. The
self-signed secrets can stay; remove them once a Developer ID release is out.

What changes for users: the in-app updater checks only that the new app's
signature is valid (`codesign --verify`) and that the update's minisign
signature matches, never which certificate signed it, so a self-signed install
updates to a Developer ID release in place. macOS ties a keychain item's
**Always Allow** to the app's signature, so on the first Developer ID update
macOS asks once more for each keychain item (saved sign-ins and cache keys);
after **Always Allow**, later updates keep the same Team ID and do not ask
again. New installs open with no Gatekeeper prompt.

### Self-signed certificate and update keys

The owner creates the self-signed certificate once with
`mise run release:self-signed-cert -- <dir outside the repo>` and sets the
`MACOS_SELF_SIGNED_P12` and `MACOS_SELF_SIGNED_PASSWORD` secrets it prints in
the tag-only `release-desktop` environment. The build job bakes `PARLA_UPDATE_PUBLIC_KEY`
into the app, so it is a repository variable:

```sh
gh variable set PARLA_UPDATE_PUBLIC_KEY --body "<public key>"
```

`PARLA_UPDATE_SECRET_KEY` stays a secret of the `release-desktop` environment, read by
the `macos-package` and `package-sign` jobs, which enter that environment only
on a `desktop-v` tag:

```sh
gh secret set PARLA_UPDATE_SECRET_KEY --env release-desktop
```

Together they sign and verify the in-app update. The same key signs the Linux
and Windows packages: `linux-build` and `windows-build` run on pull requests
labelled `release-build-full`, so they stay secret-free, and `package-sign` (ubuntu, after both) runs
`mise run release:package-sign -- <dir> <version>`, which writes
`<package>.minisig` next to every `.deb`, `.AppImage` and `-setup.exe` through
`release:update-sign` (key in a umask 077 temporary file removed on exit,
trusted comment `parla <version> <file name>`, checked with `minisign -V`
before it is kept). `publish` uploads each signature next to its package and
lists it in `SHA256SUMS`; a package without one is still published and named
in the job summary. Off a tag, `package-sign` signs the same packages with a
throwaway key and uploads nothing. The in-app updater does not download on
Linux or Windows (it links to the release page), so these signatures are for
users, as the install page explains.

## Rules

- No Slack branding, logos, colours, icons, fonts, sounds or screenshots. No
  "slack" in crate, binary, repo or domain names. One exception, the same for
  every provider: its official logo may identify it (provider picker, account or
  workspace provider badge). The file ships inside `crates/providers/<codename>/`
  and `NOTICE` says whose trademark it is; never in core, the product name, the
  app icon or Parla's colours.
- Never commit captured traffic, tokens, cookies or real user data. Use the
  redaction tooling and the `web-client-recon` skill.
- JavaScript tooling is Bun only (its built-in formatter and type checker).
- Commits are signed. Use Conventional Commit messages (`feat:`, `fix:`, `docs:`,
  `chore:`).

By participating you agree to the `CODE_OF_CONDUCT.md`.
