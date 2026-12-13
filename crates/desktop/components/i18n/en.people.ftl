## People directory
sidebar-people = People
sidebar-connected = Connected
sidebar-connecting = Connecting…
sidebar-offline = Offline
people-title = People
people-count = { $count } in { $workspace }
people-count-plain =
    { $count ->
        [one] { $count } person
       *[other] { $count } people
    }
people-search = Search by name or title
people-filter-zone = My time zone
people-filter-bots = Bots
people-message = Message
people-view-profile = View profile
people-bot = Bot
people-local-time = { $time } · { $place }
people-empty-title = No one matches
people-empty = Check the spelling, or turn a filter off.
people-none-title = No people yet
people-none = People appear here as the workspace loads them.
people-partial = Lists the people Parla has loaded. A very large workspace can have more.

## First run (Welcome, provider picker, first sync) and the tour

onboarding-step = Step { $step } of { $total }
onboarding-step-manual = Step { $step }b of { $total }
onboarding-manual-label = Manual entry
onboarding-step-welcome = Welcome
onboarding-step-provider = Choose provider
onboarding-step-sign-in = Sign in
onboarding-step-pick = Pick workspaces
onboarding-step-sync = First sync
onboarding-step-tour = Tour
onboarding-language = Language
onboarding-language-system = System default
onboarding-sync-title = Setting up { $workspace }
onboarding-sync-body = Fetching only what you need to start. History loads as you scroll.
onboarding-sync-percent = { $percent }%
onboarding-sync-store = Encrypt local store
onboarding-sync-store-opening = Opening
onboarding-sync-channels = Channels and sections
onboarding-sync-channels-count =
    { $count ->
        [one] 1 channel
       *[other] { $count } channels
    }
onboarding-sync-people = People and custom emoji
onboarding-sync-people-count =
    { $count ->
        [one] 1 person
       *[other] { $count } people
    }
onboarding-sync-encrypt-detail = SQLCipher, key in keychain
onboarding-sync-messages = Recent messages
onboarding-sync-messages-count = { $done } of { $total } conversations
onboarding-sync-waiting = Waiting
onboarding-sync-next = NEXT IN LINE
onboarding-sync-done = Done
onboarding-sync-failed = { $workspace } did not finish setting up. Open Parla to retry from the main window.
onboarding-sync-note = Cache is capped per workspace. Change its size in Settings, Privacy and storage.
onboarding-open = Open Parla
# The word the tour passes when a shortcut is not bound; the [none] variants below match it.
tour-keys-unbound = none
tour-tip = Tip { $tip } of { $total }
tour-close = Close tour
tour-skip = Skip tour
tour-back = Back
tour-next = Next
tour-done = Done
tour-sidebar-title = Your conversations
tour-sidebar-body = Channels, direct messages and your sections. Unread ones are bold; collapse a section to tidy it.
tour-rail-title = Your workspaces live here
tour-rail-body =
    { $first ->
        [none] Switch with one click, or add another with the plus button.
       *[other] Switch with { $first } to { $last }, or add another with the plus button.
    }
tour-jump-title = Jump anywhere
tour-jump-body =
    { $keys ->
        [none] Open the quick switcher to find any conversation or person by name.
       *[other] Press { $keys } to find any conversation or person by name.
    }
tour-keys-title = Everything has a shortcut
tour-keys-body =
    { $keys ->
        [none] Open the shortcuts sheet to see every key. Change any of them in Settings, Keymap.
       *[other] Press { $keys } to see every key. Change any of them in Settings, Keymap.
    }
