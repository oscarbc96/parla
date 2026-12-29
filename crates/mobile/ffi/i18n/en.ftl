# Shared strings of the native mobile apps (apps/ios, apps/android); each app looks ids up through ParlaCore::localize.
# mobile-welcome-* ids are deliberate platform variants of the desktop onboarding wording (keystore, native rendering); the shared wording lives in the core i18n catalog.
# unused-ok: mobile-welcome-title mobile-welcome-subtitle mobile-welcome-battery-title mobile-welcome-battery-text mobile-welcome-encrypted-title mobile-welcome-encrypted-text mobile-welcome-workspaces-text mobile-service-planned mobile-service-planned-hint mobile-keystore-ios mobile-keystore-android mobile-continue mobile-signin-retry mobile-signin-done mobile-signin-copy-label mobile-signin-other-host mobile-signin-other-host-label mobile-signin-other-host-hint mobile-signin-method mobile-signin-result-body mobile-sidebar-expanded mobile-sidebar-collapsed mobile-session-sign-in-again mobile-session-retry-now mobile-session-offline-cached mobile-home-workspaces mobile-home-loading mobile-home-load-failed mobile-timeline-a11y-head mobile-timeline-a11y-file mobile-timeline-a11y-reaction mobile-timeline-sending mobile-timeline-image mobile-timeline-unsupported mobile-timeline-unsupported-text mobile-timeline-call mobile-timeline-call-titled mobile-timeline-file-image mobile-timeline-file-video mobile-timeline-file-audio mobile-timeline-file-pdf mobile-timeline-file-snippet mobile-timeline-file-list mobile-timeline-file-canvas mobile-timeline-file-other mobile-timeline-file-removed mobile-timeline-load-older mobile-composer-send mobile-composer-retry mobile-composer-discard mobile-composer-send-failed mobile-timeline-action-link mobile-timeline-action-user mobile-timeline-action-conversation mobile-profile-deactivated mobile-profile-failed mobile-profile-message mobile-profile-message-opening mobile-profile-retry mobile-profile-in-call mobile-profile-message-failed mobile-profile-message-not-ready mobile-profile-message-unavailable mobile-profile-presence-active mobile-profile-presence-away mobile-profile-presence-dnd mobile-profile-presence-offline mobile-profile-status-until mobile-loading-history mobile-workspaces-add mobile-first-sync-open mobile-appearance mobile-appearance-follows-system mobile-theme-light mobile-theme-dark mobile-theme-import mobile-theme-remove mobile-theme-error-save mobile-theme-default mobile-theme-error-built-in mobile-theme-error-empty mobile-theme-error-invalid mobile-theme-error-name mobile-theme-error-too-large
mobile-welcome-title = Your team chat, light on your phone.
mobile-welcome-subtitle = An independent, open-source app for the chat services you already use.
mobile-welcome-battery-title = Light on battery
mobile-welcome-battery-text = Native rendering, no web view in the app, nothing running while you are idle.
# PAR-395: phones keep messages in memory only. Restore the encrypted-store claim
# when the persistent store lands, with the first sync store step: that needs
# mobile-first-sync-key and `phone_key_text` back (else the desktop's
# "SQLCipher" detail shows), and a true mobile-first-sync-note if wanted.
mobile-welcome-encrypted-title = Your sign-in stays on your device
mobile-welcome-encrypted-text = Your sign-in is protected by the { $keystore }. Messages are only kept in memory and are gone when the app closes.
mobile-welcome-workspaces-text = Every workspace stays signed in, with one combined inbox.
mobile-service-planned = Planned
mobile-signin-method = Sign-in method
mobile-signin-result-body = Workspaces found
mobile-keystore-ios = iOS Keychain
mobile-continue = Continue
mobile-service-planned-hint = Not available yet
mobile-keystore-android = Android Keystore
mobile-signin-retry = Try again
mobile-signin-done = Signed in
mobile-signin-copy-label = Copy the setup snippet
mobile-signin-other-host = You typed { $typed }. The sign-in page of this server is on another host:
mobile-signin-other-host-label = You typed { $typed }. The sign-in page of this server is on another host: { $host }
mobile-signin-other-host-hint = Continue only if you trust this host. Nothing opens until you do.
mobile-sidebar-expanded = Expanded
mobile-sidebar-collapsed = Collapsed
mobile-session-retry-now = Retry now
mobile-session-offline-cached = Offline, showing cached messages
mobile-session-sign-in-again = Sign in again
mobile-home-workspaces = Workspaces
mobile-home-loading = Loading your workspaces
mobile-home-load-failed = Couldn't load your workspaces.
mobile-timeline-a11y-head = { $author }, { $time }
mobile-timeline-a11y-file = { $kind }: { $name }
mobile-timeline-a11y-reaction = { $emoji } { $count }
mobile-timeline-sending = Sending
mobile-timeline-image = Image
mobile-timeline-unsupported = Unsupported block
mobile-timeline-unsupported-text = Unsupported block: { $text }
mobile-timeline-call = Call
mobile-timeline-call-titled = Call: { $title }
mobile-timeline-file-image = Image
mobile-timeline-file-video = Video
mobile-timeline-file-audio = Audio
mobile-timeline-file-pdf = PDF
mobile-timeline-file-snippet = Snippet
mobile-timeline-file-list = List
mobile-timeline-file-canvas = Canvas
mobile-timeline-file-other = File
mobile-timeline-file-removed = Removed file
mobile-timeline-load-older = Load older messages
mobile-composer-placeholder = Write a message
mobile-composer-placeholder-conversation = Message { $conversation }
mobile-composer-blank = Write a message first
mobile-composer-not-connected = Not connected yet. Try again in a moment.
mobile-composer-session-expired = Your session expired. Sign in again to send.
mobile-composer-slash-unsupported = /{ $name } is not supported in Parla
mobile-composer-send = Send message
mobile-composer-retry = Retry sending
mobile-composer-discard = Discard message
mobile-composer-send-failed = Could not send. Try again.
mobile-timeline-action-link = Open link { $name }
mobile-timeline-action-user = Show { $name }
mobile-timeline-action-conversation = Open { $name }
mobile-thread-title = Thread in { $conversation }
mobile-thread-placeholder = Reply…
mobile-thread-also-send = Also send to { $conversation }
mobile-profile-failed = Could not load this profile.
mobile-profile-presence-active = Active
mobile-profile-presence-away = Away
mobile-profile-presence-dnd = Do not disturb
mobile-profile-presence-offline = Offline
mobile-profile-in-call = In a call
mobile-profile-status-until = Until { $when }
mobile-profile-message-not-ready = Not connected yet. Try again in a moment.
mobile-profile-message-unavailable = You can't message this person here.
mobile-profile-message-failed = Could not open the conversation. Try again.
mobile-profile-deactivated = Deactivated
mobile-profile-message = Message
mobile-profile-message-opening = Opening the conversation
mobile-profile-retry = Try again
mobile-header-members = { $total ->
    [one] 1 member
   *[other] { $total } members
  }
mobile-channel-intro-line = Messages in this channel show up here.
mobile-thread-heading = Thread
mobile-first-sync-body = Fetching only what you need to start. Your sign-in is protected by the { $keystore }. Messages are only kept in memory and are gone when the app closes.
mobile-first-sync-failed = { $workspace } did not finish setting up. Try again.
mobile-first-sync-row-failed = Did not finish. Try again.
# PAR-395: nothing is stored on the phone. When the persistent store lands, say
# it loads from this phone first, then the server.
mobile-loading-history = Loading history from the server
mobile-workspaces-add = Add a workspace
mobile-first-sync-open = Open Parla
mobile-appearance = Appearance
mobile-appearance-follows-system = The app follows the system's light or dark appearance.
mobile-theme-light = Light theme
mobile-theme-dark = Dark theme
mobile-theme-default = Parla (default)
mobile-theme-import = Import a theme file
mobile-theme-remove = Remove
mobile-theme-error-too-large = The theme file is larger than 256 KB.
mobile-theme-error-invalid = This is not a Parla theme file.
mobile-theme-error-empty = The file holds no theme.
mobile-theme-error-name = A theme in the file has no name, one that is too long, or one with control characters.
mobile-theme-error-built-in = A theme in the file has the name of a Parla theme.
mobile-theme-error-save = The theme could not be saved or read.
