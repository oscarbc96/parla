# Comparing resource use with another client

`mise run perf:compare` measures running desktop apps side by side on macOS:
Parla and any other client (the official one, another build of Parla, a
browser). It samples them over the same window and writes markdown tables
under `target/perf/compare/`. It reads the system tools `top`, `ps`, `nettop`
and `du`; it needs no sudo, no build and no change to either app.

The latest results are at the end of this page.

## How it works

```sh
# Sample every process of each app for 60 s, one sample a second.
mise run perf:compare -- sample --app <bundle id> --app <bundle id> --seconds 60 --label idle

# Time from launch to the first window (quits and relaunches the app).
mise run perf:compare -- start --app <bundle id> --runs 3 --restart-ok

# Join every window measured so far into target/perf/compare/summary.md.
mise run perf:compare -- report
```

`--app` takes a bundle id (`com.justparla.parla`), a `.app` path or a
process name. With a bundle id or path, every process whose executable lies
inside the bundle counts for that app: an Electron app runs a main process,
a renderer, a GPU process and several helpers, and they are all summed. With a
process name only processes with that executable name count.

`sample` runs one `top -l <n> -s <interval>` over every process for the
whole window. At each top sample it runs `ps` to map process ids to apps, so
helpers that start during the window are counted from the moment they appear.
`nettop` is read once before and once after the window. Each run writes
`<label>.json` (machine, load, raw summary) and `<label>.md` (the table).
`--out` changes the directory, `--interval` the sample period (seconds).

The logic is `scripts/perf-compare.ts` (tests in
`scripts/perf-compare.test.ts`, run by `mise run test:repo`); the task file
is `mise-tasks/perf/compare`.

## What each metric means

All numbers are the sum over the app's processes at one sample, then
summarised over the samples of the window.

| Metric | Source | Meaning |
|---|---|---|
| CPU % mean, p95 | top `%CPU` | Share of one core used, averaged and at the 95th percentile over the samples. 100 is one full core. The first sample is skipped (top has no interval for it yet). |
| Energy impact mean, p95 | top `POWER` | The Energy Impact number Activity Monitor shows: a unitless score from CPU time, wakeups and GPU use. Lower is better; it is comparable between apps on the same machine only. |
| RSS mean, max | ps `rss` | Resident pages in RAM. It drops when macOS compresses or swaps memory, so it understates use on a machine under memory pressure. |
| Footprint mean, max | top `MEM` | Physical footprint: the memory the app is charged for, resident or compressed. This is the number Activity Monitor shows as Memory, and the better one to compare. |
| Threads max | top `#TH` | Most threads alive at one sample, all processes together. |
| Processes | ps | Most processes the app ran at one sample. |
| Idle wakeups / s | top `IDLEW` | Times per second the app woke a CPU from idle (timers, polling). Each one costs energy on a laptop. top counts them per process since it started; the rate is the rise over the window. |
| Context switches / s | top `CSW` | Times per second the app's threads were scheduled on or off a CPU: a rough count of how often it does any work. |
| Network in, out | nettop | Bytes received and sent by the app's processes during the window. |
| App bundle | du | Size of the `.app` on disk. |
| Data and caches | du | Size of the app's folders under `~/Library` (Application Support, Caches, Containers, Group Containers, HTTPStorages, WebKit, Logs, Saved Application State), found by bundle id or app name. |

`start` quits the app (AppleScript `quit`, then SIGTERM after 15 s), waits
2 s, launches it with `open -b` and polls System Events every 25 ms until the
app has a window. The time is launch to first window, with the file cache
warm (a true cold start needs `sudo purge` first). A window can show before
its content loads, so the number favours neither app but is not "ready to
read". The terminal needs the Accessibility permission for System Events.

## Caveats

- Same account, same windows. Sign both apps in to the same workspace, open
  the same channel and leave both windows the same size. Compare the same
  window (idle, switching, scrolling, typing) for both, measured the same way.
- Machine quiet. Close builds, browsers and other heavy apps. The script warns
  when the 1-minute load is above half the CPU count and records the load at
  the start and end of each window. A noisy machine inflates CPU, and memory
  pressure lowers RSS (footprint is the steadier number).
- Visible or covered. On macOS a covered window draws nothing, so an app in
  front costs more than one behind. Keep both in the same state for idle
  windows; for interactive windows the driven app is in front.
- Energy impact without powermetrics. `sudo powermetrics --samplers tasks`
  gives energy per process in mW-like units; it needs sudo. Without sudo the
  script uses top's `POWER`, the same score Activity Monitor shows.
- Wakeups, context switches and network depend on the workspace: a busy
  channel brings real-time events to both apps.
- Each run is one sample of a noisy system. Repeat a window (different
  `--label`) and compare the spread before drawing conclusions.
- Do not take screenshots of another vendor's app for publication; publish
  text and numbers only. Account data (names, channels, messages) never goes
  in the results.

## How to rerun

1. Quit what you can; let the machine settle a few minutes.
2. Start both apps, sign in to the same workspace, open the same long
   channel, make the windows the same size.
3. Idle, 10 minutes, both apps at once, untouched:
   `mise run perf:compare -- sample --app <a> --app <b> --seconds 600 --label idle`
4. Interactive windows, one app at a time, 60 s each, both apps sampled.
   Bring the app to the front and start the sample, then drive it for the
   whole window. Read the driven app's column.
   - Switching: `option-down` and `option-up` through the sidebar, about
     two conversations a second (both apps use these keys). For example:
     `osascript -e 'tell application "System Events" to repeat 50 times' -e 'key code 125 using option down' -e 'delay 0.5' -e 'end repeat'`
   - Scrolling: scroll the long channel up and back down with the trackpad
     or mouse wheel, steadily, for the whole window.
   - Typing: click the message box and type continuously (never press
     Enter), then select all and delete. For example:
     `osascript -e 'tell application "System Events" to repeat 20 times' -e 'keystroke "the quick brown fox jumps over the lazy dog "' -e 'end repeat'`
   Use labels such as `switch-parla`, `switch-other`.
5. Start time: `mise run perf:compare -- start --app <a> --runs 3 --restart-ok`
   for each app you may restart.
6. `mise run perf:compare -- report` and copy `target/perf/compare/summary.md`
   below with the date, machine and versions.

## Results

### 2026-12-21: Parla 0.0.31-beta.22 and the official client 4.51.180

Machine: Apple M2 Pro, 10 cores, 16 GB, macOS 26.7.1. Both apps signed in
to the same two workspaces; the interactive windows ran in the same small
test workspace, same channels, windows about the same size. Energy impact is
top's `POWER` (no sudo for powermetrics on this run).

Not a quiet machine: other agents were building on it, with a 1-minute load
of 8 to 30 on 10 cores (last column) and the disk briefly full. Read the
numbers as an order of magnitude, not a benchmark; rerun on a quiet machine
before quoting single figures.

Each row is the app being measured; in the interactive windows it is the
app being driven, in front.

| Window | App | CPU % mean | CPU % p95 | RSS max (MB) | Footprint mean (MB) | Footprint max (MB) | Threads | Processes | Context switches / s | Net in (KB) | Net out (KB) | Load |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Idle, 10 min | Parla | 0.0 | 0.1 | 18 | 111 | 112 | 22 | 1 | 5 | 10.3 | 0.5 | 30 |
| Idle, 10 min | Official | 0.5 | 3.1 | 252 | 620 | 623 | 133 | 7 | 103 | 0.0 | 0.0 | 30 |
| Switching, 60 s | Parla | 5.4 | 8.0 | 87 | 78 | 79 | 21 | 1 | 316 | 97.3 | 29.8 | 9 |
| Switching, 60 s | Official | 34.9 | 51.4 | 844 | 975 | 1151 | 137 | 7 | 2178 | 302.6 | 1584.5 | 10 |
| Scrolling, 60 s | Parla | 10.7 | 14.4 | 69 | 120 | 120 | 24 | 1 | 625 | 5.9 | 3.3 | 25 |
| Scrolling, 60 s | Official | 16.7 | 55.4 | 536 | 914 | 931 | 136 | 7 | 1252 | 0.0 | 0.0 | 24 |
| Typing, 60 s | Parla | 28.0 | 35.9 | 61 | 120 | 120 | 22 | 1 | 2557 | 1.1 | 1.6 | 10 |
| Typing, 60 s | Official | 91.8 | 111.2 | 820 | 1025 | 1298 | 136 | 7 | 8520 | 10.2 | 9.9 | 8 |

Energy impact equalled CPU % in every window for both apps (top reported no
idle wakeups and its `POWER` then follows CPU time), so it is not repeated.
Idle wakeups per second were 0.0 to 0.1 for both apps in every window.

| On disk and at start | Parla | Official |
|---|---:|---:|
| App bundle (MB) | 92 | 312 |
| Data and caches (MB) | 44 | 2420 |
| Start to first window (ms, 3 runs) | 1332, 1276, 411 (median 1276) | not measured |

Notes:

- Parla was restarted for the start measurement before its switching
  window, so that window shows a freshly started process (footprint 79 MB
  against 111 to 120 MB for the instance that had run for days). The
  official client was not restarted: quitting it was out of scope for this
  run, so its start time is missing.
- A first Parla switching run did not reach the app (0.1 % CPU); it was
  rerun with a `ps` CPU-time cross-check (3.95 s of CPU over the 60 s
  window, 6.6 %, against 5.4 % from the samples).
- The typing driver sends keystrokes much faster than a person types, so
  typing numbers are an upper bound for both apps.
- The test channels are short; scrolling went through their whole history
  and back.
