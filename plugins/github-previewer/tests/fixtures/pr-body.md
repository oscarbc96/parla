## Summary

Parla can now preview GitHub links under messages. This adds the GitHub previewer, the third official plugin: it runs your own locally installed GitHub CLI (`gh`) and draws a preview card for pull requests, issues, commits, file links, Actions runs and gists, plus a pull request side panel where you can reply, approve or request changes. Like GIPHY and KLIPY it is not bundled: you install it from Settings > Plugins, where the card lists every command it may run before you install. Parla finds `gh` on your PATH or uses a path you give, and never sees or stores a GitHub token. Reading uses read-only commands; the three posting commands run only when you press a button in the panel. To make this possible the plugin host gains the `exec` and `ui` host APIs, calling a plugin's link renderer and view events, a validated view-tree model, and UI components that draw plugin views with the app's own design system.

## Plan task or issue

N/A: no issue; requested directly by the owner from the "GitHub previewer" boards of the app design canvas (plugin system spec sections 7.4, 9.8, 10.8, 10.10 and 11).

## Type of change (pick one)

- [x] `feat`: new user-facing feature
- [ ] `fix`: bug fix
- [ ] `perf`: performance improvement
- [ ] `docs`: user docs (site)
- [ ] `refactor`: no behaviour change
- [ ] `test`: tests only
- [ ] `ci`: CI and workflows
- [ ] `build`: build, packaging, dependencies
- [ ] `chore`: research, tooling
- [ ] `revert`: reverts an earlier change

## User-visible change

- Settings > Plugins is now titled "Plugins", with sections "Link previews" (new) and "GIF search" (unchanged controls).
- New card "GitHub previewer": Install / Uninstall, an on/off switch, the `gh` path row (the path in use, a field to give another path with Save path, and Use detected path), three settings (Auto-expand previews, Show code for file links, Max lines 5 to 200), and a permission block shown before and after install: every `gh` command it may run, the link patterns it previews, that it opens a side panel and copies to the clipboard. Install is disabled until a `gh` is found.
- With the plugin installed and on, messages with matching github.com / gist.github.com links get a preview card under them (at most 3 per message): pull request (title, state, author and base branch, checks, review decision, change counts, labels, buttons Open PR panel / copy `gh pr checkout N` / open in browser), issue, commit, file link with highlighted lines, Actions run with its jobs (refreshes while running), gist. When `gh` is not signed in the card says so and offers `gh auth login` to copy and a Retry button.
- "Open PR panel" opens a right-hand panel with Overview, Files (file list and diff), Checks and Conversation tabs.
- The Conversation tab has a reply field with a Reply button (posts a comment on the pull request), and Approve and Request changes buttons. A review asks "Approve #N as you?" with Confirm and Cancel before anything is sent; Request changes needs a text. After posting, a toast confirms it and the panel reloads; if GitHub refuses (for example approving your own pull request) the panel shows GitHub's reason and keeps your text. The design board had "Reply on GitHub" opening the browser; the owner asked for these three actions inside the plugin instead. "Open on GitHub" stays as a button.
- The permission block lists the four posting commands in their own group: "It can also post as you, only when you press a button in its panel:".
- New settings keys: `plugins.<id>.exec.<program>` (the user-given program path) and `plugins.github-previewer.config.{auto_expand,show_code,max_lines}`.

Left out of this version, on purpose:

- The design's message actions "Preview with GitHub" and "Create issue from message": they need the plugin workspace API, which the host does not have yet, and this version posts only on pull requests.
- The set-up card's "signed in as @user · detected v2.63" line: the host has no way to ask a plugin for that outside a render.
- Split diff view (drawn as unified), syntax colouring inside plugin code blocks, images inside plugin views (alt text placeholder), and the conversation / user picker inputs of the view toolkit (drawn disabled).

Things the owner should know:

- Not verified against the real GitHub CLI output: tests script `gh` with synthetic fixtures written from the CLI and REST documentation. Please try it against a real repository before release.
- The granted `gh` path is the real file behind the name. After `gh` is upgraded (Homebrew changes the real file) or moved, the plugin stops and asks you to confirm the new location in Settings. That is the spec's rule (7.4); it will be noticeable on every `gh` upgrade.
- `gh` runs with a scrubbed environment (HOME, PATH, LANG, USER, XDG_*), so a setup that authenticates only through `GH_TOKEN` does not work.
- A branch name containing `/` in a file link is read as ref = first segment; file paths deeper than ten segments are not previewed (16-pattern limit per renderer).
- The `gh api repos/*` and `gh api gists/*` shapes allow any GET under those paths, as the design's capability line does.
- Posting was never run against the real GitHub: reply, approve and request changes are tested with a scripted `gh` only. How the typed text behaves in the real panel (kept after an error, cleared after posting) is covered by tree-level tests, not by a run of the app.
- A post and the panel reload that follows share one 5 s event deadline. On a slow network the post can succeed and the toast show while the reload is cut off; the refresh button loads it again.
- The spec's write confirmation window (section 7.5) is not built. Instead the host refuses a posting command unless the plugin is handling a button press, and the plugin asks for confirmation of reviews inside its panel. The spec also says the registry refuses third-party plugins whose commands can write; this is an official plugin and the owner asked for it.
- The lint cap on the macOS visual baseline folder goes from 36 MB to 40 MB (`hk.pkl`, the `visual-baselines` skill): `main` already holds 35.3 MiB of the 36 allowed, and this PR's ten screenshots add 1.6 MB.
- The limit of 6 posts a minute is counted per loaded plugin instance and starts again when the instance is rebuilt (for example after a settings change).

## Screenshots and visual diff

New UI, so there is no "before". From `FakeProvider` scenarios with synthetic data:

| Platform | Theme | Link previews | PR panel | PR panel, Conversation | Settings, not installed | Settings, installed |
|---|---|---|---|---|---|---|
| macOS | light | ![](https://raw.githubusercontent.com/northwind/parla/382cedf056e700361e0b47825a744ff1c09a645b/crates/ui_testing/baselines/macos/components/plugin_link_previews%402x-light.png) | ![](https://raw.githubusercontent.com/northwind/parla/382cedf056e700361e0b47825a744ff1c09a645b/crates/ui_testing/baselines/macos/components/plugin_panel%402x-light.png) | ![](https://raw.githubusercontent.com/northwind/parla/382cedf056e700361e0b47825a744ff1c09a645b/crates/ui_testing/baselines/macos/components/plugin_panel_conversation%402x-light.png) | ![](https://raw.githubusercontent.com/northwind/parla/382cedf056e700361e0b47825a744ff1c09a645b/crates/ui_testing/baselines/macos/components/settings_github_previewer%402x-light.png) | ![](https://raw.githubusercontent.com/northwind/parla/382cedf056e700361e0b47825a744ff1c09a645b/crates/ui_testing/baselines/macos/components/settings_github_previewer_installed%402x-light.png) |
| macOS | dark | ![](https://raw.githubusercontent.com/northwind/parla/382cedf056e700361e0b47825a744ff1c09a645b/crates/ui_testing/baselines/macos/components/plugin_link_previews%402x-dark.png) | ![](https://raw.githubusercontent.com/northwind/parla/382cedf056e700361e0b47825a744ff1c09a645b/crates/ui_testing/baselines/macos/components/plugin_panel%402x-dark.png) | ![](https://raw.githubusercontent.com/northwind/parla/382cedf056e700361e0b47825a744ff1c09a645b/crates/ui_testing/baselines/macos/components/plugin_panel_conversation%402x-dark.png) | ![](https://raw.githubusercontent.com/northwind/parla/382cedf056e700361e0b47825a744ff1c09a645b/crates/ui_testing/baselines/macos/components/settings_github_previewer%402x-dark.png) | ![](https://raw.githubusercontent.com/northwind/parla/382cedf056e700361e0b47825a744ff1c09a645b/crates/ui_testing/baselines/macos/components/settings_github_previewer_installed%402x-dark.png) |

Visual report (`mise run test:visual`): all scenarios pass on the final tree; the only baseline changes are the 10 new PNGs above. The two settings baselines were rendered twice and are byte-identical, and pass with no `gh` on PATH.

## Performance

Perf-Unaffected: with no renderer plugin installed, `link_previews` returns an empty list before doing any work (no engine, thread, timer or file handle is created; the plugin manager stays lazy as for GIFs). With one installed, a visible message's links are matched against the renderer patterns and served from a bounded cache (64 entries per plugin, at most 3 previews per message, one render in flight per URL); renders run off the UI thread. Refresh requests are one-shot timers (one per view, four per plugin, 5 s minimum), never repeating. `mise run test:perf`: pass. `mise run perf:suite` was not run (shared machine, never quiet).

## Tests

- [x] Tests added or updated for every behaviour change
- [ ] Failing-first evidence (link or paste): N/A: new feature; the tests were written with the code and there is no earlier behaviour to fail against
- [x] UI change: view test, `ui_testing` scenario with visual baselines for every platform, e2e step for a user flow
- [x] Hot path: `perf_budget.toml` ceilings kept or deliberately changed (say why in Performance)

What covers what:

- `plugins/github-previewer` (SDK fake host, synthetic fixtures): URL parsing including injection attempts, each card's tree, the exact argv per link kind and that every argv matches a manifest shape, not signed in, `gh` missing, rate limit, 404, auto-expand off, show-code off, max lines and "show more", a running Actions run refreshing, the panel's four tabs under the tree limits with a 5,000-line diff, stateless click handling.
- `crates/plugin_view`: the shared view-tree vectors (rules 1 to 9, size limits, patch).
- Posting: in `crates/plugin_host`, a write shape is refused during a render and allowed during a click or submit; free text takes `?`, `#`, URLs, `%`, a leading `-` and newlines, up to 65,536 bytes, never a NUL; `**` outside a write shape fails manifest validation; 6 writes a minute; an old stored grant still loads; the log line never holds the text. In the plugin (56 tests now): the exact argv of the four commands, each matching a write shape and no read shape; empty reply runs nothing; approve needs Confirm; Cancel; a refused approve shows gh's reason; a render never issues a write. In `plugins_github`: the scripted `gh` receives exactly `pr comment 385 -R <slug> --body=<text>` and the review commands, a failing `gh` shows its line, and a successful post drops the plugin's cached previews.
- `crates/plugin_host`: the process runner with real programs (`/bin/echo`, `/bin/sh` in tests only): output and exit code, scrubbed environment, empty working directory removed afterwards, timeout kills the process group, both output caps; `exec` denied without a grant, with a wrong shape, with a moved program, over its limits; renderer, view-event and ui calls through a test guest; copy refused during a render and allowed during a click; panel and view ownership checks.
- `crates/components` `plugin_view`: button, tab, switch and link events, malformed tree draws nothing, timeline asks for previews of visible messages and forwards clicks, panel events.
- `crates/parla` `plugins_github` (the real packaged plugin with a scripted `gh`; the real `gh` is never run): nothing at startup, install refused without `gh`, install with `gh` on PATH and with a user path, the grant stores the path, a PR link renders with the expected argv, cache hit without a second run, not-signed-in card, copy checkout, panel opens, argv outside the grant refused, moved `gh` refused until re-granted, uninstall, disabled plugin; open-url only to github.com and gist.github.com (look-alike hosts, userinfo and ports refused); the exec log line keeps only subcommand words. `settings_pages`: the card's controls, permission block, install gating, path validation and re-grant.
- Visual baselines exist for macOS only, like every other scenario. There is no e2e step for previews.

Local gates on the final tree, rebased on `main` (`mise run gates`): build, lint, clippy, `test`, `test:visual`, `test:perf`, `i18n:check`, `site:check-translations` and `test:repo` all pass; `mise run test:e2e` and `cargo deny check` passed on the earlier tree and were not run again after the reply and review change.

## Docs and translations

- [x] User docs: `site/content/docs/*.mdx` **and** every translation (`*.<locale>.mdx`, `meta.<locale>.json`, `src/i18n`); for a typo or formatting-only English edit add a `Translations-Unchanged: <reason>` line to this body
- [x] App catalogs (`crates/**/i18n/*.ftl`) updated in every locale
- [x] Docs updated (`docs/`, `site/content/docs/`) if behaviour, design or a budget changed
- [ ] Provider docs (`docs/providers/<codename>/`) if endpoints, events or fixtures changed N/A: no chat-provider endpoint, event or fixture changed
- [ ] `AGENTS.md` and `CONTRIBUTING.md` if the workflow changed N/A: the workflow did not change

New page `github-previews` (en, es, ca) and the `plugins.<id>.exec` key in `settings` (en, es, ca).

## Checks run locally

- [x] `mise run build`
- [x] `mise run lint` (fmt, clippy, actionlint, gitleaks on the working tree, site lint)
- [x] `mise run test`
- [x] `mise run test:repo` (repo tooling tests)
- [x] `mise run test:perf` (hot paths or budgets)
- [x] `mise run test:visual` and `mise run test:e2e` (UI changes)
- [ ] `mise run site:verify` and `bun run format` in `site/` (site or docs) N/A: `bun run format` and the site lint ran clean; `site:verify` was not run
- [x] `mise run site:check-translations -- --base origin/main` (site or docs)
- [ ] `mise run recon:check -- <dir>` clean (captures or fixtures) N/A: no captures; the plugin fixtures are synthetic, written from public CLI and API documentation

## Security, privacy and confidentiality

- [x] No tokens, cookies, real IDs, real names or unredacted captures
- [x] Core stays provider-agnostic (no provider names or types outside `crates/providers/` and the `parla` registry)
- [x] No employer, its products or internal tools named anywhere (code, docs, commits, this PR)
- [x] No third-party branding, logos, colours, icons, fonts, sounds or screenshots

This PR adds the first way for a plugin to run a local program, so the rules in one place: a plugin may run only the program named in its manifest, only at the absolute path the user saw and granted, only with arguments matching a granted shape (flags are literal; a `*` never matches a leading `-`, `..`, `?`, `#`, `://` or `%`); no shell, no stdin, a scrubbed environment, an empty temporary working directory, 10 s, 1 MB of stdout, 64 KB of stderr, 2 at a time and 30 a minute. A plugin may also declare write shapes: they run only while the plugin handles a press in its own view (never during a render, a refresh or in the background), at most 6 a minute, and only they may carry free text, as the value of a flag the shape itself spells (`--body=**`, up to 65,536 bytes). The GitHub previewer's read shapes are unchanged; its four write shapes are `gh pr comment` and `gh pr review` with `--approve` or `--request-changes`. The plugin has no network access of its own. Its buttons can open only https URLs on github.com and gist.github.com, and can copy only while handling a click. Each run logs the plugin, the program name, the subcommand words, the exit code and the duration; never the arguments, the output, the path or the text you typed.

## Breaking changes and migrations

N/A: additive. The Settings page heading changes from "GIF search" to "Plugins"; no settings key, store schema, default or key binding changes. `HostBackend` gains methods with default bodies that refuse.

## Release note

- [x] The title is a Conventional Commit written for users and its type matches the box above
