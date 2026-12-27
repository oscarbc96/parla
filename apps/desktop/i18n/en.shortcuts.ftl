## Keyboard shortcuts (the sheet and the Settings Keymap page)
shortcuts-area-navigation = Navigation
shortcuts-area-messages = Messages
shortcuts-area-composer = Composer
shortcuts-area-calls = Calls
shortcuts-area-app = App and windows
shortcuts-workspace-range = Switch to workspace 1–9
shortcuts-area-text = Text editing
settings-keymap-subtitle-before = Every action has a shortcut you can change. Your bindings live in{" "}
settings-keymap-subtitle-after = {" "}and layer over the defaults.
settings-keymap-open-file = Open keymap.json
settings-keymap-search = Search by action or keys
settings-keymap-search-by-keys = Search by keys
settings-keymap-count = { $shown } of { $total } actions
settings-keymap-filter-all = All
settings-keymap-filter-changed = Changed
settings-keymap-filter-conflicts = Conflicts · { $count }
settings-keymap-needs-modifier = Add a modifier such as Cmd, Ctrl or Alt: a plain key here would fire while you type.
settings-keymap-shadow = Also bound to { $action }. While { $context } has focus, its binding wins.
settings-keymap-col-action = Action
settings-keymap-col-shortcut = Shortcut
settings-keymap-col-context = Context
settings-keymap-col-source = Source
settings-keymap-context-any = Anywhere
settings-keymap-context-composer = Composer
settings-keymap-context-composer-send = Composer (send shortcut)
settings-keymap-context-message = Message (focused)
settings-keymap-context-sidebar = Sidebar
settings-keymap-context-workspace = Workspace
settings-keymap-context-text-input = Text input
settings-keymap-context-picker = Picker
settings-keymap-context-confirm-write = Confirm write
settings-keymap-source-default = Default
settings-keymap-source-user = You
settings-keymap-source-editing = Editing
settings-keymap-unbound = Not set
settings-keymap-edit-label = Change the shortcut of { $action }
settings-keymap-press-keys = Press keys…
settings-keymap-save = Save
settings-keymap-cancel = Cancel
settings-keymap-reset = Reset
settings-keymap-conflict = Also bound to { $action } here. Saving replaces it.
settings-keymap-footer = Enter saves, Esc cancels; Tab cannot be recorded. A second key makes a sequence such as Cmd-K Cmd-S. Contexts nest: Composer bindings win over global ones while you type.
settings-keymap-error-not-array = keymap.json is not a JSON array, so nothing was saved. Fix the file or delete it.

settings-logs-title = Logs and diagnostics
settings-logs-desc = Tokens, cookies and message text are kept out of the log and the export.
settings-log-level = Log level
settings-log-level-help = How much Parla writes to its log. It applies at once.
settings-log-error = Error
settings-log-info = Info
settings-log-debug = Debug
settings-open-logs = Open logs folder
settings-open-logs-label = Logs
settings-open-logs-help = Shows parla.log in your file manager.
settings-export-diagnostics = Export…
settings-export-label = Redacted diagnostics for a bug report
settings-export-help = Saves a text file with the version, settings, recent log lines, counters and the newest crash report, and shows it. Read it before you share it.
settings-error-export = Could not export diagnostics: { $reason }
lock-title = Parla is locked
lock-detail = Parla closed the encrypted store after a while without use. Unlock to open it again with the key from your keychain.
lock-unlock = Unlock
lock-error = Could not read the encrypted store key from the keychain. Try Unlock again.

code-viewer-meta = { $sender } in { $place } · { $time }
code-viewer-meta-direct = { $sender } · { $time }
code-viewer-jump = Jump to message
code-viewer-view = View
code-viewer-view-preview = Preview
code-viewer-view-code = Code
code-viewer-preview-limits = Scripts and web content are off.
code-viewer-remote = Load remote content
code-viewer-remote-warning = If you load it, the sender can see your IP address and that you opened this file.
code-viewer-remote-load = Load
code-viewer-remote-cancel = Cancel
code-viewer-remote-on = Scripts are off. Remote images, styles and fonts are on.
code-viewer-preview-failed = This page could not be shown. Showing its code.
code-viewer-preview-unavailable = HTML preview needs macOS 15.4 or later. Showing the code.
code-viewer-wrap = Wrap
code-viewer-line-numbers = Line numbers
code-viewer-copy = Copy
code-viewer-download = Download
code-viewer-open-in-editor = Open in editor
code-viewer-open-in-editor-tip = Opens a copy in your editor. Changes there are not saved back to the conversation.
code-viewer-open-in-editor-failed = Could not open the file in an editor.
code-viewer-open-in-editor-failed-command = Could not run composer.external_editor.
code-viewer-encoding = UTF-8
code-viewer-eol-lf = LF
code-viewer-eol-crlf = CRLF
code-viewer-indent-spaces = Spaces: { $count }
code-viewer-indent-tabs = Tabs
code-viewer-find-placeholder = Find in file
code-viewer-find-count = { $index } of { $count }
code-viewer-find-count-capped = { $index } of { $count }+
code-viewer-find-none = No results
code-viewer-find-count-label = Match { $index } of { $count }
code-viewer-find-count-label-capped = Match { $index } of more than { $count }
code-viewer-region =
    { $count ->
        [one] Code, 1 line
       *[other] Code, { $count } lines
    }
code-viewer-find-prev = Previous match
code-viewer-find-next = Next match
code-viewer-find-close = Close find
code-viewer-loading = Loading the whole file
code-viewer-failed = The whole file could not be loaded; showing the preview.
code-viewer-failed-empty = This file could not be loaded. Download it instead.
code-viewer-too-large = This file is too large to show here. Download it instead.
code-viewer-not-text = This file is not text. Download it instead.
code-viewer-lines =
    { $count ->
        [one] 1 line
       *[other] { $count } lines
    }

# Plugins page
settings-gif-title = Plugins
settings-gif-subtitle = Sandboxed WebAssembly plugins for GIF search and link previews. Each one gets only the permissions listed on its card.
settings-plugins-auto-update = Update plugins automatically
settings-plugins-auto-update-help = Installs a newer version of an official plugin when Parla starts, if it asks for no new permissions.
settings-open-plugins-folder = Open plugins folder
settings-gif-providers-title = GIF search
settings-gif-providers-desc = Nothing leaves your computer until you add a key and turn a provider on. Keys are kept in your system keychain, never in settings.json.
settings-gif-no-providers = No GIF provider is included in this build.
settings-gif-enabled = Use this provider
settings-gif-key = API key
settings-gif-key-saved = Key saved
settings-gif-key-help = Stored in your system keychain, never in settings.json.
settings-gif-key-placeholder = Paste your API key
settings-gif-save = Save
settings-gif-remove = Remove
settings-gif-get-key = Get an API key
settings-gif-hosts = Talks to { $hosts }
settings-gif-send-title = Sending
settings-gif-send-desc = How a picked GIF goes into the conversation.
settings-gif-rating = Highest rating
settings-gif-rating-help = Providers that filter by rating hide anything above this.
settings-gif-send-as = Send GIFs as
settings-gif-send-help = Uploading fetches the GIF and sends it as a file; a link sends only the address.
settings-gif-order-title = Tab order
settings-gif-order-desc = The GIF picker shows its tabs in this order.
settings-gif-order-up = Move { $title } up
settings-gif-order-down = Move { $title } down
settings-gif-folder = My GIFs folder
settings-gif-folder-help = The My GIFs tab lists the newest GIFs in this folder each time it opens.
settings-gif-folder-none = No folder chosen
settings-gif-folder-choose = Choose…
settings-gif-folder-clear = Clear
settings-gif-version = v{ $version }
settings-gif-update = Update to { $version }
settings-plugin-channel = Channel
settings-plugin-channel-stable = Stable
settings-plugin-channel-beta = Beta
settings-plugin-version = Version
settings-plugin-version-marked = { $version } ({ $marks })
settings-plugin-mark-latest = latest
settings-plugin-mark-beta = beta
settings-plugin-mark-installed = installed
settings-plugin-version-offline = Other versions are not available offline.
settings-plugin-unpin = Unpin
settings-plugin-unpin-label = Unpin { $title } from version { $version }
settings-plugin-save-failed = Could not save the setting
plugin-browser-channel-stable = Stable channel
plugin-browser-channel-beta = Beta channel
plugin-browser-version-line = Version { $version } · { $channel }
plugin-browser-version-line-pinned = Version { $version } (pinned) · { $channel }
settings-gif-send-link = Link
settings-gif-send-upload = Upload
settings-gif-key-failed = Could not save the key. Try again.
settings-gif-unavailable = GIF search is not available in this build.
settings-gif-install = Install
settings-gif-uninstall = Uninstall
settings-gif-install-first = Install { $title } to add a key.
settings-gif-install-failed = Could not install the plugin. Try again; the log has the details.
settings-gif-uninstall-failed = Could not uninstall the plugin. Try again.

# Link previews (the Plugins page)
settings-plugin-renderer-heading = Link previews
settings-plugin-renderer-desc = Plugins that add previews under messages. Some connect to online services; each lists its access when you install it.
settings-plugin-enabled = Enable this plugin
settings-plugin-install = Install
settings-plugin-uninstall = Uninstall
settings-plugin-install-failed = Could not install the plugin. Try again; the log has the details.
settings-plugin-uninstall-failed = Could not uninstall the plugin. Try again.
settings-plugins-browse = Browse plugins
settings-plugins-install-file = Install from file…
settings-plugins-local-heading = Installed from files
settings-plugins-local-desc = Plugins you installed from a .parlaclientplugin file. They are not checksum verified and never update on their own.
settings-plugins-local-source = Local file
settings-plugins-local-version = v{ $version }
settings-plugins-file-not-package = That file is not a Parla plugin package (.parlaclientplugin).
settings-plugins-file-too-large = That plugin package is over the size limit.
settings-plugins-file-invalid = That plugin package is damaged or not valid.
settings-plugins-file-official = That package uses the id of an official plugin. Install official plugins from Browse plugins.
settings-plugins-file-installed = A plugin with that id is already installed. Uninstall it first.
settings-plugins-file-runs-programs = That plugin asks to run programs on your computer, which only official plugins may do.
settings-plugins-file-newer-app = That plugin needs a newer version of Parla.
settings-plugins-file-failed = Could not install the plugin from that file. Try again.
plugin-browser-back = Back to Plugins
plugin-browser-title = Plugins
plugin-browser-tab-discover = Discover
plugin-browser-tab-installed = Installed
plugin-browser-tab-updates = Updates
plugin-browser-categories = Categories
plugin-browser-category-media = GIF search
plugin-browser-category-renderer = Link previews
plugin-browser-source = Official catalog from this release · built from source with checksums
plugin-browser-search = Search plugins
plugin-browser-official = Official
plugin-browser-byline = { $author } · Official
plugin-browser-install = Install
plugin-browser-installed = Installed
plugin-browser-update = Update to { $version }
plugin-browser-unavailable = Not in this build
plugin-browser-program-missing = { $program } was not found. Install it, or set its path on the Plugins page.
plugin-browser-install-failed = Could not install the plugin. Try again; the log has the details.
plugin-browser-loading = Loading plugins
plugin-install-working = Installing
settings-plugin-install-program-missing = { $program } was not found. Install it, or set its path below.
plugin-install-error-not-in-build = This plugin is not available in this build of Parla.
plugin-install-error-index-unavailable = Could not load the list of official plugins from GitHub. Check your connection and try again.
plugin-install-error-index-expired = The plugin list is out of date, so Parla can't install or update plugins. Check your connection and your device's date and time, then try again later.
plugin-install-error-offline = Could not reach GitHub to download the plugin. Check your connection and try again.
plugin-install-error-not-published = The plugin package for this version of Parla was not found on GitHub.
plugin-install-error-download = The plugin download failed. Try again later.
plugin-install-error-verification = The downloaded plugin did not pass verification, so it was not installed.
plugin-install-error-newer-app = This plugin needs a newer version of Parla.
plugin-install-error-grant-changed = The plugin's permissions or the location of its program changed before Install. Try again.
plugin-install-error-blocked = This plugin is blocked and cannot be installed.
plugin-install-error-version-unavailable = That version is not available.
plugin-install-error-already-installed = This plugin is already installed.
plugin-browser-empty-title = No matching plugins
plugin-browser-empty-hint = Try another word or category.
plugin-browser-updates-empty-title = Everything is up to date
plugin-browser-updates-empty-hint = Your installed plugins match the versions of this release.
plugin-browser-installed-empty-title = No plugins installed
plugin-browser-installed-empty-hint = Install one from Discover.
plugin-browser-chip-network = { $count ->
    [one] network · 1 host
   *[other] network · { $count } hosts
}
plugin-browser-chip-network-wildcard = { $count ->
    [one] network · any site under 1 domain
   *[other] network · any site under { $count } domains
}
plugin-browser-chip-reads = { $count ->
    [one] reads · 1 area
   *[other] reads · { $count } areas
}
plugin-browser-chip-writes = { $count ->
    [one] writes · 1 area
   *[other] writes · { $count } areas
}
plugin-browser-chip-exec = exec · { $program }
plugin-browser-chip-panel = panel
plugin-browser-chip-windows = windows
plugin-browser-chip-storage = storage
plugin-browser-chip-notifications = notifications
plugin-browser-chip-clipboard = clipboard
settings-plugin-no-package = Not available in this build
settings-plugin-path-regrant-failed = Saved, but the plugin could not use that path.
plugin-toast = { $name }: { $text }
plugin-stopped-title = { $name } stopped
plugin-stopped-memory = It used more than its { $mb } MB memory limit. Parla kept running.
plugin-stopped-deadline = It took too long to answer. Parla kept running.
plugin-stopped-crashed = It crashed. Parla kept running.
plugin-stopped-view-log = View log
plugin-stopped-disable = Disable
plugin-stopped-restart = Restart
plugin-denied = { $name } tried to use { $capability }: { $detail } (not allowed)
plugin-denied-bare = { $name } tried to use { $capability } (not allowed)
plugin-denied-review = Review
plugin-pin-dropped = { $name } { $pinned } is no longer available; installed { $installed }.
plugin-auto-updated = { $name } updated to { $version }.
plugin-update-needs-consent = { $name } { $version } asks for new permissions.
plugin-blocked = { $name } was turned off. Reason: { $reason }
plugin-blocked-no-reason = { $name } was turned off because it is no longer considered safe.
plugin-blocked-malicious = { $name } was turned off because it was flagged as malicious.
plugin-blocked-learn-more = Learn more
plugin-blocked-card-title = { $name } was turned off
plugin-blocked-card-no-reason = It is no longer considered safe.
plugin-blocked-card-malicious = Flagged as malicious.
plugin-blocked-card-advisory = Learn more
plugin-blocked-card-advisory-label = Learn more about why { $name } was turned off
plugin-window-title = { $title } - { $plugin }

# Plugin install dialog: one row per capability (client_plugin_host card rows)
plugin-cap-workspace-read = See the workspace's name and your account
plugin-cap-conversations-read = See your channels and conversations
plugin-cap-messages-read = Read messages in conversations you open
plugin-cap-history-read = Read channel history
plugin-cap-dms-read = Read your direct messages
plugin-cap-people-read = See people's names and profiles
plugin-cap-search-read = Search messages
plugin-cap-files-read = Read shared files
plugin-cap-reminders-read = Read your reminders
plugin-cap-scheduled-read = Read your scheduled messages
plugin-cap-saved-read = Read your saved items
plugin-cap-pins-read = Read pinned messages
plugin-cap-status-read = See your status
plugin-cap-messages-write = Send messages as you
plugin-cap-messages-edit = Edit and delete your messages
plugin-cap-reactions-write = Add and remove reactions
plugin-cap-reminders-write = Create and complete reminders
plugin-cap-scheduled-write = Schedule messages
plugin-cap-files-write = Upload files
plugin-cap-status-write = Change your status
plugin-cap-saved-write = Save and unsave items
plugin-cap-pins-write = Pin and unpin messages
plugin-cap-read-state-write = Mark conversations as read
plugin-cap-writes-detail = Writes act as you. Parla asks before the first write.
plugin-cap-network = { $count ->
    [one] Connect to one host
   *[other] Connect to { $count } hosts
}
plugin-cap-network-wildcard = { $count ->
    [one] Connect to any site under { $name }
   *[other] Connect to any site under { $count } domains
}
plugin-cap-web = { $count ->
    [one] Show web pages from one site in its own panel or window
   *[other] Show web pages from { $count } sites in its own panel or window
}
plugin-cap-storage = Keep its own storage
plugin-cap-windows = Open its own window
plugin-cap-panel = Show a side panel
plugin-cap-notifications = Show notifications
plugin-cap-clipboard-write = Copy text to your clipboard
plugin-cap-exec = Run { $program } on this computer
plugin-cap-exec-detail = Only the commands listed in plugin.toml.
plugin-cap-composer-check = Read your draft before it is sent
plugin-cap-notification-filter = Read every notification
plugin-cap-renderer = { $count ->
    [one] Preview links of one kind
   *[other] Preview links of { $count } kinds
}
plugin-cap-hooks = React to events in Parla
plugin-cap-adds-commands = Add commands
plugin-cap-adds-slash-commands = Add slash commands
plugin-cap-adds-message-actions = Add message actions
plugin-cap-adds-media-providers = Add a GIF search to the media picker
plugin-cap-adds-mcp-tools = Add tools for MCP clients
plugin-cap-can-send-what-it-reads = Can send what it reads to these places
plugin-cap-memory = Use up to { $mb } MB of memory
