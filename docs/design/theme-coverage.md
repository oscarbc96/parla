# Theme coverage: what a theme file cannot change

A theme file sets **colours only**: the keys of `color_entries` in
`crates/desktop/themes/src/theme_json.rs:207` (`style`, `parla` and `syntax`).
Every colour of the theme model has a key. Sizes, radii, fonts, line heights,
shadows, motion and opacities are fixed when the app is compiled; the font
families and sizes are user settings, not theme values.

This page lists the values the check below counts, and under
[Seen by hand](#seen-by-hand) the ones a manual sweep found past it, with the
token that would open each to a theme file. Line numbers are those of the audit
(25 December 2026, on commit `adba769f2`); `mise run lint:theme-coverage --
--list` prints today's for the counted ones.

## The check

`mise run lint:design` (part of `mise run lint`) scans the whole UI source and
counts, per file and kind, the values a theme file cannot change.
`scripts/theme-coverage-offenders.txt` holds the counts, and they may only
shrink:

- A new fixed value fails. Read it from the theme, or add
  `// design: allow <reason>` when it is content or geometry and not chrome.
- A value that moved into the theme fails until the count is lowered:
  `mise run lint:theme-coverage -- --update`. It never raises a count.
- A new constant in `themes::metrics` fails too: a name does not make a value
  themeable. Until sizes can come from a theme file, a new size token needs a
  deliberate edit of the offenders list, reviewed in the PR.

The scan reads text, not types, so a new fixed value can still pass it.
Reviewers look for these:

- a number that reaches the call through a variable, a function or a closure
  argument: `let strength = 0.9`, `pulse(.., 0.55)`;
- a conditional or a sum: `.opacity(if a { 0.4 } else { 1.0 })`,
  `px(16.0 * n)`;
- a font named through a constant: `.font_family(DEFAULT_CODE_FONT)`;
- `.font_bold()` and the like, and `Pixels(13.0)` in place of `px(13.0)`;
- a fraction such as `relative(0.5)`, or a token times a number;
- a colour or a number swapped for another in the same file, since only the
  count is compared;
- a value inside a dependency.

The web pages and the mobile apps are outside the scan.

## Summary

| Group | Gaps | Counted as |
| --- | --- | --- |
| [Colours](#colours) | 12 | `colour` |
| [Opacities and derived colours](#opacities-and-derived-colours) | 41 | `alpha` |
| [Fonts, weights and line heights](#fonts-weights-and-line-heights) | 26 | `font` |
| [Shadows and rings](#shadows-and-rings) | 83 | `shadow` |
| [Sizes written in place](#sizes-written-in-place) | 25 | `size` |
| [GPUI size helpers](#gpui-size-helpers) | 226 | `helper` |
| [Metrics constants](#metrics-constants) | 359 | `token` |
| Colours of the model without a theme key | 0 | `unkeyed` |
| Animations with a length or easing that is not a constant | 0 | `motion` |
| **Total** | **772** | |

By surface:

| Surface | State |
| --- | --- |
| Plugin views | Colours follow the theme: a plugin names a tone (accent, success, warning, danger, info, muted), never a colour. Sizes and weights are the shared ones below. |
| Web views | A child web view shows its own page. The browser app's loader and the guest call page have their own styles: [Web pages](#web-pages). |
| Icons | Every icon in `assets/icons/ui` uses `currentColor`. Brand marks, the app icon and the menu bar glyph are fixed: [Icons](#icons). |
| Scrollbars | Colour follows `text`, at a fixed strength; no key of its own: [Seen by hand](#seen-by-hand). |
| Focus rings | Colour is `border.focused`; width and offset are fixed: [Shadows and rings](#shadows-and-rings). |
| Selection | List rows use `element.selected`. Selected text is the accent at a fixed 30%: `components/text_input/element.rs:1480`. |
| Syntax highlighting | Six classes have a key; the rest, and bold or italic, do not: [Syntax highlighting](#syntax-highlighting). |
| Call UI | Colours follow the theme, apart from the hover strengths of the Leave, Join, Accept and Decline buttons and the rings of an incoming call, below; sizes are `LAYOUT_CALL_*` and `LAYOUT_VIDEO_*`. |
| Mobile | No theme file at all: [Mobile](#mobile). |

Paths are shortened: `components/` is `crates/desktop/components/src/`,
`settings_window/`, `app_core/`, `plugin_runtime/`, `calls/`, `media/` and
`themes/` are the other crates of `crates/desktop`, and `app/` is
`apps/desktop/src/`. A proposed token is a key for the theme file. Where
`parla.tokens.json` has the token already, the name is the same.

## Colours

| Where | Value | What it controls | Proposed token |
| --- | --- | --- | --- |
| `themes/accent.rs:19` | `#B83A0F` / `#FE6129` | Ember accent, light and dark | `accents.ember` |
| `themes/accent.rs:20` | `#A15C00` / `#FFA611` | Amber accent | `accents.amber` |
| `themes/accent.rs:21` | `#B5163A` / `#FD3459` | Coral accent | `accents.coral` |
| `themes/accent.rs:22` | `#4F4C99` / `#ADAADB` | Ink accent | `accents.ink` |
| `themes/accent.rs:83` | `#FFFFFF`, `#16151F` | text on an accent, picked by contrast | `accents.on_light`, `accents.on_dark` |
| `themes/lib.rs:149` | 45% saturation, lightness by theme | avatar fill; the hue comes from the name | `parla.avatar_saturation`, `parla.avatar_lightness` |
| `components/emoji_picker.rs:143` to `:148` | six colours | skin tone swatches | none: Unicode reference colours, content |

An accent preset also derives its soft ground and its selected row from the
fill, at fixed strengths (`themes/accent.rs:77` and `:90`): proposed
`accents.wash` and `accents.tint`.

## Opacities and derived colours

| Where | Value | What it controls | Proposed token |
| --- | --- | --- | --- |
| `app/media_viewer.rs:115` | `0.6` | thumbnails of the strip that are not shown | `opacity.receded` |
| `app_core/titlebar.rs:184` | `0.08` | ground of the title bar buttons | `parla.titlebar_control_background` |
| `app_core/titlebar.rs:201` | `0.45` | disabled title bar button | `opacity.disabled` |
| `components/aggregate_views/later.rs:281` | `0.6` | a saved item marked done | `opacity.done` |
| `components/call_bar.rs:522` | `0.24` | hover of the soft red controls: Leave, and the call pill's | `parla.danger_soft_hover` |
| `components/call_bar.rs:509` | `0.16` | ground of the call bar's mark and of the call pill | `parla.call_mark_background` |
| `components/call_bar.rs:528` | `0.9` | hover of the solid Leave button, the call pill's too | `parla.danger_hover` |
| `components/call_mini.rs:182` | `0.24` | hover of the soft Leave button, mini window | `parla.danger_soft_hover` |
| `components/call_mini.rs:340` | `0.9` | hover of the solid Leave button, mini window | `parla.danger_hover` |
| `components/catch_up.rs:264` | `0.5` | Regenerate while busy | `opacity.disabled` |
| `components/catch_up_all.rs:309` | `0.5` | Regenerate while busy, all channels | `opacity.disabled` |
| `components/clip.rs:1981` | `0.4` | glow of the recorder's level thumb | `parla.clip_thumb_glow` |
| `components/composer.rs:7753` | `0.22` | divider inside the Send button | `parla.on_accent_divider` |
| `components/controls.rs:119` | `0.5` | fill and border of every disabled control | `opacity.disabled` |
| `components/files_tab.rs:613` | `0.5` | text of a deleted file's row | `opacity.disabled` |
| `components/files_tab.rs:626` | `0.5` | thumbnail of a deleted file | `opacity.disabled` |
| `components/header.rs:842` | `0.9` | hover of the Join button in the header | `parla.success_hover` |
| `components/live_call_bar.rs:326` | `0.9` | hover of Join on the live call bar | `parla.success_hover` |
| `components/profile_panel.rs:834` | `0.5` | blocked item of the picture menu | `opacity.disabled` |
| `components/rail.rs:295` | `0.45` | workspace shown by another main window | `opacity.elsewhere` |
| `components/rail.rs:326` | `0.7` | workspace that is not loaded | `opacity.inactive` |
| `components/rich_text.rs:1078` | `0.55` | message button that cannot be pressed here | `opacity.disabled` |
| `components/rich_text.rs:1121` | `0.5` | card link without a target | `opacity.disabled` |
| `components/ring_banner.rs:131` | `0.9` | hover of Decline | `parla.danger_hover` |
| `components/ring_banner.rs:154` | `0.9` | hover of Accept | `parla.success_hover` |
| `components/saved_view.rs:819` | `0.6` | a saved item marked done | `opacity.done` |
| `components/search_panel.rs:1953` | `0.65` | messages around the hit in the preview | `opacity.receded` |
| `components/settings_controls.rs:1754` | `0.4` | unavailable settings control | `opacity.disabled` |
| `components/sidebar.rs:2102` | `0.75` | notification level tag of a row | `opacity.receded` |
| `components/status_dialog.rs:746` | `0.5` | pause option that needs an expiry | `opacity.disabled` |
| `components/text_input/element.rs:1480` | `0.3` | **text selection** in every field and the composer | `parla.selection_background` |
| `components/typing_dots.rs:19` | `0.3` | typing dot at rest | `opacity.typing-rest` |
| `components/typing_dots.rs:21` | `0.6` | share of the pulse a dot fades for (motion, not opacity) | `motion.typing-fade` |
| `components/workspace_picker.rs:334` | `0.62` | workspace already added | `opacity.inactive` |
| `settings_window/ai_page.rs:775` | `0.5` | Refresh while AI is off | `opacity.disabled` |
| `settings_window/ai_page.rs:1001` | `0.6` | connection card while AI is off | `opacity.disabled` |
| `settings_window/ai_page.rs:1012` | `0.6` | semantic search card while AI is off | `opacity.disabled` |
| `settings_window/ai_page.rs:1146` | `0.5` | semantic search switch while AI is off | `opacity.disabled` |
| `settings_window/gif_page.rs:801` | `0.5` | switch of a plugin that is not installed | `opacity.disabled` |
| `settings_window/gif_page.rs:2188` | `0.5` | switch of the GitHub plugin when not installed | `opacity.disabled` |
| `settings_window/lib.rs:1696` | `0.5` | marker square on the General page | `parla.marker` |

`opacity.dimmed` (0.5) is in `parla.tokens.json` already and no Rust constant
reads it, so disabled controls use 0.4, 0.45, 0.5, 0.55 and 0.6.
`opacity.disabled` above should be that token.

## Fonts, weights and line heights

| Where | Value | What it controls | Proposed token |
| --- | --- | --- | --- |
| `components/audit_log.rs:507` | `"JetBrains Mono"` | first column of the audit log | `font.family.mono` |
| `components/audit_log.rs:510` | `"JetBrains Mono"` | third column of the audit log | `font.family.mono` |
| `components/audit_log.rs:802` | `"JetBrains Mono"` | audit log detail | `font.family.mono` |
| `components/badge.rs:156` | `FontWeight::BOLD` | avatar initials | `font.weight.bold` |
| `components/message_row.rs:650` | `1.55` | message body | `line-height.message` |
| `components/onboarding.rs:733` | `relative(1.1)` | welcome headline | `line-height.display` |
| `components/onboarding.rs:980` | `relative(1.35)` | provider description | `line-height.tight` |
| `components/onboarding.rs:1585` | `relative(1.5)` | sign-in side note | `line-height.body` |
| `components/onboarding.rs:1811` | `relative(1.2)` | first sync percentage | `line-height.heading` |
| `components/plugin_view.rs:972` | `FontWeight::BOLD` | bold text of a plugin view | `font.weight.bold` |
| `components/rail.rs:442` | `FontWeight::BOLD` | mention count | `font.weight.bold` |
| `components/rail.rs:502` | `FontWeight::BOLD` | expired session mark | `font.weight.bold` |
| `components/rich_text.rs:488` | `FontWeight::BOLD` | bold text in messages | `font.weight.bold` |
| `components/rich_text.rs:530` | `FontWeight::SEMIBOLD` | mentions | `font.weight.semibold` |
| `components/rich_text.rs:859` | `FontWeight::SEMIBOLD` | card title | `font.weight.semibold` |
| `components/rich_text.rs:865` | `FontWeight::BOLD` | heading in a message | `font.weight.bold` |
| `components/rich_text.rs:891` | `relative(1.6)` | code block | `line-height.code` |
| `components/settings_controls.rs:2075` | `"JetBrains Mono"` | time field | `font.family.mono` |
| `components/settings_controls.rs:2197` | `"JetBrains Mono"` | stepper value | `font.family.mono` |
| `components/sign_in.rs:298` | `relative(1.5)` | sign-in side note | `line-height.body` |
| `components/timeline_dividers.rs:44` | `FontWeight::SEMIBOLD` | day divider | `font.weight.semibold` |
| `components/timeline_dividers.rs:94` | `FontWeight::BOLD` | New messages divider | `font.weight.bold` |
| `settings_window/advanced_page.rs:221` | `"JetBrains Mono"` | file paths on the Advanced page | `font.family.mono` |
| `settings_window/live_readout.rs:271` | `"JetBrains Mono"` | live numbers | `font.family.mono` |
| `settings_window/mcp_page.rs:668` | `"JetBrains Mono"` | MCP command line | `font.family.mono` |
| `themes/base_theme.rs:20` | `1.5` | body line height given to the Base widgets | `line-height.body` |

The eight places with `"JetBrains Mono"` ignore the code font the user chose in
Settings, not only the theme. So do two more that name it through a constant:
[Seen by hand](#seen-by-hand).

## Shadows and rings

The presets are GPUI's: fixed black shadows at a fixed blur, the same in every
theme. The rings take their colour from the theme, but their width is fixed.

| Proposed token | Uses | Where (function drawn by) |
| --- | --- | --- |
| `shadow.2xl` | 2 | `app/media_viewer.rs:1029` render, `app/media_viewer/pdf.rs:405` pdf_element |
| `shadow.lg` | 25 | `app/code_viewer.rs:1721` render, `app/crash_dialog.rs:79` render, `app/update_banner.rs:261` update_ready_card, `components/clip.rs:1220` render_clip, `components/composer.rs:5102` render_popup, `components/composer.rs:5692` render_slash_menu, `components/composer.rs:6205` render_snippet_offer, `components/composer.rs:8051` popover_frame, `components/emoji_picker.rs:973` render, `components/picker.rs:367` render, `components/controls.rs` floating, `components/plugin_install.rs:458` manifest, `components/plugin_install.rs:695` render, `components/region_overlay.rs:794` render, `components/ring_banner.rs:75` ring_banner, `components/saved_view.rs:1091` render_due_menu, `components/scheduled_view.rs:901` edit_card, `components/share_picker.rs:694` share_picker, `components/share_picker.rs:790` pill, `components/shortcuts_sheet.rs:368` render, `components/timeline.rs:3450` actions_menu, `components/timeline.rs:4848` render_date_menu, `components/toast_stack.rs:470` render, `components/tour.rs:373` coach, `plugin_runtime/safe_mode.rs:289` render |
| `shadow.md` | 28 | `app/popout.rs:650` thread_header, `components/aggregate_views.rs:1060` workspace_chip, `components/app_form.rs:500` render, `components/call_bar.rs:2098` render, `components/call_bar.rs:2104` render, `components/channel_admin.rs:56` frame, `components/channel_details.rs:1148` member_menu_view, `components/clip.rs:1835` speed_control, `components/composer.rs:6086` render_snippet_offer, `components/onboarding.rs:628` render, `components/profile_editor.rs:453` render, `components/profile_panel.rs:773` picture_menu_list, `components/reminders_view.rs:968` edit_card, `components/reminders_view.rs:1172` snooze_menu, `components/scheduled_view.rs:1110` edit_card, `components/settings_controls.rs:709` select_list, `components/settings_controls.rs:1669` slider, `components/sidebar.rs:200` render, `components/sidebar.rs:2862` overlay, `components/status_dialog.rs:450` expiry_menu, `components/status_dialog.rs:820` render, `components/submenu.rs:82` menu_panel, `components/text_input/code_label.rs:326` code_label, `components/timeline.rs:3223` hover_bar, `components/video_stage.rs:970` layout_toggle_button, `components/video_stage.rs:1027` screen_controls, `settings_window/lib.rs:3178` preview_aside, `settings_window/theme_editor_page.rs:886` theme_editor_preview |
| `shadow.ring` | 21 | `app/media_viewer.rs:145` ring, `components/call_card.rs:245` render_call, `components/channel_admin.rs:332` visibility_card, `components/clip.rs:1980` bar, `components/composer/recorder.rs:396` render_recording, `components/controls.rs:24` ring, `components/emoji_picker.rs:683` grid_cell, `components/emoji_picker.rs:927` render, `components/emoji_picker.rs:934` render, `components/message_row.rs:321` avatar_with_presence_shared, `components/reminders_view.rs:1509` render, `components/search_panel.rs:1468` render, `components/search_panel.rs:1555` render, `components/settings_controls.rs:344` choice_card_with_art, `components/settings_controls.rs:604` sound_tile, `components/settings_controls.rs:1793` accent_swatch, `components/settings_controls.rs:1800` accent_swatch, `components/settings_controls.rs:1840` accent_ring, `components/settings_controls.rs:1965` radio_card, `components/timeline.rs:4441` render_item, `components/workspace_picker.rs:361` render |
| `shadow.sm` | 7 | `components/composer.rs:7400` render, `components/composer/recorder.rs:363` card_frame, `components/composer/recorder.rs:496` render_recording, `components/reminders_view.rs:1678` render, `components/settings_controls.rs:67` switch, `components/settings_controls.rs:221` segment_frame, `components/tour.rs:560` render |

## Sizes written in place

| Where | Value | What it controls | Proposed token |
| --- | --- | --- | --- |
| `app/root_view.rs:6992` | `px(12.0)` | right inset of the overlay under the header | `space.5` |
| `app/root_view.rs:7748` | `px(8.0)` | gap between a context menu and the window edge | `space.4` |
| `calls/helper/window.rs:165` | `px(1100.0), px(800.0)` | first size of the call helper window | `layout.call-window-width` / `-height` |
| `components/header.rs:181` | `px(20.0)` | height of the one-line topic | `layout.header-topic-height` |
| `components/rail.rs:298` | `px(10.0)` | pin glyph | `icon-size.badge` |
| `components/rail.rs:402` | `px(-4.0)` | offset of the pinned disc | `layout.rail-badge-offset` |
| `components/rail.rs:403` | `px(16.0)` | pinned disc | `layout.rail-badge-size` |
| `components/rail.rs:429` | `px(-4.0)` | offset of the mention badge | `layout.rail-badge-offset` |
| `components/rail.rs:430` | `px(16.0)` | mention badge width | `layout.rail-badge-size` |
| `components/rail.rs:431` | `px(16.0)` | mention badge height | `layout.rail-badge-size` |
| `components/rail.rs:463` | `px(2.0)` | bar of the paused glyph | `layout.rail-pause-bar-width` |
| `components/rail.rs:464` | `px(6.0)` | bar of the paused glyph | `layout.rail-pause-bar-height` |
| `components/rail.rs:472` | `px(6.0)` | paused disc offset | `layout.rail-badge-offset` |
| `components/rail.rs:473` | `px(-2.0)` | paused disc offset | `layout.rail-badge-offset` |
| `components/rail.rs:474` | `px(14.0)` | paused disc | `layout.rail-state-size` |
| `components/rail.rs:478` | `px(2.0)` | gap of the paused glyph | `space.1` |
| `components/rail.rs:492` | `px(6.0)` | expired session disc offset | `layout.rail-badge-offset` |
| `components/rail.rs:493` | `px(-2.0)` | expired session disc offset | `layout.rail-badge-offset` |
| `components/rail.rs:494` | `px(14.0)` | expired session disc | `layout.rail-state-size` |
| `components/rail.rs:560` | `px(32.0)` | aggregate view buttons of the rail | `layout.rail-button-size` |
| `components/rich_text.rs:928` | `px(14.0)` | width of a list marker | `layout.list-marker-width` |
| `components/saved_view.rs:586` | `px(0.0), px(48.0)` | scroll distance that loads more (behaviour, not chrome) | none: `design: allow` |
| `components/sidebar.rs:405` | `px(8.0)` | presence dot | `layout.presence-size` |
| `components/threads_view.rs:90` | `px(0.0), px(48.0)` | scroll distance that loads more (behaviour, not chrome) | none: `design: allow` |

## GPUI size helpers

These calls carry a built-in value (`.px_3()` is 12 px at the default text
size), so they would not follow a size token even if the theme had one. The
spacing helpers map to the scale below.

| Proposed token | Uses | Where (function drawn by) |
| --- | --- | --- |
| `border.width.accent` | 1 | `components/tour.rs:603` render |
| `border.width.quote` | 1 | `components/search_panel.rs:1956` render_preview |
| `border.width.strong` | 33 | `app/code_viewer.rs:1638` render, `app/media_viewer.rs:1164` render, `components/aggregate_views.rs:972` tabs, `components/call_bar.rs:533` speaking_ring, `components/call_card.rs:280` render_call, `components/call_mini.rs:205` render, `components/channel_details.rs:1037` member_row, `components/channel_details.rs:1762` tab_button, `components/emoji_picker.rs:798` render, `components/header.rs:771` conversation_header, `components/header.rs:1035` conversation_header, `components/keycap.rs:95` kbd, `components/keycap.rs:244` capped_row, `components/live_call_bar.rs:245` render, `components/load_state.rs:40` ring, `components/load_state.rs:49` ring, `components/plugin_view.rs:896` tabs, `components/plugin_view.rs:1041` code, `components/rail.rs:311` workspace_entry, `components/rail.rs:408` workspace_entry, `components/rail.rs:437` workspace_entry, `components/rail.rs:683` render_rail, `components/rich_text.rs:915` render_node, `components/ring_banner.rs:42` ring_banner, `components/search_panel.rs:1704` render, `components/sidebar.rs:410` presence_dot, `components/sidebar.rs:798` quick_link_tone, `components/sidebar.rs:805` quick_link_tone, `components/sidebar.rs:1927` render_rows, `components/text_input/code_label.rs:130` search_field, `components/timeline.rs:5037` render_intro, `components/video_stage.rs:561` tile_element, `settings_window/keymap_page.rs:624` keymap_page |
| `font.size.lg` | 1 | `components/rich_text.rs:866` render_node |
| `font.size.sm` | 8 | `components/composer/recorder.rs:651` render_failure, `components/composer/recorder.rs:763` render_review, `components/composer/recorder.rs:798` render_review, `components/message_row.rs:623` status_glyph, `components/profile_panel.rs:1190` render, `components/profile_panel.rs:1246` render, `components/reminders_view.rs:1284` render, `components/rich_text.rs:890` render_node |
| `font.size.xs` | 32 | `components/aggregate_views.rs:870` button, `components/bookmarks_bar.rs:432` render, `components/call_card.rs:228` render_call, `components/clip.rs:1082` player_sized, `components/clip.rs:1103` audio_player, `components/composer.rs:7439` render, `components/composer.rs:7814` render, `components/composer.rs:7844` render, `components/composer/recorder.rs:437` render_recording, `components/composer/recorder.rs:484` render_recording, `components/composer/recorder.rs:518` render_recording, `components/composer/recorder.rs:779` render_review, `components/files.rs:278` shell, `components/profile_panel.rs:922` row, `components/profile_panel.rs:1286` render, `components/profile_panel.rs:1295` render, `components/reactions.rs:35` render, `components/reminders_view.rs:1017` edit_card, `components/reminders_view.rs:1026` edit_card, `components/reminders_view.rs:1723` render, `components/reminders_view.rs:1832` render, `components/rich_text.rs:951` render_node, `components/rich_text.rs:965` render_node, `components/saved_view.rs:942` render, `components/sidebar.rs:2096` render_rows, `components/sidebar.rs:2109` render_rows, `components/sidebar.rs:2613` render, `components/status_dialog.rs:717` render, `components/timeline.rs:4342` render_item, `components/timeline.rs:5257` render_footer, `components/timeline.rs:5459` render, `media/element.rs:110` placeholder |
| `radius.full` | 54 | `app/media_viewer.rs:1056` render, `app/media_viewer.rs:1100` render, `app/update_banner.rs:63` update_banner, `app/update_banner.rs:70` update_banner, `components/aggregate_views.rs:1306` render, `components/aggregate_views.rs:1401` render, `components/aggregate_views/activity.rs:170` activity_row, `components/aggregate_views/later.rs:230` later_aside, `components/call_bar.rs:1588` render, `components/call_card.rs:177` live_pill, `components/channel_details.rs:1036` member_row, `components/channel_details.rs:1784` tab_button, `components/clip.rs:1218` render_clip, `components/clip.rs:1314` render_audio_clip, `components/clip.rs:1978` bar, `components/composer.rs:1837` render_presend, `components/composer.rs:5773` render_slash_menu, `components/composer/recorder.rs:394` render_recording, `components/composer/recorder.rs:728` render_review, `components/emoji_picker.rs:921` render, `components/live_call_bar.rs:244` render, `components/live_call_bar.rs:271` render, `components/onboarding.rs:909` render, `components/onboarding.rs:988` render, `components/onboarding.rs:1012` render, `components/onboarding.rs:1402` sign_in_aside, `components/onboarding.rs:1673` render, `components/onboarding.rs:1744` render, `components/onboarding.rs:1751` render, `components/onboarding.rs:1964` stepper_with, `components/profile_panel.rs:1221` render, `components/rail.rs:407` workspace_entry, `components/rail.rs:436` workspace_entry, `components/rail.rs:479` workspace_entry, `components/rail.rs:498` workspace_entry, `components/reactions.rs:123` pills_row, `components/reactions.rs:164` pills_row, `components/ring_banner.rs:128` ring_banner, `components/search_panel.rs:1688` render, `components/sidebar.rs:406` presence_dot, `components/sidebar.rs:2133` render_rows, `components/sidebar.rs:2438` render, `components/sidebar.rs:2657` render, `components/sign_in.rs:757` render, `components/sign_in.rs:789` render, `components/tour.rs:286` coach, `components/tour.rs:389` coach, `components/tour.rs:556` render, `components/typing_dots.rs:61` dots, `components/video_stage.rs:573` tile_element, `components/video_stage.rs:594` tile_element, `components/video_stage.rs:617` tile_element, `components/workspace_picker.rs:273` chip, `components/workspace_picker.rs:467` render |
| `radius.lg` | 1 | `components/rail.rs:564` aggregate_entries |
| `radius.md` | 2 | `components/files.rs:274` shell, `components/reactions.rs:34` render |
| `radius.sm` | 4 | `components/composer.rs:5129` render_popup, `components/composer.rs:6962` render_toolbar, `components/composer.rs:8098` action_button, `components/rail.rs:465` workspace_entry |
| `radius.xl` | 1 | `components/rail.rs:643` render_rail |
| `space.1` (2 px) | 3 | `components/call_card.rs:219` render_call, `components/composer.rs:5772` render_slash_menu, `components/composer.rs:6974` render_toolbar |
| `space.2` (4 px) | 43 | `app/root_view.rs:7460` render, `components/clip.rs:1060` player, `components/clip.rs:1105` audio_player, `components/clip.rs:1458` render_open_clip, `components/composer.rs:1939` render_edit_strip, `components/composer.rs:2008` render_external, `components/composer.rs:5669` render_slash_menu, `components/composer.rs:5698` render_slash_menu, `components/composer.rs:5699` render_slash_menu, `components/composer.rs:5803` render_slash_menu, `components/composer.rs:5806` render_slash_menu, `components/composer.rs:6984` render_toolbar, `components/composer.rs:7437` render, `components/composer.rs:7520` render, `components/composer.rs:7583` render, `components/composer.rs:7843` render, `components/composer.rs:7878` render, `components/files.rs:269` shell, `components/files.rs:270` shell, `components/rail.rs:527` aggregate_entries, `components/rail.rs:637` render_rail, `components/rail.rs:642` render_rail, `components/reactions.rs:33` render, `components/reactions.rs:107` pills_row, `components/reactions.rs:110` pills_row, `components/reactions.rs:134` pills_row, `components/rich_text.rs:454` render_rich_text, `components/rich_text.rs:899` render_node, `components/rich_text.rs:913` render_node, `components/rich_text.rs:927` render_node, `components/rich_text.rs:945` render_node, `components/rich_text.rs:979` render_node, `components/rich_text.rs:982` render_node, `components/rich_text.rs:1163` render_node, `components/rich_text.rs:1164` render_node, `components/sidebar.rs:2095` render_rows, `components/sidebar.rs:2107` render_rows, `components/sidebar.rs:2108` render_rows, `components/sidebar.rs:2609` render, `components/sidebar.rs:2612` render, `components/timeline.rs:4337` render_item, `components/timeline.rs:4514` render_item, `components/timeline.rs:5458` render |
| `space.3` (6 px) | 2 | `components/composer.rs:5687` render_slash_menu, `components/composer.rs:6976` render_toolbar |
| `space.4` (8 px) | 22 | `components/app_form.rs:543` render, `components/channel_admin.rs:131` footer, `components/composer.rs:1938` render_edit_strip, `components/composer.rs:2007` render_external, `components/composer.rs:5771` render_slash_menu, `components/composer.rs:5805` render_slash_menu, `components/composer.rs:5842` render_read_only, `components/composer.rs:5900` render_join, `components/composer.rs:6975` render_toolbar, `components/composer.rs:7414` render, `components/composer.rs:7436` render, `components/composer.rs:7438` render, `components/composer.rs:7842` render, `components/profile_panel.rs:906` row, `components/profile_panel.rs:1189` render, `components/reactions.rs:32` render, `components/rich_text.rs:914` render_node, `components/rich_text.rs:963` render_node, `components/rich_text.rs:990` render_node, `components/rich_text.rs:1033` render_node, `components/thread_panel.rs:819` render, `components/timeline.rs:4341` render_item |
| `space.5` (12 px) | 15 | `app/root_view.rs:7458` render, `app/root_view.rs:7459` render, `components/composer.rs:5697` render_slash_menu, `components/composer.rs:5722` render_slash_menu, `components/composer.rs:5725` render_slash_menu, `components/composer.rs:5802` render_slash_menu, `components/composer.rs:5804` render_slash_menu, `components/composer.rs:5841` render_read_only, `components/composer.rs:5899` render_join, `components/profile_panel.rs:1188` render, `components/timeline.rs:5256` render_footer, `components/timeline.rs:5265` render_footer, `components/timeline.rs:5457` render, `components/workspace_picker.rs:531` render, `components/workspace_picker.rs:532` render |
| `space.6` (16 px) | 3 | `components/rich_text.rs:982` render_node, `components/timeline.rs:5471` render, `components/timeline.rs:5471` render |

`.border_1()`, the hairline, is not counted; `border.width.hairline` would open
it.

## Seen by hand

The scan does not count these. They come from a sweep on 26 December 2026 of the
files it scans: the decimal numbers other than 0 and 1 on lines it does not
count, and the arguments of the opacity, fade, size, fraction, font and line
height calls that are not a plain number. Tests and comments were left out, and
each hit was judged by eye. Whole numbers were searched only in constants whose
name speaks of a size. Geometry that only adds up tokens (twice a padding, half
a height) is left out. So the list is what that sweep found, not proof that
nothing else is fixed.

| Where | Value | What it controls | Proposed token |
| --- | --- | --- | --- |
| `components/message_row.rs:565` | 0.5 | a message that is still being sent | `opacity.pending` |
| `components/call_card.rs:358` | 0.9 | hover of Join on the call card: fill and label of the solid button, border and label of the outline one | `parla.success_hover`, `parla.link_hover` |
| `components/ring_banner.rs:56`, `:57` | 0.55, 0.22 | inner and outer presence ring around the caller | `parla.call_ring_inner`, `parla.call_ring_outer` |
| `components/typing_dots.rs:81`, `:83` | 1.0, 0.6, 0.3 | the three typing dots when still (reduced motion) and in the first frame | `opacity.typing-rest` for the last; the middle one is derived from it |
| `components/settings_controls.rs:1490`, `:1491`, `:1493` | 0.55 | sidebar bars of the theme card preview | none: see below |
| `components/settings_controls.rs:1501`, `:1502` | 0.4 | message bars of the theme card preview | none: see below |
| `components/audit_log.rs:140`, `:149` | `DEFAULT_CODE_FONT` | time and tool name in the recent calls table; ignores the user's code font too | `font.family.mono` |
| `components/audit_log.rs:442` to `:445`, `:448`, `:449` | 150, 110, 130, 110, 80 and 60 px | column widths of the audit log | `layout.audit-column-*` |
| `components/rich_text.rs:923` | 16 px a level | indent of a list in a message | `space.6` |
| `components/files.rs:17`, `:535`, `:546` | 360 by 240 px | largest picture or PDF preview of a file card | `layout.media-width`, `layout.media-height` |
| `media/element.rs:105` | 120 by 80 px | box of a picture that has not loaded | `layout.media-placeholder-width`, `-height` |
| `components/text_input/element.rs:1077` | 1.25 of the font size | largest custom emoji in a field | none: follows the text size |
| `components/load_state.rs:64` to `:66`, `components/plugin_view.rs:2860` to `:2862`, `components/settings_controls.rs:1500` to `:1502`, `:1860` | 22% to 90% | lengths of placeholder and preview bars | none: they stand for text of any length |
| `components/plugin_panel.rs:643`, `components/settings_controls.rs:1300`, `components/share_picker.rs:615`, `components/shortcuts_sheet.rs:271` | 2/5, 2/5, 1/2, 1/5 | share of the row an item may take | none: a proportion of the layout |
| `components/people_directory.rs:664`, `components/text_input/mod.rs:195`, `components/timeline.rs:3380` | 4.5 rows, 10 rows, a third of `layout.popover-md` | most height of the groups list and of a growing field, most width of a plugin's tag | none: follows the token it multiplies |
| `themes/accent.rs:77`, `:90` | 0.12 or 0.16, 0.22 or 0.30 | accent wash and tint | `accents.wash`, `accents.tint` |
| `gpui-base` 1.0.0, `src/scrollbar.rs:1119` onwards | 0.35, 0.55 hovered or dragged, of the text colour | scrollbar thumb | `parla.scrollbar_thumb`, `parla.scrollbar_thumb_hover` |
| the same | transparent | scrollbar track | `parla.scrollbar_track` |
| `gpui-base` 1.0.0, `src/scrollbar.rs:22` to `:31` | 6 px, 8 px active, 4 px inset, square, 48 px at least | scrollbar thumb shape | `scrollbar.width`, `.active-width`, `.inset`, `radius.scrollbar`, `scrollbar.min-length` |
| `app_core/titlebar.rs:20`, `:22` | platform values | room for the macOS window buttons | none: set by the system |

The theme card preview is a small drawing of a theme. Its colours are already
those of the theme it shows; the strengths only make bars read as plain or
strong text, so a key would change the drawing and nothing in the app.

`themes/parla_tokens.rs:173` onwards derives a colour at a fixed strength when a
theme leaves its key out. Those are defaults: the theme can set each key.

`base_theme.rs` gives the Base widgets every palette colour, but no
`ScrollbarTheme`, which is where the scrollbar keys would go
(`components/text_input/mod.rs:1537` draws it).

## Syntax highlighting

`themes/theme_json.rs:187` to `:192` read `syntax.keyword`, `string`,
`function`, `comment`, `number` and `type`, colour only. Anything else in a
theme's `syntax` block is ignored: other classes (`variable`, `property`,
`operator`, `punctuation`, `constant`, `tag`, `attribute`) draw in the text
colour. Proposed: `syntax.<class>` for those, and `font_style` and
`font_weight` on each, as in a Zed theme.

## Icons

| Where | What it controls | Proposed token |
| --- | --- | --- |
| `app/tray.rs:77`, `:78` | menu bar glyph, a template image the system tints | none: the system's |
| `app/tray.rs:169` to `:172` | size and corner of a workspace swatch in the menu | none: the menu's size |
| `assets/brand`, provider and plugin marks | brand marks | none: brand colours |

The app icon has a **Themed** style that reads the theme's `logo.*` colours.

## Web pages

| Where | Value | What it controls | Proposed token |
| --- | --- | --- | --- |
| `apps/web/web/boot.css:7` to `:36` | the variables of `docs/design/tokens.css` | loader colours: the built-in themes only, since it draws before the settings load | `loader.background`, `.text`, `.accent`, kept from the last theme |
| `apps/web/web/boot.css:9` | Inter, then the system font | loader font | `font.family.ui` |
| `apps/web/web/boot.css:19` to `:35`, `:56` to `:58` | 16, 480, 14, 24 and 2 px | loader sizes | `space.6`, `layout.loader-width`, `font.size.md`, `layout.loader-spinner` |
| `apps/web/web/boot.css:38` | 0.9 s | loader spinner | `motion.duration.spin` |
| `apps/web/call/web/style.css:2`, `:3` | its own light and dark palette | guest call page | `guest.background`, `.text`, `.card`, `.line`, `.accent`, `.on-accent`, `.danger`, `.tile` |
| `apps/web/call/web/style.css:29`, `:41`, `:43` | white on 55% black | captions and Retry on a video tile | `guest.caption`, `guest.caption-text` |
| `apps/web/call/web/style.css:6` onwards | rem and px sizes | guest page sizes | `guest.radius`, `guest.space` |
| `crates/server/http/src/http/pages_ui.rs:12` to `:19` | the same palette, copied | the server's sign-in pages | the `guest.*` tokens |

The guest call page and the sign-in pages are the server's, so their theme
would be a server setting and not the user's file.

## Mobile

| Where | What it controls | Proposed token |
| --- | --- | --- |
| `apps/ios/ParlaApp/Theme/ParlaTokens.swift` | every iOS colour and size, generated from `parla.tokens.json` by `mise run mobile:tokens` | the desktop keys, read at run time |
| `apps/android/app/src/main/java/com/justparla/parla/theme/ParlaTokens.kt` | the same for Android | the desktop keys, read at run time |
| `apps/ios/ParlaApp/Assets.xcassets/BrandBackground.colorset`, `apps/android/app/src/main/res/values/colors.xml`, `values-night/colors.xml` | launch screen, drawn by the system before the app runs | none: the system reads it from the package |
| `parla-logo-intro.json`, `parla-logo-intro-dark.json` in both apps | colours of the logo animation | `logo.*` |

The mobile apps have no theme file: they follow light or dark only.

## Exempt lines

Lines with `// design: allow <reason>` are content or geometry: picture and
document sizes, a colour a message or a workspace supplies, overdraw
estimates, and return types the check would misread. `rg 'design: allow'
crates apps` lists them.

## Metrics constants

`crates/desktop/themes/src/metrics.rs`. The proposed key of each is its token:
`parla.tokens.json` has it already unless the row says "Proposed".

| Line | Constant | Value | Token and what it controls |
| --- | --- | --- | --- |
| 11 | `SPACE_0` | 0 px | Token `space.0`. |
| 14 | `SPACE_1` | 2 px | Token `space.1`. |
| 17 | `SPACE_2` | 4 px | Token `space.2`. |
| 20 | `SPACE_3` | 6 px | Token `space.3`. |
| 23 | `SPACE_4` | 8 px | Token `space.4`. |
| 26 | `SPACE_5` | 12 px | Token `space.5`. |
| 29 | `SPACE_6` | 16 px | Token `space.6`. |
| 32 | `SPACE_7` | 20 px | Token `space.7`. |
| 35 | `SPACE_8` | 24 px | Token `space.8`. |
| 38 | `SPACE_9` | 32 px | Token `space.9`. |
| 41 | `SPACE_10` | 40 px | Token `space.10`. |
| 44 | `SPACE_11` | 48 px | Token `space.11`. |
| 47 | `SPACE_12` | 64 px | Token `space.12`. |
| 50 | `RADIUS_XS` | 4 px | Token `radius.xs`. |
| 53 | `RADIUS_2XS` | 5 px | Token `radius.2xs`. |
| 56 | `RADIUS_CHROME` | 7 px | Token `radius.chrome`. |
| 59 | `RADIUS_SM` | 6 px | Token `radius.sm`. |
| 62 | `RADIUS_MD` | 8 px | Token `radius.md`. |
| 65 | `RADIUS_LG` | 12 px | Token `radius.lg`. |
| 68 | `RADIUS_XL` | 16 px | Token `radius.xl`. |
| 71 | `RADIUS_2XL` | 20 px | Token `radius.2xl`. |
| 74 | `RADIUS_FULL` | 999 px | Token `radius.full`. |
| 77 | `RADIUS_AVATAR` | 8 px | Token `radius.avatar`. |
| 80 | `RADIUS_FLOATING` | 9 px | Token `radius.floating`. |
| 82 | `RADIUS_TILE` | 14 px | Token `radius.tile`. |
| 84 | `RADIUS_CONTROL_LG` | 10 px | Token `radius.control-lg`. |
| 87 | `FONT_SIZE_3XS` | 10 px | Token `font.size.3xs`. |
| 90 | `FONT_SIZE_2XS` | 11 px | Token `font.size.2xs`. |
| 93 | `FONT_SIZE_XS` | 12 px | Token `font.size.xs`. |
| 96 | `FONT_SIZE_SM` | 13 px | Token `font.size.sm`. |
| 99 | `FONT_SIZE_MD` | 14 px | Token `font.size.md`. |
| 102 | `FONT_SIZE_LG` | 15 px | Token `font.size.lg`. |
| 105 | `FONT_SIZE_XL` | 17 px | Token `font.size.xl`. |
| 108 | `FONT_SIZE_2XL` | 20 px | Token `font.size.2xl`. |
| 111 | `FONT_SIZE_3XL` | 24 px | Token `font.size.3xl`. |
| 114 | `FONT_SIZE_4XL` | 32 px | Token `font.size.4xl`. |
| 117 | `FONT_SIZE_5XL` | 44 px | Token `font.size.5xl`. |
| 120 | `FONT_SIZE_TITLE` | 28 px | Token `font.size.title`. |
| 123 | `FONT_SIZE_WORDMARK` | 30 px | Token `font.size.wordmark`. |
| 126 | `FONT_SIZE_DISPLAY` | 40 px | Token `font.size.display`. |
| 129 | `FONT_SIZE_6XL` | 72 px | Token `font.size.6xl`. |
| 132 | `FONT_WEIGHT_REGULAR` | 400 | Token `font.weight.regular`. |
| 135 | `FONT_WEIGHT_MEDIUM` | 500 | Token `font.weight.medium`. |
| 138 | `FONT_WEIGHT_SEMIBOLD` | 600 | Token `font.weight.semibold`. |
| 141 | `FONT_WEIGHT_BOLD` | 700 | Token `font.weight.bold`. |
| 144 | `ICON_SIZE_SM` | 14 px | Token `icon-size.sm`. |
| 147 | `ICON_SIZE_BASE` | 15 px | Token `icon-size.base`. |
| 150 | `ICON_SIZE_MD` | 16 px | Token `icon-size.md`. |
| 153 | `ICON_SIZE_LG` | 18 px | Token `icon-size.lg`. |
| 156 | `ICON_SIZE_XL` | 20 px | Token `icon-size.xl`. |
| 159 | `ICON_SIZE_2XL` | 26 px | Token `icon-size.2xl`. |
| 162 | `LAYOUT_TITLEBAR` | 44 px | Token `layout.titlebar`. |
| 165 | `LAYOUT_RAIL` | 68 px | Token `layout.rail`. |
| 168 | `LAYOUT_SIDEBAR` | 264 px | Token `layout.sidebar`. |
| 171 | `LAYOUT_SIDEBAR_MIN` | 200 px | Token `layout.sidebar-min`: narrowest width of the open sidebar. |
| 174 | `LAYOUT_SIDEBAR_MAX` | 480 px | Token `layout.sidebar-max`: widest width of the sidebar. |
| 178 | `LAYOUT_SIDEBAR_COLLAPSE` | 120 px | Token `layout.sidebar-collapse`: dragging narrower than this closes the sidebar on release. |
| 181 | `LAYOUT_DETAIL_PANEL` | 400 px | Token `layout.detail-panel`. |
| 183 | `LAYOUT_DETAIL_PANEL_MIN` | 320 px | Proposed `layout.detail-panel-min`: Narrowest width of the side panel. |
| 185 | `LAYOUT_DETAIL_PANEL_MAX` | 640 px | Proposed `layout.detail-panel-max`: Widest width of the side panel. |
| 188 | `LAYOUT_LOCK_TEXT` | 400 px | Token `layout.lock-text`: the lock screen's explanation width. |
| 191 | `LAYOUT_COMPOSER_MIN` | 96 px | Token `layout.composer-min`. |
| 194 | `LAYOUT_ROW_COMPACT` | 28 px | Token `layout.row-compact`. |
| 197 | `LAYOUT_ROW_COZY` | 34 px | Token `layout.row-cozy`. |
| 200 | `LAYOUT_TITLEBAR_BUTTON` | 28 px | Token `layout.titlebar-button`. |
| 203 | `LAYOUT_TITLEBAR_SEARCH` | 520 px | Token `layout.titlebar-search`. |
| 206 | `LAYOUT_TITLEBAR_SEARCH_MIN` | 240 px | Token `layout.titlebar-search-min`. |
| 209 | `LAYOUT_TITLEBAR_LIGHTS` | 88 px | Token `layout.titlebar-lights`. |
| 212 | `LAYOUT_MSG_PAD_COZY` | 10 px | Token `layout.msg-pad-cozy`. |
| 215 | `LAYOUT_MSG_AVATAR` | 36 px | Token `layout.msg-avatar`. |
| 218 | `LAYOUT_SIDEBAR_HEADER` | 52 px | Token `layout.sidebar-header`. |
| 221 | `LAYOUT_SIDEBAR_SEARCH` | 32 px | Token `layout.sidebar-search`. |
| 224 | `LAYOUT_RAIL_TILE` | 44 px | Token `layout.rail-tile`. |
| 227 | `LAYOUT_RAIL_CONTROL` | 52 px | Token `layout.rail-control`. |
| 230 | `LAYOUT_LOGO_MARK` | 72 px | Token `layout.logo-mark`. |
| 233 | `LAYOUT_LOGO_ABOUT` | 104 px | Token `layout.logo-about`. |
| 236 | `LAYOUT_HEADER` | 56 px | Token `layout.header`. |
| 239 | `LAYOUT_HEADER_ACTION` | 30 px | Token `layout.header-action`. |
| 242 | `LAYOUT_HEADER_DM` | 60 px | Token `layout.header-dm`. |
| 245 | `LAYOUT_AVATAR_MD` | 28 px | Token `layout.avatar-md`. |
| 248 | `LAYOUT_DIALOG_MESSAGE` | 440 px | Token `layout.dialog-message`. |
| 251 | `LAYOUT_MSG_PAD_THREAD_ROOT` | 14 px | Token `layout.msg-pad-thread-root`. |
| 254 | `LAYOUT_MAC_TOP_INSET` | 32 px | Token `layout.mac-top-inset`. |
| 257 | `LAYOUT_MENU_ROW` | 26 px | Token `layout.menu-row`. |
| 260 | `LAYOUT_AVATAR_SM` | 26 px | Token `layout.avatar-sm`. |
| 263 | `LAYOUT_AVATAR_XS` | 22 px | Token `layout.avatar-xs`. |
| 266 | `LAYOUT_AVATAR_2XS` | 18 px | Token `layout.avatar-2xs`. |
| 269 | `LAYOUT_AVATAR_THREAD` | 20 px | Token `layout.avatar-thread`. |
| 272 | `LAYOUT_SEARCH_FIELD` | 44 px | Token `layout.search-field`. |
| 275 | `LAYOUT_FILTER_BUTTON` | 30 px | Token `layout.filter-button`. |
| 278 | `LAYOUT_FILTER_BUTTON_MAX` | 200 px | Token `layout.filter-button-max`. |
| 281 | `LAYOUT_ATTACHMENT_TILE_WIDTH` | 220 px | Token `layout.attachment-tile-width`. |
| 284 | `LAYOUT_ATTACHMENT_TILE_HEIGHT` | 160 px | Token `layout.attachment-tile-height`. |
| 287 | `LAYOUT_GROUP_HEADER` | 44 px | Token `layout.group-header`. |
| 290 | `LAYOUT_SELECTION_RING` | 3 px | Token `layout.selection-ring`. |
| 293 | `LAYOUT_TIMELINE_MIN` | 320 px | Token `layout.timeline-min`. |
| 296 | `LAYOUT_CONTEXT_PANE_MIN` | 280 px | Token `layout.context-pane-min`. |
| 299 | `LAYOUT_PANE_DEFAULT` | 220 px | Token `layout.pane-default`. |
| 302 | `LAYOUT_PANE_MAIN_MIN` | 280 px | Token `layout.pane-main-min`. |
| 305 | `LAYOUT_PANE_MIN` | 200 px | Token `layout.pane-min`. |
| 308 | `LAYOUT_PANE_MAX` | 480 px | Token `layout.pane-max`. |
| 311 | `LAYOUT_PANE_STACK` | 720 px | Token `layout.pane-stack`. |
| 314 | `LAYOUT_AVATAR_LG` | 72 px | Token `layout.avatar-lg`. |
| 317 | `LAYOUT_AVATAR_CARD` | 56 px | Token `layout.avatar-card`. |
| 320 | `LAYOUT_EMPTY_TILE` | 52 px | Token `layout.empty-tile`. |
| 323 | `LAYOUT_SUGGESTION_TILE` | 34 px | Token `layout.suggestion-tile`. |
| 326 | `LAYOUT_AVATAR_RING` | 44 px | Token `layout.avatar-ring`. |
| 329 | `LAYOUT_PEOPLE_PANEL` | 480 px | Token `layout.people-panel`. |
| 332 | `LAYOUT_LATER_ASIDE` | 380 px | Token `layout.later-aside`. |
| 335 | `LAYOUT_PRESET_ROW` | 40 px | Token `layout.preset-row`. |
| 338 | `LAYOUT_ICON_BUTTON_SM` | 22 px | Token `layout.icon-button-sm`. |
| 341 | `LAYOUT_COMMAND_NAME` | 90 px | Token `layout.command-name`. |
| 344 | `LAYOUT_INDICATOR_DOT` | 10 px | Token `layout.indicator-dot`. |
| 347 | `LAYOUT_WORKSPACE_BADGE` | 36 px | Token `layout.workspace-badge`. |
| 350 | `LAYOUT_ACCENT_SWATCH` | 36 px | Token `layout.accent-swatch`. |
| 353 | `LAYOUT_SIGN_IN_TOP` | 40 px | Token `layout.sign-in-top`. |
| 356 | `LAYOUT_SIGN_IN_HEADER` | 44 px | Token `layout.sign-in-header`. |
| 359 | `LAYOUT_SIGN_IN_ASIDE` | 330 px | Token `layout.sign-in-aside`. |
| 362 | `LAYOUT_MANUAL_ASIDE` | 340 px | Token `layout.manual-aside`. |
| 365 | `LAYOUT_SIGN_IN_NOTE` | 32 px | Token `layout.sign-in-note`. |
| 368 | `LAYOUT_DIALOG_TOP` | 96 px | Token `layout.dialog-top`. |
| 371 | `LAYOUT_MEDIA_WIDTH` | 360 px | Token `layout.media-width`. |
| 374 | `LAYOUT_MEDIA_HEIGHT` | 240 px | Token `layout.media-height`. |
| 377 | `LAYOUT_CARET` | 1.5 px | Token `layout.caret`. |
| 380 | `LAYOUT_FIELD_XS` | 120 px | Token `layout.field-xs`. |
| 383 | `LAYOUT_FIELD_SM` | 140 px | Token `layout.field-sm`. |
| 386 | `LAYOUT_FIELD_MD` | 220 px | Token `layout.field-md`. |
| 389 | `LAYOUT_INPUT_MIN` | 36 px | Token `layout.input-min`. |
| 392 | `LAYOUT_TEXT_AREA_MIN` | 80 px | Token `layout.text-area-min`. |
| 395 | `LAYOUT_HEADER_INFO_MAX` | 280 px | Token `layout.header-info-max`. |
| 398 | `LAYOUT_TAB_HEIGHT` | 38 px | Height of the tab row under the channel header. Token `layout.tab-height`. |
| 400 | `LAYOUT_HEADER_TOTAL` | 94 px | Proposed `layout.header-total`: The channel header strip plus its tab row (`LAYOUT_HEADER` + `LAYOUT_TAB_HEIGHT`). |
| 402 | `LAYOUT_DETAILS_TAB_HEIGHT` | 40 px | Proposed `layout.details-tab-height`: Height of the tabs of the channel details panel. |
| 404 | `LAYOUT_MEMBER_ROW` | 44 px | Proposed `layout.member-row`: Height of a person row in the channel details members tab. |
| 406 | `LAYOUT_SETTING_ROW` | 40 px | Proposed `layout.setting-row`: Height of a settings row in the channel details panel. |
| 409 | `LAYOUT_POPOVER_SM` | 240 px | Token `layout.popover-sm`. |
| 412 | `LAYOUT_POPOVER_MD` | 300 px | Token `layout.popover-md`. |
| 415 | `LAYOUT_MENU_ROW_LG` | 32 px | Token `layout.menu-row-lg`. |
| 417 | `LAYOUT_POPOVER_SEND_LATER` | 320 px | Token `layout.popover-send-later`. |
| 420 | `LAYOUT_COMPOSER_READ_ONLY` | 44 px | Token `layout.composer-read-only`. |
| 423 | `LAYOUT_POPOVER_LG` | 380 px | Token `layout.popover-lg`. |
| 426 | `LAYOUT_TOAST_WIDTH` | 360 px | Token `layout.toast-width`. |
| 429 | `LAYOUT_POPOVER_MAX_HEIGHT` | 360 px | Token `layout.popover-max-height`. |
| 432 | `LAYOUT_DIALOG_SM` | 420 px | Token `layout.dialog-sm`. |
| 435 | `LAYOUT_CALL_CARD_MAX` | 420 px | Token `layout.call-card-max`. |
| 438 | `LAYOUT_CALL_TITLE_MIN` | 96 px | Token `layout.call-title-min`. |
| 441 | `LAYOUT_VIDEO_TILE` | 160 px | Token `layout.video-tile`. |
| 444 | `LAYOUT_VIDEO_TILE_WIDTH` | 284 px | Token `layout.video-tile-width`. |
| 447 | `LAYOUT_VIDEO_STAGE` | 360 px | Token `layout.video-stage`. |
| 450 | `LAYOUT_VIDEO_STAGE_MAX` | 448 px | Token `layout.video-stage-max`. |
| 453 | `LAYOUT_VIDEO_STRIP_WIDTH` | 112 px | Token `layout.video-strip-width`. |
| 456 | `LAYOUT_VIDEO_STRIP_HEIGHT` | 63 px | Token `layout.video-strip-height`. |
| 459 | `LAYOUT_VIDEO_SCREEN_MIN` | 120 px | Token `layout.video-screen-min`. |
| 462 | `LAYOUT_VIDEO_NARROW_WIDTH` | 640 px | Token `layout.video-narrow-width`. |
| 465 | `LAYOUT_CALL_WINDOW_WIDTH` | 960 px | Token `layout.call-window-width`. |
| 468 | `LAYOUT_CALL_WINDOW_HEIGHT` | 600 px | Token `layout.call-window-height`. |
| 471 | `LAYOUT_CALL_WINDOW_MIN_WIDTH` | 480 px | Token `layout.call-window-min-width`. |
| 474 | `LAYOUT_CALL_WINDOW_MIN_HEIGHT` | 320 px | Token `layout.call-window-min-height`. |
| 477 | `LAYOUT_CALL_BAR_HEIGHT` | 68 px | Token `layout.call-bar-height`. |
| 480 | `LAYOUT_CALL_PENDING_HEIGHT` | 32 px | Token `layout.call-pending-height`. |
| 483 | `LAYOUT_CALL_BUTTON` | 34 px | Token `layout.call-button`. |
| 486 | `LAYOUT_CALL_TILE` | 32 px | Token `layout.call-tile`. |
| 489 | `LAYOUT_CALL_CONTROL` | 44 px | Token `layout.call-control`. |
| 492 | `LAYOUT_CALL_MINI_WIDTH` | 320 px | Token `layout.call-mini-width`. |
| 495 | `LAYOUT_CALL_MINI_HEIGHT` | 200 px | Token `layout.call-mini-height`. |
| 498 | `LAYOUT_CALL_MINI_BAR_HEIGHT` | 50 px | Token `layout.call-mini-bar-height`. |
| 501 | `LAYOUT_CALL_PILL_HEIGHT` | 32 px | Token `layout.call-pill-height`. |
| 504 | `LAYOUT_CALL_PILL_BUTTON` | 26 px | Token `layout.call-pill-button`. |
| 507 | `LAYOUT_CALL_PILL_PANEL` | 340 px | Token `layout.call-pill-panel`. |
| 510 | `LAYOUT_CALL_PILL_ROW` | 40 px | Token `layout.call-pill-row`. |
| 513 | `LAYOUT_CALL_PILL_CONTROL` | 36 px | Token `layout.call-pill-control`. |
| 516 | `LAYOUT_CALL_PILL_MAX` | 270 px | Token `layout.call-pill-max`. |
| 519 | `LAYOUT_CALL_PILL_FEW` | 246 px | Token `layout.call-pill-few`. |
| 522 | `LAYOUT_CALL_PILL_COMPACT` | 176 px | Token `layout.call-pill-compact`. |
| 525 | `LAYOUT_CALL_PILL_MIN` | 152 px | Token `layout.call-pill-min`. |
| 528 | `LAYOUT_CALL_PILL_ROW_NARROW` | 860 px | Token `layout.call-pill-row-narrow`. |
| 531 | `LAYOUT_CALL_PILL_TIGHT` | 600 px | Token `layout.call-pill-tight`. |
| 534 | `LAYOUT_DIALOG_MD` | 520 px | Token `layout.dialog-md`. |
| 537 | `LAYOUT_DIALOG_STATUS` | 500 px | Token `layout.dialog-status`. |
| 540 | `LAYOUT_DIALOG_LG` | 560 px | Token `layout.dialog-lg`. |
| 543 | `LAYOUT_FIELD_LG` | 44 px | Token `layout.field-lg`. |
| 546 | `LAYOUT_PROFILE_COVER` | 200 px | Token `layout.profile-cover`. |
| 549 | `LAYOUT_SIGN_IN_WIDTH` | 560 px | Token `layout.sign-in-width`. |
| 552 | `LAYOUT_SIGN_IN_CONTENT_MAX` | 560 px | Token `layout.sign-in-content-max`. |
| 555 | `LAYOUT_SIGN_IN_HEIGHT` | 640 px | Token `layout.sign-in-height`. |
| 558 | `LAYOUT_WINDOW_WIDTH` | 1100 px | Token `layout.window-width`. |
| 561 | `LAYOUT_WINDOW_HEIGHT` | 700 px | Token `layout.window-height`. |
| 564 | `LAYOUT_WINDOW_POPOUT_HEIGHT` | 700 px | Token `layout.window-popout-height`. |
| 567 | `LAYOUT_WINDOW_POPOUT_WIDTH` | 900 px | Token `layout.window-popout-width`. |
| 570 | `LAYOUT_WINDOW_PLUGIN_WIDTH` | 1200 px | Token `layout.window-plugin-width`. |
| 573 | `LAYOUT_WINDOW_PLUGIN_HEIGHT` | 800 px | Token `layout.window-plugin-height`. |
| 576 | `LAYOUT_WINDOW_ABOUT_WIDTH` | 560 px | Token `layout.window-about-width`. |
| 579 | `LAYOUT_WINDOW_ABOUT_HEIGHT` | 640 px | Token `layout.window-about-height`. |
| 582 | `LAYOUT_WINDOW_AUDIT_WIDTH` | 980 px | Token `layout.window-audit-width`. |
| 585 | `LAYOUT_WINDOW_AUDIT_HEIGHT` | 560 px | Token `layout.window-audit-height`. |
| 588 | `LAYOUT_WINDOW_SETTINGS_WIDTH` | 1120 px | Token `layout.window-settings-width`. |
| 591 | `LAYOUT_WINDOW_SETTINGS_HEIGHT` | 760 px | Token `layout.window-settings-height`. |
| 594 | `LAYOUT_WINDOW_SETTINGS_MIN_WIDTH` | 760 px | Token `layout.window-settings-min-width`. |
| 597 | `LAYOUT_WINDOW_SETTINGS_MIN_HEIGHT` | 520 px | Token `layout.window-settings-min-height`. |
| 600 | `LAYOUT_SETTINGS_HEADER` | 48 px | Token `layout.settings-header`. |
| 603 | `LAYOUT_SETTINGS_NAV` | 220 px | Token `layout.settings-nav`. |
| 606 | `LAYOUT_SETTINGS_LABEL` | 200 px | Token `layout.settings-label`. |
| 609 | `LAYOUT_SETTINGS_ROW_LABEL_MIN` | 160 px | Token `layout.settings-row-label-min`. |
| 612 | `LAYOUT_SETTINGS_NOTIFY_COLUMN` | 168 px | Token `layout.settings-notify-column`. |
| 615 | `LAYOUT_SETTINGS_SOUND_NAME` | 80 px | Token `layout.settings-sound-name`. |
| 618 | `LAYOUT_SETTINGS_CONTENT_MAX` | 560 px | Token `layout.settings-content-max`. |
| 621 | `LAYOUT_SETTINGS_INSET` | 10 px | Token `layout.settings-inset`. |
| 624 | `LAYOUT_SEGMENT_PAD` | 3 px | Token `layout.segment-pad`. |
| 627 | `LAYOUT_SETTINGS_SEARCH_WIDTH` | 360 px | Token `layout.settings-search-width`. |
| 630 | `LAYOUT_SETTINGS_SEARCH_HEIGHT` | 30 px | Token `layout.settings-search-height`. |
| 633 | `LAYOUT_SETTINGS_SECTION_PAD` | 18 px | Token `layout.settings-section-pad`. |
| 636 | `LAYOUT_SETTINGS_PREVIEW` | 260 px | Token `layout.settings-preview`. |
| 639 | `LAYOUT_SETTINGS_PREVIEW_WINDOW` | 300 px | Token `layout.settings-preview-window`. |
| 642 | `LAYOUT_SETTINGS_PREVIEW_SIDEBAR` | 92 px | Token `layout.settings-preview-sidebar`. |
| 645 | `LAYOUT_THEME_EDITOR_GROUPS` | 168 px | Token `layout.theme-editor-groups`. |
| 648 | `LAYOUT_THEME_EDITOR_ASIDE` | 330 px | Token `layout.theme-editor-aside`. |
| 651 | `LAYOUT_THEME_EDITOR_PREVIEW` | 190 px | Token `layout.theme-editor-preview`. |
| 654 | `LAYOUT_THEME_EDITOR_HEX` | 112 px | Token `layout.theme-editor-hex`. |
| 657 | `LAYOUT_THEME_EDITOR_CONTRAST` | 92 px | Token `layout.theme-editor-contrast`. |
| 660 | `LAYOUT_PLUGIN_BROWSER_NAV` | 240 px | Token `layout.plugin-browser-nav`. |
| 663 | `LAYOUT_PLUGIN_CARD_MIN` | 288 px | Token `layout.plugin-card-min`. |
| 666 | `LAYOUT_PLUGIN_CARD_TILE` | 40 px | Token `layout.plugin-card-tile`. |
| 669 | `LAYOUT_SETTINGS_SLIDER_WIDTH` | 180 px | Token `layout.settings-slider-width`. |
| 672 | `LAYOUT_SETTINGS_MENU_STRIP` | 22 px | Token `layout.settings-menu-strip`. |
| 675 | `LAYOUT_SETTINGS_KEYMAP_TABLE_MAX` | 440 px | Token `layout.settings-keymap-table-max`. |
| 678 | `LAYOUT_THEME_CARD_HEIGHT` | 108 px | Token `layout.theme-card-height`. |
| 681 | `LAYOUT_SWITCH_WIDTH` | 34 px | Token `layout.switch-width`. |
| 684 | `LAYOUT_DAY_TILE` | 30 px | Token `layout.day-tile`. |
| 687 | `LAYOUT_STEPPER_VALUE` | 56 px | Token `layout.stepper-value`. |
| 690 | `LAYOUT_STATUS_PILL` | 22 px | Token `layout.status-pill`. |
| 693 | `LAYOUT_THEME_CARD_WIDTH` | 150 px | Token `layout.theme-card-width`. |
| 696 | `LAYOUT_THEME_PREVIEW_HEIGHT` | 72 px | Token `layout.theme-preview-height`. |
| 699 | `LAYOUT_THEME_PREVIEW_SIDEBAR` | 34 px | Token `layout.theme-preview-sidebar`. |
| 702 | `LAYOUT_DENSITY_CARD_WIDTH` | 200 px | Token `layout.density-card-width`. |
| 705 | `LAYOUT_TIME_FIELD_WIDTH` | 72 px | Token `layout.time-field-width`. |
| 708 | `LAYOUT_EDIT_BORDER` | 1.5 px | Token `layout.edit-border`. |
| 711 | `LAYOUT_SCHEDULED_TIME` | 76 px | Token `layout.scheduled-time`. |
| 714 | `LAYOUT_WINDOW_CONFIRM_MIN_WIDTH` | 480 px | Token `layout.window-confirm-min-width`. |
| 717 | `LAYOUT_WINDOW_CONFIRM_MIN_HEIGHT` | 320 px | Token `layout.window-confirm-min-height`. |
| 720 | `LAYOUT_WINDOW_CONFIRM_HEIGHT` | 520 px | Token `layout.window-confirm-height`. |
| 723 | `LAYOUT_CONFIRM_LABEL` | 110 px | Token `layout.confirm-label`. |
| 726 | `LAYOUT_SIGNATURE_BAR` | 3 px | Token `layout.signature-bar`. |
| 729 | `LAYOUT_CARD_STRIPE` | 3 px | Token `layout.card-stripe`. |
| 732 | `LAYOUT_LOAD_STATE_HEIGHT` | 240 px | Token `layout.load-state-height`. |
| 735 | `LAYOUT_STEPPER_SEGMENT` | 18 px | Token `layout.stepper-segment`. |
| 738 | `LAYOUT_STEPPER_SEGMENT_ACTIVE` | 28 px | Token `layout.stepper-segment-active`. |
| 741 | `LAYOUT_CODE_CELL_W` | 40 px | Token `layout.code-cell-width`. |
| 744 | `LAYOUT_CODE_CELL_H` | 48 px | Token `layout.code-cell-height`. |
| 747 | `LAYOUT_CODE_DASH_W` | 8 px | Token `layout.code-dash-width`. |
| 750 | `LAYOUT_CODE_DASH_H` | 2 px | Token `layout.code-dash-height`. |
| 754 | `LAYOUT_COMPACT_PAD` | 14 px | Token `layout.compact-pad`: padding of a compact surface (a provider card, a workspace row and the onboarding footer). |
| 758 | `LAYOUT_INLINE_GAP` | 14 px | Token `layout.inline-gap`: between an icon or logo and its text, and between a workspace row's parts. |
| 762 | `LAYOUT_TIGHT_GAP` | 10 px | Token `layout.tight-gap`: between a control and its hint, a card's head and its chips, or the rows of a short list. |
| 765 | `LAYOUT_WELCOME_INSET` | 72 px | Token `layout.welcome-inset`. |
| 768 | `LAYOUT_WELCOME_INSET_END` | 56 px | Token `layout.welcome-inset-end`. |
| 771 | `LAYOUT_WELCOME_GAP` | 28 px | Token `layout.welcome-gap`. |
| 774 | `LAYOUT_WELCOME_CARD_PAD` | 28 px | Token `layout.welcome-card-pad`. |
| 777 | `LAYOUT_WELCOME_CARD_GAP` | 22 px | Token `layout.welcome-card-gap`. |
| 780 | `LAYOUT_WELCOME_SIGNATURE_WIDTH` | 96 px | Token `layout.welcome-signature-width`. |
| 783 | `LAYOUT_BUTTON_LG` | 44 px | Token `layout.button-lg`. |
| 786 | `LAYOUT_WORKSPACE_LOGO` | 44 px | Token `layout.workspace-logo`. |
| 789 | `LAYOUT_SELECTION_HALO` | 3 px | Token `layout.selection-halo`. |
| 792 | `LAYOUT_FIRST_SYNC_WIDTH` | 600 px | Token `layout.first-sync-width`. |
| 795 | `LAYOUT_SYNC_STEP_ICON` | 28 px | Token `layout.sync-step-icon`. |
| 798 | `LAYOUT_SYNC_LOGO` | 52 px | Token `layout.sync-logo`. |
| 801 | `LAYOUT_TOUR_SPOTLIGHT_HEIGHT` | 240 px | Token `layout.tour-spotlight-height`. |
| 804 | `LAYOUT_TOUR_RADIUS` | 14 px | Token `layout.tour-radius`. |
| 807 | `LAYOUT_TOUR_CARET` | 14 px | Token `layout.tour-caret`. |
| 810 | `LAYOUT_TOUR_DOT` | 7 px | Token `layout.tour-dot`. |
| 813 | `LAYOUT_TOUR_DOT_ACTIVE` | 18 px | Token `layout.tour-dot-active`. |
| 816 | `LAYOUT_COACH_PAD` | 18 px | Token `layout.coach-pad`. |
| 819 | `LAYOUT_COACH_PAD_BOTTOM` | 14 px | Token `layout.coach-pad-bottom`. |
| 822 | `LAYOUT_COACH_WIDTH` | 340 px | Token `layout.coach-width`. |
| 825 | `LAYOUT_COACH_HEIGHT` | 200 px | Token `layout.coach-height`. |
| 828 | `EASING_STANDARD` | [0.2, 0.0, 0.0, 1.0] | Token `motion.easing.standard`: the control points of a cubic Bezier. |
| 831 | `EASING_EXIT` | [0.4, 0.0, 1.0, 1.0] | Token `motion.easing.exit`: the control points of a cubic Bezier. |
| 834 | `EASING_POP` | [0.34, 1.56, 0.64, 1.0] | Token `motion.easing.pop`: ease out with a small overshoot, for scale only. |
| 858 | `DURATION_FAST` | 120 ms | Token `motion.duration.fast`. |
| 861 | `DURATION_BASE` | 180 ms | Token `motion.duration.base`. |
| 864 | `DURATION_SLOW` | 260 ms | Token `motion.duration.slow`. |
| 867 | `DURATION_FEEDBACK` | 1500 ms | Token `motion.duration.feedback`. |
| 870 | `DURATION_SPINNER_DELAY` | 150 ms | Token `motion.duration.spinner-delay`. |
| 873 | `DURATION_SPINNER_TURN` | 1000 ms | Token `motion.duration.spinner-turn`. |
| 876 | `DURATION_TYPING_PULSE` | 1200 ms | Token `motion.duration.typing-pulse`. |
| 879 | `LAYOUT_SWITCHER_WIDTH` | 640 px | Token `layout.switcher-width`. |
| 882 | `LAYOUT_SHEET_WIDTH` | 960 px | Token `layout.sheet-width`. |
| 885 | `LAYOUT_SHEET_SEARCH` | 260 px | Token `layout.sheet-search`. |
| 888 | `LAYOUT_SWITCHER_TOP` | 120 px | Token `layout.switcher-top`. |
| 891 | `LAYOUT_SWITCHER_INPUT_HEIGHT` | 56 px | Token `layout.switcher-input-height`. |
| 894 | `LAYOUT_POPOUT_HEADER` | 52 px | Token `layout.popout-header`. |
| 897 | `LAYOUT_COLUMN_WIDE` | 160 px | Token `layout.column-wide`. |
| 900 | `LAYOUT_CENTER_MIN` | 400 px | Token `layout.center-min`. |
| 903 | `LAYOUT_WINDOW_MIN_WIDTH` | 800 px | Token `layout.window-min-width`. |
| 906 | `LAYOUT_WINDOW_MIN_HEIGHT` | 480 px | Token `layout.window-min-height`. |
| 909 | `LAYOUT_SIGN_IN_MIN_WIDTH` | 440 px | Token `layout.sign-in-min-width`. |
| 912 | `LAYOUT_SIGN_IN_MIN_HEIGHT` | 520 px | Token `layout.sign-in-min-height`. |
| 915 | `LAYOUT_WINDOW_MEDIA_WIDTH` | 1200 px | Token `layout.window-media-width`. |
| 918 | `LAYOUT_WINDOW_MEDIA_HEIGHT` | 800 px | Token `layout.window-media-height`. |
| 921 | `LAYOUT_WINDOW_MEDIA_MIN_WIDTH` | 640 px | Token `layout.window-media-min-width`. |
| 924 | `LAYOUT_WINDOW_MEDIA_MIN_HEIGHT` | 480 px | Token `layout.window-media-min-height`. |
| 927 | `LAYOUT_MEDIA_VIEWER_HEADER` | 52 px | Token `layout.media-viewer-header`. |
| 930 | `LAYOUT_MEDIA_VIEWER_FOOTER` | 76 px | Token `layout.media-viewer-footer`. |
| 933 | `LAYOUT_MEDIA_VIEWER_THUMB_WIDTH` | 64 px | Token `layout.media-viewer-thumb-width`. |
| 936 | `LAYOUT_MEDIA_VIEWER_THUMB_HEIGHT` | 44 px | Token `layout.media-viewer-thumb-height`. |
| 939 | `LAYOUT_MEDIA_VIEWER_NAV` | 44 px | Token `layout.media-viewer-nav`. |
| 942 | `LAYOUT_MEDIA_VIEWER_ZOOM_LABEL` | 44 px | Token `layout.media-viewer-zoom-label`. |
| 945 | `LAYOUT_MEDIA_VIEWER_META` | 180 px | Token `layout.media-viewer-meta`. |
| 948 | `LAYOUT_MEDIA_VIEWER_CARD` | 320 px | Token `layout.media-viewer-card`. |
| 951 | `LAYOUT_CODE_VIEWER_TOOLBAR` | 40 px | Token `layout.code-viewer-toolbar`. |
| 954 | `LAYOUT_CODE_VIEWER_LINE` | 21 px | Token `layout.code-viewer-line`. |
| 957 | `LAYOUT_CODE_VIEWER_GUTTER` | 52 px | Token `layout.code-viewer-gutter`. |
| 960 | `LAYOUT_CODE_VIEWER_STATUS` | 28 px | Token `layout.code-viewer-status`. |
| 963 | `LAYOUT_CODE_VIEWER_FIND_INPUT` | 160 px | Token `layout.code-viewer-find-input`. |
| 966 | `LAYOUT_CODE_VIEWER_FIND_COUNT` | 64 px | Token `layout.code-viewer-find-count`. |
| 969 | `LAYOUT_CODE_VIEWER_NARROW` | 880 px | Token `layout.code-viewer-narrow`. |
| 972 | `LAYOUT_WINDOW_ABOUT_MIN_WIDTH` | 440 px | Token `layout.window-about-min-width`. |
| 975 | `LAYOUT_WINDOW_ABOUT_MIN_HEIGHT` | 480 px | Token `layout.window-about-min-height`. |
| 978 | `LAYOUT_WINDOW_POPOUT_MIN_WIDTH` | 480 px | Token `layout.window-popout-min-width`. |
| 981 | `LAYOUT_WINDOW_POPOUT_MIN_HEIGHT` | 400 px | Token `layout.window-popout-min-height`. |
| 984 | `LAYOUT_WINDOW_AUDIT_MIN_WIDTH` | 640 px | Token `layout.window-audit-min-width`. |
| 987 | `LAYOUT_WINDOW_AUDIT_MIN_HEIGHT` | 400 px | Token `layout.window-audit-min-height`. |
| 990 | `LAYOUT_WINDOW_ASK_WIDTH` | 1040 px | Token `layout.window-ask-width`. |
| 993 | `LAYOUT_WINDOW_ASK_HEIGHT` | 720 px | Token `layout.window-ask-height`. |
| 996 | `LAYOUT_WINDOW_ASK_MIN_WIDTH` | 720 px | Token `layout.window-ask-min-width`. |
| 999 | `LAYOUT_WINDOW_ASK_MIN_HEIGHT` | 440 px | Token `layout.window-ask-min-height`. |
| 1002 | `LAYOUT_ASK_HISTORY` | 240 px | Token `layout.ask-history`. |
| 1005 | `LAYOUT_ASK_COLUMN` | 720 px | Token `layout.ask-column`. |
| 1008 | `LAYOUT_COLLECTION_COLUMN` | 920 px | Token `layout.collection-column`. |
| 1011 | `LAYOUT_CODE_HEAD` | 36 px | Token `layout.code-head`. |
| 1014 | `LAYOUT_CODE_MAX_W` | 760 px | Token `layout.code-max-w`. |
| 1017 | `LAYOUT_CANVAS_MAX_W` | 720 px | Token `layout.canvas-max-w`. |
| 1020 | `LAYOUT_CLIP_VOLUME` | 64 px | Token `layout.clip-volume`. |
| 1023 | `SHARE_POPUP_HEIGHT` | 0.4 | Token `share.popup-height`. |
| 1026 | `LAYOUT_SLASH_ROW` | 34 px | Token `layout.slash-row`. |
| 1029 | `LAYOUT_UPLOAD_CHIP` | 236 px | Token `layout.upload-chip`. |
| 1032 | `LAYOUT_FILE_BADGE_WIDTH` | 34 px | Token `layout.file-badge-width`. |
| 1035 | `LAYOUT_FILE_BADGE_HEIGHT` | 38 px | Token `layout.file-badge-height`. |
| 1038 | `LAYOUT_EMOJI_PICKER` | 352 px | Token `layout.emoji-picker`. |
| 1041 | `LAYOUT_EMOJI_CELL` | 34 px | Token `layout.emoji-cell`. |
| 1044 | `LAYOUT_ICON_TILE` | 30 px | Token `layout.icon-tile`. |
| 1047 | `LAYOUT_SKIN_SWATCH` | 18 px | Token `layout.skin-swatch`. |
| 1050 | `LAYOUT_EMOJI_PREVIEW` | 26 px | Token `layout.emoji-preview`. |
| 1053 | `LAYOUT_CELL_RING` | 1.5 px | Token `layout.cell-ring`. |
| 1056 | `LAYOUT_CLIP_WIDTH` | 480 px | Token `layout.clip-width`. |
| 1059 | `LAYOUT_CLIP_HEIGHT` | 270 px | Token `layout.clip-height`. |
| 1062 | `LAYOUT_CLIP_THUMB_WIDTH` | 168 px | Token `layout.clip-thumb-width`. |
| 1065 | `LAYOUT_CLIP_THUMB_HEIGHT` | 96 px | Token `layout.clip-thumb-height`. |
| 1068 | `LAYOUT_REC_DOT` | 10 px | Token `layout.rec-dot`. |
| 1071 | `LAYOUT_WAVE_BAR` | 3 px | Token `layout.wave-bar`. |
| 1074 | `LAYOUT_CODE_GUTTER` | 40 px | Token `layout.code-gutter`. |
| 1077 | `LAYOUT_SKELETON_IMAGE_WIDTH` | 140 px | Token `layout.skeleton-image-width`. |
| 1080 | `LAYOUT_SKELETON_IMAGE_HEIGHT` | 90 px | Token `layout.skeleton-image-height`. |
| 1083 | `LAYOUT_CODE_FADE` | 56 px | Token `layout.code-fade`. |
| 1086 | `LAYOUT_LIST_COLUMN_W` | 176 px | Token `layout.list-column-w`. |
| 1089 | `LAYOUT_LIST_FILTER_W` | 264 px | Token `layout.list-filter-w`. |
| 1092 | `LAYOUT_PASTE_PREVIEW_H` | 128 px | Token `layout.paste-preview-h`. |
| 1095 | `LAYOUT_DIALOG_PLUGIN_INSTALL` | 600 px | Token `layout.dialog-plugin-install`. |
| 1098 | `LAYOUT_PLUGIN_MANIFEST` | 380 px | Token `layout.plugin-manifest`. |
| 1101 | `LAYOUT_PLUGIN_INSTALL_ICON` | 52 px | Token `layout.plugin-install-icon`. |
