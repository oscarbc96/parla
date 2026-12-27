# GitHub pull request window and panel: split plan

Status: for owner approval, 2026-12-24. No code ships with this document.

## Why

The GitHub plugin's window and panel miss much of what the design boards
draw: who wants to merge what, counts, a timeline, the job log, diff tools.
The owner decided to build all of it. This plan splits the work into slices,
names every plugin API addition and the new network permission, and says
where only the board changes.

Findings were re-checked in the source at `fd434adbe`; those on tabs, icons,
avatars and the window title at `bd16e8065`. "Measured" below means
run against the GitHub API on 2026-12-24; "unproven" means exactly that.

## Decisions to approve

| # | Question | Recommendation |
|---|---|---|
| Q1 | Plugin API: 0.3, or more additive functions on 0.2? | One 0.3 that carries every addition below, now with reveal, header title and icon names |
| Q2 | How does the job log reach its host? | A redirect-only permission with a number pattern (see Job log) |
| Q3 | "Rendered by Parla from the plugin's view tree" footer (D3-25) | Remove it for every plugin; the shield stays and the board gains it |
| Q4 | Tab name "Files" or "Files changed" (D4-36) | Keep "Files"; update the board |

Slices 1 to 5 need none of Q1 and Q2 and can start on approval of the split.

## What each finding gets

| ID | Outcome | Slice |
|---|---|---|
| D3-21 | Build: author, commit count, base and head in the header | 2, 5 |
| D3-22 | Build: tab counts, viewed progress, added and removed totals; change bar in the tab row | 2, 8 |
| D3-23 | Build: diff head with counts, change bar, copy path, open in browser, collapse | 7, 8 |
| D3-24 | Build: word marks (host only); expandable lines, Reply in browser | 5, 7, 8 |
| D3-25 | Footer: build (remove it). Shield: **board only**, nothing built | 5, 12 |
| D4-28 | Build: one-line window header; the host draws it, the plugin supplies title and subtitle | 5, 7, 8 |
| D4-29 | Build: opened-by, role and failed-check text first, then rail and icons | 3, 9 |
| D4-30 | Bug: past reviewers. Then assignee, milestone, linked issue, label colours | 1, 3, 9 |
| D4-31 | Build: merge summary, also when the pull request can merge | 3 |
| D4-32 | **Board only**, nothing built: the reply box is a core feature and stays | 12 |
| D4-33 | Build: two-line commit rows, time, Latest, files of a commit, open; avatars are initials | 4 |
| D4-34 | Build: workflow groups, durations, totals; status icons, the skipped one with the new names | 4, 10 |
| D4-35 | Build: job log | 10 |
| D4-36 | Build the counts and summary; failed count in the danger tone; the "Files" label is **board only** | 2, 11, 12 |
| D4-37 | Build: position, totals, Viewed beside the picker, hint; chevrons | 2, 8 |

The board changes (shield, reply box, "Files") are slice 12 of this plan.
PAR-266 matched other boards to the code and is merged (#956); it did not
cover these three.

## Evidence that shapes the plan

- **Past reviewers is a plain bug.** `side()` in
  `plugins/client/github/src/window/conversation.rs` reads only
  `requested_reviewers`, and GitHub drops a person from that list once they
  review. Measured: the 12 newest merged pull requests of a busy public
  repository all have a review and an empty `requested_reviewers`. The plugin
  already fetches `/pulls/{n}/reviews`, so the fix needs no new request.
- **Hidden lines never show.** `parse_diff` in `src/panel.rs` always sets
  `hidden_before: 0`, so even the plain "N hidden lines" row is not drawn.
- **A plugin cannot switch a tab or scroll.** The selected tab is host state
  that only the user's click changes (`ViewUi::select_tab`), and `ui.wit` has
  no call for either. The job log's "Show in Files" needs both (slice 7).
- **Plugins cannot name a chevron.** The app has the art (`chev-left` and so
  on), but `icon_named` in `plugin_view.rs` does not map it, and an unknown
  name draws the generic plug icon.
- **The window's title is set only when it opens.** `window-spec` has a title,
  `header-spec` has none. Today the plugin passes "#385" there and draws the
  title and repository as two lines of the body.
- **Much is data the plugin already has.** The pull request response carries
  `commits`, `additions`, `deletions`, `changed_files`, assignees and
  milestone counts.
- **An API bump grants permissions without asking.**
  `PluginRuntime::reinstall` (`crates/desktop/plugin_runtime/src/manager.rs`)
  calls `commit_install(id, true)` with no `Grant::diff`, unlike the
  automatic update path. Found by reading; no test proves it yet. Someone who
  jumps from an 0.2 app straight to one where slice 10 has shipped would get
  the log permission silently. Slice 6 fixes this before any bump.

## Slices

Order is the table order. Each slice is one pull request unless it says
otherwise, and one ticket.

| # | Slice | Touches | Depends on |
|---|---|---|---|
| 1 | Past reviewers with their state | GitHub plugin | none |
| 2 | Header text, counts, totals, panel Files tab | GitHub plugin | PAR-255 |
| 3 | Conversation side column and merge summary | GitHub plugin | 1 |
| 4 | Commits and Checks tabs | GitHub plugin | none |
| 5 | Word marks, one-line window header, footer | host, GitHub plugin | PAR-255, Q3 |
| 6 | Ask before an API-bump reinstall adds permissions | host | none |
| 7 | Plugin API 0.3, all plugins moved to it | API, host, SDK, plugins | 5, 6, Q1, Q2 |
| 8 | Diff tools in the plugin | GitHub plugin | 2, 7 |
| 9 | Timeline rail, role chips, coloured labels | GitHub plugin | 3, 7 |
| 10 | Job log | GitHub plugin | 4, 7, 8 |
| 11 | Failed-check count in the danger tone | GitHub plugin | 2, 7 |
| 12 | Boards: shield, reply box, "Files" | design boards, `docs/design` | Q3, Q4 |

PAR-255 redraws the GitHub fixtures and baselines, so slices that change
those pictures wait for it. Slices 11 and 12 are small and can go as soon as
what they depend on is there. Slices 1 to 5 edit neighbouring files of one
plugin: run them one after another.

### 1. Past reviewers

List everyone who reviewed plus everyone still requested, one row each, with
the latest state that counts: approved, changes requested, dismissed,
commented or waiting. A later comment does not replace an approval. A person
who reviewed and was requested again shows as waiting. The pull request's
author, who appears in reviews when replying, is left out.

Acceptance:
- A test with an empty `requested_reviewers` and one approval fails before
  the change and shows the reviewer as approved after it.
- Tests cover approval then comment, request again, a team, and the author.
- No additional request (the test backend's request list is unchanged).

### 2. Header text, counts, totals, panel Files tab

Header subtitle: "octo wants to merge 4 commits into main from topic", short
form when merged or closed. Counts on all four tabs; Checks keeps showing the
failed count, as plain text like today (its colour is slice 11). At the right of the Files
tab: "3 / 14 viewed", +142 −37 and the existing Unified and Split control (the change bar beside
the totals needs a new node and is slice 8).
Panel Files tab: "1 of 14", totals, Viewed beside the picker, and the hint
that split view opens in the window.

Conversation counts comments and reviews with a body. The viewed total uses
`changedFiles`; the GraphQL read covers the first 100 files, so above 100 the
text says "at least".

Acceptance:
- Tree tests assert each string for open, merged and closed states, for one
  commit (singular), and for a pull request with more than 100 files.
- Conversation, Commits and Files counts show before their tab is opened. The
  failed-check count comes with the second read and the viewed count with the
  GraphQL read; until then those two are absent, not zero.
- A user without sign-in sees no viewed progress.

### 3. Conversation side column and merge summary

Side column: assignees, milestone with a progress bar (closed of all issues),
linked issues. Linked issues need one GraphQL field
(`closingIssuesReferences`, first 10) and so only show when signed in.
The description gets an opened-by line with the time, and timeline rows show
the author's role (member, contributor, first time) as a badge.

Merge summary: one callout, always present on an open pull request, such as
"1 failing check · 1 approving review · no conflicts". Danger when a check
fails or there is a conflict, warning when a review is missing, success when
it can merge.

Approving reviews are counted with slice 1's rule: a later comment does not
replace an approval. Today `reviews()` in `api.rs` keeps each person's last
review of any state, so a comment drops the approval from the decision.

Acceptance:
- A test with an approval and then a comment by the same person fails before
  the change and counts one approving review after it.
- Tree tests for blocked, conflicting, mergeable, draft and
  "GitHub is still computing" (`mergeable: null`).
- Empty assignees, milestone and issues draw no empty section.
- A failed linked-issue read leaves the rest of the column in place.

### 4. Commits and Checks tabs

Commits: two-line rows with avatar, relative time, a Latest badge, SHA, Copy
and Open in browser. The host draws every plugin avatar as initials and
ignores its URL; that stays. "Files" on a commit reads
`GET /repos/{slug}/commits/{sha}` and shows that commit's file tree and diff
**inside the Commits tab**, in place of the list, under a line "Files of
abc1234" with a "Back to commits" button. It does not switch to the Files tab:
a plugin cannot on 0.2, and this way the Files tab keeps its place. There are
no Viewed boxes there because GitHub records them for the whole pull request.

Checks: a summary "1 failing, 5 successful, 1 skipped", rows grouped by
workflow, durations on jobs and steps, and status icons using the existing
`icon` node and names (`success`, `error`, `running`, `clock`). Skipped has no
icon name on 0.2, so it shows the word only until slice 10. The workflow name
comes from the jobs response (`workflow_name`); `checks()` hard-codes it empty
today. Checks that are not from Actions sit under their app's name.

Acceptance:
- One commit read per opened commit, reused from the cache on reopening.
- Tree tests: opening a commit's files replaces the list, Back restores it,
  and the Files tab's tree is the same before and after.
- Durations are tested for running, finished and missing times.
- A list of 100 checks and 60 commits stays under 2,000 nodes and 256 KB.
- Grouping makes at most one jobs read per run and stays under the 4
  concurrent and 120 per minute request limits.

### 5. Word marks, window header, footer

- **Word marks.** `diff_rows.rs` already pairs removed and added runs. Compare
  each pair word by word and draw the changed ranges with a stronger tint.
  Skip a pair that is over 500 characters or mostly different. The host draws
  every row of a diff, visible or not, so the ranges are computed once per
  tree and cached, not on each frame. Every plugin's diffs gain it.
- **Window header, host half.** One 52 px line for a plugin window: badge,
  title (from `window-spec`), subtitle, actions. The host truncates the title.
  The plugin name moves to the shield's popover. The workspace name goes from
  the window header only. The panel keeps its header.
- **Window header, GitHub plugin half.** `window_spec` passes the pull
  request's title and number, cut to the 100-byte limit on a character
  boundary with the number kept whole. `window::build` drops its `heading`
  (title) and `caption` (repository) lines, and the repository joins the
  window's subtitle. The panel's own two lines stay. A window that opened with
  a load error has no title to pass, so it keeps "#385" in the header and the
  body heading after Retry; slice 8 removes that exception.
- **Footer.** Removed from panel and window (Q3), with its text in every
  locale. The shield button is unchanged.

Acceptance:
- `design-system` tokens only: the tint and height are added to
  `parla.tokens.json` first if missing.
- Visual scenarios in light and dark, unified and split, plus a long title and
  the minimum window width (the title truncates, the actions do not).
- Plugin tests: title and repository appear once each, in the header and not
  in the body; a title over 100 bytes with multi-byte characters opens; a
  window opened with an error shows the title after Retry.
- `mise run test:perf` and the scroll scenarios within budget.
- The plugin's name is still reachable by keyboard and screen reader.

### 6. Ask before a reinstall adds permissions

`reinstall` compares the staged manifest with the stored grant, as the
automatic update does. Same or fewer permissions: reinstall as today. More:
leave the plugin off and raise the existing "needs consent" notice. `migrate`,
which moves a renamed plugin to its new id, commits the same way and gets the
same check.

Acceptance: a test in `apps/desktop/tests/plugins_versions.rs` installs an
old-API plugin, publishes a build that asks for one more host, and fails
before the change because the plugin is installed without consent. The
existing reinstall tests still pass. A second test does the same for a rename.

### 7. Plugin API 0.3

Everything in "Plugin API additions", with host drawing, SDK builders,
validation, vectors, and all plugins and examples moved to `api = "0.3"` in
the same pull request. No plugin's behaviour or permissions change here: the
redirect permission exists, but no plugin asks for it yet. It is the largest
slice; it may be reviewed as a stack (one pull request per step) that lands
together.

Steps, each with its own tests:
1. Redirect permission.
2. Diff fields, with the change bar drawn in the diff head from the counts.
3. **Tab count and tone.** `tabs` takes only plain strings today and the host
   colours a tab only by selection, so a danger-tone count is not possible
   on 0.2.
4. **Reveal.** `ui.reveal` selects a tab, or scrolls to a diff line and marks
   it. The host keeps owning the selection: it applies the request once, and
   later tree updates keep whatever tab the user is on. Needs a scroll handle
   on the plugin body, which has none today.
5. **Icon set.** Map `chevron-left`, `chevron-right`, `chevron-up` and
   `chevron-down` to the existing `chev-*` art, `skipped` to `minus`, `person`
   to `user` and `edit` to `pencil`. Add three new drawings, `commit`, `merge`
   and `tag`, in the style of the set; `merge` draws the layers icon today.
   The full list of names goes into `view.wit`, where none is written.
6. New nodes: timeline, swatch label, change bar; icon button, first line number,
   header title.
7. All plugins, examples and fixtures moved to 0.3.

Acceptance:
- Each addition has a WIT test, a view-tree vector, a validation test for its
  limits and a visual scenario in light and dark.
- Reveal, host tests: it selects the tab and scrolls to the line; an update
  after it keeps the tab the user then picked; it is refused outside a user
  action and for another plugin's view; an unknown node, tab or line returns
  `not-found` and moves nothing.
- Icons: a test fails for a name in `view.wit` that draws the plug icon.
- Redirect permission, host tests: the allowed redirect works; a direct fetch,
  a POST, a second redirect, letters in place of digits, a longer name and a
  different `from` are refused; headers are dropped; the URL is absent from
  log output. Manifest tests for every rule, card and `Grant::diff` tests.
- `rg 'api = "0\.2"' plugins` finds nothing; the "newer minor" fixture moves
  to 0.4; an 0.2 plugin is refused with the existing message.
- The API README has "Changes in 0.3" and `writing-plugins` (en, es, ca) is
  updated; its first example still says `api = "0.1"`.
- Release order is written in the pull request: plugin packages for 0.3 are in
  the index before the app release that needs them.

### 8. Diff tools in the plugin

Fill in the new diff fields. Expanding reads the file at the head commit with
the existing `file_at_ref`, once per file, and adds up to 100 lines per click
as context. The change bar goes beside the totals in the tab row, and in each
diff head. "Reply in browser" opens the comment's `html_url`. The panel's
Previous and Next become chevron buttons (`chevron-left`, `chevron-right`
from slice 7). The window passes its title in `header-spec.title`, so it also
follows Retry and a renamed pull request, and the body heading kept for a
failed open goes.

Acceptance:
- A test proves line numbers stay right after expanding above, between and
  below hunks, for renamed and added files.
- Expanding stops with "Open in browser" when the file is over 1 MB, is
  binary, or the view would pass its size limits.
- Tree tests assert the change bar's numbers in the tab row and the counts of
  each file, and that a pull request with no changed lines draws no bar.
- `parse_diff` tests assert the hidden count between hunks.

### 9. Timeline rail, role chips, coloured labels

Conversation events move to the new `timeline` nodes with an icon per event
(`commit`, `review`, `comment`, `merge`, `tag`, `person`, `edit`, `x-circle`;
any other event uses `info`), including "1 check failed" from the checks
already read. Review comments quote
their code with `code` and real line numbers. Labels use `swatch-label`.

Acceptance:
- Tree tests per event type, and an unknown event draws a neutral row.
- Labels are readable in light and dark: the colour is a swatch, the text
  uses the theme.
- At most 20 entries as today, within the node limit.

### 10. Job log

See the next section. Last on purpose: its new permission makes every user
confirm the plugin update, and must not hold back slices 8 and 9.

### 11. Failed-check count in the danger tone

The Checks tab passes its failed count with the danger tone through the new
tab fields. Other counts stay neutral. All tabs move from counts inside the
label to the count field.

Acceptance:
- Tree tests: failed checks give a danger count, none gives no tone.
- Visual scenario, light and dark, with the tab selected and not selected.
- The screen reader name says what the number is ("Checks, 1 failed"), so
  colour is not the only signal.

### 12. Boards

Nothing is built. On the pull request boards: add the shield button and leave
the footer out (D3-25), add the reply box at the end of Conversation (D4-32),
and name the tab "Files" (D4-36). Record in `docs/design/README.md` any
difference that stays.

Acceptance: the three boards show each item, checked against the current
baselines, and D3-25, D4-32 and D4-36 are named in the pull request.

## Job log

### What is there

`GET /repos/{slug}/actions/jobs/{id}/logs` answers 302 to a signed URL on
Azure Blob Storage. The host checks each redirect against the plugin's
network permission, so today the call is refused.

Measured:
- 11 jobs of one repository redirected to 8 different hosts, all named
  `productionresultssa<number>.blob.core.windows.net`.
- `GET /meta` lists 140 such names (0 to 19, 30 to 49, 100 to 199).
- The public suffix list contains `blob.core.windows.net`.
- One failed job: 46,290 bytes, 487 lines, 17 groups, one `##[error]`.
  `Range: bytes=0-1023` and `bytes=45000-` answer 206 with the total in
  `Content-Range`. A suffix range (`bytes=-1024`) is ignored and answers 200
  with the whole log.
- Steps carry times to the second and several steps share one second.

### Permission options

| Option | Verdict |
|---|---|
| List the 140 hosts | Not possible: a manifest holds at most 16. Also unreadable, and stale when GitHub adds one |
| `*.blob.core.windows.net` | Refused by the validator (public suffix), and rightly: any Azure customer can own a name there |
| `*.core.windows.net` | Wider still. No |
| **Redirect-only pattern** | Recommended |

```toml
[[capabilities.network_redirects]]
from = "api.github.com"
to = "productionresultssa#.blob.core.windows.net"
```

Rules, enforced by the host:
- `from` must be an exact host in `network`. `to` is a host name with at most
  one `#`, in the first label, standing for 1 to 4 digits, after at least 8
  literal characters. No `*`. At most 4 entries.
- It allows only a GET that arrives by a redirect from `from`. A direct fetch
  of a `to` host is refused, and a `to` host may not redirect further.
- Only `Range` and `Accept` follow; no other plugin header does.
  `Authorization` is already dropped on a host change.
- The plugin never gets the signed URL, and the host never logs it.

The signed URL is a credential for that log. The remaining risk is small:
someone who registers a matching Azure name still needs GitHub itself to
redirect to it.

Card row (final wording with the i18n change): "Download files GitHub links
to: productionresultssa#.blob.core.windows.net", at the same level as an
exact host. `Grant::diff` treats a new entry as a new permission, so the
update waits for the user. Until then the installed version keeps working.

### Showing it

- Only when a failed job is opened: one read, no polling. A running job, an
  expired log (GitHub answers 404 or 410; unproven here) and a missing
  permission each get their own sentence and "Open in browser".
- First `bytes=0-0` for the size, then the last 512 KB with an open-ended
  range. Show at most 500 lines ending at the failure. The WIT body limit is
  4 MB and a quarter of the plugin's memory, so whole logs are not read.
- The log has no step marker and step times are not unique, so the failed
  step is found by the `##[error]` line, back to the `##[group]` before it.
  With several failed steps, step times narrow the search. No match: show the
  tail and say so.
- Strip timestamps, ANSI codes and `##[...]` markers. Draw as plain text,
  never as Markdown. Copy log copies what is shown.
- "Show in Files" appears when an annotation, or a `path:line` in the log,
  names a changed file. The plugin puts that file in the Files tab, then calls
  `ui.reveal` for the tab and the line. A line outside the shown hunks is
  expanded first (slice 8); if that is not possible, the file opens at its top.
- Logs can hold secrets that GitHub failed to mask: memory only, gone when
  the window closes, never in the plugin's storage or Parla's log.

Acceptance:
- Plugin tests from synthetic logs: one failure, several, none, over 512 KB,
  cut in the middle of a character, ANSI codes, 404.
- Plugin tests for "Show in Files": a line in a hunk, a line that needs
  expanding, and a file too large to expand. Skipped steps draw `skipped`.
- An update from the previous version waits for consent, and the old version
  keeps working until then.

## Plugin API additions

All in 0.3. Changing a WIT record or variant changes the component's type, so
existing 0.2 components would not link (reasoned from the version policy,
unproven by a test).

| Addition | Shape | Used by |
|---|---|---|
| Tab count and tone | `tabs(list<tab-label>)` with `tab-label { text, count: option<u32>, tone: option<tone>, count-label: option<string> }`; was `list<string>` | D4-36, slice 11 |
| Diff counts | `diff-block.counts: option<tuple<u32, u32>>`; the host draws the numbers and the change bar | D3-23 |
| Change bar | node `change-bar { additions, deletions }`, for the tab row | D3-22 |
| Diff file link | `diff-block.url: option<string>`: Open in browser button | D3-23 |
| Hidden lines at the end | `diff-block.hidden-after: u32` | D3-24 |
| Expandable lines | `diff-block.expandable: bool`; sends the existing `expand` event with the hunk index, or the hunk count for the end | D3-24 |
| Note link | `diff-note.url: option<string>`: Reply in browser | D3-24 |
| Timeline | nodes `timeline` and `timeline-item { icon, label, tone }`; children are the content | D4-29 |
| Coloured label | node `swatch-label { text, swatch: option<tuple<u8, u8, u8>> }`; the name `label` is taken by today's plain text node, which stays | D4-30 |
| Icon button | `button-block.icon: option<string>`; `label` becomes its accessible name | D4-33, D4-37 |
| First line number | `code-block.first-line: u32` | D4-29, D4-35 |
| Reveal | function `ui.reveal(view, target) -> result<_, error>` with `reveal-target { tab(tuple<node-id, u32>), diff-line(tuple<node-id, u32>) }`: tab index, or new-side line number. Only while handling a user action, on the plugin's own view | D4-35 |
| Header title | `header-spec.title: option<string>`, at most 300 bytes; replaces the title given at opening | D4-28 |
| Icon names | `chevron-left`, `chevron-right`, `chevron-up`, `chevron-down`, `skipped`, `person`, `edit`, and new art `commit`, `merge`, `tag` | D4-29, D4-34, D4-37 |
| Redirect permission | manifest `[[capabilities.network_redirects]]` | D4-35 |

Drawn by the host with no API: copy path and collapse in the diff head (copy
is the user's own click; collapse is view state), and word marks.

URLs follow the rules of `ui.open-url`. An unknown icon name draws the generic
plug icon, as today. `mise run i18n:check` covers the new host
strings.

### Why 0.3 and not more functions on 0.2

`web` and `ui.set-image` were added to 0.2 as new functions, which old
plugins ignore. The same could be done here with a `ui.decorate(view, ...)`
call beside the tree, but the tree and its decorations could then disagree,
`ui.patch` would need a second path, and the new nodes would not fit at all.
`ui.reveal` and the icon names alone could ship on 0.2; they are here because
only slices that need 0.3 anyway use them.

The cost of 0.3: the host loads only its exact minor while the major is 0, so
all plugins move at once. Official ones are reinstalled automatically at
first launch; offline, they stay off until the next launch with a network.
Plugins installed from a file stop until their author rebuilds them. One bump
is why every addition, including the permission, belongs in slice 7 even
though slice 10 uses it later.

## Every slice

- Test first; synthetic fixtures only.
- User docs `plugins/github-previews` in en, es and ca, plugin strings in the
  same locales, and the plugin changelog through the release flow.
- Before and after pictures, light and dark, from `FakeProvider` scenarios.
- `design-reviewer` on slices 2 to 5 and 7 to 12.
- Limits hold: 2,000 nodes, 256 KB per tree, 6 header actions, 120 requests a
  minute. No polling, no timer.

## Not in this plan

- Avatar pictures: the host draws initials for every plugin.
- The setup popover on the board (D4-38): done in PAR-266.
- GitHub fixtures (D4-39): PAR-255.
- Replying to a review comment inside Parla, live logs of a running job, and
  logs of other CI services.
