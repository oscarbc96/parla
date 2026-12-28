# Parla web client: design

- Status: draft for owner review (2026-12-05). Choices are the author's proposals unless marked "owner".
- Branch: `feat/web-client`, stacked on `feat/parla-server` (PR #336).
- Normative wire protocol: `docs/providers/native/protocol.md` ("P§"). Server spec: `docs/specs/2026-11-20-server-design.md` ("S§").
- Revises S§2 non-goal "Mobile or web chat clients" (owner request 2026-12-05).

## 1. Intent

Owner: people without the desktop app can work in a Parla Server workspace from a browser.

- It uses the same endpoints as the desktop app (the native provider's protocol).
- It reuses everything it can: domain, store, protocol, call_crypto, i18n, themes and design tokens.
- It keeps the same design.
- It ships in two places:
  1. served by the server itself;
  2. hosted on the marketing site (`site/`), where the user types a server address.
- It absorbs the call guest page (`apps/server/guest-page`). The guest "join call" becomes a route of the web client, and the old page is removed at parity (done: `apps/server/guest-page` is gone and its glue lives in `apps/web/call`; see 8).

## 2. Key question: can the GPUI desktop UI run in a browser?

**Answer: yes. The plan uses the GPUI views on wasm.**

Evidence (gpui-fast snapshot `=0.1.19`, `~/.cargo/registry/src/*/gpui-fast-web-0.1.19`):

1. **There is a browser backend.** The crate `gpui-fast-web` (lib `gpui_web`, 7.4k lines) contains:
   - `WebPlatform`, `WebWindow` and `WebDispatcher`;
   - a canvas text system on cosmic-text plus a browser canvas fallback;
   - an IME mirror textarea, clipboard, keyboard layout, and a fetch HTTP client;
   - WebGPU rendering with an automatic WebGL2 fallback (`WebBackendPreference`).

   It owns one document canvas and supports one top-level window.
2. **We already depend on it.** `gpui-fast-platform 0.1.19` (our `gpui_platform`) has `[target.'cfg(target_family = "wasm")'.dependencies.gpui_web]`. Its `current_platform()` returns `gpui_web::WebPlatform` on wasm, and it offers `single_threaded_web()` and `web_init()`. `gpui-fast-web 0.1.19` and `gpui-fast-wgpu` (wgpu 30) are already in the root `Cargo.lock`.
3. **Single-threaded works on stable Rust.** The workspace sets `gpui_platform` `default-features = false`, so the `multithreaded` feature is off: no `wasm_thread`, no SharedArrayBuffer, no COOP/COEP headers needed. `parking_lot/nightly` only turns on nightly features with `target_feature = "atomics"`, so stable Rust builds it.
4. **gpui-base is wasm-aware.** `gpui-base 0.11.0` handles wasm itself (`web-time`, `instant/wasm-bindgen`, cfg paths). `gpui-fast` core carries wasm target dependencies (getrandom, jiff, uuid).
5. **No idle frames.** The frame loop is on demand: `WebWindow::wake_frame_loop` asks for one `requestAnimationFrame` only when something changed. That fits the "no idle timers, 0 frames idle" budgets.
6. **Same wasm-bindgen as the guest page.** The guest page already pins `wasm-bindgen =0.2.130` and `web-sys =0.3.107`, the same versions as the root lockfile.

**Known gaps of the GPUI web backend.** These are design inputs, not blockers.

| Gap | Effect | Answer |
|---|---|---|
| The GPUI web backend had no accessibility adapter (`a11y_tree_update` was a no-op in `gpui_web/window.rs`) | The canvas is invisible to screen readers; breaks design rule 8 on the web | Phase 3: an AccessKit to hidden-DOM bridge (ARIA tree): the `a11y_dom` crate plus an in-tree patch of the vendored `gpui-fast-web` (`third_party/gpui/patches`), opt-in through an "Enable accessibility" button. Keyboard focus sync and landmarks follow. General release waits for it (Q6) |
| One top-level window | No pop-out threads or separate call windows | In-window panels only |
| `prompt_for_paths` unsupported | No native file dialog | DOM bridge: hidden `<input type=file>` plus drag and drop |
| Empty font database at start | Fonts must load before the window opens | Load Inter from hashed assets with fetch, not `include_bytes!` |
| Text lives in the canvas | No browser find, no browser spellcheck | App search covers find; spellcheck is open |
| Needs WebGPU or WebGL2 | Every current browser | Boot shows "unsupported browser" otherwise |

**The DOM alternative was rejected.** Core crates in wasm plus a hand-written DOM UI would re-implement about 78k lines of `crates/desktop/components`, need a second set of visual baselines, and drift from the design. DOM is used only where a canvas cannot do the job: the guest call surface (video elements), file input, notifications, and the accessibility mirror.

## 3. wasm32-unknown-unknown status of the shared crates

Static analysis; PR 1.0 turns it into a CI check (`mise run web:check`, a `cargo check --target wasm32-unknown-unknown` matrix with `CARGO_TARGET_DIR=target/wasm-check`).

| Crate | Status | What blocks it | Fix |
|---|---|---|---|
| `protocol` | builds | none | none |
| `call_crypto` | builds | none (has wasm target deps) | none |
| `domain` | builds, panics at run time | `std::time::Instant::now()` panics on wasm32-unknown-unknown; pulls `settings` | `web_time::Instant` |
| `store` (trait + `MemoryStore`) | as `domain` | through `domain` and `settings` | none; `MemoryStore` is the phase 1 store |
| `effects` | builds | none (provider round trips as plain async functions over `domain` and `store`; no spawn, timer or clock) | none |
| `store_sqlite` | no | sqlcipher, OpenSSL, files | not on the web; `store_indexeddb` is its browser counterpart |
| `store_indexeddb` | builds (empty on the host) | none; web-sys IndexedDB only on wasm32 | the browser `Store`; see `docs/store-indexeddb.md` |
| `settings` | with problems | `notify` PollWatcher thread, `dirs`, `std::fs` | default feature `fs` holds files and watching; web uses a `localStorage` source |
| `i18n` | with care | `rust-embed` reads disk in debug; `sys-locale` needs `js` | `rust-embed/debug-embed`, `sys-locale/js` on wasm |
| `themes` | builds | `include_bytes!` fonts add 2 MB | load fonts as fetched assets on wasm |
| `write_confirm` | run-time risk | `governor` uses `Instant` | check in PR 1.0 |
| `components` | after gating | `notify`, `tempfile`, `dirs`, `std::fs`, `std::thread`, external editor | default feature `native` holds them |
| `native` provider | no | tokio `rt-multi-thread`/`net`, `tokio-tungstenite`, getrandom 0.3, reqwest builder calls, loopback sign-in | runtime and transport seams (4.2) |
| `chime_signal`, `calls`, `mcp`, plugin host, `ai` | not needed | | not in the web build |

## 4. Architecture and crate layout

```
apps/web/                     package parla_web (MPL-2.0, root workspace member)
  src/lib.rs                  host-testable: router, boot config, server address entry,
                              OAuth redirect state, web root view
  src/boot.rs                 wasm only: #[wasm_bindgen(start)], web_init, fonts, window
  src/dom/                    wasm only: file input, Notification, title/badge, visibility
  web/index.html, web/boot.css  loader shell (CSS variables from docs/design/tokens.css)
  i18n/{en,es,ca}.ftl         namespace "web"
  tests/it.rs
apps/web/call/                package parla_web_call (phase 2): browser call module
crates/providers/native/provider   runtime and transport seams; default feature `desktop`
crates/providers/native/web   `native_web` (new): fetch, WebSocket, timers, spawn_local,
                              redirect sign-in, token store
crates/providers/native/call_guest  (phase 2) guest flow, webinar and MLS group logic,
                              moved from apps/server/guest-page/src
scripts/web/build.sh          bundle build (mise run web:build)
```

### 4.1 Web shell (`apps/web`)

- Boot (plain JS) reads its mode from `<meta name="parla-mode">`: `embedded` (server injects its public URL), `site`, or `guest` (`/call/<code>`); handles `/app/callback/` before GPUI starts; then loads the wasm.
- Guest mode never loads the GPUI module, only the call module (phase 2).
- Routing uses the fragment (`/app/#/w/{ws}/c/{conv}`); no server rewrites needed.
- `WebRoot` is new and lighter than `apps/desktop/src/root_view.rs`, built from `components` (sidebar, rail, header, timeline, message_row, composer, onboarding, sign-in). Shared shell logic moves from `apps/desktop` into `components`, never copied.
- `domain` state runs on GPUI's foreground executor; provider futures run through `spawn_local`.
- `MemoryStore` in phases 1 to 3; settings in `localStorage`.
- Same tokens, themes and metrics; `mise run lint:design` covers `apps/web`.

### 4.2 Native provider seams

- `Runtime` trait (spawn, sleep): desktop on tokio, web on `spawn_local` and `setTimeout`.
- `EventSocket` trait: desktop tokio-tungstenite with `Authorization` (unchanged); web `web_sys::WebSocket` plus the auth first frame (5.3).
- `tokio::time::Instant` becomes `web_time::Instant`; `tokio::sync` stays.
- reqwest stays; desktop-only builder calls are cfg-gated; web API calls use fetch `redirect: "error"`.
- getrandom 0.3 moves to 0.4 (`wasm_js`).
- `sign_in.rs` and `accounts.rs` go behind `desktop`; `native_web` provides `WebSignIn` (full-page redirect) and `WebSecrets`.
- Domain mapping, richtext, errors, auth (PKCE, `parse_callback`, `exchange`, renew), realtime cursor, backoff stay shared.

## 5. Server changes (`apps/server`)

### 5.1 OAuth browser public client

- New client `parla-web`; `AuthConfig` gains `web_client_id` and `web_redirect_uris`.
- Redirects: `https` only, exact match; `{public_url}/app/callback/` when the server serves the client; plus the operator's list; loopback `http://127.0.0.1:{port}/app/callback/` only in development.
- Same PKCE S256, `state`, `iss`, single-use 60 s codes; `device_kind=web`; default scope `chat` (`admin` on request is planned: Q3, section 14).
- Web devices get `web_refresh_ttl_s` (Q3).

### 5.2 Discovery (additive)

- `web_url` = `{public_url}/app/` when served; `auth.web_client_id`; optional `web: { version }`. Behaviour is announced by capabilities, never inferred from versions.

### 5.3 Event socket auth by first frame

- Capability `events_auth_frame`. Without `Authorization` on the upgrade, the first frame must be `{ "type": "auth", "token": "..." }` within 10 s, else close `1008`; bad token closes `4001`/`4003`. Never a token in the URL. Same pattern as the guest socket hello. Handshakes rate-limited per address.

### 5.4 CORS (site copy only, phase 5)

- Config `web_client.origins`, default empty (Q2). Covers discovery, issuer metadata, token and revocation endpoints, `/v1/*`, file routes; never account pages, authorize, ops. Echo allowed `Origin`, `Vary: Origin`, no credentials, Private Network Access answered. Socket checks `Origin`. One axum layer in `http/cors.rs`.

### 5.5 Serving the bundle

- Feature `web-client` replaces `guest-page` (the alias stays for one release, then goes). `build.rs` embeds `apps/web/dist`.
- `src/web_client.rs` (generalised from `guest_page.rs`): `/app/`, `/app/callback/`, `/app/assets/*` (hashed, immutable), `/call/<code>` (phase 2).
- Strict CSP (`script-src 'self' 'wasm-unsafe-eval'`, `frame-ancestors 'none'`, ...), COOP same-origin, no-referrer, nosniff.

### 5.6 HTTPS

- Served copy: same origin, server TLS. Site copy: https only except loopback; browser trust store decides.

## 6. Site hosting (phase 5)

- `mise run web:build` with `PARLA_WEB_MODE=site`; an Astro hook copies `apps/web/dist` into `site/dist/app/`; Pages takes the dist from the latest `web-v*` release asset, verified.
- GitHub Pages cannot send headers: CSP via `<meta>`, frame-busting in boot. Shared origin `oscarbc96.github.io` is unsuitable for token storage (Q1).

## 7. Tokens in the browser

- Access token in memory only. Refresh token, when "keep me signed in": IndexedDB, encrypted with a non-extractable WebCrypto key; otherwise `sessionStorage`.
- Full-page redirect OAuth; PKCE verifier and `state` in `sessionStorage`. Sign-out revokes and clears.

## 8. Guest page absorption (phase 2)

- `apps/server/guest-page/src/{model,webinar,group,support}.rs` move to `crates/providers/native/call_guest`; `strings.rs` becomes en/es/ca catalogs; videocall glue moves to `apps/web/call`; `guest-page.sh` folds into `scripts/web/build.sh`.
- Parity gate: the browser smoke (`server:guest-page-smoke`, which drives the guests on the app build's `/call/<code>`) passes on the new route; then one PR removes `apps/server/guest-page`. Status 2026-12-07: done. The directory, `scripts/server/guest-page.sh`, the `server:guest-page`, `-prepare` and `-check` tasks and the server's `GuestPage` embed (`Config::guest_page`) are removed; the server serves guest call links from the call module of the embedded `apps/web/dist`, and releases build with `--features web-client`. `server:guest-page-interop` is not a gate: it never ran on main and is removed.

## 9. Build and bundle

`scripts/web/build.sh` via `mise run web:build`: cargo deny; `cargo build --locked --target wasm32-unknown-unknown` with profile `web-release`; `wasm-bindgen --target web`; `wasm-opt -Oz`; content-hashed assets; output `apps/web/dist/` (ignored).

## 10. Release (Q4)

Proposed: independent release-please component `web` (`apps/web`, tags `web-vX.Y.Z`, `--latest=false`). The server release embeds the web client from its tag commit; the site serves the newest `web-v*`.

## 11. Tests

- `apps/server/tests/web_client.rs`: redirect rules, `device_kind=web`, discovery, auth frame (success, timeout, bad token, Origin), CSP and assets; CORS in phase 5.
- `native_web`: host tests plus `wasm-bindgen-test` in headless Chromium.
- `native` provider: existing tests pass unchanged behind `desktop`.
- `apps/web/tests/it.rs`: router, boot config, address normalisation, view tests with `FakeProvider`; visual baselines light and dark.
- `mise run web:smoke` (Playwright via bun, outside default gates).
- `mise run web:check` in CI.
- Perf budgets in `apps/web/tests/perf_budget.toml`: size, start paint/content, idle (0 frames, 0 timers), memory, frame scroll/type.
- i18n en/es/ca; docs `site/content/docs/(desktop)/web.mdx`, `server/web-client.mdx`, protocol pages, `docs/providers/native/protocol.md`.

## 12. Phased PR plan

**Phase 1 (stack of four PRs):**

1. **1.0 `build(web)`**: core crates build for wasm32 (`web_time`, `settings/fs`, `components/native`, i18n features, getrandom 0.4); `mise run web:check` and CI job. No user change.
2. **1.1 `feat(server)`**: `parla-web` OAuth client, auth frame plus `events_auth_frame`, discovery fields, `web-client` feature serving `/app/`; tests and protocol docs.
3. **1.2 `refactor(native)`**: `Runtime` and `EventSocket` seams, desktop unchanged; new `native_web`.
4. **1.3 `feat(web)`**: `apps/web`: sign in, channel list, live history, send a message; en/es/ca; docs; perf; smoke. Server-served copy only.

**Later:** phase 2 calls and guest page removal; phase 3 messaging parity plus accessibility bridge; phase 4 IndexedDB store, Web Push, several servers; phase 5 site copy (CORS, origins, PNA, persistent tokens, Pages; blocked on Q1, Q2). `release-web.yml` ships ahead of the phases, with the first `web-v` release. Order changed by the owner on 2026-12-07: calls moved up, the site copy moved last.

## 13. Risks

- Bundle size of GPUI plus wgpu plus gpui-base on wasm is unknown until 1.3 measures it.
- gpui-fast-web is young (0.1.x); exact pins, bugs upstream.
- Accessibility gap until the bridge lands.
- Shared-crate gating must not slow or change desktop; perf suite runs on the seam PRs.

## 14. Owner decisions (2026-12-06)

- Q1: the site copy lives on a dedicated custom domain; phase 5 waits for it.
- Q4: independent `web` release component, tags `web-vX.Y.Z`.
- Q5: `apps/web` and code moved out of the guest page are MPL-2.0.

Owner decisions (2026-12-24, PAR-265):

- Q3: a browser may hold `admin` too, for members administration and server status. The web refresh token lifetime stays 90 days. How the scope is asked for, limited and checked, and "keep me signed in" (section 7, not built yet), are proposed in `2026-12-24-web-shell-account-admin-plan.md` and wait for approval. Until that ships, a browser still gets `chat` only.
- Q8: mobile browsers are in, with a phone layout (same plan). Calls in Firefox were not part of the decision and stay unsupported.

## 15. Open questions for the owner

1. Q1: dedicated origin for the site copy (shared `oscarbc96.github.io` exposes token storage).
2. Q2: servers trust the official site by default, or opt-in (proposed opt-in)?
3. Q3 (answered 2026-12-24, section 14): persistent refresh tokens, web token lifetime, `chat` only or `admin` too?
4. Q4: independent `web` release (proposed) or part of the server?
5. Q5: `apps/web` MPL-2.0, and moving Elastic-2.0 guest page code into MPL-2.0 crates.
6. Q6: release-gate on the accessibility bridge; who upstreams it?
7. Q7: confirm the server spec non-goal change.
8. Q8 (answered 2026-12-24, section 14): Firefox calls and mobile browsers in or out for v1?
9. Q9: ship Inter (about 2 MB) or system fonts?
10. Q10: `/app/` path; rename `crates/desktop` (for example `crates/ui`)?
