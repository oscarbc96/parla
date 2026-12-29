---
name: gpui-pitfalls
description: Use when writing or reviewing Parla GPUI (GPUI Fast / gpui-fast) code - click handlers and actions, popovers and menus, accessibility, focus, render cost, timers, secrets, and GPUI tests. Hard-won rules from this codebase, each with the why and the fix.
---

# GPUI pitfalls

Each rule: what to do, why, where it is done right. Search the code (rg) for
the cited names.

## Actions from clicks

- **Do not call `cx.dispatch_action` (App) in a click handler.** Why: the
  clicked window is already being updated, so GPUI logs "window not found"
  and drops it. Fix: call the function directly, e.g.
  `crate::app_state::open_settings(cx)` (`apps/desktop/src/app_state.rs`,
  test `apps/desktop/tests/settings_triggers.rs`), or use
  `window.dispatch_action(Box::new(..), cx)` (`root_view.rs` OpenAuditLog).
  Test the real click, not the action.

## Popovers, menus, selects

- **Float them: `gpui::deferred(gpui::anchored()..)`.** Why: an inline child
  takes layout space and pushes its siblings. Fix:
  `apps/desktop/src/root_view.rs` (notify menu),
  `crates/desktop/components/src/composer.rs`, `reminders_view.rs`; or
  `deferred(div().absolute()..)` (`call_bar.rs` `device_menu`).
- **Close on click-outside and Escape.** `.on_mouse_down_out(..)` plus
  `.on_key_down` on `"escape"` with `cx.stop_propagation()` (`call_bar.rs`).
- **A press on the open menu's own button must close it, not reopen it.**
  Why: `on_mouse_down_out` closes the menu on the mouse-down, then the
  button's handler toggles it open again; a "just closed" flag cleared with
  `window.defer` is already gone when the click (mouse-up) arrives. Fix:
  `components::menu_toggle::JustClosed` (keyed when a view has several
  menus): the press-outside calls `closed(key)`, the button skips its toggle
  when `take(&key)`, and the view root clears it in
  `capture_any_mouse_down` at the start of every press (`channel_details.rs`,
  `aggregate_views.rs`). Test: click the button twice and expect it closed.

## Accessibility and focus

- **Label custom controls.** `.role(gpui::Role::..)`, `.aria_label(..)`,
  `.aria_value(..)` exist on `div` (gpui `elements/div.rs`). Why: a styled div
  is invisible to screen readers. Examples: `components/src/onboarding.rs`
  (RadioGroup/RadioButton), `composer.rs` (ProgressIndicator).
- **Every interactive element is a tab stop with the ring.**
  `.tab_stop(true).focusable().focus_visible_style(focus_style(colors))`; use
  `components::controls::button`/`button_frame`. A disabled control drops the
  tab stop and the pointer (`controls.rs` `.when(enabled, ..)`).

## Render cost

- **No per-frame allocations in `render`.** Why: render runs every frame and
  the `alloc_per_*` perf budgets count allocations. Fix: static keys
  (`icon.rs` `atlas_key` is `&'static str`), build strings and `SharedString`s
  when the data changes, not per render; draw hover-only chrome on demand
  (`docs/design/README.md`, the sidebar "+").
- **Repaint only what changed.** Observe the narrowest entity and `notify`
  only the view that shows it. Test it: `components/tests/sidebar.rs`
  `unrelated_session_notification_does_not_repaint_the_sidebar` counts renders.
- **A cached view rebuilds whenever any entity it read during render
  notifies.** Why: gpui-fast records every `entity.read(cx)` in a draw. Fix:
  copy what you show in the observer (the sidebar's `refresh`), or read with
  `Entity::read_untracked` (vendored patch `0002`) and notify yourself when
  what you read changes: the timeline's `src()` with the session's
  `shown_rev`, tested in `apps/desktop/tests/timeline_repaints.rs`. Clock
  text then needs its own single timer (`arm_status_wake`).

## Timers

- **No polling, no idle timers.** One timer for the earliest deadline;
  re-arm only when the data changes or it fires; dropping the `Task` cancels
  it. Examples: `parla/src/reminders.rs` `arm_reminder_wake`,
  `parla/src/workspaces.rs` (lean timer), `chime_signal/src/machine.rs`
  `next_deadline`.

## Motion

Plan, tokens and inventory: `docs/design/motion.md`.

- **Ask `components::motion::still(cx)`.** True under `Motion::Frozen`
  (screenshots, baselines) or `cx.reduce_motion()` (setting or OS, set by
  `parla::app_state::apply_reduce_motion`). Then spatial motion finishes at
  once. Presets `motion::{enter, exit, pop}` and `motion::presence(id, open,
  cx)` carry the tokens. Why: baselines must be deterministic and reduced motion
  is an accessibility setting.
- **Run only on a state change, then stop.** One-shot: `with_animation` with
  an id that changes per event (a re-render must not restart it); return the
  element untouched once `t >= 1.0`. Mount and unmount: `gpui_base::Presence`
  with a `Transition` from `metrics::duration_*()`. A moving value: `gpui_base::Transition`.
  `repeat()` only while a visible state holds (someone types, something
  loads) and dropped when it ends (`typing_dots.rs`, `spinner.rs`). Why: the
  idle budgets (`cpu.idle`, `wake.idle`, `idle.frames` 0) and `cpu.anim`.
- **Tokens only.** Durations `duration_fast()`/`base` (`slow` for wide travel),
  curves `cubic_bezier(easing_standard() | easing_exit() | easing_pop(), t)`;
  the constants ignore the theme. `easing_pop()` overshoots, so use it on scale only, never on a size or offset.
  Examples: `composer.rs` typing line, `copy_feedback.rs`.
- **Scale with `.scale(factor, origin)`, not by sizes.** Paint only: layout and
  hit area stay, so nothing around it moves. End at exactly 1.0 (views in a scaled
  element are not retained) and put it inside a `deferred`, not around it.
  Examples: `motion.rs` `PopupSample::wrap`, `reactions.rs`.
- **Animate inside the view that changed.** Never notify a parent or a list
  to drive a row's animation; a retained list must not repaint for one row.
- **Test it.** End state after the duration, end state on the first frame
  with `cx.set_reduce_motion(true)`, and no frame requested after the end.

## Secrets

- **Wipe and redact.** Hold secrets in a type that zeroizes on drop and has a
  redacted `Debug`, no `Clone`/`Display`/`Serialize`: `domain/src/secret.rs`
  `SecretText`. Use `zeroize::Zeroizing` for temporaries
  (`parla/src/dev_credentials.rs`).

## Tests

- GPUI test context: `#[gpui::test] fn t(cx: &mut TestAppContext)`, a window
  with `cx.add_window_view(..)`, then `run_until_parked()` and a draw.
- Click what is drawn: `vcx.debug_bounds("<debug_selector>")` then
  `vcx.simulate_click(b.center(), Modifiers::none())`
  (`parla/tests/settings_triggers.rs`). Keys: `vcx.simulate_keystrokes("down")`.
- Layout must not jump: read bounds before and after and assert equal
  (`components/tests/search_panel.rs` "the width does not jump").

## GPUI Fast API notes

GPUI Fast (`gpui-fast` 0.1.19) is gpui-pre 0.3.14 plus retained views and
scroll layers.

- **A retained view must `cx.notify()` when state outside entities and
  globals, or the clock, changes what `render` shows.** Why: a retained view
  replays its last paint until notified. Fix: notify at the change; examples:
  `files_tab` `load_more`, the timeline status expiry.
- **Hover is frozen 100 ms after a wheel event.** Why: scroll layers replay
  while scrolling. Tests that hover right after a scroll can disable the
  freeze (`set_hover_freeze(false)`).
- **Scroll layers allocate GPU tiles for `div` scroll areas** (up to 64 MB per
  window, a `mem.idle1` risk); lists replay row paint ops without tiles.
- **Diagnose with env switches:** `GPUI_VIEW_RETENTION=0` turns retained views
  off, `GPUI_SCROLL_LAYERS=0` turns scroll layers off. Stale paint that
  disappears with retention off is a missing `cx.notify()`.

- **Parse dynamic key strings with `Keystroke::parse_with_os(&str, os)`.**
  Why: gpui-pre's `Keystroke::parse` takes `&'static str`. Fix: pass the
  platform's OS, e.g. `cx.platform_info().os` in tests or `os.gpui()` in
  `settings/src/keymap.rs`.
- **Convert colours with the `themes::color` helpers** (`rgb_to_hsla`,
  `hsla_to_rgba`, `themes/src/color.rs`). Why: gpui-pre has no `ColorExt`;
  `Rgba` and `Hsla` use plain `r g b a` and `h s l a` fields.
