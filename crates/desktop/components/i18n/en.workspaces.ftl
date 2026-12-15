## Workspace picker (several workspaces found after a sign-in)
workspace-picker-title = Choose workspaces
workspace-picker-subtitle = This session can open { $total } workspaces. Each one syncs separately and you can add or remove them later in Settings.
workspace-picker-add =
    { $count ->
        [one] Add one workspace
       *[other] Add { $count } workspaces
    }
workspace-picker-back = Back
workspace-picker-another-account = Use another account
workspace-picker-selected =
    { $count ->
        [one] One selected
       *[other] { $count } selected
    }
workspace-picker-cancel = Cancel
workspace-picker-added = Already added
workspace-picker-sso = SSO
workspace-picker-2fa = 2FA
workspace-picker-signed-out = signed out
workspace-picker-state-waiting = Waiting
workspace-picker-state-signing-in = Signing in
workspace-picker-state-done = Added
workspace-picker-state-needs-user = Needs you
workspace-picker-state-failed = Failed
workspace-picker-needs-you = Sign in to { $name } to continue
workspace-picker-skip = Skip
workspace-picker-close = Close
workspace-picker-state-skipped = Skipped
workspace-picker-updated = Updated
workspace-picker-updating = Updating...
workspace-picker-nothing-added = No workspace could be added.

# The label of an icon-only close button.
close-label = Close
picker-hint-navigate = navigate
picker-hint-select = open
picker-hint-close = close
sidebar-jump = Jump or search
message-queued = Queued
composer-read-only = Sign in again to send messages
composer-join-prompt = You are not in this channel yet. Join it to send messages.
composer-join = Join channel
composer-joining = Joining…

header-star = Star channel
header-unstar = Unstar channel
header-details = Channel details
header-live-call = Call
header-dm-local-time = { $time } local time
header-dm-local-time-city = { $time } local time ({ $city })
header-profile = View profile
header-more = More
header-title-menu = Conversation options for { $name }
header-tab-messages = Messages
header-tab-files = Files
files-loading = Loading files
files-load-error-title = Couldn't load files
files-load-error-hint = Check your connection, then try again.
files-empty-title = No files yet
files-empty-hint = Files shared in this conversation show up here, newest first.
files-row-meta = { $size } · { $sharer } · { $date }
files-loading-more = Loading more files
files-load-more-error = Couldn't load more files.
files-end-cap = Showing the newest { $count } files.
details-title = Channel details
details-close = Close details
details-none = Open a conversation to see its details.
details-tab-about = About
details-tab-members = Members
details-tab-settings = Settings
details-topic = Topic
details-no-topic = No topic set
details-purpose = Description
details-no-purpose = No description
details-edit = Edit
details-add-people = Add people
details-leave = Leave channel
details-archive = Archive channel
details-channel-name = Channel name
details-rename = Rename
details-pins = Pinned messages
details-pop-out = Open in new window
details-quick-star = Star
details-quick-starred = Starred
details-quick-all = All
details-quick-mentions = Mentions
details-quick-nothing = Nothing
details-quick-live-call = Call
details-files = Files
details-copy-channel-link = Copy channel link
details-copy-link = Copy link
details-you = { $name } (you)
details-bot = App
details-member-options = Member options
details-member-message = Message
details-member-profile = View profile
details-member-remove = Remove from channel
details-members-search = Find members
details-members-recent = Showing people who wrote here recently. The full member list is not available.
details-members-none = No members to show yet.
details-members-no-match = Nobody matches that search.
details-members-more = { $count } more. Search to find them.
details-members-online = Online · { $count }
details-members-away = Away · { $count }
details-members-show-all = Show all members
details-members-show-all-count = Show all { $count } members
header-members-recent = { $members }. The avatars show people who wrote here recently.

## Snippets
snippet-lines =
    { $count ->
        [one] 1 line
       *[other] { $count } lines
    }
snippet-language-text = Plain text
snippet-copy = Copy
snippet-download = Download
snippet-open = Open in viewer
snippet-expand =
    { $count ->
        [one] Expand 1 more line
       *[other] Expand { $count } more lines
    }
snippet-collapse = Collapse
snippet-copy-preview = Copy preview
snippet-partial = Showing { $shown } of { $total } lines. Copy preview copies only these; download the file for the rest.
snippet-partial-unknown = Showing the first part. Copy preview copies only this; download the file for the rest.
snippet-offer-filter = Filter languages
snippet-offer-no-language = No language matches.
snippet-too-large = This paste is over { $size }, too large for a snippet.
snippet-attach-as-file = Attach as a file
snippet-offer-heading =
    { $count ->
        [one] Long paste: 1 line
       *[other] Long paste: { $count } lines
    }
snippet-offer-title = Title (optional)
snippet-offer-language = Language
snippet-offer-auto = auto-detected
snippet-offer-share = Create snippet
snippet-offer-paste = Paste as text
snippet-offer-dismiss = Discard the paste
snippet-offer-dialog-title = Create a code snippet
snippet-offer-wrap = Wrap lines
snippet-offer-numbers = Line numbers
snippet-offer-as-file = Send as a file instead
composer-staged-snippet = { $language } · { $lines }
sidebar-drafts = Drafts
sidebar-new-message = New message
sidebar-find-channel = Find a channel
sidebar-message-someone = Message someone
switcher-placeholder-compose = Write to a channel or person
switcher-placeholder-channels = Find a channel
switcher-placeholder-people = Find a person
switcher-empty-channels = No matching channels.
switcher-empty-people = No matching people.
drafts-title = Drafts
drafts-empty-title = No drafts
drafts-empty = Text you leave in a composer waits here.
drafts-note = Drafts stay on this device, encrypted in the local store. The sidebar shows a Drafts entry while any exist.
drafts-thread-in = Thread in { $conversation }
drafts-edited = Edited { $when }
drafts-delete = Delete draft
timeline-remind-close = Close the reminder times
header-tab-canvas = Canvas
canvas-loading = Loading canvas
canvas-load-error-title = Couldn't load the canvas
canvas-load-error-hint = Check your connection, then try again.
canvas-untitled = Untitled canvas
canvas-open-browser = Open in browser
canvas-viewer-title = Canvas
canvas-check-read-only = Read-only
canvas-too-large-title = This canvas is too large to show here
canvas-too-large-hint = Open it in the browser.
