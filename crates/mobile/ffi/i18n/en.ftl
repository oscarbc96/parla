# Shared strings of the native mobile apps (apps/ios, apps/android); each app looks ids up through ParlaCore::localize.
# mobile-welcome-* ids are deliberate platform variants of the desktop onboarding wording (keystore, native rendering); the shared wording lives in the core i18n catalog.
# unused-ok: mobile-welcome-title mobile-welcome-subtitle mobile-welcome-battery-title mobile-welcome-battery-text mobile-welcome-encrypted-text mobile-welcome-workspaces-text mobile-service-planned mobile-service-planned-hint mobile-keystore-ios mobile-keystore-android mobile-continue mobile-signin-placeholder mobile-signin-retry mobile-signin-done mobile-signin-copy-label mobile-signin-method mobile-signin-result-body mobile-sidebar-unread mobile-sidebar-mentions mobile-sidebar-muted mobile-sidebar-presence-active mobile-sidebar-presence-away mobile-sidebar-live-call mobile-sidebar-external mobile-sidebar-selected mobile-sidebar-expanded mobile-sidebar-collapsed
mobile-welcome-title = Your team chat, light on your phone.
mobile-welcome-subtitle = An independent, open-source app for the chat services you already use.
mobile-welcome-battery-title = Light on battery
mobile-welcome-battery-text = Native rendering, no web view in the app, nothing running while you are idle.
mobile-welcome-encrypted-text = Messages are cached in an encrypted store. Keys stay in the { $keystore }.
mobile-welcome-workspaces-text = Every workspace stays signed in, with one combined inbox.
mobile-service-planned = Planned
mobile-signin-placeholder = Signing in to { $name } comes next.
mobile-signin-method = Sign-in method
mobile-signin-result-body = Workspaces found
mobile-keystore-ios = iOS Keychain
mobile-continue = Continue
mobile-service-planned-hint = Not available yet
mobile-keystore-android = Android Keystore
mobile-signin-retry = Try again
mobile-signin-done = Signed in
mobile-signin-copy-label = Copy the setup snippet
mobile-sidebar-unread = Unread
mobile-sidebar-mentions = { $count ->
        [one] { $count } mention
       *[other] { $count } mentions
    }
mobile-sidebar-muted = Muted
mobile-sidebar-presence-active = Active
mobile-sidebar-presence-away = Away
mobile-sidebar-live-call = { $count ->
        [one] Live call, { $count } person
       *[other] Live call, { $count } people
    }
mobile-sidebar-external = Shared with other organisations
mobile-sidebar-selected = Selected
mobile-sidebar-expanded = Expanded
mobile-sidebar-collapsed = Collapsed
