# GitHub

A Parla renderer and side panel that previews github.com links with the
**local GitHub CLI**. The plugin itself has no network grant (`network = []`)
and never sees a GitHub token: everything goes through the host's `exec` API
to `gh`, with the user's own sign-in. It reads, and it can post three things
on a pull request when the user presses a button in its panel (a comment, an
approval and a request for changes) and create an issue from a message.

## What it shows

- Pull requests: title, state, author and base branch, checks summary, review
  decision, change counts, labels and buttons for the panel, checkout command
  and browser.
- Issues: title, state, who opened it and when, comment count and assignees.
- Commits: the first line of the message, author, when and change counts.
- Workflow runs: workflow and run number, state, branch, jobs and their
  durations. A running workflow asks for a refresh every 15 seconds.
- Files at a ref: the linked lines (`#L40` or `#L40-L58`) in a code node with
  line numbers, a language guessed from the file extension and a
  "Show more lines" button.
- Gists: description, owner, file names and the first file as code.

The PR panel has four tabs: Overview (summary and body), Files (file tree and
diff), Checks (one row per check) and Conversation (comments and reviews).
The Conversation tab ends with a reply field: **Reply** posts the text as a
comment, **Approve** and **Request changes** submit a review with the text as
its comment (optional for an approval, required for a request for changes).
Before any of the three runs, Parla asks in its own confirmation window,
which shows the exact `gh` command and the exact text; nothing is posted
until you allow it there, and a no leaves the panel and your text as they
were. A success shows a toast and loads the pull request again; a
refusal by gh shows gh's own first line above the form and keeps the text. Diffs are cut to fit
the host's view limits of 2,000 nodes and 256 KB, with a note when files or
lines were left out.

**Create issue from message**, in the GitHub section of a message's
actions menu, hands the plugin the message's text, its link and its links (an
`issue-draft` submit). The plugin only opens its **New issue** panel with a
form filled in from them: the repositories of the message's GitHub links (or
one typed as `owner/repo`), the first line as the title, the message and its
link as the description. **Create issue** runs `gh issue create`, after the same
confirmation as a reply; the panel then shows the new issue's address.

The description, the comments and the reviews are GitHub-flavoured markdown
and are drawn with the view toolkit (`src/markdown.rs`, parsed with
`pulldown-cmark`): headings, bold, italic and inline code, code blocks with
their language, bullet, numbered and task lists, quotes, GitHub alerts,
tables and rules. Plugin views do not draw images, so an image is its alt
text; HTML comments are dropped and other HTML loses its tags. Only `https`
links on github.com and gist.github.com are clickable; any other link is its
text followed by the address in parentheses. Each text has a share of the
view limits: one that is longer is cut and ends with "Show on GitHub".

A link the plugin cannot parse shows "Cannot preview this link" without
running `gh`. When `gh` is signed out, missing, rate limited or cannot see a
private resource, the card explains why and offers Retry; a signed-out card
also offers to copy `gh auth login`.

## Commands

Only these argv shapes are granted; anything else is refused by the host.
The reads (`allow`) run at any time:

```text
gh pr view <n> -R <owner>/<repo> --json <fields>
gh pr diff <n> -R <owner>/<repo>
gh issue view <n> -R <owner>/<repo> --json <fields>
gh api repos/<owner>/<repo>/<rest>
gh api gists/<id>
gh api -X GET -H 'Accept: application/vnd.github.raw+json' repos/<owner>/<repo>/contents/<path> -f ref=<ref>
gh auth status
```

`gh api` without `-X` is a GET. The one shape with `-f` pins the method to
`GET`, so the ref is passed as a query field: a `?ref=` query or a `..` path
step cannot be smuggled through an argv glob. Owners, repositories, numbers,
shas, refs, paths, fragments and gist ids are all checked before they reach
an argument; injected flags, escapes and path traversal are rejected.

The writes (`write`) run only while the plugin handles something the user
just did in its panel (never while a preview is drawn or refreshed), at most
six times a minute:

```text
gh pr comment <n> -R <owner>/<repo> --body=<your text>
gh pr review <n> -R <owner>/<repo> --approve
gh pr review <n> -R <owner>/<repo> --approve --body=<your text>
gh pr review <n> -R <owner>/<repo> --request-changes --body=<your text>
gh issue create -R <owner>/<repo> --title=<your text> --body=<your text>
```

`--body=**` and `--title=**` in the manifest are free text: each text travels
as the value of that one flag, in one argument, so nothing in it can become
another argument or flag. With two texts, the confirmation shows the title in
the command and the body as the exact text. The form's id carries the repository, the number and the action and
is checked again when the submit arrives; the text comes only from the form.

## Settings

- **Auto-expand previews** (default on): when off, a preview shows one line
  and a Preview button instead of running `gh` immediately.
- **Show code for blob links** (default on): when off, file and gist cards
  show their metadata without downloading content.
- **Max lines** (5–200, default 40): how many lines a code preview shows at
  once; the button adds another step up to 400 lines per card.

Open or running things are cached for 60 seconds; settled pull requests,
issues, commits, blobs at a full sha and failures are cached for 30–600
seconds. Clicks are stateless: their ids carry the target, which is checked
again when the click arrives. Refresh events use a small in-memory map of
open views, because the host's refresh event names only a view.

## URL patterns and limits

```text
github.com/*/*/pull/*
github.com/*/*/issues/*
github.com/*/*/commit/*
github.com/*/*/actions/runs/*
github.com/*/*/blob/*/*  ...  github.com/*/*/blob/*/*/*/*/*/*/*/*/*/*/*
gist.github.com/*
gist.github.com/*/*
```

A renderer pattern's `*` matches one path segment, so blob links need one
pattern per path depth. The 16-pattern manifest limit leaves room for ten
blob patterns: files up to **ten path segments** after the ref are matched.
Deeper paths are not previewed. A fragment such as `#L40` is ignored by
pattern matching and read by the plugin.

A URL path like `blob/feature/foo/README.md` is ambiguous: GitHub cannot tell
whether the ref is `feature` or `feature/foo` either. The plugin takes the
**first path segment as the ref** (`feature`) and the rest as the file path;
refs containing `/` are therefore not previewable.

Message actions are not included in this version: "Preview with GitHub" and
"Create issue from message" need a workspace API the host does not have yet,
and creating an issue would be a write. The setup card's "detected v2.63"
line is omitted too, because the host cannot call an arbitrary plugin export
to report the CLI version.

## Development

Build the guest with `mise run client-plugins:build`, test it with the SDK's fake
host using `mise run client-plugins:test`, and package the three official plugins
with `mise run client-plugins:package`. JSON fixtures under `tests/fixtures/` are
synthetic and contain no real repositories, people or credentials.

Licence: `Apache-2.0 OR MIT`.
