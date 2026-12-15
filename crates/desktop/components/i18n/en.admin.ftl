## Channel admin dialogs
channel-cancel = Cancel
confirm-type-name = Type { $name } to confirm
channel-close = Close
channel-field-name = Name
channel-field-topic = Topic
channel-field-purpose = Description
channel-name-empty = Give the channel a name.
channel-name-too-long = Names can be at most { $max } characters.
channel-name-characters = Use lowercase letters, numbers, hyphens and underscores.
channel-create-title = Create a channel
channel-create-subtitle = Channels are where a team talks about one topic.
channel-create-step-details = Details
channel-create-step-people = Add people
channel-create-purpose = Description (optional)
channel-create-next = Next
channel-create-next-hint = Next: add people or skip for now
channel-create-name-placeholder = e.g. plan-budget
channel-create-as = It will be created as #{ $name }.
channel-create-visibility = Visibility
channel-create-public = Public
channel-create-public-hint = Anyone in the workspace can find and join it.
channel-create-private = Private
channel-create-private-hint = Only people who are invited can see it.
channel-browse-title = Browse channels
channel-browse-placeholder = Search by channel name
channel-browse-create = Create channel
channel-browse-join = Join
channel-browse-joining = Joining…
channel-browse-open = Open
channel-browse-join-label = Join #{ $name }
channel-browse-open-label = Open #{ $name }
channel-browse-joined = Joined
channel-browse-archived = Archived
channel-browse-unarchive = Unarchive
channel-browse-unarchiving = Unarchiving…
channel-browse-unarchive-label = Unarchive #{ $name }
channel-browse-members = { $count ->
    [one] 1 member
   *[other] { $count } members
}
channel-browse-results = { $count ->
    [one] 1 result for “{ $query }”
   *[other] { $count } results for “{ $query }”
}
channel-browse-loading = Loading channels…
channel-browse-empty = No channels match that search.
channel-browse-more = Show more
channel-browse-filter-all = All channels
channel-browse-filter-joined = Joined
channel-browse-filter-not-joined = Not joined
channel-browse-filter-archived = Archived
channel-browse-sort = Sort
channel-browse-sort-label = Sort: { $sort }
channel-browse-sort-recommended = Recommended
channel-browse-sort-name = Name
channel-browse-sort-members = Most members
channel-browse-within-loaded = Filtered and sorted within loaded channels
channel-browse-filtered-empty = No loaded channels match this filter.
channel-edit-title = Edit channel
channel-edit-topic-placeholder = What is being talked about now
channel-edit-purpose-placeholder = What this channel is for
channel-edit-save = Save
channel-invite-placeholder = Search by name
channel-invite-none = Nobody to add matches that search.
channel-invite-submit = { $count ->
    [0] Add
    [one] Add 1 person
   *[other] Add { $count } people
}
## Sidebar settings and organise mode
sidebar-settings = Sidebar settings
sidebar-settings-unreads = Show Unreads section
sidebar-settings-sort = Sort
sidebar-settings-sort-alpha = A–Z
sidebar-settings-sort-recent = Recent
sidebar-settings-density = Density
sidebar-settings-density-compact = Compact
sidebar-settings-density-cozy = Cozy
sidebar-settings-organise = Organise sidebar
sidebar-done = Done
sidebar-organise-hint = Drag rows and sections by their handle.
sidebar-new-section-placeholder = New section name
sidebar-new-section-hint = enter
sidebar-section-menu-title = Section: { $name }
sidebar-section-rename = Rename
sidebar-section-move-up = Move up
sidebar-section-move-down = Move down
sidebar-section-delete = Delete section

# Spoken names of the key symbols drawn as icons (screen readers).
keycap-command = Command
keycap-shift = Shift
keycap-option = Option
keycap-control = Control
keycap-return = Return
keycap-backspace = Delete
keycap-tab = Tab
keycap-up = Up arrow
keycap-down = Down arrow
keycap-left = Left arrow
keycap-right = Right arrow
keycap-check = Selected

# Fallback for gpui-pre's missing aria_disabled: appended to a disabled
# control's name, or used alone as its description.
a11y-unavailable-suffix = , unavailable
a11y-unavailable = Unavailable

# Plugin views: the host's own strings around and inside a view a plugin
# describes (link preview cards under messages, the plugin panel).
plugin-tag-label = Plugin: { $name }
plugin-preview-loading = Loading preview
plugin-preview-failed = This preview is not available
plugin-preview-open-code = Open in code viewer
plugin-panel-permissions = Permissions
plugin-panel-refresh = Refresh
plugin-panel-footer = Rendered by Parla from the plugin's view tree
plugin-panel-slow = { $plugin } is slow to answer…
plugin-panel-cancel = Cancel
plugin-panel-failed = { $plugin } could not finish: { $error }
plugin-panel-failed-unknown = { $plugin } could not finish that.
plugin-panel-retry = Retry
plugin-view-button-busy = { $label }, working
plugin-view-loading = Loading
plugin-view-load-more = Load more
plugin-view-progress = Progress
plugin-view-picker-unsupported = Not supported yet
confirm-write-plugin-title-command = { $plugin } wants to run { $program }
confirm-write-subtitle-command = Nothing runs until you allow it.
confirm-write-label-command = Command
confirm-write-as-program = You, through { $program } on this computer
confirm-write-exact-text = Exact text
plugin-panel-pop-out = Pop out into a window
plugin-header-more = More actions
plugin-tree-filter-clear = Clear filter
plugin-pane-resize = Resize panel
welcome-all-set = You're all set
welcome-synced = { $workspace } is synced: { $channels ->
        [one] 1 channel
       *[other] { $channels } channels
    } and { $direct ->
        [one] 1 direct message.
       *[other] { $direct } direct messages.
    }
welcome-pick = Pick a conversation in the sidebar, or jump to one with the search field.

# Plugin install consent dialog (board PluginInstall)
plugin-install-title = Install { $name }
plugin-install-version = Version { $version }
plugin-install-version-by = Version { $version } · by { $authors }
plugin-install-official = Official
plugin-install-verified = Checksum verified
plugin-install-unverified = Unverified file
plugin-install-close = Close
plugin-install-heading = This plugin will be able to
plugin-install-no-code = No code runs: it adds themes or icons only.
plugin-install-risk-low = Low
plugin-install-risk-medium = Medium
plugin-install-risk-writes = Writes
plugin-install-sandbox-title = Never sees your session token.
plugin-install-sandbox = Calls go through Parla, which allows only what is listed above. Runs sandboxed with a { $mb } MB memory cap.
plugin-install-reuses-data = Its saved data from before is kept.
plugin-install-cancel = Cancel
plugin-install-confirm = Install
plugin-install-read-only = read-only
plugin-install-manifest-note = Capabilities are the plugin's own limit, enforced by the host on every call.
plugin-install-view-source = View source

## Clip recorder (composer)

clip-recorder-max = max { $time }
clip-recorder-level = Audio level
clip-recorder-audio = Audio
clip-recorder-camera = Camera
clip-recorder-screen = Screen
clip-recorder-kind = Record
clip-recorder-default-device = System microphone
clip-recorder-discard = Discard
clip-recorder-stop = Stop
clip-recorder-send = Send clip
clip-recorder-close = Close
clip-recorder-open-settings = Open System Settings
clip-recorder-error-denied = Parla can't use your microphone. Allow it in System Settings, Privacy & Security, Microphone, then try again.
clip-recorder-error-denied-camera = Parla can't use your camera. Allow it in System Settings, Privacy & Security, Camera, then try again.
clip-recorder-error-denied-screen = Parla can't record your screen. Allow it in System Settings, Privacy & Security, Screen & System Audio Recording, restart Parla, then try again.
clip-recorder-error-device = No microphone, camera or screen could be opened.
clip-recorder-error-write = The clip could not be saved.
clip-recorder-error-unsupported = Recording clips isn't available on this system.
clip-review-title = Clip recorded
clip-review-caption = Add a caption…
clip-review-retake = Retake
plugin-diff-viewed = Viewed
plugin-diff-hidden-lines = { $count ->
    [one] 1 hidden line
   *[other] { $count } hidden lines
}
