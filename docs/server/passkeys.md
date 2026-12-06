# Passkeys

Parla Server supports passkeys (WebAuthn) for sign-in. This page says what is
implemented, how the ceremonies are bound and what is deliberately left out.

## When they are offered

Passkeys need a secure context. Discovery lists `passkey` in `auth.methods`,
and the sign-in pages show the passkey button, only when `server.public_url`
is `https` or a loopback address (`127.0.0.1`, `localhost`, `[::1]`). The
relying party id is the host of the public URL and the expected origin is its
scheme, host and port. A passkey made for one public URL does not work after
the URL's host changes.

## What is implemented

A narrow subset, written in the server and checked by tests with a software
authenticator:

- Registration with `none` attestation. No attestation chain is verified, so
  a passkey proves possession of a key, not the make of the authenticator.
- Assertion for ES256 (ECDSA over P-256 with SHA-256, COSE algorithm -7),
  using the RustCrypto `p256` crate (MIT or Apache-2.0). Ed25519 is not
  offered: it would need another signature crate and every mainstream
  authenticator supports ES256.
- A small CBOR reader for the attestation object and the COSE key: definite
  lengths only, no tags or floats, depth, item count and string sizes capped.

Every ceremony checks the challenge (single use, valid for two minutes, held
in memory, at most 4096 at a time, bound to the browser session or, for the
API, to the user and device), the origin, the relying party id hash, the
user-present flag and the user-verified flag (always required), and for an
assertion the signature over the authenticator data and client data hash.
A signature counter that is in use must increase; a counter that does not is
treated as a cloned authenticator and refused. A credential id can be
registered once, by one user. A user may hold up to 20 passkeys.

## Signing in

On the sign-in page the button "Sign in with a passkey" asks the browser for
an assertion and posts it to `POST /webauthn/options` and
`POST /webauthn/assert` (cookie session, `X-CSRF-Token` header). Because
user verification is required, a passkey is a complete sign-in on its own and
also satisfies a second-factor requirement: on the second-factor page the same
button finishes a half-signed-in session when the passkey belongs to the same
user. Failures count against the per-address throttle.

## Managing passkeys

Native clients call the API (bearer token, never a personal access token):

| Call | Purpose |
| --- | --- |
| `POST /v1/me/passkeys/options` | Registration options and a challenge. |
| `POST /v1/me/passkeys` | Finish registration: `{ id, client_data_json, attestation_object, name? }`, all base64url. `201` with the passkey; `409` for a credential id already registered; `401` for a failed ceremony. |
| `GET /v1/me/passkeys` | `{ items: [{ id, name, created, last_used, user_verified }] }`. |
| `PATCH /v1/me/passkeys/{id}` | Rename: `{ name }`. |
| `DELETE /v1/me/passkeys/{id}` | Remove. `409` when it is the account's only way to sign in (no password and no other passkey). |
| `POST /v1/me/passkeys/link` | `{ url, expires_in_s }`: a link, valid once for two minutes, that opens the management page in a browser. Needs a recent sign-in or `POST /v1/me/reauth`. |
| `POST /v1/me/reauth` | `{ password }`: confirms the password for ten minutes. Registering a passkey and minting the link answer `403` without a sign-in or confirmation in the last ten minutes. `204`; `403` for a wrong password. |

The management page (`/security/passkeys`) lists passkeys, renames and
removes them with plain forms, and adds one with the same script. It is
reached only through such a link.

## The script and the policy

Pages stay free of script. The sign-in, second-factor and management pages
load one file, `GET /static/passkey.js`, from the server itself; there is no
inline script. Only those pages send a policy with `script-src 'self'` and
`connect-src 'self'` (in addition to the usual one); every other page keeps
`default-src 'none'`.
