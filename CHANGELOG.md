# Changelog

## [0.0.3](https://github.com/oscarbc96/parla/compare/v0.0.2...v0.0.3) (2026-12-01)

The two fixes reported on 0.0.2: messages sent after switching channels went to the wrong channel (#162), and `gh` installed with mise, asdf or Nix was not found, with no message when the install failed (#164).

### Features

* **calls:** keep the call window on top and shrink it to a mini window ([#119](https://github.com/oscarbc96/parla/pull/119))
* **calls:** pick a screen or window to share, with a presenter pill and viewer controls ([#129](https://github.com/oscarbc96/parla/pull/129))
* **calls:** show mute badges, the people count, Chat and the shortcut hint in the huddle window ([#148](https://github.com/oscarbc96/parla/pull/148))
* **components:** show every workspace's Later items beside All unreads ([#116](https://github.com/oscarbc96/parla/pull/116))
* **composer:** record an audio clip, review it with a caption, and send it ([#155](https://github.com/oscarbc96/parla/pull/155))
* **gifs:** add a My GIFs tab, order the picker tabs, and show plugin versions and updates ([#159](https://github.com/oscarbc96/parla/pull/159))
* **parla:** open a main window per workspace ([#135](https://github.com/oscarbc96/parla/pull/135))
* **parla:** show a tray icon on Linux ([#117](https://github.com/oscarbc96/parla/pull/117))
* **plugins:** create a GitHub issue from a message, after confirming ([#112](https://github.com/oscarbc96/parla/pull/112))

### Fixes

* **calls:** drop remote video frames larger than 1080p ([#122](https://github.com/oscarbc96/parla/pull/122))
* **components:** show a message's new content when the provider replaces it without an edit ([#131](https://github.com/oscarbc96/parla/pull/131))
* **domain:** clear the unread badge when an unread mention is deleted ([#152](https://github.com/oscarbc96/parla/pull/152))
* **domain:** count a thread reply once when it is sent with the thread closed ([#149](https://github.com/oscarbc96/parla/pull/149))
* **domain:** keep a conversation's mention badge when it is partly read on another device ([#150](https://github.com/oscarbc96/parla/pull/150))
* **domain:** load history for a conversation that was sent to before it was opened ([#140](https://github.com/oscarbc96/parla/pull/140))
* **domain:** show older messages when scrolling up past the first 200 ([#151](https://github.com/oscarbc96/parla/pull/151))
* **mcp:** deliver pending replies when an agent closes its input right after a request ([#147](https://github.com/oscarbc96/parla/pull/147))
* **mcp:** keep agent rate limits when an agent reconnects or opens several connections ([#145](https://github.com/oscarbc96/parla/pull/145))
* **mcp:** rate-limit and audit calls to unknown tools and refuse requests over 1 MiB ([#156](https://github.com/oscarbc96/parla/pull/156))
* **mcp:** reject an idempotency key reused for a different message ([#124](https://github.com/oscarbc96/parla/pull/124))
* **mcp:** return other workspaces' unreads when one conversation's history fails ([#146](https://github.com/oscarbc96/parla/pull/146))
* **parla:** send to the conversation on screen after switching channels ([#162](https://github.com/oscarbc96/parla/pull/162))
* **plugins:** cap the length of media results a plugin returns ([#134](https://github.com/oscarbc96/parla/pull/134))
* **plugins:** drop credentials on cross-host redirects and check avatar hosts ([#132](https://github.com/oscarbc96/parla/pull/132))
* **plugins:** find gh installed with mise, asdf or Nix and say why an install fails ([#164](https://github.com/oscarbc96/parla/pull/164))
* **plugins:** never reuse another package's compiled code or secrets on reinstall ([#125](https://github.com/oscarbc96/parla/pull/125))
* **redact:** remove workspace slugs, invite codes and IDs next to underscores from captures ([#139](https://github.com/oscarbc96/parla/pull/139))
* **settings:** apply a settings edit while another tool keeps writing to the config folder ([#144](https://github.com/oscarbc96/parla/pull/144))
* **slack:** only resume a realtime socket on a trusted host ([#120](https://github.com/oscarbc96/parla/pull/120))
* **slack:** wipe pasted sign-in cookies from memory after use ([#123](https://github.com/oscarbc96/parla/pull/123))
* **store:** stop showing a read conversation as unread after a restart ([#154](https://github.com/oscarbc96/parla/pull/154))
* **store_sqlite:** keep messages with unparsable timestamps when paging and in threads ([#121](https://github.com/oscarbc96/parla/pull/121))
* **store_sqlite:** show the matching word in search snippets for punctuated words ([#118](https://github.com/oscarbc96/parla/pull/118))

### Performance

* **components:** skip the timeline window mirror when a session change leaves it alone ([#136](https://github.com/oscarbc96/parla/pull/136))
* **components:** sort and filter channel members without lowercasing per comparison ([#126](https://github.com/oscarbc96/parla/pull/126))
* **components:** stop rebuilding avatar names and thread summaries on every redraw ([#141](https://github.com/oscarbc96/parla/pull/141))
* **i18n:** format localized strings without copying their arguments ([#137](https://github.com/oscarbc96/parla/pull/137))
* **plugins:** keep one plugin timer thread and stop it while a command waits for confirmation ([#160](https://github.com/oscarbc96/parla/pull/160))
* **plugins:** parse link preview patterns once per plugin instead of on every link ([#161](https://github.com/oscarbc96/parla/pull/161))
* **redact:** record captures without rewriting the whole index per event ([#143](https://github.com/oscarbc96/parla/pull/143))
* **settings:** stop re-reading an invalid workspace settings file on every lookup ([#115](https://github.com/oscarbc96/parla/pull/115))
* **slack:** parse message text once and decode replies without a JSON tree ([#133](https://github.com/oscarbc96/parla/pull/133))
* **store:** answer a local search with one store read and no full-table sort ([#153](https://github.com/oscarbc96/parla/pull/153))
* **store:** let new messages through while old history is pruned ([#157](https://github.com/oscarbc96/parla/pull/157))

### Docs

* shorten the GitHub previews page description for search results ([#128](https://github.com/oscarbc96/parla/pull/128))


## [0.0.2](https://github.com/oscarbc96/parla/compare/v0.0.1...v0.0.2) (2026-12-01)


### Features

* **calls:** video and screen sharing in native huddle calls on macOS ([#40](https://github.com/oscarbc96/parla/issues/40)) ([d884109](https://github.com/oscarbc96/parla/commit/d884109f0b70c123525c2f6b9d60a2ed84b5f8f7))
* **components:** change a scheduled message's time in a calendar dialog ([#68](https://github.com/oscarbc96/parla/issues/68)) ([b304b4c](https://github.com/oscarbc96/parla/commit/b304b4c01ace2c0bf250722b28a70c274129b39a))
* **components:** edit messages in place in the conversation ([#63](https://github.com/oscarbc96/parla/issues/63)) ([b81c1c5](https://github.com/oscarbc96/parla/commit/b81c1c5c157cb24b8e731b1025a23928f714eb9a))
* **components:** link the manual sign-in form to a step-by-step guide ([#83](https://github.com/oscarbc96/parla/issues/83)) ([2b1d990](https://github.com/oscarbc96/parla/commit/2b1d990f176c29cd7d60dc03e910463d87081a34))
* **components:** open long pastes in a "Create a code snippet" dialog ([#64](https://github.com/oscarbc96/parla/issues/64)) ([845d401](https://github.com/oscarbc96/parla/commit/845d401e9e7ef56a9a5c3013befad52647116fd9))
* **components:** pause notifications until a status clears ([#74](https://github.com/oscarbc96/parla/issues/74)) ([16b77c7](https://github.com/oscarbc96/parla/commit/16b77c7d65ed7f9e133ad7a2457d358c4a96cefd))
* **components:** pick a clip's speed from a menu, 0.75x to 2x ([#69](https://github.com/oscarbc96/parla/issues/69)) ([65eebe6](https://github.com/oscarbc96/parla/commit/65eebe601964fe0f7e006c5190f0b12584c087b2))
* **components:** press Enter on a selected message to open its actions ([#76](https://github.com/oscarbc96/parla/issues/76)) ([49a18a0](https://github.com/oscarbc96/parla/commit/49a18a0f18b1a8310ba19451ad5b13c87fb07d7c))
* **components:** preview code files shared as files in a code card ([#81](https://github.com/oscarbc96/parla/issues/81)) ([1066219](https://github.com/oscarbc96/parla/commit/10662195dccb4dd499ebbf7ce1a312bd6a5114e1))
* **components:** rename a channel from the Settings tab of its details ([#85](https://github.com/oscarbc96/parla/issues/85)) ([8603dfd](https://github.com/oscarbc96/parla/commit/8603dfd6e3c0b336d39b33e1abf64adf870b8a98))
* **components:** show a clip's transcript beside it and jump by line ([#79](https://github.com/oscarbc96/parla/issues/79)) ([f5e9b02](https://github.com/oscarbc96/parla/commit/f5e9b02903eed2037a536c81862cb82215939904))
* **components:** show Later due dates as pills, red when overdue ([#84](https://github.com/oscarbc96/parla/issues/84)) ([ae2e0ee](https://github.com/oscarbc96/parla/commit/ae2e0eef488b2afab4877e9c55477b1f5f4492ad))
* **components:** show shared diffs with coloured changes and +/− counts ([#80](https://github.com/oscarbc96/parla/issues/80)) ([e21ee6c](https://github.com/oscarbc96/parla/commit/e21ee6c8a8a49214b60e64eb97330bca847766a5))
* **components:** show the connection at the bottom of the sidebar ([#58](https://github.com/oscarbc96/parla/issues/58)) ([8a1304f](https://github.com/oscarbc96/parla/commit/8a1304f7e7674d466ca493da93850efc8743973c))
* **components:** type @ in the quick switcher to list only people ([#82](https://github.com/oscarbc96/parla/issues/82)) ([9ccae5c](https://github.com/oscarbc96/parla/commit/9ccae5c79794ae958cd7b4cea2bba6d9378131cb))
* **gifs:** send GIFs from the composer with installable GIPHY and KLIPY plugins ([#13](https://github.com/oscarbc96/parla/issues/13)) ([83b55ae](https://github.com/oscarbc96/parla/commit/83b55ae794055aa675a0e25564295315274546f9))
* **parla:** add a File menu to the macOS menu bar ([#101](https://github.com/oscarbc96/parla/issues/101)) ([7a0a535](https://github.com/oscarbc96/parla/commit/7a0a5352227fc6eee1cd9544701d83bf14fbc486))
* **parla:** add a Go menu with back, forward, the quick switcher, search and the all-workspace views ([#54](https://github.com/oscarbc96/parla/issues/54)) ([855b7e2](https://github.com/oscarbc96/parla/commit/855b7e2fc07a868d6065796396d431244de65cef))
* **parla:** add a Permissions button to plugin panels and windows ([#104](https://github.com/oscarbc96/parla/issues/104)) ([7d4375b](https://github.com/oscarbc96/parla/commit/7d4375bff36b94508be779fb71e25a20a2c61052))
* **parla:** add a theme editor to Settings, Appearance ([#89](https://github.com/oscarbc96/parla/issues/89)) ([086cfd9](https://github.com/oscarbc96/parla/commit/086cfd90d395583792bbb99736a2cd92749ed77b))
* **parla:** add Open plugins folder to Settings, Plugins ([#96](https://github.com/oscarbc96/parla/issues/96)) ([d8533b3](https://github.com/oscarbc96/parla/commit/d8533b39fca236eb7b9ca3b6d78629acc66ccdf0))
* **parla:** add Test sound to Settings, Calls ([#100](https://github.com/oscarbc96/parla/issues/100)) ([4e92072](https://github.com/oscarbc96/parla/commit/4e92072a124fb991d20cf22717541e332f66725e))
* **parla:** ask before installing a plugin, listing what it can do ([#102](https://github.com/oscarbc96/parla/issues/102)) ([9a0278a](https://github.com/oscarbc96/parla/commit/9a0278a252b1fb889c0f150796d31f020ea24292))
* **parla:** ask for the workspace's name before removing it ([#60](https://github.com/oscarbc96/parla/issues/60)) ([07b6142](https://github.com/oscarbc96/parla/commit/07b61421f168f47dbe464a0437847e5d790fd683))
* **parla:** browse the official plugins from Settings, Plugins ([#103](https://github.com/oscarbc96/parla/issues/103)) ([e9dc696](https://github.com/oscarbc96/parla/commit/e9dc696054590bbc83ca1f88df4f40df84d32cb8))
* **parla:** confirm GitHub posts in Parla's own window, render markdown in the pull request panel and pop it out into a window ([#49](https://github.com/oscarbc96/parla/issues/49)) ([af37d8c](https://github.com/oscarbc96/parla/commit/af37d8cab4a8357456266531386674eb96c121aa))
* **parla:** install a plugin from a file after an unverified-file consent ([#108](https://github.com/oscarbc96/parla/issues/108)) ([6e18a51](https://github.com/oscarbc96/parla/commit/6e18a51f76b7b96d903628a5681e964e44a32456))
* **parla:** lay out the macOS installer window, show a paused dock badge and render every app icon size ([#36](https://github.com/oscarbc96/parla/issues/36)) ([f0d23f1](https://github.com/oscarbc96/parla/commit/f0d23f1e632d22bf83a55a640f227acf9ef5de88))
* **parla:** let Remove all local data also clear settings, export first and quit ([#107](https://github.com/oscarbc96/parla/issues/107)) ([86b5b01](https://github.com/oscarbc96/parla/commit/86b5b014be2e776fb4bfa37518014b7f1f1e4770))
* **parla:** list recently opened threads and files in the quick switcher ([#106](https://github.com/oscarbc96/parla/issues/106)) ([c5f807d](https://github.com/oscarbc96/parla/commit/c5f807d36d5389aab98edf848a73ae89b159e131))
* **parla:** list the newest MCP tool calls on the Settings MCP page ([#86](https://github.com/oscarbc96/parla/issues/86)) ([bc32c61](https://github.com/oscarbc96/parla/commit/bc32c61247100e99f09ee306d26192544c3ca22d))
* **parla:** open GitHub file previews in the code viewer and show more link previews ([#105](https://github.com/oscarbc96/parla/issues/105)) ([819cae7](https://github.com/oscarbc96/parla/commit/819cae72b2e23787f0d3e467a450a86b6ff99c2f))
* **parla:** open the command palette by typing &gt; in the quick switcher ([#92](https://github.com/oscarbc96/parla/issues/92)) ([d1291aa](https://github.com/oscarbc96/parla/commit/d1291aa851fb473989191cb33f82e4e554ad6a13))
* **parla:** pause notifications for a custom number of minutes ([#93](https://github.com/oscarbc96/parla/issues/93)) ([026d59e](https://github.com/oscarbc96/parla/commit/026d59ebbb4d048d047a9278668e1eaf96697cc1))
* **parla:** show a crash report dialog at the launch after a crash ([#65](https://github.com/oscarbc96/parla/issues/65)) ([1b12000](https://github.com/oscarbc96/parla/commit/1b12000a2add0b39c3ad1333726441e2607bd6ce))
* **parla:** show a huddle tile on the workspace rail during a call ([#99](https://github.com/oscarbc96/parla/issues/99)) ([3bb80fa](https://github.com/oscarbc96/parla/commit/3bb80fab68bc3a90e116d083e424c79efe5a715c))
* **parla:** show an "Update ready" card when an update is installed ([#66](https://github.com/oscarbc96/parla/issues/66)) ([aab16c5](https://github.com/oscarbc96/parla/commit/aab16c51578b00e5307b76ececcd7cd82747276d))
* **parla:** show uploaded videos as a compact row with Play inline ([#88](https://github.com/oscarbc96/parla/issues/88)) ([7de8806](https://github.com/oscarbc96/parla/commit/7de8806e8a294972b7295a378be3be2e2d59f5a1))
* **parla:** show why a plugin stopped and when it is refused a permission ([#98](https://github.com/oscarbc96/parla/issues/98)) ([bd293f0](https://github.com/oscarbc96/parla/commit/bd293f026566ca49f383717445a28a01be4b4260))
* **parla:** title the unreadable-cache banner and add Details ([#70](https://github.com/oscarbc96/parla/issues/70)) ([18bf2e8](https://github.com/oscarbc96/parla/commit/18bf2e8826c1592c2861f16cb83399c834bb209c))
* **parla:** welcome with "You're all set" before a conversation is open ([#75](https://github.com/oscarbc96/parla/issues/75)) ([9172b8e](https://github.com/oscarbc96/parla/commit/9172b8e71414f75eb3afed1f8e7df6c4ec342053))
* **plugins:** preview GitHub links with your local gh, and reply or review from the PR panel ([#46](https://github.com/oscarbc96/parla/issues/46)) ([09234fc](https://github.com/oscarbc96/parla/commit/09234fc8a304483bf894414b352bcb328f08c34e))


### Fixes

* **calls:** send the leave when it arrives during a signalling write ([#45](https://github.com/oscarbc96/parla/issues/45)) ([4a310cf](https://github.com/oscarbc96/parla/commit/4a310cfef17e33b5a820ef7d71c7ac657d95a854))
* **components:** draw sidebar and titlebar icons, avatars and key caps as designed ([#14](https://github.com/oscarbc96/parla/issues/14)) ([6181427](https://github.com/oscarbc96/parla/commit/61814274d0679f9da1a4196bb99edd70cf1b7147))
* **components:** draw the snippet dialog's language list above the dialog ([#71](https://github.com/oscarbc96/parla/issues/71)) ([be4f066](https://github.com/oscarbc96/parla/commit/be4f0661f11972d696f33f32595af7220cd9872f))
* **components:** float the incoming ring over the main pane, give confirmations an icon tile and tint plugin commands in the slash menu ([#51](https://github.com/oscarbc96/parla/issues/51)) ([15aa496](https://github.com/oscarbc96/parla/commit/15aa4963e99a4a2bae1a75143d497c7f12d17f0d))
* **components:** give popovers the design's shadow, caps headers and key caps, and dim the window behind dialogs ([#22](https://github.com/oscarbc96/parla/issues/22)) ([8dc0c11](https://github.com/oscarbc96/parla/commit/8dc0c1142d74c4681b3080a4ba6b1f5c69cea900))
* **components:** give search filter buttons, avatars and a richer context pane, and turn Unreads and Mentions into a tabbed Activity view ([#34](https://github.com/oscarbc96/parla/issues/34)) ([0ca355a](https://github.com/oscarbc96/parla/commit/0ca355ab66f2c7bc7cd81ac7926057e90e6d78f9))
* **components:** give the call bar icon controls, a title tile, the elapsed time and overlapping avatars, and a control row in the call window ([#43](https://github.com/oscarbc96/parla/issues/43)) ([354037d](https://github.com/oscarbc96/parla/commit/354037d6d945eed71247c1496c503bbec0de737a))
* **components:** group the quick switcher and show people in mention completion ([#24](https://github.com/oscarbc96/parla/issues/24)) ([0985a79](https://github.com/oscarbc96/parla/commit/0985a7956dec9fa51666946c274d05c3bd9b5ce4))
* **components:** keep whole words in the shortcuts sheet's labels ([#78](https://github.com/oscarbc96/parla/issues/78)) ([1c1f3a2](https://github.com/oscarbc96/parla/commit/1c1f3a29038adac8d2fc2c90b5eb6dcbf9baa7e5))
* **components:** mark the message being edited in the timeline ([#62](https://github.com/oscarbc96/parla/issues/62)) ([b849ad8](https://github.com/oscarbc96/parla/commit/b849ad87155f6b4dc324d0f96327f0f237a177ae))
* **components:** match the channel view's header, composer, code, attachments and reactions to the design ([#27](https://github.com/oscarbc96/parla/issues/27)) ([c6da1f5](https://github.com/oscarbc96/parla/commit/c6da1f59943b6514a6a64a0c805812303d36bf0a))
* **components:** match the composer's tools row, split Send button and send-later picker to the design ([#21](https://github.com/oscarbc96/parla/issues/21)) ([b52a117](https://github.com/oscarbc96/parla/commit/b52a1178c149fe2598c077d368186ad90c895465))
* **components:** match the emoji picker, upload chips, slash menu, clip player, media viewer and code viewer to the design ([#38](https://github.com/oscarbc96/parla/issues/38)) ([34ac7d1](https://github.com/oscarbc96/parla/commit/34ac7d1f21739c2ec6f008eecd86b2ee58ffb69a))
* **components:** match the incoming-call banner, huddle card, header huddle controls and About window to the design ([#32](https://github.com/oscarbc96/parla/issues/32)) ([3b09ffc](https://github.com/oscarbc96/parla/commit/3b09ffc27e3ab22934ef2c666c5a81bd7e902d9e))
* **components:** match the profile and status dialog, channel details, create and browse channels, notification menu and sidebar organise to the design ([#41](https://github.com/oscarbc96/parla/issues/41)) ([92d5808](https://github.com/oscarbc96/parla/commit/92d5808662580c688ec69cfeb0877771a4ef2b2d))
* **components:** match the sign-in, manual entry, first sync and tour screens to the design ([#29](https://github.com/oscarbc96/parla/issues/29)) ([ffc31e1](https://github.com/oscarbc96/parla/commit/ffc31e1f23084e997abd932362338081c64cc550))
* **components:** match the thread panel, pop-out thread, message states, DMs, app messages and code snippets to the design ([#31](https://github.com/oscarbc96/parla/issues/31)) ([9532639](https://github.com/oscarbc96/parla/commit/953263964d3d8d669475a2d0e43a3bd9e767ac2a))
* **components:** match the timeline to the design: ground, mention chips, thread summary and APP tag ([#16](https://github.com/oscarbc96/parla/issues/16)) ([747953a](https://github.com/oscarbc96/parla/commit/747953aa72882521576a8f0ddbfc2a90b6e77808))
* **components:** match the welcome, provider picker and workspace picker screens to the design ([#28](https://github.com/oscarbc96/parla/issues/28)) ([099d657](https://github.com/oscarbc96/parla/commit/099d6574797327232b23e738413eb0d2b70e0c0b))
* **components:** open a conversation menu's notification levels in a submenu beside it ([#56](https://github.com/oscarbc96/parla/issues/56)) ([8115987](https://github.com/oscarbc96/parla/commit/8115987ce8221983aec6869dcefd8fb6b3724a69))
* **components:** put Add people beside the member search and group members by presence ([#52](https://github.com/oscarbc96/parla/issues/52)) ([11163e2](https://github.com/oscarbc96/parla/commit/11163e2e6815868e246e1236bf841e8bf7d6bfd1))
* **components:** restyle Clear cache, Mark all read, pin Unpin, the switcher's Enter key and the expired-session and store banners ([#50](https://github.com/oscarbc96/parla/issues/50)) ([e87e8f1](https://github.com/oscarbc96/parla/commit/e87e8f1bd39687d2f41f613e13ecb9377998e493))
* **components:** restyle the Reminders and Scheduled views and their inline editors to match the design ([#35](https://github.com/oscarbc96/parla/issues/35)) ([be11574](https://github.com/oscarbc96/parla/commit/be11574eff52ffb10b29ca238ec07fedfbbfe7a3))
* **components:** scroll the timeline down to a message you send ([#47](https://github.com/oscarbc96/parla/issues/47)) ([0ae8468](https://github.com/oscarbc96/parla/commit/0ae84688bb438066c87eb54dce9d797041265b2f))
* **components:** show the author's avatar on pinned messages and keep bookmarks on one line ([#57](https://github.com/oscarbc96/parla/issues/57)) ([fc46753](https://github.com/oscarbc96/parla/commit/fc46753286f5c052c2f7fc57dacec8dccb9199ae))
* **components:** show the message hover toolbar and an icon actions menu with shortcuts ([#20](https://github.com/oscarbc96/parla/issues/20)) ([377a242](https://github.com/oscarbc96/parla/commit/377a242baf3931c188f59218236e749465a09d57))
* **components:** stack the members' avatars and say how many people are in an empty group conversation ([#53](https://github.com/oscarbc96/parla/issues/53)) ([d09cb9f](https://github.com/oscarbc96/parla/commit/d09cb9fc72cc4373bd1e9e3ee573ce0bc9333bbf))
* **components:** upload picked GIFs by default and play GIF files in messages and the viewer ([#48](https://github.com/oscarbc96/parla/issues/48)) ([c08bd6a](https://github.com/oscarbc96/parla/commit/c08bd6a0581b7e5bb657765de3b6e606a42d18dc))
* **components:** use a danger button for destructive confirmations and fix the dark accent swatch and long-string settings rows ([#23](https://github.com/oscarbc96/parla/issues/23)) ([1b38d45](https://github.com/oscarbc96/parla/commit/1b38d451d2a02391725c6c77749b28d3a4b9b07d))
* **parla:** add settings search, page icons, a live preview, typography and theme import, and restyle the keymap page ([#33](https://github.com/oscarbc96/parla/issues/33)) ([e041567](https://github.com/oscarbc96/parla/commit/e041567e05de2f1b161a77d0a597d4f72ef3b5aa))
* **parla:** keep Browse channels inside a small window ([#73](https://github.com/oscarbc96/parla/issues/73)) ([ec51185](https://github.com/oscarbc96/parla/commit/ec511856d54117a05b3ac1e378ccc7f241b2a173))
* **parla:** keep the timeline's one-key shortcuts out of its text fields ([#77](https://github.com/oscarbc96/parla/issues/77)) ([ad7c005](https://github.com/oscarbc96/parla/commit/ad7c005e5b5163fbd5309a7d4796e7fce5ca03aa))
* **parla:** list what is removed when removing a workspace or all local data ([#59](https://github.com/oscarbc96/parla/issues/59)) ([6d6b389](https://github.com/oscarbc96/parla/commit/6d6b389bc10d803cf41fac3ec17595fcb77a3c58))
* **parla:** load pop-out window images through their own workspace ([#109](https://github.com/oscarbc96/parla/issues/109)) ([dbbf4bf](https://github.com/oscarbc96/parla/commit/dbbf4bfb95795b33c6d35595b1b00602207d9ba2))
* **parla:** mark a typed slash command as a token in the composer ([#90](https://github.com/oscarbc96/parla/issues/90)) ([8093ea5](https://github.com/oscarbc96/parla/commit/8093ea570ff1aa0638ee8fb81ea146e21e7de80f))
* **parla:** match the Notifications, Workspaces, Calls, Advanced and MCP settings pages to the design ([#30](https://github.com/oscarbc96/parla/issues/30)) ([ead529e](https://github.com/oscarbc96/parla/commit/ead529e7ca5796469c35cb4c8ae82aeed3d198aa))
* **parla:** put the New section field under the last sidebar section ([#91](https://github.com/oscarbc96/parla/issues/91)) ([df6bef4](https://github.com/oscarbc96/parla/commit/df6bef4cd8c2be420dfabeaf1c62697fcc2d9f5f))
* **parla:** restyle the tray menu, toasts and loading states, add screen-reader roles to messages and cycle regions with F6 ([#37](https://github.com/oscarbc96/parla/issues/37)) ([1be8a5e](https://github.com/oscarbc96/parla/commit/1be8a5e756fd85a6ac435fe29be9adc44b32c328))
* **parla:** restyle the update, offline and store banners and add an empty-channel intro ([#25](https://github.com/oscarbc96/parla/issues/25)) ([0b8aac9](https://github.com/oscarbc96/parla/commit/0b8aac9d2999d53f741a6854f394fe8c0606004a))
* **parla:** say plugins are sandboxed on the Settings Plugins page ([#97](https://github.com/oscarbc96/parla/issues/97)) ([7ed4b7a](https://github.com/oscarbc96/parla/commit/7ed4b7ac9a529257fcb8aa9dafe0c88117ed47ef))
* **parla:** show four GIFs per row in the GIF picker ([#94](https://github.com/oscarbc96/parla/issues/94)) ([74505b4](https://github.com/oscarbc96/parla/commit/74505b4483c6873194ba6d5ec33b57dcb8336e36))
* **parla:** show the offline notice as a strip above the composer with the number of queued messages ([#55](https://github.com/oscarbc96/parla/issues/55)) ([0123c54](https://github.com/oscarbc96/parla/commit/0123c54496155fc67cef59ab605a4de42512d10a))
* **parla:** show the Scheduled panel's full title, tabs on their own row ([#87](https://github.com/oscarbc96/parla/issues/87)) ([3b5e21f](https://github.com/oscarbc96/parla/commit/3b5e21f7d5b5449af0f99f2ef1b3166b0fb20f1a))
* **parla:** state the GIF rating and send mode under the GIF grid ([#95](https://github.com/oscarbc96/parla/issues/95)) ([2e0c0ab](https://github.com/oscarbc96/parla/commit/2e0c0ab21469e11662ad9d90c4b838222a439b0d))
* standard editing keys in text fields and macOS notification permission at launch ([#12](https://github.com/oscarbc96/parla/issues/12)) ([f83fbc7](https://github.com/oscarbc96/parla/commit/f83fbc7bfd7de65de367e2021394fac4234c5da6))
* **themes:** ship Inter so text renders in the design's font and weights ([#10](https://github.com/oscarbc96/parla/issues/10)) ([4193f3c](https://github.com/oscarbc96/parla/commit/4193f3c8031b458541b88ab32bc03d09b20611c8))

## 0.0.1 (2026-11-28)


### Features

* initial public release ([66ab2ac](https://github.com/oscarbc96/parla/commit/66ab2ac79d32329a67efc6a3072f967bd78bb761))


### Fixes

* build and test on Linux ([#4](https://github.com/oscarbc96/parla/issues/4)) ([91bd0b8](https://github.com/oscarbc96/parla/commit/91bd0b87a014e65fe01fcec9efbc1e9e64a98282))
