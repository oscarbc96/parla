## Workspace rail
rail-add-workspace = Add workspace
rail-settings = Settings
rail-live-call = Call in progress in { $place }
rail-self = Your profile: { $name }

## Sidebar handle and toggle
sidebar-resize-label = Resize sidebar
panel-resize-label = Resize side panel
sidebar-show = Show sidebar
sidebar-hide = Hide sidebar
sidebar-announce-hidden = Sidebar hidden
sidebar-announce-shown = Sidebar shown

## Quick switcher
switcher-not-joined = Not joined
switcher-placeholder = Jump to a conversation
switcher-empty = No matching conversations.
switcher-group-channels = Channels
switcher-group-people = People
switcher-group-recent = Recent
switcher-group-screens = Screens
switcher-group-settings = Settings
switcher-group-threads = Threads
switcher-group-saved = Saved
switcher-group-plugins = Plugins
switcher-group-workspaces = Workspaces
switcher-search-messages = Search messages for “{ $query }”
switcher-hint-people = people
switcher-hint-commands = commands
switcher-unread = Unread
switcher-unread-count = { $count } unread
switcher-thread = Thread in { $place }: { $snippet }
switcher-thread-bare = Thread in { $place }
switcher-file-image = Image
switcher-file-video = Video
switcher-file-audio = Audio
switcher-file-pdf = PDF
switcher-file-snippet = Snippet
switcher-file-list = List
switcher-file-canvas = Canvas
switcher-file-other = File

## Command palette
command-palette-placeholder = Search for an action
command-palette-empty = No matching actions.

## Send later and Scheduled
send-later-button = Send later
send-later-title = Send later
send-later-custom = Custom…
send-later-today = Today at { $time }
send-later-tomorrow = Tomorrow at { $time }
send-later-weekday =
    { $day ->
        [mon] Monday
        [tue] Tuesday
        [wed] Wednesday
        [thu] Thursday
        [fri] Friday
        [sat] Saturday
       *[sun] Sunday
    } at { $time }
send-later-in-minutes =
    { $count ->
        [one] In 1 minute
       *[other] In { $count } minutes
    }
send-later-in-hours =
    { $count ->
        [one] In 1 hour
       *[other] In { $count } hours
    }
send-later-in-days =
    { $count ->
        [one] In 1 day
       *[other] In { $count } days
    }
send-later-local = Schedule locally (Parla must be open)
send-later-past = That time has already passed.
send-later-too-far = Schedules can be at most { $days } days ahead.
send-later-invalid = Use a date like 2026-12-01 and a 24-hour time like 09:30.
send-later-date-placeholder = YYYY-MM-DD
send-later-time-placeholder = HH:MM
send-later-schedule = Schedule
send-later-summary = { $when } · { $zone }
send-later-month = { $month } { $year }
send-later-prev-month = Previous month
send-later-next-month = Next month
calendar-month-1 = January
calendar-month-2 = February
calendar-month-3 = March
calendar-month-4 = April
calendar-month-5 = May
calendar-month-6 = June
calendar-month-7 = July
calendar-month-8 = August
calendar-month-9 = September
calendar-month-10 = October
calendar-month-11 = November
calendar-month-12 = December
calendar-weekday-mon = Mon
calendar-weekday-tue = Tue
calendar-weekday-wed = Wed
calendar-weekday-thu = Thu
calendar-weekday-fri = Fri
calendar-weekday-sat = Sat
calendar-weekday-sun = Sun
scheduled-title = Scheduled messages
scheduled-empty = Nothing is scheduled.
scheduled-empty-hint = Use Send later in the composer to schedule a message.
scheduled-explainer = { $server } schedules are kept by the workspace and send even when Parla is closed. { $local } schedules (threads, files) send only while Parla is running.
scheduled-server-tag = Server
scheduled-local-tag = local, needs app open
scheduled-sending = sending now
scheduled-failed = failed: { $reason }
scheduled-to = To { $conversation }
scheduled-edit = Edit
scheduled-delete = Delete
scheduled-send-now = Send now
scheduled-retry = Retry
scheduled-discard = Discard
scheduled-save = Save
scheduled-cancel = Cancel
scheduled-edit-error = Check the date and time first.
scheduled-edit-change-time = Change send time
scheduled-edit-quick = Quick picks
scheduled-edit-time-label = Date and time
scheduled-edit-save-time = Save time
scheduled-local-label = Local
scheduled-in-thread = in thread
scheduled-in-minutes = in { $count } min
scheduled-in-hours = in { $count } h
scheduled-day-today = Today · { $date }
scheduled-day-tomorrow = Tomorrow · { $date }
scheduled-filter-label = Show
scheduled-filter-all = All · { $count }
scheduled-filter-failed = Failed · { $count }
scheduled-failed-empty = Nothing failed.
scheduled-failed-empty-hint = Local messages that could not be sent show here.
scheduled-edit-toolbar = Formatting
scheduled-edit-hint = Scheduled on the server · edits sync
sidebar-scheduled = Scheduled

timeline-jump-to-latest = Viewing older messages. Jump to latest
timeline-jump-date = Jump to a date
timeline-jump-yesterday = Yesterday
timeline-jump-last-week = Last week
timeline-jump-last-month = Last month

search-scope-messages = Messages
search-scope-files = Files
search-scope-people = People
search-scope-conversations = Channels
search-from-provider = From { $provider }
search-sort = Sort
search-sort-label = Sort: { $sort }
search-sort-relevant = Most relevant
search-sort-newest = Newest
search-sort-oldest = Oldest
search-sort-within-loaded = Sorted within loaded results
search-offline-note = Offline: showing only messages stored on device.
search-offline-note-server = Offline: search needs a connection.
search-warning-unknown = No match for { $names }, so it was ignored.
search-remote-error = The server search failed, showing results stored on device.
search-remote-error-server = The server search failed.
search-more-error = Couldn't load more results. Showing the ones already loaded; use "Show more results" to try again.
search-more = Show more results
search-more-loading = Loading more results…
search-clear = Clear search
search-pill = Filter { $filter } { $value }
search-pill-remove = Remove filter { $filter } { $value }
search-recent = Recent searches
search-recent-clear = Clear
search-recent-row = Search again: { $query }
search-copy-link = Copy link
search-filter-in = Filter by conversation
search-filter-from = Filter by author
search-filter-before = Filter by end date
search-filter-after = Filter by start date
search-filter-has = Filter by content
search-date-today = Today
search-date-week = Last 7 days
search-date-month = Last 30 days
search-date-year = This year
search-date-before-today = Before today
search-date-before-week = More than 7 days ago
search-date-before-month = More than 30 days ago
search-date-before-year = Before this year
search-has-file = A file
search-has-link = A link
search-has-reaction = A reaction
search-has-pin = A pin
search-results-sources =
    { $count ->
        [one] 1 result
       *[other] { $count } results
    } · { $server } from the server, { $local } from your local cache
rail-all-unreads = All unreads
rail-all-mentions = All mentions
rail-all-scheduled = All scheduled
rail-open-elsewhere = { $workspace }, open in another window
aggregate-activity-title = Activity
aggregate-tab-unreads = Unreads
aggregate-tab-threads = Threads
aggregate-tab-mentions = Mentions
aggregate-tab-later = Later
aggregate-all-workspaces = All workspaces
aggregate-mentions-only = Mentions only
aggregate-open-channel = Open channel
aggregate-fold = Collapse
aggregate-unfold = Expand
aggregate-collapsed-plain = Collapsed
aggregate-collapsed =
    { $others ->
        [0] Collapsed · { $names }
        [one] Collapsed · { $names } and 1 other
       *[other] Collapsed · { $names } and { $others } others
    }
aggregate-show-more-messages =
    { $count ->
        [one] Show 1 more message
       *[other] Show { $count } more messages
    }
aggregate-scheduled-title = All scheduled
aggregate-unreads-empty = Nothing unread in any workspace.
aggregate-mentions-empty = No mentions in any workspace.
aggregate-tab-all = All
aggregate-activity-empty = Nothing new. Reactions, mentions and invitations show up here.
aggregate-activity-reaction = Reacted { $emoji } to your message
aggregate-activity-reaction-plain = Reacted to your message
aggregate-activity-mention = Mentioned you
aggregate-activity-invite = Added you to { $conversation }
aggregate-activity-thread =
    { $count ->
        [0] New replies
        [one] 1 new reply
       *[other] { $count } new replies
    }
aggregate-activity-direct =
    { $count ->
        [0] New message
        [one] 1 new message
       *[other] { $count } new messages
    }
aggregate-activity-channel =
    { $count ->
        [0] New messages
        [one] 1 new message
       *[other] { $count } new messages
    }
aggregate-activity-app = App notification
aggregate-activity-reminder = Reminder
aggregate-activity-other = Activity
aggregate-activity-place = { $conversation } · { $date } { $time }
aggregate-activity-label = { $heading }. { $summary }. { $place }. { $workspace }
aggregate-activity-label-unread = Unread. { $heading }. { $summary }. { $place }. { $workspace }
aggregate-open-to-load = open to load
aggregate-mark-all-read = Mark all read
aggregate-mark-read = Mark read
aggregate-confirm-mark =
    { $count ->
        [one] Mark this conversation as read?
       *[other] Mark all { $count } conversations as read?
    }
aggregate-show-more = Show more ({ $count } left)
aggregate-confirm = Mark read
