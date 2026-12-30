## Files and uploads
file-deleted = File deleted
file-click-to-show = Click to show
file-download = Download
file-play-inline = Play inline
file-attachments =
    { $count ->
        [one] 1 attachment
       *[other] { $count } attachments
    }
file-attachments-hide = Hide attachments
file-attachments-show = Show attachments
file-download-all = Download all
file-scroll-previous = Scroll to earlier attachments
file-scroll-next = Scroll to later attachments
file-saved = Saved { $name }
file-show-in-folder = Show in folder
toast-dismiss = Dismiss notification
toast-link-copied = Link copied
toast-email-copied = Email address copied
toast-text-copied = Text copied
size-bytes = { $value } B
size-kb = { NUMBER($value, minimumFractionDigits: 1) } KB
size-mb = { NUMBER($value, minimumFractionDigits: 1) } MB
size-gb = { NUMBER($value, minimumFractionDigits: 1) } GB
upload-not-a-file = { $name } is not a file
upload-too-large = { $name } is larger than 1 GB and was not uploaded
upload-unreadable = { $name } cannot be read: { $error }

## Clips
clip-play = Play
clip-downloading = Downloading...
clip-opening = Opening...
clip-pause = Pause
clip-resume = Resume
clip-open-in-browser = Open in browser
clip-error-no-source = No playable source.
clip-error-download = Download failed: { $detail }
clip-error-unsupported = Playback is not supported on this system yet.
clip-error-file-missing = The file is missing.
clip-error-path = The file path cannot be opened.
clip-error-thread = The player must open on the main thread.
clip-error-no-item = The file has nothing playable.
clip-error-decoder = The decoder failed.
clip-error-decoder-detail = The decoder failed: { $detail }
clip-mute = Mute
clip-unmute = Unmute
clip-captions = Captions
clip-captions-chip = CC
clip-speed-label = Playback speed, { $speed }
clip-speed-value = { $fraction ->
    [whole] { $whole }x
   *[other] { $whole }.{ $fraction }x
}
clip-seek-value = { $position } of { $total }
clip-volume-value = { $percent }%
clip-captions-error = Captions could not be loaded.
clip-transcript = Transcript
clip-seek = Position
clip-volume = Volume
clip-open-in-viewer = Open in viewer
clip-full-screen = Full screen
clip-exit-full-screen = Exit full screen

## Rich text
rich-open-in = Open in { $provider }
rich-actions-disabled = Interactive app controls open in the browser
rich-unsupported = Unsupported block
rich-unsupported-text = Unsupported block: { $text }
rich-image = [image]
rich-image-alt = [image: { $alt }]

## Sign-in
sign-in-back = Back
sign-in-pick = Pick a workspace
sign-in-wordmark = Parla
sign-in-independent = Parla is independent and not affiliated with any chat service.
sign-in-consent = I understand and accept
sign-in-private = Private window
sign-in-browser-note = This is your workspace's own sign-in page, shown in an isolated webview that is destroyed afterwards.
sign-in-keychain = Saved to your keychain only
sign-in-other-host = You typed { $typed }. The sign-in page of this server is on another host:
sign-in-other-host-label = You typed { $typed }. The sign-in page of this server is on another host: { $host }
sign-in-other-host-hint = Continue only if you trust this host. Nothing opens until you do.
sign-in-other-host-continue = Continue
sign-in-manual-title = Paste your session
sign-in-show-secret = Show
sign-in-hide-secret = Hide
sign-in-paste-secret = Paste
sign-in-where = Where to find them
sign-in-aside-title = Sign in as you normally do
sign-in-aside-body = Use the page on the right exactly like your browser. When you land in your workspace, Parla picks up the session and closes this window.
sign-in-aside-step-address = Workspace address
sign-in-aside-step-signin = Sign in on the page
sign-in-aside-step-signin-detail = Email, SSO or magic link all work
sign-in-aside-step-pick = Choose workspaces
sign-in-aside-keeps = What Parla keeps
sign-in-aside-keeps-session = Session token and cookie
sign-in-aside-keeps-list = Your workspace list
sign-in-aside-keeps-password = Your password, ever
sign-in-aside-info = The password stays inside this page. Credentials go straight to your system keychain, never to a server of ours.
sign-in-aside-manual = Enter manually instead
file-list = List
list-loading = Loading list
list-load-error-title = Couldn't load the list
list-load-error-hint = Check your connection, then try again.
list-untitled = Untitled list
list-open-browser = Open in browser
list-viewer-title = List
list-too-large-title = This list is too large to show here
list-too-large-hint = Use the service's own app to see it.
list-filter-placeholder = Filter rows
list-rows =
    { $count ->
        [one] 1 row
       *[other] { $count } rows
    }
list-rows-filtered = { $shown } of { $total }
list-truncated = Only the first { $count } rows are shown
list-no-match-title = No rows match
list-no-match-hint = Try a different filter.
list-no-rows-title = This list has no rows
list-sort-none = not sorted
list-sort-asc = sorted ascending
list-sort-desc = sorted descending
list-column-label = { $column }, { $state }
list-check-on = Checked
list-check-off = Not checked
list-link-open = Open { $url }
list-date-today = Today
list-date-tomorrow = Tomorrow
list-date-yesterday = Yesterday
list-date-overdue = Overdue: { $date }
list-in-channel = in #{ $channel }
file-canvas = Canvas
app-form-submit = Submit
app-form-cancel = Cancel
app-form-choose = Choose
app-form-required = Required
app-form-text-placeholder = Type your answer
app-form-email-placeholder = name@example.com
app-form-link-placeholder = https://example.com
app-form-number-placeholder = Enter a number
app-form-time-placeholder = HH:MM
app-form-missing = Fill in this field.
app-form-time-invalid = Enter a time as HH:MM.
app-form-unsupported = Parla can’t show this field.
app-form-blocked = This form has a required field Parla can’t show. Fill it in with the service’s own app.
app-form-remove = Remove { $item }
app-date-previous-month = Previous month
app-date-next-month = Next month
app-control-more = More actions
app-control-confirm-title = Are you sure?
app-control-confirm-ok = OK

## Files page
sidebar-files = Files
files-page-title = Files
files-page-close = Close files
files-filter-type-label = Filter by type: { $kind }
files-filter-person-label = Filter by person: { $person }
files-type-all = All types
files-type-image = Images
files-type-video = Videos
files-type-audio = Audio
files-type-pdf = PDFs
files-type-snippet = Snippets
files-type-other = Other
files-person-anyone = Anyone
files-person-me = You
files-person-search = Search people
files-person-search-label = Search people to filter files by
files-workspace-empty-title = No files match
files-workspace-empty-hint = Try another type or person.
files-workspace-none-title = No files yet
files-workspace-none-hint = Files shared in this workspace show up here.
files-load-older = Look further back
