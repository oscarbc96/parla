# Parla design tokens

The tokens and the rules in this folder are the public source of truth for
Parla's look. The design boards the app was drawn from are the maintainer's
reference and are not published; the tokens, the built-in themes, the
`design-system` skill and the visual baselines under
`crates/ui_testing/baselines` show the expected result.

## Files

- `parla.tokens.json`: the design tokens in the W3C Design Tokens format. This
  is the **source of truth**. Primitives come from the Parla logo (navy
  `#211E4C`, amber `#FFA611`, orange `#FE6129`, coral `#FD3459`); semantic
  tokens per theme (`theme.light`, `theme.dark`) reference the primitives.
- `tokens.css`: CSS variables from the tokens, for the site and for mockups.
  No generator exists: keep it in step by hand, in the same change as the tokens.

## Built-in themes

`assets/themes/parla.json` ships the built-in themes **Parla Light** and **Parla
Dark** (the defaults). They mirror the tokens file. `assets/themes/parla-high-contrast.json` ships
**Parla High Contrast Light** and **Parla High Contrast Dark** (tokens
`theme.high-contrast-light` and `theme.high-contrast-dark`): every text pair
at 7:1 or more (WCAG AAA), focus rings and control borders at 4.5:1, other
borders and indicators at 3:1, checked by `crates/themes/tests/high_contrast.rs`.
They replace Parla Light and Parla Dark while macOS "Increase contrast" is on
and the user has not set `theme.light` / `theme.dark`, and can be picked by
name anywhere. HC Light has a light sidebar so badges, presence and rings hold
3:1 and 4.5:1 there too. The test `brand_themes_match_design_tokens` in
`crates/themes/tests/themes.rs` compares the sidebar background, text,
background and element background of all four themes with the tokens, so the two
files cannot drift. Change a colour in the tokens first, then in the theme.

## Fork a theme

Copy one theme object from `assets/themes/parla.json` (for example `Parla Dark`)
into a theme-family file in your user `themes/` folder, give it a new `name`,
and edit the colours. Parla reloads it live; select it by name under `theme` in
`settings.json`. See the themes page of the user docs for the file shape.

## Rules for contributors and agents

UI code takes every colour from the active theme and every size from
`themes::metrics` (generated from the tokens; `crates/themes/tests/metrics.rs`
keeps them equal). Raw `rgb`/`hsla`/`#hex` and off-scale `px(..)` in
`crates/components` and `crates/parla` fail `mise run lint:design`. A missing
token is added here first, then to the themes. The full rules, the token to
Rust map and the board to code map are in the `design-system` skill
(`.agents/skills/design-system/SKILL.md`); the `design-reviewer` subagent
checks UI PRs against them.

## Deviations from the boards

Where the app differs from a board on purpose, the reason is recorded here.

| Board | Difference | Reason |
| --- | --- | --- |
| Welcome, ProviderPicker, Stepper | The add-workspace window (rail "+") shows these boards in their own window at the main window's size and minimum size, not the sign-in window's. Welcome has a Cancel button under "Get started", and the stepper reads "of 4" (no first sync or tour step). | The boards are laid out for the main window and do not reflow below it. Added workspaces join the main window, so there is nothing to sync-screen or tour; the window needs a visible way out. |
| Sidebar | The Channels and Direct messages "+" shows only while its section header is hovered or has keyboard focus (the header, or the "+" inside it); the board draws it always. Chevrons show on every foldable header, as on the board; Unreads cannot fold and has none. | Performance: an always-drawn "+" on every header costs about 110 allocations per sidebar redraw and broke the `alloc_per_long_alert_redraw` budget. Budgets change only deliberately, so the icon is drawn on demand. |
| SidebarOrganise | "Sidebar settings…" and "Organise sidebar" are entries of the workspace menu (the workspace name), not a "Sidebar settings" row at the foot of the sidebar; the popover adds an "Organise sidebar" button. Done sits on the sidebar ground (`sidebar.hover`, strong text), not the signal fill. The section menu has Rename, Move up, Move down and Delete section (no per-section sort, unreads only or mute). "Move to" is one row menu entry per section, not a submenu. The drop target is tinted `signal.soft` instead of a signal line between rows. | No always-drawn row at the foot or header button: every sidebar redraw would pay for it and every baseline would move. Signal (#FE6129) with white text is under 4.5:1. Per-section sort, unreads only and mute need their own settings and are left for later; the menu has no submenus. Moving rows within a section is not offered: a section follows the sidebar sort. |
| CodeViewer | No file tabs, font size buttons, "Follows Parla theme" chip, line selection menu or minimap; every find match is drawn in `text` on the soft signal ground (the syntax colours fall under 4.5:1 on it in Parla Light and Parla Dark), the current one adds a signal underline and semibold weight instead of a solid signal ground with dark text, and its line gets the hover ground. The language is a static outlined label, not a picker. Find has no case toggle (ASCII case is always ignored). | Scope: one file per window. A solid signal ground needs a text-on-signal token that does not exist; the underline keeps the match readable in every theme, forked ones included. |
| New messages divider | The label does not apply `tracking.caps` (0.06em letter spacing). | GPUI has no letter spacing; it is applied once GPUI supports it. |
| Popover caps headers (quick switcher, emoji picker, slash menu, section menu, status presets) | They use the caps size, weight and uppercase, without the board's 0.06em tracking. | GPUI has no letter spacing (see New messages divider). |
| QuickSwitcher, Profile | The scrim dims the window with `bg.overlay` but does not blur it (the board adds a 2px backdrop blur). | GPUI cannot blur the layer behind a view. |
| QuickSwitcher | The input row shows the `esc` key cap but no "> commands" chip. | The quick switcher has no `>` mode; commands are the command palette (`cmd-shift-p`), and a chip for a mode that does not exist would mislead. |
| ChannelMenus | The conversation menu draws a key cap only for "Open in new window". "Mute", "Mark all as read" and "Copy link" have no binding, so they show none. | The board names another client's shortcuts; Parla shows its real bindings, never invented ones. |
| ComposerExtras | The slash menu floats over the composer's width instead of a fixed popover width. | Rows carry a command name, its description and its source ("Built in", "Plugin · notes"), which a narrow popover would truncate. |
| QuickSwitcher | Results are grouped into Channels, People and Recent; Recent lists conversations opened lately. The footer names navigate, open and close only. | Parla's switcher lists conversations and people, not threads or files, so Recent can only hold conversations. There is no open-a-conversation-in-a-new-window action (only popouts), no `>` command mode and no `@` people prefix, so the footer shows the shortcuts that work. |
| States | The offline banner has no "Retrying in N s" countdown; it is one line with the queued-messages line and **Retry now**. | The realtime connection retries with its own internal backoff, which the UI cannot read, and a second-by-second countdown would need a timer running while the app is idle. **Retry now** retries at once. |
| States | The empty channel's subline reads "Here are a few ways to get going." without "You created this channel today". | The provider and the local store do not record who created a channel or when, so the app cannot say it truthfully. |
| SystemSurfaces | The local store banner names the free space on the disk ("The disk that holds it has 1.2 GB free"), not a store quota such as "7.6 of 8 MB". | Parla has no fixed store size: `storage.cache_mb` is the SQLite page cache, not a cap on stored messages. The banner reports the volume that holds the store, and **Manage storage** opens the settings page. |
| States | The update-ready toast uses the stack's link action for **Restart** and its X for **Later**, and has no filled button pair. It appears beside the ready notice above the timeline, which stays until the restart. | The toast stack draws one link action and a close button; the persistent ready card above the timeline carries the buttons. |
| Pop-out windows | An empty channel's intro offers only **Share a file**; **Add people** and **Set a topic** show in the main window. | The invite and edit-channel dialogs belong to the main window; a pop-out has no copy of them, so it does not draw dead controls. |
| Titlebar | No toggle-sidebar or history button. The help button opens the docs, the search pill shows its own `cmd-shift-f` key cap (not the board's `cmd-k`, which opens the quick switcher), and the bell is crossed out while notifications are paused. | There is no hidden-sidebar state or history menu to open; both are features of their own. A key cap names the key that runs the control. The board only draws the bell, so the paused state had no shape. |
| Sidebar | The workspace name stays 17px (the board's 16px) and a section header keeps the row's height with no 14px top margin (the board's `.sb-head`). Unreads is a section header, not a quick-link row, and Mentions is not a sidebar row. | There is no 16px font token. The rows are one uniform height in the virtualised list (a budgeted hot path), so a taller header would need a variable-height list. Parla's Unreads is a foldable section and it has no all-mentions view. |
| Mentions, AppMessagesDrafts | A mention chip is drawn without its 4px corner radius (the ground follows the glyphs), and the APP tag has no 0.04em letter spacing. | GPUI text highlights paint a run's ground with no corner radius, and text has no letter spacing; both wait for GPUI support. |
| Main, Popovers (message actions) | The menu shows Edit message and Delete message only on the reader's own messages, offers Open in new window on every delivered message, and shows Remind me about this only when the provider does not keep reminders itself. A provider without threads, saved items, pins or message links leaves those entries out. The shortcut at the right is the key the keymap really binds to the action (some have none), not the boards' bare letters. | Capabilities decide what a message can offer: editing or deleting someone else's message is never possible, and an action the service cannot run would fail. A shortcut must name the key that runs the action, following the user's keymap. |
| PluginPanel | No plugin side panels, plugin message actions or pre-send checks in the main window. | Plugins are a later milestone: `plugin_host` validates plugin manifests and capabilities, but no plugin is wired into the window, composer or message actions yet. |
| Composer | The tools row draws attach (+), emoji, mention (@) and slash commands (/), with a rule before the commands; the board also has GIF and clip-recorder buttons. | There is no GIF picker and no clip recorder yet; a button with no feature behind it would be a dead control. |
| MessageStates | The offline notice stays a pane banner at the top of the workspace; the board's compact strip above the composer is not drawn. | The banner belongs to the window shell, not the composer component, and the strip's "2 messages" needs the session's queued count. Moving it changes every window's layout, not just the composer's. |
| CodeSnippets | A long paste is offered in an inline card inside the composer, not a 760px dialog over a scrim. | A dialog with a window scrim is hosted by the window, not by the composer view; the snippet editor would need that host and a product decision on the wrap/line-number switches. |
| Main | Reaction emoji use the platform's colour emoji in the app; the visual baselines show monochrome outline glyphs because the harness registers only the bundled Noto Emoji subset. | The golden-image harness shapes from the fonts it is given; bundling a colour emoji face is a ~10 MB licensing and product decision of its own. |
| Main | The channel title has no chevron after the name and star. | There is no channel switcher or title menu to open, so a chevron would promise an interaction the app lacks. |
| Main | Inline code uses the `code.bg` ground and `code.text` colour with no 1px frame or corner radius. | A GPUI text highlight paints a background and a colour only: a styled span cannot carry a border or a radius without splitting the paragraph into separate elements. |
| Main | The "(edited)" mark sits inline after the text in the subtle colour, at body size. | GPUI rich text carries one size per paragraph run; a 12px span cannot be mixed into 14px body text. It used to be pushed to the far right of the row. |
| Rail | Three aggregate entries (All unreads, All mentions, All scheduled) with icons, not one "All workspaces" tile. | Parla has three separate cross-workspace views; collapsing them into one tile would remove destinations the sidebar does not repeat. |
| Welcome, ProviderPicker | The Welcome headline has no `-0.02em` tracking, and the headline breaks in two messages ("Your team chat," / "light on your machine.") rather than one localised sentence with a `<br>`. | GPUI has no letter spacing (see the New messages divider row). A hard break inside one message is not expressible in Fluent (a newline is folded to a space), so each language sets its own two lines. |
| WorkspacePicker | The "Signed in as" row (avatar, email, Keychain chip) is not drawn, a row shows its address only (no member count or unread badge), and Back and "Use another account" both leave the list instead of going back to the provider window. | The neutral picker session carries no account identity, member count or unread count: the provider's workspace listing reports none of them, and unread belongs to a workspace that is not added yet. Once the provider window has listed the workspaces it is hidden and cannot be brought back, so both ways out restart the sign-in (in the add-workspace window they close it). |
| SignInBrowser | The browser bar has no back or reload buttons and no URL: it shows a lock, the waiting text, a "Private window" chip and Cancel. The consent screen ("I understand and accept", then the sign-in options) stays before the provider page. | The provider page is the provider's own window; Parla does not drive its history or read its address. The consent screen carries the unofficial-client notice that must be accepted before any sign-in starts. |
| ManualEntry | No "Workspace address" field and no "Signed in as …, 3 workspaces found" banner before Continue: a field shows a "looks like" line when its value has the expected shape, and the workspaces are verified when the form is sent. | The pasted session names its workspaces, so an address would be a second, conflicting source. Verifying while typing would send credentials on every keystroke. |
| FirstSync | No time estimate or "3.1 MB of ~5 MB" next to the percentage; the percentage stays 24px (`font.size.3xl`, the board's 28px) without tracking. The note names no cache size ("Cache is capped per workspace"), and a queued workspace's badge uses the 8px radius (the board's 7px). | The sync reports steps, not bytes or a rate, so any estimate would be invented. There is no 28px font token and GPUI has no letter spacing. The cache size is a user setting. 7px is off the radius scale. |
| FirstRunTour | The tip title stays 15px (`font.size.lg`, the board's 16px). The rail tip keeps "or add another with the plus button" instead of "Right-click a workspace to open it in its own window, or drag to reorder". | There is no 16px font token. The rail's menu has no "open in its own window" entry and workspaces cannot be dragged, so the board's copy would describe features that do not exist. |
| FirstRunTour (shortcuts) | The sheet lays out five columns per row and adds a sixth group, "Text editing", on a second row; the footer button reads "Edit keymap", not "Edit in keymap.json". | Parla binds text-editing keys the board does not list. The button opens Settings, Keymap (which edits `keymap.json` and works before the file exists), not the file itself. |
| SettingsNotifications | No 2x2 sound tiles (one sound switch instead) and no per-conversation overrides table. The huddle ringtone is a pill beside its switch, not a tile. | Parla ships one synthesised sound, so a four-sound picker would need new sound assets (a product decision); overrides live in each conversation's notification menu, not in a settings-wide list. The ringtone pill picks between the shipped chime and silent. |
| SettingsAccounts | No cache usage bar, and the meta line under a workspace name gives `team · person` but not the session age or the cached message count. Lock store when idle stays a 5-way duration segment, and a connected row has no "Notifications" button. Delete all data stays in a danger strip below the two cards. | The store does not expose a per-category size breakdown, a session start time or a live cached-message count to the window. A switch cannot express 5, 15, 30 and 60 minutes, and there is no per-workspace notifications page to open. The board has no danger zone, but deleting the store must stay reachable from this page. |
| SettingsCalls | No ringtone tiles, camera preview aside, Camera select, noise suppression, input level meter, Test sound button or "Turn camera on when joining" switch; the Microphone and Speaker selects carry their mic and headphones icons. | Parla carries one ringtone and no video, audio level, test tone or noise-suppression pipeline yet; the camera-on-join key exists but would be inert, so exposing it is left until video lands. |
| SettingsAdvanced | No "Right now" live readout against the performance budgets; the number fields keep their `-` and `+` steppers. | The window has no live budget sampler and adding one would need a polling timer. A static number would not stay editable; the value keeps the board's mono face, unit cell and fixed width. |
| SettingsMCP | No `stdio \| HTTP` transport choice and no global write-policy radio group; the three cards are Client config, Workspaces and Audit log (Tools beside Audit log), and each workspace keeps its Share, Allow write actions and Ask before each write switches. | The server talks stdio only and MCP has no global write policy key: the policy is per workspace in `settings.json`, so a single global choice would overwrite it. |
| McpConfirm | Deny keeps the default focus and the allowing buttons disarm for a second after focus or a stray key; the title stays 17px and the prompt window keeps a fixed height. | Safety: stray typing must never allow a write, so the board's Allow-once focus and instant answer are not taken. 18px is not on the type scale, and the window is sized when it opens. |
| Thread | The notification bell is drawn only when the provider can follow threads. | A provider without thread follow has no state for the bell to show, and a control that does nothing is worse than none. |
| DirectMessages | The direct message header keeps the 17px name; the People directory filters by time zone and bots, not by title, channel or "Active now", and its chip toggles in place instead of opening a menu. | There is no 16px font token. Presence is only known for the people on screen, so "Active now" cannot be an honest filter over the whole directory, and a title or channel filter needs data the provider does not return here. A chip menu would be a new control. |
| MessageStates | A queued row keeps full opacity; only its "Queued" label is subtle. | The board fades the whole row to .62, which drops the subtle label, the time and the body under 4.5:1 in both built-in themes. WCAG AA wins. |
| CodeSnippets | The snippet header has Copy, Download and Open in viewer (external mark); it has no Raw button. | Files are fetched through the provider, not a public raw URL, so Raw has nothing to open: Open in viewer shows the raw text. |
| AppMessagesDrafts | Every bot's avatar is the server mark on the soft accent; the board's per-app icon (calendar on `signal-soft`) is not drawn. | The domain knows only `is_bot`; there is no app identity to pick a per-app icon or ground from. |
