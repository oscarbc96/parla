## Composer
composer-placeholder = Write a message
# The draft's placeholder when the conversation is known: "Message #design-system".
composer-placeholder-conversation = Message { $conversation }
# Above the composer: who else is typing here. $count is how many; $first and
# $second are display names (only used for one and two people).
composer-typing =
    { $count ->
        [1] { $first } is typing
        [2] { $first } and { $second } are typing
       *[other] Several people are typing
    }
# The strip above the composer when a plugin's pre-send check found
# something in the draft. $count is how many issues.
composer-presend-chip =
    { $count ->
        [one] Pre-send check: 1 issue
       *[other] Pre-send check: { $count } issues
    }
# After the issue's own text: "… · from Spellguard plugin".
composer-presend-from = from { $plugin } plugin
composer-presend-fix = Fix
composer-presend-send-anyway = Send anyway
composer-presend-edit = Edit
composer-edit-placeholder = Edit message
composer-reply-placeholder = Reply…
composer-reply-in-thread-placeholder = Reply in thread
composer-attach = Attach files
composer-emoji = Add emoji
composer-gif = GIFs
composer-mention = Mention someone
composer-commands = Slash commands
composer-record = Record a clip
composer-send = Send
composer-key-hint = { $send } send { $dot } { $newline } new line
composer-key-enter = enter
composer-edit-key-hint = esc to cancel · { $save } to save
composer-key-cmd-enter-mac = ⌘⏎
composer-key-cmd-enter = Ctrl+⏎
composer-broadcast = Also send to conversation
composer-broadcast-prefix = Also send to
composer-broadcast-to = Also send to { $conversation }
composer-mention-group =
    Group · { $count ->
        [one] 1 person
       *[other] { $count } people
    }
composer-paste-failed = Could not read the pasted image: { $error }
composer-paste-unsupported = Pasting images is not available here yet
composer-open-in-editor = Open in editor
composer-editing-in = Editing in { $editor }
composer-editing-in-default = Editing in your text editor
composer-editing-done = Done
composer-editing-cancel = Cancel
composer-edit-banner = Editing message
composer-save = Save
composer-editor-failed = Could not open the editor: { $error }
composer-link-placeholder = Web address
composer-link-invalid = Enter a web address (http, https or mailto)
composer-link-empty = Enter a link
composer-link-title-add = Add link
composer-link-title-edit = Edit link
composer-link-text-label = Text
composer-link-url-label = URL
composer-link-text-placeholder = Text to show
composer-link-save = Save
composer-link-cancel = Cancel
composer-link-card-label = Link { $url }
composer-link-card-edit = Edit link
composer-link-card-copy = Copy link
composer-link-card-remove = Remove link
composer-link-card-open = Open link
composer-staged-ready = Ready · { $size }
composer-staged-uploading = Uploading · { $size }
composer-staged-uploading-pct = { $done } of { $size } · { $percent }%
composer-staged-failed = Upload failed · { $reason }
composer-staged-cancelled = Upload cancelled
composer-staged-retry = Retry
composer-staged-remove = Remove { $name }
composer-staged-cancel = Cancel upload of { $name }
composer-staged-hint-ready =
    { $count ->
        [one] Sends with 1 file
       *[other] Sends with { $count } files
    }
composer-staged-hint-uploading =
    { $count ->
        [one] Send waits for 1 upload
       *[other] Send waits for { $count } uploads
    }
composer-staged-bar = Uploading { $name }
composer-staged-hint-failed =
    { $count ->
        [one] 1 file was not sent
       *[other] { $count } files were not sent
    }
format-bold = Bold
format-italic = Italic
format-underline = Underline
format-strike = Strike through
format-code = Code
format-code-block = Code block
format-quote = Quote
format-bullet-list = Bulleted list
format-numbered-list = Numbered list
format-link = Link
slash-usage-remind = /remind <me|@person|#conversation> <what> <when>
slash-usage-dnd = /dnd [<minutes>m|<hours>h|off]
slash-usage-status = /status [:emoji:] [text], or /status clear
slash-usage-away = /away
slash-usage-active = /active
slash-usage-invite = /invite @person [@person ...] [#channel]
slash-usage-topic = /topic <text>
slash-usage-leave = /leave
slash-usage-mute = /mute
slash-usage-msg = /msg <@person|#channel> [text]
slash-usage-me = /me <text>
slash-usage-collapse = /collapse
slash-usage-expand = /expand
slash-usage-shrug = /shrug [text]
slash-usage-gif = /gif [search]
slash-desc-remind = Set a reminder for you or someone else
slash-desc-dnd = Pause notifications for a while
slash-desc-status = Set or clear your status
slash-desc-away = Mark yourself as away
slash-desc-active = Mark yourself as active
slash-desc-invite = Invite people to a channel
slash-desc-topic = Set the channel topic
slash-desc-leave = Leave the channel
slash-desc-mute = Mute or unmute this conversation
slash-desc-msg = Message a person or channel
slash-desc-me = Send an action line, like "/me waves"
slash-desc-collapse = Hide images and link previews in this conversation until clicked
slash-desc-expand = Show images and link previews in this conversation again
slash-desc-shrug = Append a shrug to your message
slash-desc-gif = Search GIFs and send one
slash-header-matching = Matching “/{ $query }”
slash-header-all = Commands
slash-source-builtin = Built in
slash-source-workspace = Workspace
slash-source-plugin = Plugin · { $plugin }
slash-hint-move = move
slash-hint-complete = complete
slash-hint-run = run
slash-hint-close = close
completion-hint-insert = insert
completion-people = People
completion-channels = Channels
completion-emoji = Emoji
completion-matching = Matching “{ $query }”
slash-unsupported = /{ $name } is not supported in Parla
slash-unknown-name = No person or conversation is named { $name }
slash-not-here = /{ $name } works only in a channel
slash-not-in-thread = /{ $name } does not work in a thread
slash-app-no-answer = /{ $name } did not answer. Try again.
slash-app-failed = /{ $name } failed: { $error }
slash-remind-repeat-unsupported = This provider cannot keep repeating reminders
slash-remind-others-unsupported = This provider cannot remind other people or conversations
composer-send-later-files = Send later is not available while files are attached
slash-plugin-failed = { $plugin } could not run /{ $name }: { $error }
slash-plugin-args-too-long = /{ $name } takes at most { $max } bytes of arguments
slash-note-label = { $plugin }, only you see this
slash-note-dismiss = Dismiss
composer-code-language = Language of this code block: { $language }
composer-code-language-search = Search languages
composer-code-language-none = No languages match
