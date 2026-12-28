# GitHub

A Parla renderer and side panel that previews github.com links over GitHub's
REST API. The plugin has a network grant for `api.github.com`, `github.com`
and `raw.githubusercontent.com`; it runs no local program. Sign-in uses
GitHub's OAuth device flow, and the token is kept in the system keychain
through the host's `secrets` API.

## What it shows

- Repositories (`github.com/<owner>/<repo>`): description, stars, forks,
  language, last update, topics and the first lines of the README, with **Show
  more** and **Show less** in place. A click on the card opens the repository. A
  repository GitHub does not show stays a plain link.
- Pull requests: title, state, author and base branch, checks summary, review
  decision, change counts, labels and buttons for the checkout command and
  browser. A click on the card, or Enter while it has focus, opens the panel.
- Issues: title, state, who opened it and when, comment count and assignees.
  A click on the card, or Enter while it has focus, opens the issue in the
  browser.
- Commits: the first line of the message, author, when and change counts.
- Workflow runs: workflow and run number, state, branch, jobs and their
  durations. A running workflow asks for a refresh every 15 seconds.
- Files at a ref: the linked lines (`#L40` or `#L40-L58`) in a code node with
  line numbers, a language guessed from the file extension and a
  "Show more lines" button.
- Gists: description, owner, file names and the first file as code.

The PR panel opens at once with a loading state and a progress step beside the
host's spinner ("Loading pull request #N…", "Loading N changed files…"). The
header, description and conversation arrive after the first wave of requests;
the Files and Checks tabs show skeletons until the second wave lands. Refresh
and posts keep the content on screen, say "Updating…" and swap it in once.
GETs send `If-None-Match` and reuse the stored body on a 304 (an in-memory
cache of at most 48 entries and 4 MB, emptied when the token changes).

The PR panel has four tabs: Overview (summary and body), Files (file tree and
diff), Checks (one row per check) and Conversation (comments and reviews).
The Conversation tab ends with a reply field: **Reply** posts the text as a
comment, **Approve** and **Request changes** submit a review with the text as
its comment (optional for an approval, required for a request for changes).

Only the actions the pull request's state and the user allow are offered
(`src/permissions.rs`, from `viewerDidAuthor`, `viewerCanClose`,
`viewerCanReopen`, `repository.viewerPermission` and `isArchived`, read with the
viewed state of the files): a closed one offers Reopen, your own offers no
review, and merging and re-running need write access. Without that answer only
Reply is offered.

Every write first draws a confirmation step in the panel. **Post** sends it,
**Keep editing** leaves the text where it was. A success shows a toast and
loads the pull request again; a refusal shows GitHub's own first line above
the form and keeps the text. Diffs are cut to fit the host's view limits of
2,000 nodes and 256 KB, with a note when files or lines were left out.

**Create issue from message**, in the GitHub section of a message's
actions menu, hands the plugin the message's text, its link and its links (an
`issue-draft` submit). The plugin only opens its **New issue** panel with a
form filled in from them: the repositories of the message's GitHub links (or
one typed as `owner/repo`), the first line as the title, the message and its
link as the description. **Create issue** draws the same confirmation, then
posts with the API; the panel then shows the new issue's address.

The description, the comments and the reviews are GitHub-flavoured markdown
and are drawn with the view toolkit (`src/markdown.rs`, parsed with
`pulldown-cmark`): headings, bold, italic and inline code, code blocks with
their language, bullet, numbered and task lists, quotes, GitHub alerts,
tables and rules. Plugin views do not draw images, so an image is its alt
text; HTML comments are dropped and other HTML loses its tags. Only `https`
links on github.com and gist.github.com are clickable; any other link is its
text followed by the address in parentheses.

## Sign in

The first preview asks for a sign-in. The official package carries Parla's own
GitHub OAuth app client ID: it is public, built in, and the plugin never asks
the user for another one. The client secret is not needed or used. Builds made
without it can pass `PARLA_GITHUB_CLIENT_ID=<id>`; a missing ID shows a
configuration message instead of asking the user.

The panel shows a device code. Open <https://github.com/login/device>, enter
the code and authorize Parla. The plugin polls the token endpoint every few
seconds, stores the access token in the system keychain and shows the
signed-in state. **Sign out** deletes the token. A revoked or expired token
returns the next preview to the sign-in card. A private org repo that stays
invisible because the org restricts OAuth Apps or requires SAML gets a
**Manage GitHub access** button on its card, opening the authorized-app page.

## The API it calls

All requests are HTTPS to `api.github.com`, plus the two device-flow forms on
`github.com`. Reads are GETs:

```text
GET    /repos/<owner>/<repo>
GET    /repos/<owner>/<repo>/readme
GET    /repos/<owner>/<repo>/pulls/<n>
GET    /repos/<owner>/<repo>/pulls/<n>/files
GET    /repos/<owner>/<repo>/pulls/<n>/reviews
GET    /repos/<owner>/<repo>/pulls/<n>              (unified diff)
GET    /repos/<owner>/<repo>/issues/<n>
GET    /repos/<owner>/<repo>/issues/<n>/comments
GET    /repos/<owner>/<repo>/commits/<sha>/check-runs
GET    /repos/<owner>/<repo>/commits/<sha>/status
GET    /repos/<owner>/<repo>/commits/<sha>
GET    /repos/<owner>/<repo>/actions/runs/<id>
GET    /repos/<owner>/<repo>/actions/runs/<id>/jobs
GET    /repos/<owner>/<repo>/contents/<path>?ref=<ref>
GET    /gists/<id>
```

The three writes are POSTs and run only after the panel's confirmation step:

```text
POST /repos/<owner>/<repo>/issues/<n>/comments
POST /repos/<owner>/<repo>/pulls/<n>/reviews
POST /repos/<owner>/<repo>/issues
```

Owners, repositories, numbers, shas, refs, paths, fragments and gist ids are
all checked before they reach a URL; injected flags, escapes and path
traversal are rejected.

## Settings

- **Auto-expand previews** (default on): when off, a preview shows one line
  and a Preview button instead of calling GitHub immediately.
- **Show code for blob links** (default on): when off, file and gist cards
  show their metadata without downloading content.
- **Max lines** (5–200, default 40): how many lines a code preview shows at
  once; the button adds another step up to 400 lines per card.

Open or running things are cached for 60 seconds; settled pull requests,
issues, commits, blobs at a full sha and failures are cached for 30–600
seconds. Clicks are stateless: their ids carry the target, which is checked
again when the click arrives. Refresh events use a small in-memory map of
open views and of the device flow being polled.

## URL patterns and limits

```text
github.com/*/*
github.com/*/*/pull/*
github.com/*/*/issues/*
github.com/*/*/commit/*
github.com/*/*/actions/runs/*
github.com/*/*/blob/*/*  ...  github.com/*/*/blob/*/*/*/*/*/*/*/*/*/*
gist.github.com/*
gist.github.com/*/*
```

A renderer pattern's `*` matches one path segment, so blob links need one
pattern per path depth. The 16-pattern manifest limit leaves room for nine
blob patterns: files up to **nine path segments** after the ref are matched.
Deeper paths are not previewed. A fragment such as `#L40` is ignored by
pattern matching and read by the plugin.

A URL path like `blob/feature/foo/README.md` is ambiguous: GitHub cannot tell
whether the ref is `feature` or `feature/foo` either. The plugin takes the
**first path segment as the ref** (`feature`) and the rest as the file path;
refs containing `/` are therefore not previewable.

## Development

Build the guest with `mise run client-plugins:build`, test it with the SDK's fake
host using `mise run client-plugins:test`, and package the three official plugins
with `mise run client-plugins:package`. JSON fixtures under `tests/fixtures/` are
synthetic and contain no real repositories, people or credentials.

Licence: `Apache-2.0 OR MIT`.
