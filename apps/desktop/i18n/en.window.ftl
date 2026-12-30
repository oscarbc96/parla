## Window
shell-no-accounts = No accounts yet. Sign in to get started.
shell-connecting = Connecting...
shell-still-connecting = Still connecting...
shell-retry = Retry
shell-start-failed = Could not start the workspace.
shell-load-failed = Could not load the workspace: { $reason }
shell-unknown-provider = This account belongs to an unknown provider ({ $provider }).
shell-unknown-sign-in-option = This sign-in option is not available.
shell-remove-title = Remove { $name } from Parla?
shell-remove-detail = This signs you out of this workspace on this device only. Nothing is deleted on the server.
shell-remove-confirm = Remove workspace
shell-open-in-new-window = Open in new window
shell-remove-item-messages = Its cached messages and files
shell-remove-item-drafts = Its drafts and queued messages that were not sent
shell-remove-item-drafts-counted = { $drafts ->
        [one] 1 draft
       *[other] { $drafts } drafts
    }, { $scheduled ->
        [one] 1 scheduled message
       *[other] { $scheduled } scheduled messages
    } kept on this device, and queued messages that were not sent
shell-remove-item-sign-in = Its saved sign-in
shell-set-status = Set a status...
shell-set-away = Set yourself as away
shell-set-active = Set yourself as active
shell-delete-all-title = Remove all local data?
shell-delete-all-detail = Use this before uninstalling, or to start over.
shell-delete-all-confirm = Remove and quit
shell-delete-all-export = Export settings first
shell-delete-all-export-pick = Export
shell-delete-all-exported = Settings exported to { $path }
shell-delete-all-export-failed = The settings could not be exported: { $reason }
shell-delete-all-item-workspaces = { $count ->
        [one] 1 workspace and its encrypted store
       *[other] { $count } workspaces and their encrypted stores
    }
shell-delete-all-item-credentials = Credentials and store keys
shell-delete-all-item-ai-index = AI search index
shell-delete-all-item-plugins = Plugins and their storage
shell-delete-all-item-settings = Settings, keymap and your themes
shell-delete-message-title = Delete message?
shell-delete-message-body = This removes it for everyone in { $channel }. It can't be undone.
shell-delete-message-body-conversation = This removes it for everyone in this conversation. It can't be undone.
shell-delete-message-confirm = Delete
shell-removal-failed = Could not finish removing the data: { $reason }
menu-view-details = View details
menu-view-channel-details = View channel details
menu-star = Star
menu-move-to = Move to
menu-move-to-channels = Channels
menu-move-to-direct-messages = Direct messages
menu-sidebar-settings = Sidebar settings…
menu-organise-sidebar = Organise sidebar
menu-unstar = Unstar
menu-star-channel = Star channel
menu-unstar-channel = Unstar channel
menu-mark-read = Mark all as read
menu-collapse-previews = Collapse previews
menu-expand-previews = Expand previews
menu-copy-link = Copy link
menu-edit-channel = Edit channel…
menu-add-people = Add people…
menu-close-conversation = Close conversation
menu-leave-channel = Leave channel
menu-archive-channel = Archive channel
shell-pop-out = Open in new window
menu-open-split = Open in Split
shell-notify-settings = All notification settings…
shell-show-details = Show channel details
shell-hide-details = Hide channel details
shell-pop-out-title = { $conversation } · { $workspace }
thread-back = Back to main window
thread-more = More
thread-close-window = Close thread
thread-move-back = Move to main window

## Banners
expiry-message = Your { $workspace } session expired.
expiry-detail = You can still read cached messages.
expiry-sign-in-again = Sign in again
expiring-message = Your { $workspace } session ends soon.
expiring-detail = Sign in again now to avoid losing your place.
offline-retry-now = Retry now
store-banner-unreadable = The local cache for this workspace cannot be opened. Messages will load again from { $provider }. Queued messages and drafts saved on this device cannot be recovered.
store-banner-rebuild = Rebuild cache
store-banner-title = Running without the cache
store-banner-details = Details
store-banner-unavailable = The local cache for this workspace could not be opened just now. Nothing was deleted. Messages will load from { $provider } meanwhile. Choose Try again to open it again.
store-banner-retrying = Trying again…
store-banner-retry = Try again
store-full-message = Local store is nearly full
store-full-detail = The disk that holds it has { $free } free.
store-full-manage = Manage storage
store-notice-unencrypted = Full-disk encryption is off: image caches are stored unencrypted on this device.
mcp-notice-socket-unsafe = MCP: the folder { $path } is not private to your user, so MCP is not listening. Make it yours with mode 0700 and restart Parla.
mcp-notice-audit = MCP: the audit log cannot be opened. Run "Rebuild audit log" to start a new one.
mcp-notice-audit-unavailable = MCP: the audit log could not be opened just now. It was not changed. Restart Parla to try again.
warning-keymap = keymap: { $detail }
warning-keymap-bad-keystrokes = keymap: bad keystrokes { $keystrokes }
warning-keymap-bad-context = keymap: bad context "{ $context }" for { $keystrokes }, binding ignored
shell-photo-remove-title = Remove your profile photo?
shell-photo-remove-detail = Your initials are shown instead.
shell-photo-remove-confirm = Remove photo

## Split panes
pane-limit = Pane limit reached ({ $count })
pane-replaced = Pane limit reached: replaced the focused pane
pane-replaced-no-room = Not enough room to split: replaced the focused pane
pane-no-room = Not enough room to split
pane-empty-hint = Press { $keys } to open anything
pane-label = Pane { $index } of { $count }, { $name }
pane-name-workspace = { $name }, { $workspace }
pane-empty = empty pane
pane-screen = screen
pane-conversation = conversation
pane-thread = Thread in { $name }
pane-divider-label = Resize panes
