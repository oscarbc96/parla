---
name: visual-baselines
description: Use when adding or changing a Parla visual (golden image) scenario, regenerating baselines, or fixing a test:visual failure. How to add a FakeProvider scenario, update only the named baselines, find failures, and keep images within budget.
---

# Visual baselines

Golden PNGs live in `crates/desktop/ui_testing/baselines/<os>/components/<name>@<scale>x-{light,dark}.png`.
Each scenario renders in light and dark (`Variant::defaults(name)`): 1x on Linux
and Windows, 2x on macOS except the large groups in `MACOS_1X_GROUPS`
(`src/variant.rs`), which render at 1x to keep the set within its budget (site
shot scenarios stay at 2x, `MACOS_2X_SCENARIOS`).

## Add a scenario

1. `crates/desktop/ui_testing/src/scenario.rs`: a `fn <name>() -> Scenario` with
   `FakeProvider` data (synthetic names only), listed in `all()`. The name is
   the baseline name: stable, unique, snake_case.
2. New data the components read: `src/source.rs` (component source traits);
   new layout or open state: `src/stage.rs` (`StageOptions`).
3. `crates/desktop/ui_testing/tests/visual_components.rs`: add the name to
   `plain_tests!(..)`, or a `#[test]` calling `run(name, opts)` for options.
4. `crates/desktop/ui_testing/scenario-map.toml`: map the source files that can change
   it, so a source change names the affected scenarios.
5. Write the baselines (below) and Read both PNGs before committing.

## Regenerate only what you meant to change

```sh
mise run test:visual:update -- <name> [<name> ..]   # sets PARLA_VISUAL_UPDATE=1
mise run test:visual -- --no-fail-fast        # list every failing scenario
```

- Never run a blanket update; `git status crates/desktop/ui_testing/baselines` must
  show only the scenarios you named. Revert others (`git checkout -- <png>`).
- A failure you did not cause (stale after a rebase): take main's PNG, then
  regenerate only your scenarios.

## Regenerate in CI (no local build)

Without a local build, or for Linux baselines (they cannot be rendered on a
Mac), render them on the runners: run the `Visual baselines` workflow (`gh
workflow run visual-baselines.yml -f ref=<branch> [-f os=macos-latest|ubuntu-latest]`,
both OSes by default) or add the `update-baselines` label to a same-repository
pull request. Each OS uploads its changed PNGs (baselines, and on macOS
`site/public/shots`) as the artifact `baselines-<run id>-<macOS|Linux>` with
`CHANGED.txt`, kept for 3 days. Download
it (`gh run download <run id>`), check the list holds only the scenarios you
meant to change, copy the files over the tree and commit them in your own
signed commit; the workflow never pushes, because a commit from its token
would not start CI.

## Budgets and follow-ups

- Each PNG at most 200 KB, each platform dir at most 64 MB (hk checks both).
- A baseline listed in `scripts/site-shots.config.json` changed: run
  `mise run site:shots`; `mise run site:check-shots` (in `lint`) fails a stale image.
- PR: `mise run test:visual:shots` for before/after, or a `UI-Unchanged: <reason>` line.
