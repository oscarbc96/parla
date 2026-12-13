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
