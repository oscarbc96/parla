# GitHub plugin strings, from its settings card and the plugin browser. The
# plugin package carries them; the client only resolves keys from this
# catalog, never from its own.
# unused-ok: about settings-title settings-description setting-auto-expand setting-show-code setting-max-lines setting-max-lines-decrease setting-max-lines-increase exec-label exec-help exec-placeholder exec-save exec-clear exec-saved exec-not-absolute exec-not-found exec-directory exec-not-executable gh-status-invalid gh-status-not-found gh-status-found gh-status-missing gh-permissions-heading gh-gh-line gh-writes-line gh-your-text gh-patterns-heading gh-panel gh-clipboard network-heading network-line network-writes
about = Previews pasted GitHub links over the GitHub API.
settings-title = GitHub
settings-description = Shows GitHub pull requests, issues, commits and files as previews under messages. It uses the GitHub API with your own sign-in, and can post a reply or a review after you confirm it.
setting-auto-expand = Auto-expand previews
setting-show-code = Show code for file links
setting-max-lines = Max lines
setting-max-lines-decrease = Decrease max lines
setting-max-lines-increase = Increase max lines
exec-label = gh path
exec-help = The GitHub CLI Parla may run. Leave empty to use the one found on your login PATH.
exec-placeholder = /usr/local/bin/gh
exec-save = Save path
exec-clear = Use detected path
exec-saved = Path saved
exec-not-absolute = Give the full path, starting with / or ~/ (for example ~/.local/share/mise/shims/gh).
exec-not-found = Nothing exists at that path.
exec-directory = That path is a folder. Give the path to the gh program itself.
exec-not-executable = That file is not an executable program.
gh-status-invalid = gh path can't be used
gh-status-not-found = gh not found
gh-status-found = gh found at
gh-status-missing = gh was not found. Install the GitHub CLI or give its path below.
gh-permissions-heading = This plugin can run these commands as you
gh-gh-line = Talks to GitHub through gh, as you. Parla never sees or stores a GitHub token.
gh-writes-line = It can also post as you, only when you press a button in its panel or window. Parla asks before each post:
gh-your-text = your text
gh-patterns-heading = Shows previews for
gh-panel = Opens a side panel
gh-clipboard = Copies to the clipboard when you press a copy button
network-heading = This plugin talks to GitHub for you
network-line = It uses api.github.com and github.com over HTTPS with your GitHub sign-in. The token stays in your system keychain.
network-writes = It can post as you, only after a confirmation step in its own panel.
