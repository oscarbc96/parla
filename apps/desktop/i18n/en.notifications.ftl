## Notifications
notification-action-reply = Reply
notification-action-mark-read = Mark as read
notification-title-channel = { $author } in #{ $channel }
notification-unknown-author = Unknown
notification-body-file = Sent a file: { $name }
notification-body-files = Sent { $count } files
notification-reminder-title = Reminder
reminder-about-message = Follow up on this message
session-expired-title = Sign in to { $workspace } again
session-expired-body = Your session ended. Click to sign in.
notifications-permission-denied = Notifications are turned off for Parla in System Settings. Turn them on under Notifications > Parla.

## Scheduled messages
schedule-late-title =
    { $count ->
        [one] Send the overdue scheduled message?
       *[other] Send the { $count } overdue scheduled messages?
    }
schedule-late-detail =
    { $count ->
        [one] This message was scheduled for a time when Parla was not open.
       *[other] These messages were scheduled for a time when Parla was not open.
    }
schedule-late-keep = Keep scheduled for later
schedule-late-send = Send now
schedule-late-line = { $label }: { $text }
action-workspace-pause-notifications = Pause notifications
action-workspace-set-status = Set a status
action-workspace-pop-out-conversation = Open conversation in new window
action-workspace-pop-out-thread = Open thread in new window
action-workspace-new-window = New window
message-edit-failed = Could not edit the message. It was left as it was.
message-delete-failed = Could not delete the message. It is still there.
file-delete-failed = Could not delete the file. It is still there.
live-call-open-in = Open this call in { $provider }
live-call-start-failed = Couldn't start a call here.
call-fallback-browser = Couldn't open the call window; opened in your browser
call-fallback-app = Couldn't open the call window; opened in the provider's app
call-native-fallback-browser = Couldn't join with native audio; opened in your browser
call-native-fallback-app = Couldn't join with native audio; opened in the provider's app
call-native-no-mic = The microphone is unavailable; you can listen but not speak
call-native-mic-denied = The microphone is blocked; you can listen but not speak. Allow it in System Settings, Privacy & Security, Microphone, then rejoin.
call-native-no-speaker = The speaker is unavailable; check your audio output
call-person-unknown = Someone
call-native-failed = The call ended unexpectedly
call-helper-crashed = The call window closed unexpectedly
call-switch-title = Leave the current call and join this one?
call-switch-leave = Leave and join
call-switch-stay = Stay
call-window-title = Call in { $name }
call-window-title-empty = Call
call-window-empty = Nobody has their camera on
call-invite-title = Add people to the call
call-declined-toast = { $name } declined the call
call-video-you = You
call-video-unavailable = The camera could not be turned on
call-screen-unavailable = The screen could not be shared
call-video-permission = Parla may not use the camera: allow it in System Settings, Privacy & Security, Camera
call-screen-permission = Parla may not record the screen: allow it in System Settings, Privacy & Security, Screen Recording, then restart Parla
action-call-toggle-mute = Toggle microphone mute
action-call-leave = Leave the call
action-call-show-window = Show the call window
action-call-toggle-video-window = Show or hide the call window
action-call-toggle-keep-on-top = Turn Keep on top for the call window on or off
action-call-toggle-stage-layout = Switch the call window between the speaker view and the grid
action-call-show-mini-window = Show the mini call window

## Ringing
ring-title = { $caller } is huddling with you
ring-body = Incoming call
ring-join = Join
ring-decline = Decline
ring-missed-title = Missed call from { $caller }

## Menu-bar icon
tray-open = Open Parla
tray-quit = Quit Parla
tray-exit = Exit
tray-pause = Pause notifications
tray-resume = Resume notifications
tray-header =
    { $mentions ->
        [one] { $unread } unread, { $mentions } mention
       *[other] { $unread } unread, { $mentions } mentions
    }
tray-set-status = Set status…
tray-settings = Settings…
tray-workspace-expired = { $name } (sign in again)
tray-tooltip = Parla
tray-tooltip-mentions =
    { $count ->
        [one] Parla, { $count } mention
       *[other] Parla, { $count } mentions
    }
action-mcp-open-audit-log = Open the MCP audit log
action-ai-ask = Ask about your conversations…

## MCP status
mcp-status-off = MCP: off
mcp-status-on =
    { $count ->
        [0] MCP: on, no clients
        [one] MCP: on, { $count } client
       *[other] MCP: on, { $count } clients
    }
call-share-region-stopped = Sharing stopped: the display is no longer available
