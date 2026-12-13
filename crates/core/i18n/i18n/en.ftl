# unused-ok: time-just-now time-minutes-ago time-hours-ago time-days-ago signin-capability-messages signin-capability-threads signin-capability-live-calls signin-capability-calls signin-capability-files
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

onboarding-welcome-title-line-1 = Your team chat,
onboarding-welcome-title-line-2 = light on your machine.
onboarding-welcome-body = An independent, open-source desktop client for the chat services you already use. Next, choose your service and sign in with the session from your browser.
onboarding-get-started = Get started
onboarding-welcome-next = Next: choose your chat service. You can add more later.
onboarding-value-light-title = Low on memory and battery
onboarding-value-light-body = Native GPU rendering, no browser engine in the main window, and no timers while you are idle.
onboarding-value-encrypted-title = Encrypted, on your device
onboarding-value-encrypted-body = Messages are cached in an encrypted local store. Keys live in your system keychain.
onboarding-value-workspaces-title = All your workspaces
onboarding-value-workspaces-body = Switch with one click, with unread badges for each and one combined inbox.
onboarding-value-yours-title = Make it yours
onboarding-value-yours-body = Themes, accents, density and keymaps are plain JSON you can share.
onboarding-footer = Parla is independent and not affiliated with any chat service. Your password never reaches Parla.
onboarding-footer-privacy = Privacy
onboarding-footer-licence = Licence MPL-2.0
onboarding-provider-title = Choose where you chat
onboarding-provider-body = Parla works with more than one chat service. Pick one to sign in to first.
onboarding-provider-available = Available
onboarding-provider-later = You can add more accounts from any provider later.
onboarding-provider-move = move
onboarding-provider-continue = continue
onboarding-continue = Continue with { $provider }
onboarding-provider-footer = Parla is not affiliated with these services. Names are trademarks of their owners.
onboarding-back = Back
