## Notification controls
notify-pause-title = Pause notifications
notify-pause-30m = 30 minutes
notify-pause-1h = 1 hour
notify-pause-2h = 2 hours
notify-pause-tomorrow = Until tomorrow { $time }
notify-pause-custom = Custom...
notify-pause-custom-placeholder = 45m
notify-pause-custom-hint = Minutes, or like 1h30m
notify-paused-today = Notifications paused until { $time }
notify-paused-tomorrow = Notifications paused until tomorrow { $time }
notify-paused-date = Notifications paused until { $when }
notify-resume = Resume notifications
notify-menu-notifications = Notifications
notify-level-title = Notify about
notify-level-default = Default
notify-level-all = Every new message
notify-level-mentions = Mentions and keywords
notify-level-nothing = Nothing
notify-mute = Mute conversation
notify-unmute = Unmute conversation
notify-mute-channel = Mute channel
notify-unmute-channel = Unmute channel
notify-threads = Replies to threads I follow
notify-threads-hint = Always on for threads you started
notify-sound = Sound
notify-sound-on = Subtle
notify-sound-off = Off
notify-mute-hour = Mute for 1 hour
header-notify = Notifications

reminders-title = Reminders
reminders-loading = Loading reminders...
reminders-empty = No reminders.
reminders-overdue = Overdue
reminders-empty-hint = Add one above: say what and when.
reminders-upcoming = Upcoming
reminders-recurring = Recurring
reminders-completed = Completed
reminders-mark-complete = Mark complete
reminders-delete = Delete
reminders-add = Add reminder
reminders-add-error = Write what to remember, then when, for example "Stretch in 20 minutes" or "Send the notes tomorrow at 09:00".
reminders-local-note = This workspace keeps no reminders, so Parla keeps them on this computer. It does not alert you when one is due yet.
reminders-when = { $date }, { $time }
reminders-snooze = Snooze
reminders-edit = Edit reminder
reminders-preset-in-20-minutes = In 20 minutes
reminders-preset-in-1-hour = In 1 hour
reminders-preset-in-3-hours = In 3 hours
reminders-preset-tomorrow = Tomorrow { $time }
reminders-preset-next-week = Next Monday { $time }
reminders-edit-what = Remind me to
reminders-edit-when = When
reminders-edit-when-keep = Leave blank to keep { $when }
reminders-edit-repeat = Repeat
reminders-repeat-never = Never
reminders-repeat-daily = Every day
reminders-repeat-weekly = Every week
reminders-edit-cancel = Cancel
reminders-edit-save = Save
reminders-edit-error = Write what to remember, and a time like "tomorrow at 09:00" or leave it blank.
reminders-edit-repeat-hint = Choose how it repeats under Repeat; write only when it comes next.
reminders-about-message = Follow up on this message
reminders-linked-message = Linked message · { $place }
reminders-open-message = Open the message
reminders-add-placeholder = Send the notes tomorrow at 09:00
reminders-add-hint = Write it the way you’d say it, then when: “in 2 hours”, “tomorrow at 09:00”, “on monday”, “every monday”. Parla reads the time on this computer.
reminders-done = Done
reminders-filter-label = Show
reminders-filter-open = Open · { $count }
reminders-completed-empty = Nothing completed yet.
reminders-completed-empty-hint = Tick a reminder to complete it.
reminders-clear-completed = Clear completed
reminders-context-rest = in { $place }: “{ $excerpt }”
sidebar-reminders = Reminders

## Profile panel
profile-title = Profile
profile-loading = Loading profile...
profile-load-error-title = Couldn't load this profile
profile-load-error-hint = Try again in a moment.
profile-local-time-label = Local time
profile-local-time = { $time } · { $place } ({ $offset })
profile-offset-same = same time
profile-offset-ahead = { $amount } ahead
profile-offset-behind = { $amount } behind
profile-amount-min = { $m } min
profile-amount-h =
    { $h ->
        [one] 1 hour
       *[other] { $h } hours
    }
profile-amount-hm = { $h } h { $m } min
profile-presence-active = Active
profile-presence-away = Away
profile-dnd = Notifications
profile-live-call-label = Huddle
profile-live-call = In a huddle
profile-email = Email
profile-phone = Phone
profile-copy = Copy
profile-bot = App
profile-deactivated = This account is deactivated
profile-message = Message
profile-live-call-start = Huddle
profile-edit-status = Edit status
profile-set-away = Set yourself as away
profile-set-active = Set yourself as active

## Status dialog
status-title = Set your status
status-text-placeholder = What is your status?
status-clear-after = Clear after
status-pause-label = Pause notifications
status-pause-off = Off
status-pause-until-clears = Until status clears
status-pause-needs-expiry = Pick when it clears
status-pause-custom = Custom…
status-pause-minutes = Minutes
status-expiry-never = Don't clear
status-expiry-30m = 30 minutes
status-expiry-1h = 1 hour
status-expiry-4h = 4 hours
status-expiry-today = Today
status-expiry-week = This week
status-expiry-custom = Custom...
status-custom-placeholder = 45m
status-custom-hint = Minutes, or like 1h30m
status-save = Save status
status-cancel = Cancel
status-close = Close
status-field-clear = Clear
status-emoji-pick = Choose an emoji
status-custom-label = Duration
status-footer-hint = Teammates see this next to your name.
status-preset-focusing = Focusing
status-preset-meeting = In a meeting
status-preset-commuting = Commuting
status-preset-sick = Out sick
status-preset-holiday = On holiday
status-presets-for = For { $workspace }

## Message actions, pins, bookmarks, Later and Threads
message-action-reply = Reply in thread
message-action-react = Add reaction
message-action-save = Save for later
message-action-unsave = Remove from saved
message-action-pin = Pin to conversation
message-action-unpin = Unpin
message-action-copy-link = Copy link
message-action-mark-unread = Mark unread
message-action-open-window = Open in new window
message-action-preview-links = Show link previews
# Heading of the message menu's group of entries that plugins add.
message-actions-plugins = Plugins
message-action-create-issue = Create issue from message
message-action-edit = Edit message
message-action-delete = Delete message
message-action-remind = Remind me about this
message-actions = Message actions
message-actions-more = More actions
collections-loading = Loading...
collections-loading-message = Loading message...
collections-more = Show more
header-read-only = Read only
header-pins = Pins
header-pins-count = Pins ({ $count })
pins-title = Pinned messages
pins-title-in = Pinned in { $name }
pins-empty = Nothing is pinned here yet.
pins-unpin = Unpin
bookmarks-add = Add bookmark
bookmarks-add-title = Title
bookmarks-add-link = Link (https://...)
bookmarks-save = Add
bookmarks-invalid = Needs a title and an http, https or mailto link.
saved-title = Later
saved-empty = Nothing saved for later.
saved-remove = Remove
saved-due = Due { $date }
saved-overdue = Overdue · { $when }
later-aside-label = Saved for later
later-aside-in-progress = In progress
later-aside-done = Done
later-aside-none-done = Nothing marked done.
threads-title = Threads
threads-empty = You are not following any threads.
threads-unread =
    { $count ->
        [one] 1 unread reply
       *[other] { $count } unread replies
    }
sidebar-threads = Threads
sidebar-later = Later
action-timeline-toggle-pin = Pin or unpin message
action-timeline-toggle-saved = Save or unsave message
action-timeline-copy-link = Copy link to message
live-call-bar-title = Huddle
live-call-bar-started-now = Started just now
live-call-bar-started-minutes = Started { $minutes } min ago
live-call-bar-started-hours = Started { $hours } h ago
live-call-bar-more = +{ $count }
live-call-bar-join = Join
live-call-bar-start = Start huddle
live-call-bar-self-in = You are in this huddle on another device
call-bar-connecting = Connecting...
call-bar-leaving = Leaving...
call-bar-participants =
    { $count ->
        [one] 1 in the huddle
       *[other] { $count } in the huddle
    }
call-bar-mute = Mute
call-bar-unmute = Unmute
call-bar-mute-in-window = Mute in the call window
call-bar-camera-on = Camera on
call-bar-camera-off = Camera off
call-bar-camera-start = Start video
call-bar-camera-cancel = Cancel starting video
call-bar-camera-stop = Stop video
call-bar-screen-start = Share screen
call-bar-screen-cancel = Cancel starting share
call-bar-screen-stop = Stop sharing
call-bar-show-window = Show call window
call-bar-leave = Leave
call-bar-open-in-browser = Open in browser
call-bar-speaking = { $name } is speaking
call-bar-speaking-more =
    { $count ->
        [one] { $name } and 1 more are speaking
       *[other] { $name } and { $count } more are speaking
    }
call-bar-more = +{ $count }
call-bar-devices = Devices
call-bar-device-default = System default
call-bar-device-input = Microphone
call-bar-device-output = Speaker
call-bar-person-muted = { $name }, muted
call-bar-title-channel = #{ $name } huddle
call-bar-title = Huddle with { $name }
call-bar-title-empty = Huddle
call-video-speaking = { $name }, speaking
call-video-screen-of = { $name }'s screen
call-video-more = +{ $count } more
call-window-keep-on-top = Keep on top
call-window-mini = Mini window
call-bar-chat = Open the huddle's conversation
call-shortcut-mute = mute
call-shortcut-leave = leave
call-mini-expand = Back to the call window
call-screen-fit = Fit
call-screen-actual = Actual size
call-screen-full-screen = Full screen
call-screen-exit-full-screen = Exit full screen
share-title = Share your screen
share-tab-screen = Entire screen
share-tab-window = Window
share-display = Display { $number }
share-display-size = { $width } × { $height }
share-display-main-size = Main · { $width } × { $height }
share-window-name = { $app } · { $title }
share-loading = Looking for screens and windows...
share-failed = Parla cannot list your screens. Allow Screen Recording for Parla in System Settings, then try again.
share-no-displays = No screen to share.
share-no-windows = No window to share.
share-hide-own = Hide Parla windows from the share
share-hide-own-hint = Your messages and notifications stay private
share-cursor = Show cursor
share-permission = macOS asks for screen recording permission once
share-cancel = Cancel
share-start = Share { $name }
share-start-none = Share
share-pill = You are sharing { $name }
share-stop = Stop
live-call-card-heading = Huddle
live-call-card-live = Live
live-call-card-heading-in = Huddle in #{ $name }
live-call-card-heading-ended = Huddle ended
live-call-card-lasted = Lasted { $minutes } min
live-call-card-here = { $count } here
live-call-card-joined =
    { $count ->
        [one] 1 person joined
       *[other] { $count } people joined
    }
live-call-card-more = +{ $count }
live-call-live-pill = Huddle live
header-join-live-call = Join huddle
live-call-card-started-by = Started by { $name }
call-card-join = Join
ring-banner-text = { $caller } is calling you
ring-banner-detail = Huddle · ringing
ring-banner-join = Join
ring-banner-decline = Decline
