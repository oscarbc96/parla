# Motion

Parla is warm and playful: navy `#211E4C` with amber, orange and coral. Its
motion should feel the same way. Things you do answer back quickly, and nothing
makes you wait for an animation. This page is the plan: what moves today, the
rules every animation follows, and every place a small animation would help,
with its tokens and its reduced-motion fallback. The work is filed as tickets
PAR-187 (the foundation, done) to PAR-196 (see [Tickets](#tickets)).

## Principles

1. **Quick.** Enter in `fast` (120 ms) or `base` (180 ms). Leave in `fast`.
   `slow` (260 ms) is only for travel wider than a sidebar (a pane split).
   Nothing over 240 ms that you have to wait for.
2. **Never in the way.** Input is never blocked. A click on something that is
   still animating acts on its final state, and a new change starts from where
   the old one is (no snap back to the start).
3. **Caused by you or by news.** Motion answers a state change: you sent, you
   reacted, someone wrote, a menu opened. It runs once and stops. Nothing loops
   while idle (the typing dots and the spinner loop only while their state
   holds, and both already stop).
4. **Small.** Scale 0.96 to 1, or 0.6 to 1 for a pop; slides of 4 to 8 px
   (`SPACE_2` to `SPACE_4`), or the panel's own width. No rotation over 180
   degrees, no bounce on position or size, so text never jumps.
5. **Reduced motion is a first-class path.** Under reduced motion a spatial
   animation (slide, scale, size) finishes at once; a short opacity fade of
   `fast` or less may stay (it is not motion). Every row of the inventory
   names its fallback.
6. **Cheap.** Animations count against frame time (`frame.scroll`,
   `frame.type`) and `cpu.anim` in `apps/desktop/tests/perf_budget.toml`.
   An animation that ends draws no more frames, so `cpu.idle`, `wake.idle` and
   `idle.frames` stay at their idle values.

## Tokens

All in `parla.tokens.json` under `motion`, mirrored in `themes::metrics`
(checked by `crates/desktop/themes/tests/metrics.rs`).

| Token | Value | Rust | Use |
| --- | --- | --- | --- |
| `motion.duration.fast` | 120 ms | `DURATION_FAST` | small things appear, every exit, hover fades |
| `motion.duration.base` | 180 ms | `DURATION_BASE` | panels, toasts, pops, page slides |
| `motion.duration.slow` | 260 ms | `DURATION_SLOW` | wide travel only (a pane split) |
| `motion.duration.feedback` | 1500 ms | `DURATION_FEEDBACK` | how long "Copied" or a check mark stays |
| `motion.duration.spinner-delay` | 150 ms | `DURATION_SPINNER_DELAY` | a spinner waits this long before it shows |
| `motion.duration.spinner-turn` | 1000 ms | `DURATION_SPINNER_TURN` | one spinner turn |
| `motion.duration.typing-pulse` | 1200 ms | `DURATION_TYPING_PULSE` | one cycle of the typing dots |
| `motion.easing.standard` | `cubic-bezier(0.2, 0, 0, 1)` | `EASING_STANDARD` | everything that enters or moves |
| `motion.easing.exit` | `cubic-bezier(0.4, 0, 1, 1)` | `EASING_EXIT` | everything that leaves |
| `motion.easing.pop` | `cubic-bezier(0.34, 1.56, 0.64, 1)` | `EASING_POP` | scale only: a reaction, a badge, a check mark (peaks near 1.1) |
| `motion.typing-fade` | 0.6 | `TYPING_FADE` | share of the typing pulse a dot takes to fade back to rest |

`motion.easing.pop` is new with this plan; the other tokens already existed.
Distances come from the spacing scale (`SPACE_2` 4 px, `SPACE_4` 8 px).

A theme file can set every token above (same names, see
`theme-coverage.md`, Motion keys). Views read them through the functions of
`themes::metrics` (`duration_base()`, `easing_standard()`, `typing_fade()`);
the constants are only the defaults. A duration is capped so nothing blocks
(`fast` and `base` at 240 ms) and a loop can only be slowed down (`spinner-turn`
at least 1000 ms, `typing-pulse` at least 1200 ms), so a theme never draws more
frames a second than the default. Only `easing.pop` may overshoot, and reduced
motion wins over whatever a theme says.

## What moves today

| Where | What | How | Reduced motion |
| --- | --- | --- | --- |
| `components/src/composer.rs` (`sync_typing`, `render_typing`) | the "is typing" line grows in (`base`, standard) and shrinks out (`fast`, exit) | `with_animation` (`motion::enter`, `motion::exit`), one timer per transition | shown or hidden at once |
| `components/src/typing_dots.rs` | three dots brighten in turn | `with_animation(..).repeat()`, only while someone types | still dots |
| `components/src/spinner.rs` | spinner turns after a 150 ms delay | `with_animation(..).repeat()` while loading | a still glyph |
| `components/src/copy_feedback.rs` | the success mark: a check pops by scale from 0.6 (`base`, pop) on copy, save, remind, schedule and copy link, back after `feedback` | `with_animation` (`motion::pop`), one timer for the whole app | the check shows without the pop |
| `components/src/toast_stack.rs` | a toast slides up 8 px and fades in (`base`, standard), drops 4 px and fades out (`fast`, exit); the others glide to their place (`base`, standard) | `motion::presence` per toast, GPUI Base `transition` for the glide; no timer beyond the toast's own stay | appears, moves and leaves at once |
| `components/src/nav_stack.rs` (onboarding pages) | horizontal page slide (`base`) | GPUI Base `NavStackState` | `NavMotion::Immediate` |
| `components/src/caret.rs`, `text_input/caret_view.rs` | caret blink with a `fast` fade | one timer per blink phase, stops when unfocused | caret stays on |
| `media` (animated GIF and emoji) | frame clock | `media::clock`, `Motion::Frozen` stops it | first frame |
| `components/src/badge_motion.rs` (sidebar rows, `rail.rs`) | a new mention badge fades in (`base`, standard) and pops from 0.6 about its middle, number included (`base`, pop on the scale only); a count that rises crossfades with a 4 px rise (`fast`); a cleared badge fades out and shrinks to 0.8 (`fast`, exit); a rail count past 99 does not move while it reads "99+". The rail's unread bar only fades in and out. A row turning unread crossfades its name to `sidebar.text-strong` (`fast`). The scale is paint only: layout and hit area stay | one small view per moving badge or name; frames are asked for only until the run ends. A run draws only its own view again, not the sidebar, as long as a frame keeps its layout (Parla's patch to GPUI Fast, `third_party/gpui/patches/gpui-fast/0013-*`) and the sidebar has no scroll layer: right after scrolling, a moving badge may draw the whole sidebar for a while. Nothing moves until the session is synced, at first sync and at each re-sync (`SidebarSource::synced`) | drawn at once |
| `components/src/reaction_motion.rs`, `reactions.rs` (timeline and thread pills) | a new pill pops from 0.6 (`base`, pop); a count crossfades with a 4 px rise (`fast`, standard); your toggle crossfades the colours and presses from 0.9 (`fast`, standard), both painted at that scale about the pill's middle, so the row's layout does not move; a pill at 0 fades and narrows out (`fast`, exit). Only live changes of messages already shown move (what a load or refetch brings does not); while one does, the list redraws every frame (rows are not views) | progress from the start time and `request_animation_frame` until it ends | shown at once |
| `components/src/timeline_motion.rs` (your sent row, a live message while you are at the bottom) | the row fades in with a 4 px (`SPACE_2`) rise (`base`, standard); never for history, scrollback, a channel switch or a reload | state per row; `request_animation_frame` until the run ends (the timeline draws each of those frames: GPUI cannot redraw one list row) | appears at once |
| `components/src/timeline_motion.rs` (pending and failed sends) | pending is drawn at `opacity.pending` and fades to full on confirm (`fast`); a failed send's error line fades in (`fast`), no shake | state per row, the timeline draws the frames | dimmed, then full or the error line at once |
| `components/src/timeline_motion.rs` ("New" divider, jump-to-latest pill) | the divider fades in; the pill slides up 8 px (`SPACE_4`) with a fade (`base`) | state per row, the timeline draws the frames | appear at once |
| Empty views (`timeline.rs` empty channel and intro, `aggregate_views.rs`, `later.rs`, `drafts_view.rs`, `saved_view.rs`, `threads_view.rs`, `catch_up.rs`, `catch_up_all.rs`) | the tile or note fades in with a 4 px rise, once per mount (`base`, standard) | `motion::hello` | in place at once |
| Loading skeleton to content (`timeline.rs`, `list_view.rs`, `thread_panel.rs`) | content fades in (`fast`, standard); in the timeline and lists on the pane's ground, which covers the still skeleton as it fades, in the thread panel the reply rows alone | `motion::handoff` | swaps |
| The first-run tour (`tour.rs`) | the coach card and spotlight move to the next spot (`base`, standard) | `motion::presence` | jumps |
| `components/src/motion.rs` | the one reduced-motion check, the presets and the mount wrapper the rows above use (no motion of its own) | `still`, `enter`, `exit`, `fade_in`, `pop`, `feedback`, `presence`, `openness`, `collapse_openness`, `popup`, `linger`, `toggle`, `glide`, `hello`, `handoff` | finishes at once |
| `components/src/popover.rs`, the Notify, conversation and Do Not Disturb menus (`apps/desktop` hosts), the pins popover | open: grows from 0.96 at the anchor side, with a fade and 4 px (`SPACE_2`) from it; close: fade | `motion::popup`, `motion::linger` (`fast`, standard in, exit out); a closing one takes no press or key | at once |
| `components/src/submenu.rs` | a submenu grows from 0.96 and slides 4 px out of its menu, and fades out | `motion::popup`; it is drawn deferred, so it takes the parent menu's fade itself | at once |
| `components/src/composer.rs` send later | the menu opens like a popover; its chevron turns 180 degrees | `motion::popup`, `motion::toggle` (`fast` standard) | at once |
| slash menu, completion list, quick switcher | fade plus 4 px rise on open, at full size (you are reading the rows as you type); the highlight slides between rows | `motion::popup` with `flat()`, `motion::glide` (`fast` standard) | at once |
| emoji and GIF picker (composer, timeline, status dialog) | open and close as a popover; the emoji tab tile slides to the picked tab | `motion::linger`, `motion::glide` | at once |
| `reactions.rs` tooltips | fade in | `with_animation` (`motion::fade_in`) | at once |
| `apps/desktop/src/root_view.rs` (right panel: thread, details, profile, group) | slides in from the right by its width with a fade (`base`, standard), out reversed (`fast`, exit); the centre takes its final width and is clipped, so the timeline is laid out again each frame but its text does not rewrap. A closing thread keeps its messages, and a group its members, until it is gone; the keyboard leaves at once | `gpui_base::transition` on how open it is (`motion::openness`), so a toggle mid-way reverses | at once; a drag of its edge is not animated; a plugin panel always appears at once, as its view can move to another window, and so do the panels inside the panes of a split window |
| `apps/desktop/src/root_view.rs` (sidebar) | width closes to 0 and back (`base`, standard), contents clipped, not reflowed | same | at once; a drag of its edge is not animated |
| `apps/desktop/src/root_view/split_motion.rs` (pane split, `split-panes.md`) | a new pane grows from the divider and the old one narrows; closing reverses it (`slow`, standard). Every pane has its final size, focus and hit area from the first frame: the bare ground of a pane (`components/src/pane_ground.rs`) covers what the moving line has not reached, so nothing is laid out again. A closed pane is let go at once and the line runs over empty ground. A close or split mid-way starts from where the line is drawn | one line per split on the way, kept by the window; ended by a divider drag or step, equalize, a window or sidebar resize, a zoom, a swap and a workspace switch; closing or popping out a zoomed pane starts none | at once; restored panes always appear at once |
| `apps/desktop/src/root_view/split_view.rs` (focused pane) | the focus border and its bar crossfade between the panes (`fast`, standard) | `motion::toggle` per pane | swaps |
| `components/src/search_panel.rs` (context pane) | slides in and out like the right panel; the results beside it follow its width | same | at once |
| `components/src/controls.rs` (`button`) | a pressed button scales to 0.97, label included (`fast`), back on release; layout and hit area stay | GPUI `press_scale` (`motion::feedback`) | no scale |
| `components/src/controls.rs`, `sidebar.rs`, `list_view.rs` | icon button, sidebar button and column heading hover backgrounds crossfade in (`fast`), out at once. Sidebar and list rows change at once: a fade redraws the whole view on every frame, too much for a pointer sweep | GPUI `hover_fade` (`motion::feedback`) | swaps |
| `components/src/timeline.rs` (hover bar) | the bar fades in (`fast`) after the pointer has rested `fast` on the row; out at once. It is not drawn or clickable before that | one-shot timer, ended when the pointer leaves, then `with_animation` | shown at once |
| `components/src/settings_controls.rs`, `controls.rs` (`check_box`) | the switch thumb slides, the check mark draws (`fast`) | `motion::toggle` | swaps |
| `components/src/composer.rs` (Send, Send later) | the chevron fades and slides `SPACE_2` in and out, Send's colour crossfades (`fast`) | `motion::toggle` | swaps |
| `components/src/load_state.rs` | skeleton blocks | **still on purpose**: a shimmer would repaint every frame while waiting | nothing to do |
| `components/src/call_pill.rs` | you join: the call pill fades in (`base`) | `with_animation` (`motion::enter`), once | appears at once |
| `components/src/live_call_bar.rs`, `call_bar.rs` | you join: the bar above the timeline and the browser's call bar slide down 8 px with a fade, and your own tile in the bar above the timeline fades in (the call window's controls do not slide) | `with_animation` (`motion::enter`), once | appears at once |
| `components/src/call_motion.rs` (both call bars and the call pill) | someone else joins or leaves (told apart by their id, not their name): their avatar pops in by scale from 0.6, or fades out (the pill never draws more faces than it has places, so one from behind "+N" waits for the one leaving) | `motion::pop` (`.scale`), `motion::exit`; one timer to drop the mark | at once |
| `components/src/call_bar.rs`, `call_mini.rs`, `call_pill.rs` | mute and camera toggles crossfade their icons (`fast`: the new one with the standard curve, the old one with the exit curve) | `with_animation`, one timer | swaps |
| `components/src/ring_banner.rs` | the banner slides in (`base`); the two rings pulse while it rings, and the loop goes with the banner | `with_animation`, and `.repeat()` with 12 steps over `typing-pulse` in a view of its own | still rings |

"All caught up" was planned with a logo bubble that pops once. The pop was
dropped: those views have no logo bubble, so the note fades in like the other
empty views.

Everything else (the sidebar's menus, the thread window's more menu, the
command palette) appears and disappears in one frame.

The GIF picker's tabs have no underline, so
they switch at once. A closing popup covers its own area until it is gone, so
its rows cannot be pressed.

## How to animate in GPUI

The rules below are also in the `gpui-pitfalls` skill (section Motion).

- **Is motion on?** Ask `components::motion::still(cx)`. It covers both of
  Parla's switches: `components::motion(cx)` (`Motion::Frozen` for
  screenshots and visual baselines) and `cx.reduce_motion()` (the
  `reduce_motion` setting or the OS, set by
  `parla::app_state::apply_reduce_motion`).
- **Presets.** `components::motion::{enter, fade_in, exit, pop}` return the
  `gpui::Animation` with the duration and curve tokens (`pop` overshoots:
  scale only). Use them before hand-building one.
- **One-shot on a state change: `with_animation`.** Give the element an id
  that changes with the event, so a new event restarts it and a plain
  re-render does not. Rows of a virtual list that can leave the screen keep the
  start time instead (`components/src/reaction_motion.rs`). GPUI's
  `AnimationElement` already renders the end state under `cx.reduce_motion()`
  and schedules no frames after the end. The animator gets the eased value,
  so end with the settled element at 1: a `standard` or `exit` value may
  return the element untouched once `t >= 1.0`, a `pop` value may not (it is
  above 1 while it overshoots), so pass it to `scale` for every `t` (a factor
  of 1 is no scale).
- **Mount and unmount (popovers, toasts, panels): `motion::presence`.**
  `presence(id, open, cx).sample(window, cx)` (over GPUI Base `Presence`)
  keeps a closing element drawn through its exit, reports
  `should_render() == false` when it is gone, and finishes at once when
  `still`. A pure fade that may run under reduced motion builds its own
  `gpui_base::Transition` with `ReducedMotion::Continue`.
- **A value that moves (a width, an offset): GPUI Base `Transition` on the
  value**, not a timer and a field. It reverses from where it is when the
  target flips mid-way.
- **Curves.** `with_easing(|t| themes::metrics::cubic_bezier(easing_standard(), t))`;
  `easing_pop()` only on scale.
- **Scale with `.scale(factor, origin)`**, never by sizes. It scales what is
  painted, text included, about `origin`, a fraction of the element's bounds
  (`point(0.5, 0.0)` is the middle of the top edge). Layout, hit area, focus and
  accessibility stay at the final place, and a clip from outside the element does
  not move. Text keeps the glyphs it has at rest, so it is a little soft while it
  moves: use it for motion, not to show something at another size. End at exactly
  1.0, where the element is a normal one again; views inside it are drawn on every
  frame until then. A `deferred` child is not scaled: scale inside it. It is
  Parla's own patch to GPUI Fast (`third_party/gpui/patches/gpui-fast/0010-*`).
- **No idle work.** No timer, `repeat()` or `request_animation_frame` without
  a state that ends it. A loop (`repeat`) is only allowed while a state holds
  that the user can see (someone types, something loads), and it stops when
  the state ends. A finished animation leaves no element state that asks for
  frames. Animations in hidden or inactive windows draw nothing (`cpu.anim`).
- **No layout bounce.** Animate opacity, scale and translation. Animate a size
  only when the thing itself opens (the typing line, a panel), with
  `overflow_hidden`, and never with `EASING_POP`.
- **Retained views.** Animate inside the view that changed; do not notify a
  parent to drive a child's animation (`gpui-pitfalls`, Repaint only what
  changed). Keep the timeline and sidebar rows retained: an animation on one
  row must not repaint the list. GPUI Fast cannot do that inside a `list`
  (its rows are not views): there, the list redraws while the pill moves, and
  the test checks that no other row moves or is measured again.
- **Tests.** Each animated thing gets a GPUI test that (1) the end state is
  drawn after `DURATION_*` on the test executor, (2) under
  `cx.set_reduce_motion(true)` the end state is drawn on the first frame, and
  (3) after the end no frame is requested (`run_until_parked` returns and a
  second draw paints nothing new): `assert_no_frames` in
  `components/tests/common`. A stepped loop (spinner, typing dots) wakes on a
  timer, so also count its renders. Visual baselines run with
  `Motion::Frozen`, so they always show the end state.

## Inventory

One row per place. Durations and curves are the tokens above. "Fallback" is
what reduced motion does. Ticket is the group it is filed under.

| Place | Trigger | Purpose | Animation | Duration, curve | Fallback | Ticket |
| --- | --- | --- | --- | --- | --- | --- |
| Long press | n/a on desktop | | hover covers it; the mobile apps follow their platform | | | none |
| Typing indicator | someone types | already done (PAR-046) | | | | done |
| Caret | focus | already done (PAR-047, PAR-110) | | | | done |
| Copy buttons | copy | already done (PAR-028) | | | | done |

## Tickets

Ordered by delight per effort. PAR-187 comes first because the others use it.

| Ticket | Group | Size |
| --- | --- | --- |
| PAR-187 | Motion foundation: one reduced-motion helper, preset transitions, a frame-stop test helper (done) | S |
| PAR-188 | Popovers, menus, the send-later chevron, pickers and tooltips (done) | S |
| PAR-189 | Reactions pop | S |
| PAR-190 | Toasts and success check marks (done) | S |
| PAR-191 | Unread badges and sidebar rows (done) | S |
| PAR-192 | Sending and new messages in the timeline (done) | M |
| PAR-193 | Panels, sidebar collapse and the pane split (done) | M |
| PAR-194 | Hover, press and toggle feedback (done) | M |
| PAR-195 | Calls: join, participants, ring (done) | M |
| PAR-196 | Empty states, caught up, loading handoff and the tour (done) | S |

Each ticket's PR: test first (end state, reduced motion, no frames after the
end), `mise run test:perf` and the `scroll` and `idle` perf scenarios in the
Performance section, before and after recordings or shots, and this page
updated (move the row to "What moves today").
