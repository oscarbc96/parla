# unused-ok: time-just-now time-minutes-ago time-hours-ago time-days-ago signin-capability-messages signin-capability-threads signin-capability-live-calls signin-capability-calls signin-capability-files signin-planned-teams-description signin-planned-google-chat-description signin-planned-mattermost-description signin-planned-matrix-description signin-planned-discord-description signin-picker-2fa signin-picker-added signin-picker-cancel signin-picker-close signin-picker-nothing-added signin-picker-signed-out signin-picker-skip signin-picker-sso signin-picker-state-done signin-picker-state-failed signin-picker-state-needs-user signin-picker-state-signing-in signin-picker-state-skipped signin-picker-state-waiting signin-picker-updated signin-picker-updating signin-picker-title profile-amount-h profile-amount-hm profile-amount-min profile-offset-ahead profile-offset-behind
# unused-ok: first-sync-body first-sync-channels-count first-sync-channels first-sync-done first-sync-encrypt-detail first-sync-failed first-sync-messages-count first-sync-messages first-sync-next first-sync-note first-sync-people-count first-sync-people first-sync-percent first-sync-store-opening first-sync-store first-sync-title first-sync-waiting first-sync-now
# (the first-sync ids are read through the helpers in the domain crate, src/first_sync.rs)
# (the relative-time ids are chosen at run time in src/format.rs; the sign-in capability ids are chosen at run time in the sign_in crate)
time-just-now = just now
time-minutes-ago =
    { $count ->
        [one] { $count } minute ago
       *[other] { $count } minutes ago
    }
time-hours-ago =
    { $count ->
        [one] { $count } hour ago
       *[other] { $count } hours ago
    }
time-days-ago =
    { $count ->
        [one] { $count } day ago
       *[other] { $count } days ago
    }

signin-capability-messages = Messages
signin-capability-threads = Threads
signin-capability-live-calls = Live calls
signin-capability-calls = Calls
signin-capability-files = Files
signin-error-interrupted = Sign-in was interrupted.
signin-error-expired = The session has expired.
signin-error-unavailable = This way of signing in is not available.
signin-error-no-workspace = No workspace could be verified.
signin-planned-teams-description = Chats and channels from your work or school account.
signin-planned-google-chat-description = Spaces and direct messages from your Google account.
signin-planned-mattermost-description = Self-hosted team chat on your own server.
signin-planned-matrix-description = Open, decentralised chat on any homeserver.
signin-planned-discord-description = Servers and direct messages from your Discord account.

onboarding-get-started = Get started
onboarding-value-encrypted-title = Encrypted, on your device
onboarding-value-workspaces-title = All your workspaces
onboarding-footer = Parla is independent and not affiliated with any chat service. Your password never reaches Parla.
onboarding-provider-title = Choose where you chat
onboarding-provider-body = Parla works with more than one chat service. Pick one to sign in to first.
onboarding-provider-available = Available
onboarding-provider-later = You can add more accounts from any provider later.
onboarding-continue = Continue with { $provider }
onboarding-provider-footer = Parla is not affiliated with these services. Names are trademarks of their owners.
onboarding-back = Back

# Sign-in screens, shared by the desktop and the phone apps.
sign-in-title = Sign in to { $provider }
sign-in-waiting = Waiting for sign-in...
sign-in-cancel = Cancel
sign-in-copy = Copy
sign-in-submit = Sign in
sign-in-guide = Step-by-step guide

# Workspace picker (several workspaces found after a sign-in), shared by the desktop and the phone apps.
signin-picker-title = Choose workspaces
signin-picker-add =
    { $count ->
        [one] Add one workspace
       *[other] Add { $count } workspaces
    }
signin-picker-cancel = Cancel
signin-picker-added = Already added
signin-picker-sso = SSO
signin-picker-2fa = 2FA
signin-picker-signed-out = signed out
signin-picker-state-waiting = Waiting
signin-picker-state-signing-in = Signing in
signin-picker-state-done = Added
signin-picker-state-needs-user = Needs you
signin-picker-state-failed = Failed
signin-picker-skip = Skip
signin-picker-close = Close
signin-picker-state-skipped = Skipped
signin-picker-updated = Updated
signin-picker-updating = Updating...
signin-picker-nothing-added = No workspace could be added.

first-sync-title = Setting up { $workspace }
first-sync-body = Fetching only what you need to start. History loads as you scroll.
first-sync-percent = { $percent }%
first-sync-store = Encrypt local store
first-sync-store-opening = Opening
first-sync-channels = Channels and sections
first-sync-channels-count =
    { $count ->
        [one] 1 channel
       *[other] { $count } channels
    }
first-sync-people = People and custom emoji
first-sync-people-count =
    { $count ->
        [one] 1 person
       *[other] { $count } people
    }
first-sync-encrypt-detail = SQLCipher, key in keychain
first-sync-messages = Recent messages
first-sync-messages-count = { $done } of { $total } conversations
first-sync-waiting = Waiting
first-sync-now = In progress
first-sync-next = NEXT IN LINE
first-sync-done = Done
first-sync-failed = { $workspace } did not finish setting up. Open Parla to retry from the main window.
first-sync-note = Cache is capped per workspace. Change its size in Settings, Privacy and storage.

provider-error-session-expired = session expired
provider-error-not-allowed = not allowed: { $detail }
provider-error-rate-limited = rate limited
provider-error-bootstrap-timeout = the server did not answer in time
provider-error-network = network error: { $detail }
provider-error-detail = { $detail }
provider-error-unsupported = not supported here
provider-error-too-large = too large

# Sidebar sections, shared by the desktop and the phone apps (read through domain::sidebar).
sidebar-unreads = Unreads
sidebar-starred = Starred
sidebar-channels = Channels
sidebar-direct-messages = Direct messages
sidebar-show-more = Show more ({ $count })
sidebar-show-fewer = Show fewer
name-unknown = Unknown

# What a screen reader says for a sidebar row, joined with commas.
sidebar-a11y-channel = channel
sidebar-a11y-private-channel = private channel
sidebar-a11y-direct = direct message
sidebar-a11y-group = { $count ->
    [one] group, 1 member
   *[other] group, { $count } members
}
sidebar-a11y-unread = unread
sidebar-a11y-mentions = { $count ->
    [one] 1 mention
   *[other] { $count } mentions
}
sidebar-a11y-muted = muted
sidebar-a11y-active = active
sidebar-a11y-away = away
sidebar-a11y-live-call = { $count ->
    [one] live call, 1 person
   *[other] live call, { $count } people
}
sidebar-a11y-external = shared with other organisations
sidebar-a11y-status = status: { $status }

## Timeline
timeline-empty = No messages yet
timeline-channel-intro = This is the start of { $name }
timeline-channel-intro-detail = Here are a few ways to get going.
timeline-intro-add-people = Add people
timeline-intro-set-topic = Set a topic
timeline-intro = This is the start of your conversation with { $name }. Messages here are only between the two of you.
timeline-intro-group = This is the start of your conversation with { $name }.
timeline-intro-group-count = { $count ->
    [one] 1 person and you
   *[other] { $count } people and you
}
timeline-intro-self = This is your space. Keep notes, drafts and links here; only you can see them.
timeline-intro-profile = View profile
timeline-intro-share = Share a file
timeline-loading = Loading history from cache, then the server
timeline-load-error-title = Couldn't load messages
timeline-load-error-hint = Check your connection, then try again.
timeline-retry = Retry
message-edited = (edited)
message-ephemeral = Only visible to you
message-not-sent = Not sent.
message-failed-maybe-sent = May have been sent. Check before retrying.
# Muted line above a thread reply that was also sent to the channel; it opens the thread.
timeline-broadcast-context = Replied to a thread: { $snippet }
timeline-broadcast-context-bare = Replied to a thread
reactions-and-others =
    { $names } and { $count ->
        [one] 1 other
       *[other] { $count } others
    }
timeline-day-today = Today
timeline-day-yesterday = Yesterday
timeline-new-divider = New
thread-replies =
    { $count ->
        [one] 1 reply
       *[other] { $count } replies
    }
offline-queued = { $count ->
    [0] You are offline. Messages you send will go out when you are back online.
    [one] You are offline. 1 message will send when you are back online.
   *[other] You are offline. { $count } messages will send when you are back online.
}

# A person's local time on their profile (read through domain::local_time_line), shared by the desktop and the phone apps.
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
