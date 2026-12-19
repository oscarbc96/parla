---
name: app-qa
description: Use when a Parla bug must be reproduced in the real window, or when asked to QA, sweep, smoke-test or "check everything works" in the desktop app (features, plugins, memory and CPU). Drives the running app with computer-use tools in two modes - Debug (reproduce a report, capture evidence, write the failing test) and Explore (sweep features and plugins, measure resources, file one ticket per failure). macOS only. Long sweeps go to the app-qa subagent.
---

# App QA

Drive the real Parla window to find and pin down problems. Builds on the
`app-screenshot` skill (launching, capturing, privacy); read it first. This
skill adds how to operate the window and what to hand back.

Two modes:

- **Debug**: one reported bug. Reproduce it, capture evidence, then write
  the failing test that the fix makes pass. Run it inline.
- **Explore**: a sweep of features, plugins and resources. Hand it to the
  `app-qa` subagent (`.agents/agents/app-qa.md`) so the screenshots and
  accessibility dumps stay out of the caller's context.

## Target

| target | when | how |
|---|---|---|
| Fixture | every PR screenshot and dry run; any bug that reproduces on synthetic data | build with `--features fixture`, bundle it (below), then `mise run app:shot -- --fixture --no-build --binary target/debug/Parla.app/Contents/MacOS/parla --keep-running --wait-log "bootstrap ok"` |
| Crispetes (default real target) | bugs and sweeps that need real data | the dev build, bundled the same way, launched without `--fixture`; then switch to the Crispetes workspace in the rail |
| Installed app | the build lock is busy, or a release sweep is asked for | open `/Applications/Parla.app`; it has no fixture, so it is always a real-account run |

**Bundle before you drive.** Computer-use tools find apps by bundle ID; a
bare `target/debug/parla` has none and cannot be reached. Wrap it:
`scripts/dev-bundle.sh target/debug/parla target/debug/Parla.app` then
`scripts/dev-sign.sh --adhoc-fallback target/debug/Parla.app`. The dev bundle
shares the installed app's ID (`com.justparla.parla`), so with both running
the tools reach whichever window they find first, often the installed one
with the owner's real data:

- Before a dev or fixture run, check `pgrep -lf MacOS/parla`. If the
  installed app is running, ask the owner before quitting it, quit it by
  pid (`kill -TERM <pid>`), never by app name or ID (that can quit yours),
  and reopen it (`open -a /Applications/Parla.app`) when you are done.
- After granting access, `app_list_windows` must show one Parla window
  set; screenshot it small first and confirm it is the target (the fixture
  workspace is "Perf Fixture") before any click.

- Crispetes is the owner's test workspace, already signed in in the dev
  build's data dir. Act only there; other workspaces in the same build are
  off limits. `PARLA_QA_WORKSPACE=<name>` overrides it for one run.
- Never commit or paste secrets: tokens, cookies, passwords, credentials,
  the account file or `development_credentials.json`. Real-account shots,
  captures and logs stay under `target/`, never in a PR, issue or chat.
- Read-only by default everywhere. No sending, reacting, editing, uploading,
  calling or changing settings that other people can see without the
  owner's OK in this session. A theme or local setting you toggle is put
  back, and the report says so.

## Build lock and disk

One local builder at a time, machine-wide:

```sh
mkdir ../.parla-local.lock && echo PAR-<n> > ../.parla-local.lock/owner   # take it
rm -rf ../.parla-local.lock                                                # release, even on failure
```

- Take it before any build or app run from the repo; wrap builds in
  `buildlock`. If `mkdir` fails, another agent holds it: use the installed
  app if a real-account run fits the task, else wait and re-check every few
  minutes.
- Under 15 GB free (`df -g .`): no build; use the installed app or stop.
- Quit the app you started (by its pid) and release the lock as soon as the
  run is done.

## Operating the window

Order of preference: **accessibility tree, then screenshot, then
coordinates.**

1. Find controls through the accessibility tree (an `ax_find`-style tool,
   by role and name) and press them there. This works with the window in
   the background and costs no image.
2. Use a screenshot to check what the user sees, not to find buttons. Zoom
   on a region (the sidebar, the composer) instead of the full screen.
3. Click coordinates only when a control has no accessible name. That
   itself is a finding (see PAR-128): record it.

Rules learned in PAR-119:

- **Background mode first.** Drive the app without taking over the mouse;
  ask for full control only for things that need it (drag, a native
  panel, the media viewer), say why, and release it right after.
- **Window behind others or on another Space**: bring that app to the
  current Space and focus it; do not click through other apps' windows.
- **Dialogs**: Esc first; a native panel (Open, Save, permissions) is
  cancelled, never confirmed, unless the step needs it. A system dialog
  you cannot close is a stop: tell the owner.
- **Menus and shortcuts** beat hunting for buttons, and work in the
  background: Go has the quick switcher, message search, unreads, mentions
  and scheduled; View has the sidebar, light and dark, and the command
  palette; Parla has Settings. The menu titles follow the UI language.
- **Controls missing from the accessibility tree** (sidebar rows, the
  workspace rail, the search field, most of Settings: PAR-130, PAR-131):
  click by coordinates from a screenshot, and type into a field you opened
  through a menu with the focused-element target. Check the effect with a
  zoom, since those actions are unverified.
- **Typing** goes to the focused field only after you checked focus; a
  stray key in a real conversation leaves a draft (PAR-119 left one). Clear
  anything you typed and say so in the report.
- **Context**: at most one screenshot per step, zoomed; prefer the
  accessibility tree and log lines (`--wait-log`, `parla.log`) as evidence.
  Keep a running pass/fail table instead of re-reading old shots.

## Debug mode

1. Restate the report as steps and an expected result.
2. Pick the target (fixture first). Take the lock, launch with
   `--keep-running`, note the pid.
3. Reproduce. Evidence: a zoomed screenshot under `target/shots/`, the
   accessibility node, and the log lines around it.
4. Not reproduced after a fair try: say so, with what you tried. Do not
   guess a fix.
5. Reproduced: find the code path (`rg`, `ast-grep`), write the failing
   test (core tests use `FakeProvider`; UI uses a visual or GPUI test, see
   `visual-baselines` and `gpui-pitfalls`), and see it fail. The fix is a
   separate step or ticket unless the brief says otherwise.

## Explore mode

Scope (from PAR-119; trim it to the brief):

- **Plugins**: each installed and registry plugin: install, enable, open its
  panel or window, run its main action, disable.
- **Features**: sign-in state, channels, DMs, threads, composer (format,
  emoji, GIF, files, slash, send later), search, quick switcher, command
  palette, reminders, scheduled, profile, settings pages, themes light and
  dark, calls and screen share (no call to others), popout windows, media
  viewer, notifications, accessibility names.
- **Resources**: `ps -o rss=,%cpu= -p <pid>` and `footprint <pid>` at idle
  (after 2 min quiet), while scrolling, with each plugin open, and after
  closing everything (leak check: 0, 2 and 3 min). Compare with
  `apps/desktop/tests/perf_budget.toml` and name the budget ID. Report
  numbers only; never a release perf claim (local builds are not release
  builds; a debug build's footprint is far above release, so mark it
  "debug, not comparable" instead of pass or fail). For budget work use
  `mise run perf:measure` instead.

## Output

A report in the ticket that asked for the run, in this shape:

```markdown
## Report (YYYY-MM-DD)

Target: fixture | Crispetes | installed <version>. Build: <commit or version>.
Changed and restored: <none, or what>.
Failures filed: PAR-<n>, ...

### Plugins
| plugin | installed | registry | UI test |

### Features
| feature | result | evidence |

### Memory and CPU
| state | footprint | RSS | CPU | budget |
```

- `result` is `pass`, `fail` (with its ticket), `partial`, `not run` (with
  why) or `inconclusive`. Evidence is a short fact, never a real name or
  message text.
- **One ticket per failure**: next free PAR number in the tickets folder,
  status `open`, a README row, steps, expected and actual, the evidence
  path under `target/` (not the image itself for a real-account run).
  Do not fix failures in the sweep.
- Real-account shots are deleted when the tickets are written.
