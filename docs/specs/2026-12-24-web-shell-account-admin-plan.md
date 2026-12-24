# Web shell, account and administration: split plan

Status: proposed 2026-12-24, waiting for approval. Nothing here is built. Ticket
PAR-265 (design drift W-02, W-03, W-20, W-21, W-22, W-23).

**Goal:** the browser app works on a phone, has a top bar, an account page,
members administration and a server status page, and can be installed.

**Extends** `2026-12-05-web-client-design.md` ("W§"). It answers its Q3 and Q8.

**Not here:** the Activity feed itself, sidebar menus, header panels, search
page and offline banner (PAR-241), the new version toast (PAR-248), the server's
own sign-in pages (PAR-246), native phone apps (PAR-064, PAR-065), calls in
Firefox, and any administration beyond the list in "What a browser may
administer".

## What the code does today

Read at `fd434adbe`. Static reading, not run in a browser.

| Finding | State | Where |
| --- | --- | --- |
| W-02 | Confirmed. The sidebar is always drawn at 264px, so 126px is left at 390px. `narrow` only swaps the timeline for an open side panel, below 984px. | `apps/web/src/shell.rs` |
| W-03 | Confirmed. No top bar. Search, Settings and Sign out are three stacked buttons under the sidebar. | `apps/web/src/shell.rs` |
| W-20 | Confirmed. No manifest, icon, service worker or welcome text. The page policy already allows a manifest and a worker from the same site. | `apps/web/web/index.html`, `crates/server/http/src/web_client.rs` |
| W-21 | Confirmed. Settings has Language, Theme and Notifications. The server routes exist and need no wider scope. | `apps/web/src/settings_panel.rs`, `crates/server/base/src/auth/scopes.rs` |
| W-22 | Confirmed. No client has a members screen, desktop included. The server routes exist and need `admin`, which a browser never gets. | `crates/server/http/src/http/{admin,pages}.rs` |
| W-23 | Confirmed. `parla-server doctor` is a command. Over HTTP there are only `/healthz`, `/readyz` and `/metrics`. | `apps/server/src/cli/doctor.rs`, `crates/server/http/src/ops/http.rs` |

The reading also found things the slices must handle:

1. **Touch is already there.** The in-tree `gpui-fast-web` handles touch
   scrolling, tap versus pan, the soft keyboard, the visual viewport and window
   insets. Nothing in it or in `components` handles a long press, and several
   controls appear only on hover. No real phone has been tried.
2. **A session ends with its tab.** The refresh token is in `sessionStorage`.
   "Keep me signed in" (W§7) was never built, so an installed app would ask for
   a sign-in at every launch.
3. **The server remembers a browser for 8 hours.** Its sign-in cookie lets a
   second authorization pass with one click, so a click alone does not prove
   who is there.
4. **Refreshing deletes every access token of the device**, and keeps the scope
   granted at sign-in for as long as the session lives, even after a demotion.
5. **`admin` covers every other scope.** Many ordinary handlers also do more
   for a token that has it (`people.rs`, `conversations.rs`, `bots.rs`,
   `exports.rs`).
6. **The scope table is not applied to sessions.** Only personal tokens are
   checked against it (`extract.rs`); a browser or desktop session is limited by
   each handler. So a list of permitted routes needs a new check.
7. **Two administration routes do not ask for `admin` today.** Approving and
   denying an invite request (`invite_requests.rs`, `approve` and `deny`) check
   only that the token can write and that the person is an owner or admin. The
   scope table says `admin`, but see 6. So an admin's ordinary `chat` browser
   session can already decide requests, and approving one creates an invite.
   Protocol §9.60.4 names no scope either. Slice 6 closes this first.
8. The app and the sign-in pages share an origin. A script running in the app
   could request those pages with the cookie, so a consent button alone is not
   protection either.

## Decisions needed

Each has a recommendation. Slices 1 to 5 do not wait for any of them.

| # | Question | Recommended | Other option | Blocks |
| --- | --- | --- | --- | --- |
| 1 | How does a browser get `admin`? | **On request, for a short time** (below). | At sign-in, as the desktop app does. Simpler, but a 90 day credential with full power sits in browser storage. | 6 to 9 |
| 2 | How long does it last? | **30 minutes**, not renewable, set by the operator. | 15 minutes, or 60. | 6 |
| 3 | What may a browser administer? | **Members, invites and status only.** | Everything `admin` covers, as on the desktop. | 6 |
| 4 | Is "Keep me signed in" part of this work? | **Yes, off by default**, as W§7 designed it. | No. An installed app then asks for a sign-in at each launch. | 10, 11 |
| 5 | Who sees server status? | **Owners of the organization.** | Every workspace admin. | 9 |
| 6 | Calls in Firefox? Decision 5 covers mobile browsers only. | **Stay out.** The app already explains why they do not work. | A separate ticket. | none |

## Administration in a browser

### Which scopes

| Session | Scope | Lives |
| --- | --- | --- |
| Normal browser session | `chat`, as today | access token in memory, refresh token 90 days (unchanged) |
| Administration | `admin`, limited to the routes below | one access token, 30 minutes, memory only, **no refresh token** |

The normal session never changes. It keeps the event socket and every ordinary
request. The administration token is used only by the administration screens.

### Asking for it

1. **Administration** is in the account menu only for an owner or admin,
   according to the role `GET /v1/session` returns. That is a courtesy: the
   server decides.
2. The app sends the page to `/oauth/authorize` with `client_id=parla-web`,
   `scope=admin` and `prompt=login`, with PKCE and `state` as at sign-in. The
   pending request is marked as administration, so its answer can never be
   taken for a new sign-in. During a live call the app asks first, because
   leaving the page ends the call.
3. The server **requires a fresh proof**, whatever its cookie says: password,
   passkey or email code, plus the second factor when the account has one.
4. A **consent page** then says it in plain words, for example: "Parla in this
   browser will be able to manage members and invites for 30 minutes." It names
   the account and the server, with Allow and Cancel. It is a page of its own,
   not today's Continue page, which shows no permissions.
5. The app resumes its `chat` session, then exchanges the code with that
   session's access token attached. The server checks that both belong to the
   same user and the same browser device, and returns only an access token.
6. The app shows that administration is on, when it ends, and **Stop**. On
   expiry, reload or Stop, the screens ask for it again.

Cancel, a refusal or a failure leaves the user signed in as before.

### What a browser may administer

The token is accepted on these rows of the scope table and nowhere else. The
check is new and has one home, `Authed::from_token` (`extract.rs`), which both
requests and the event socket's first frame go through.

- `w/admin/members`, `members.csv`, `members/{u}` and its `sign-out`,
  `force-password-reset` and `reset-second-factor`
- `w/admin/overview`
- `w/admin/invites`, `invites/{id}`, `v1/admin/invites/{id}/resend`, and
  `w/invite-requests/{id}/approve` and `deny`
- `v1/admin/status` (new, slice 9)

Who may do what with invites, and with which token:

| Action | Owner or admin | Member, where the policy lets members invite | Checked today |
| --- | --- | --- | --- |
| Send | `admin` | `chat`, plain members only | scope and role |
| Resend | `admin`, any invite | `chat`, **only invites they made** | scope and role |
| List, revoke | `admin` | no | scope and role |
| Approve, deny a request | `admin` | no | **role only: slice 6 adds the scope** |
| List requests | `chat`: all of them | `chat`: their own | role, unchanged |

The app lists requests with the normal session and decides them with the
administration token. The policy is `invite_workspace`.

Still desktop, API or command line only: exports, ownership transfer, creating
or deleting workspaces, organization accounts and settings, integrations,
webhooks, and reading conversations as an admin. A route added later is refused
until someone adds it to this list.

### Server checks

Every one of these is on the server; none relies on the app.

| When | Check |
| --- | --- |
| Authorize | Only `parla-web` with an exact registered redirect. The user is an owner or admin of the organization or of a workspace in it (`may_admin`). Otherwise the answer is `access_denied`; it is not silently reduced to `chat`. |
| Proof | A sign-in completed **for this request**. The 8 hour cookie does not count. Usual rate limits and lockout. |
| Consent | Bound to this exact request by `authz_digest`, extended with the administration mark. The page refuses requests that are not a top-level navigation (`Sec-Fetch-Mode`, `Sec-Fetch-Dest`), as `opener.rs` does. |
| Exchange | Single use code, 60 seconds, PKCE. The attached `chat` token must be valid, for the same user and a `web` device. The role is checked again. |
| Every request | Token not expired, device not revoked, route on the list, and the **current** role in that workspace. A demoted admin is refused on the next request. |
| Approve or deny an invite request | **New:** `admin_scope` before anything is read or created, then the role as today. Applies to every kind of token. |
| Refresh | Can never return `admin` for `parla-web`. |
| End | Sign out, sign out everywhere and removal of the session end it with its device. A password change ends it too, even where the session itself is kept. |

Storage: the token is a new kind, `elevated`, on the existing device row. A
normal refresh deletes only `access` tokens and leaves it alone. At most one per
device; a new one replaces it. Both back ends, SQLite and PostgreSQL, need it.

Asking, granting, refusing and stopping are written to the server's auth log,
with no token or code in them. Member changes keep their present audit events.

An operator can turn it off: `auth.web_admin`, on by default, with
`auth.web_admin_ttl_s`. Discovery gains `auth.web_admin`. The app shows
Administration only when it is `true`, so an older server, which would reduce
the request to `chat`, is never asked.

### Tests for people who are not admins

Written first, in `crates/server/http/tests/web_client.rs` and a new
`web_admin.rs`. The existing test that a browser asking for `chat admin` at a
normal sign-in still gets `chat` stays as it is.

| Case | Expected |
| --- | --- |
| Member, guest, or deactivated user asks | `access_denied`, no code |
| Admin of workspace A uses the token on workspace B | 403 |
| Admin of another organization on the same server | refused |
| Admin acts on an owner, or invites an admin without being an owner | 403, as today |
| Demoted between consent and exchange | no token |
| Demoted or deactivated with a live token | refused on the next request |
| Owner or admin with a `chat` token approves or denies an invite request | 403 with `detail.scope = "admin"`; the request stays pending, no invite is created and no mail is sent. **Fails today** (200). |
| The same with an administration token, or a desktop `chat admin` session | 200 |
| Member with an `admin` scope token approves or denies | 403, by role |
| `chat` token of an owner or admin on **every** listed route | 403 |
| `chat` token of a member or guest on every listed route | 403, except the next row |
| Member with a `chat` token, where the policy lets members invite | may invite a plain member and resend **their own** invite; 403 to resend another person's, to invite any other role, to list and to revoke |
| The same member where the policy does not | 403 to send and to resend, their own included |
| Administration token on every row **not** listed, ordinary chat routes and the event socket included | 403 |
| Admin with a live server cookie and no fresh proof | asked to sign in, no code |
| Consent form replayed, or made for a normal sign-in | refused |
| Consent requested by a script and not by navigation | refused |
| Exchange with no `chat` token, another user's, a desktop's, or a revoked one | `invalid_grant` |
| Refresh, before and after | `chat` only; the token survives an ordinary refresh |
| Expiry, sign out, sign out everywhere, password change | refused |
| `auth.web_admin` off | not in discovery; a request is refused |

The two "every route" tests walk the scope table, so a new route cannot be
missed. In the app: a member never sees Administration, opening its address
directly shows a refusal and sends no administration request, and the token is
never written to `sessionStorage`, `localStorage` or IndexedDB.

## Layout

### Phone

A window narrower than `LAYOUT_SIDEBAR + LAYOUT_TIMELINE_MIN` (584px) shows one
screen at a time. It needs no new token. Only the width counts, so opening the
soft keyboard never changes the layout.

| Address | Screen |
| --- | --- |
| `#/w/{ws}` | the conversation list |
| `#/w/{ws}/c/{conv}` | the conversation, with a back button |
| thread or side panel open | the panel, with a back button |

The button and the browser's Back do the same. Resizing past the limit keeps the
conversation, scroll position, draft and focus.

### Top bar

Height `LAYOUT_TITLEBAR` (44px), across the window: workspace switcher, search
field (`LAYOUT_TITLEBAR_SEARCH`), live call icon, Activity bell, account avatar.
The avatar opens a menu with Account, Settings, Administration and Sign out. On
a phone the search field becomes a button. Touch targets are at least
`LAYOUT_RAIL_TILE` (44px).

New addresses, so Back and reload work: `#/w/{ws}/account`,
`#/w/{ws}/admin/members`, `#/w/{ws}/admin/invites`, `#/w/{ws}/admin/status` and,
with PAR-241, `#/w/{ws}/activity`. Unknown addresses still open Home.

## Slices

One PR each. Order is value first, then risk. `after` names what must be merged.

| # | Slice | IDs | After | Size |
| --- | --- | --- | --- | --- |
| 1 | Top bar, account menu, new addresses | W-03 | | M |
| 2 | Phone: one screen at a time | W-02 | 1 | M |
| 3 | Phone: touch and keyboard | W-02 | 2 | M |
| 4 | Account: profile and sessions | W-21 | 1 | M |
| 5 | Account: password, two-factor, passkeys, export | W-21 | 4 | M |
| 6 | Server: administration on request | W-22 | decisions 1 to 3 (its step 1 waits for none) | L |
| 7 | Members | W-22 | 1, 6 | L |
| 8 | Invites and roles | W-22 | 7 | M |
| 9 | Server status | W-23 | 7, decision 5 | M |
| 10 | Keep me signed in | W-20 | decision 4 | M |
| 11 | Install as an app | W-20 | 10 | S |
| 12 | Welcome dialog | W-20 | 1, 11 | S |
| 13 | Activity bell | W-03 | 1, Activity from PAR-241 | S |

6 can run beside 1 to 5. So can 10.

**Every slice** also needs: failing tests first; English, Spanish and Catalan
app text and user docs; light, dark and high contrast; keyboard use, focus ring
and the accessibility mirror; `mise run web:shots` before and after; the
`web.wasm` change against the 20 MB budget; CI green. Protocol changes update
`docs/providers/native/protocol.md`. Slices with a new neutral operation add it
to `domain` with `FakeProvider`, with no provider names.

### 1. Top bar, account menu, new addresses

Files: `apps/web/src/{shell,route,root}.rs`, a new `top_bar.rs`.

- [ ] The bar spans the window; the three stacked buttons are gone.
- [ ] The switcher lists the workspaces kept in this tab and switches without a
      new sign-in. Drafts of the one left are still there on return.
- [ ] The live call icon shows only during a call and opens its conversation.
- [ ] Every item works by keyboard, and Escape closes the menu before anything else.
- [ ] No bell until slice 13: nothing is drawn that does nothing.

### 2. Phone: one screen at a time

Files: `apps/web/src/{shell,route}.rs`, `apps/web/tests/shell.rs`.

- [ ] At 390px the list fills the width, then the conversation does.
- [ ] Back by button, browser and Escape agree, in a thread too.
- [ ] 583px and 584px are tested on each side of the limit; resizing keeps the
      draft, scroll position and focus.
- [ ] From 584px up nothing changes: existing baselines are untouched.
- [ ] The hidden screen is absent from the accessibility mirror and paints nothing.

### 3. Phone: touch and keyboard

Files: `components` (message actions, header, sidebar rows), `shell.rs`,
`index.html`, and `third_party/gpui` only if a long press cannot be built above it.

- [ ] First, one day on a real iPhone (Safari) and Android phone (Chrome), with
      the findings in the PR: scroll, tap, soft keyboard, text selection, rotation.
- [ ] Every action that needs hover today has a touch path. A long press opens
      the message menu; a scroll never does.
- [ ] The composer stays above the soft keyboard, and nothing sits under the
      notch or home bar (`viewport-fit=cover` with the window insets).
- [ ] Scrolling meets the existing frame budgets.

### 4. Account: profile and sessions

Files: a new `apps/web/src/account.rs`, `profile_editor.rs`, native provider,
`domain`.

- [ ] Edit the fields `v1/me/profile` accepts; a refusal keeps what was typed.
- [ ] Sessions list with this browser marked. End one, or all others.
- [ ] Ending this one signs out and wipes the local copy, as Sign out does.
- [ ] Works with a `chat` token only; a test proves no wider scope is asked for.

### 5. Account: password, two-factor, passkeys, export

- [ ] Change the password; turn two-factor on and off; recovery codes shown once.
- [ ] Each asks for proof as the server requires, and explains the ten minute
      rule to an account with neither password nor authenticator.
- [ ] Passkeys open the server's own page through its one-time link. The app does
      not add a second passkey screen.
- [ ] Export: request, progress, download.
- [ ] Passwords, codes and secrets never reach a log, storage or the
      accessibility mirror's text.

### 6. Server: administration on request

**Step 1, a commit or PR of its own that can land before the decisions:** approve
and deny require the `admin` scope.

- [ ] A test in `crates/server/http/tests/invite_requests.rs` signs an admin in as
      `parla-web` and gets 403 on both, with the request still pending and no
      invite or mail. It is seen to fail (200) first.
- [ ] `invite_requests.rs`: `admin_scope(&auth)?` is the first line of `approve`
      and `deny`. The role check in the store stays.
- [ ] A desktop admin still approves and denies; the existing tests are unchanged.
- [ ] Protocol §9.60.4 says both need scope `admin` and the role.

**Step 2:** the administration session.

Files: `crates/server/http/src/http/{pages,pages_ui,auth,extract}.rs`,
`crates/server/http/src/auth/oauth.rs`, `crates/server/base/src/auth/scopes.rs`,
`crates/server/store/src/identity.rs`, `crates/core/protocol/src/discovery.rs`,
`apps/server/src/cli/settings.rs`.

- [ ] Every row of "Tests for people who are not admins" is a test that failed first.
- [ ] Normal web and desktop sign-in behave as before; their tests are unchanged.
- [ ] The consent page works without script, in three languages.
- [ ] Protocol §5.1.1 and §5.3, `sign-in.mdx` and the configuration docs updated.
- [ ] A security review by someone other than the author before merge.

### 7. Members

Files: a new `apps/web/src/admin/`, native web sign-in (administration request),
native provider, `domain`.

- [ ] Asking, granting, refusing, expiring and Stop work as in "Asking for it".
- [ ] Search and filter by role and status, page by page, at 10,000 members with
      only visible rows drawn.
- [ ] Sign out, force a password reset, reset the second factor, deactivate and
      reactivate, each with a confirmation naming the person.
- [ ] An action the server would refuse for this admin's rank is not offered, and
      a refusal is shown if it comes anyway.
- [ ] CSV downloads through the app; the token is never in an address.
- [ ] Usable at 390px.

### 8. Invites and roles

- [ ] Invite, list, resend and revoke; approve and deny requests.
- [ ] Change a role, and a guest's end date. Only an owner can make an admin.
- [ ] Changing your own role warns first. If you lose the role, the screens close
      on the next answer.
- [ ] An invite link is shown once and never logged.
- [ ] A plain member allowed to invite by the workspace's policy can do it from
      the app **without** administration, and can resend an invite they made. No
      resend is offered for anyone else's, and no list or revoke.
- [ ] The server gives members no list of their own invites, so the app offers
      their resend beside the invite just sent, until the page is reloaded. A list
      would need a new route; it is not part of this slice.
- [ ] The app sends approve and deny only with the administration token.

### 9. Server status

New `GET /v1/admin/status`, read only, for owners of the organization.

- [ ] Shows version, start time, database and schema state, free disk space, file
      storage, mail, clock and public address, each as fine, warning or failed,
      with what to do.
- [ ] Shares its checks with `doctor`, so both give the same answer.
- [ ] A request never runs an integrity scan or sends mail. Slow results are kept
      for 60 seconds; refresh is a button, not a timer.
- [ ] No paths, host names beyond the public one, keys, addresses of people, or
      raw error text. A test feeds each check a failure with a secret in it.
- [ ] On a server with several organizations, an owner sees nothing about the others.
- [ ] A workspace admin who is not an owner gets 403 and no menu entry.

### 10. Keep me signed in

Files: `crates/providers/native/web/src/storage.rs`, sign-in screen.

- [ ] A tick box, off by default. Off is exactly today's behaviour.
- [ ] On: the refresh token is in IndexedDB, encrypted with a key the page cannot
      export. The 90 day limit does not change.
- [ ] Two tabs refreshing at once do not trip reuse detection, which would revoke
      the session: one tab refreshes at a time (Web Locks), tested in a browser.
- [ ] Sign out, session end and "Remove data" delete the token and its key, in
      every tab.
- [ ] If storage is unavailable or cleared, it falls back to this tab only and says so.
- [ ] An administration token is never kept, whatever this is set to.

### 11. Install as an app

Files: `apps/web/web/`, web build, `web_client.rs`, scope table (public rows).

- [ ] A manifest and Parla icons, served by the server under the app's path,
      correct when the server is mounted under a prefix.
- [ ] **No service worker** unless a target browser refuses to install without
      one. If needed, it caches nothing: a cache would fight the update path (PAR-248).
- [ ] Install is in the account menu when the browser offers it. Safari gets
      written steps.
- [ ] The installed app opens signed in when slice 10 is on, and signs in and
      returns inside its own window when it is not.

### 12. Welcome dialog

- [ ] Shown once per browser after the first sign-in, never over an address that
      opens a message or a call.
- [ ] Offers keep me signed in, notifications and install, only when each is
      possible. The browser's permission prompt appears only after a click.
- [ ] Can be closed by keyboard and never returns.

### 13. Activity bell

- [ ] The bell shows the unread count and opens the Activity screen from PAR-241.
- [ ] The count comes from events, with no polling, and is spoken as text.

## Risks

| Risk | Answer |
| --- | --- |
| A script injected into the app acts as an admin | It can only while administration is on, only on the listed routes. Getting the token needs a fresh proof. The page policy still allows only the site's own scripts. |
| Real phones behave unlike the code suggests | Slice 3 starts with real devices, before the touch work is estimated. |
| The app outgrows 20 MB | Each PR reports its change. The administration screens are last, so they can be cut without losing the rest. |
| Two teams edit `shell.rs` (PAR-241) | Slice 1 lands first; PAR-241 adds its panels to the new bar. |

## Not checked

- The design boards (WebChannel, WebPhoneList, WebPhoneChannel, WebWelcome,
  WebAccount, WebAdmin, WebServerAdmin) were not available. Each slice compares
  with its board before it starts.
- Nothing was tried on a phone, and no test or build was run for this plan.
- Whether each target browser installs an app without a service worker.
