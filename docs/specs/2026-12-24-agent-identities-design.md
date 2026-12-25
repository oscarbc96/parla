# Agent identities and asks: design

- Status: exploration, draft for owner review (2026-12-24). Everything is the author's proposal unless marked "owner".
- Branch: `spike/agent-identities`. The code on it is throwaway evidence, not the implementation.
- Applies to Parla Server only (provider codename `native`).

## 1. Intent

Owner: I launch an agent to do something. It gets blocked, or needs something from a person, and it can message that person in Parla, for example to ask an engineer. Agents register through OIDC, like federated identity. It must work as a public feature and also be restrictable for an enterprise.

Success looks like this: a job in CI needs a decision, Bob gets a direct message saying what it is, who launched it and what it needs, Bob taps an answer, and the job continues. Nobody created or stored a secret.

**Failure even if it works:** Bob cannot tell who is behind an agent, cannot stop it, or strangers' agents can spam or map the company.

## 2. What exists today

| Need | Today | Gap |
|---|---|---|
| An agent as a chat member | Bots: `is_bot`, an owner, retired when the owner leaves | No trace of what vouches for it, nor which run is speaking |
| Limited credentials | Scoped bot tokens with expiry | Always a copied secret; no exchange from an outside identity |
| Ask with buttons | `actions` blocks, clicks delivered as `interaction` | A click needs a live socket or a webhook, so an agent that stopped misses it |
| OIDC | None, for people or programs | Issuer discovery, signature checks, trust rules |
| Outbound safety | One guarded fetcher (address rules, limits) | Needs a JSON kind; reused as is otherwise |
| Restriction | Workspace permissions, organisation settings | No setting for outside agents |
| The recipient's say | Mute, do not disturb | No accept, decline or block for a first contact |
| Audit | Access logs only, which are explicitly not an audit log | Agent events in the server's action record, with export for enterprises |

So this is mostly an identity and consent feature. Messaging is already there.

## 3. Model

Three things are kept apart, because mixing them is what makes agent bots untrustworthy:

- **Agent**: a stable member ("Release agent"). It is a bot with one more way to sign in (see "One account, three ways to get a token" below). One agent serves many runs, so launching 500 jobs does not create 500 members (the limit is 100 bots per workspace).
- **Sponsor**: the person accountable for it, always shown. This is the existing bot owner. When the sponsor leaves, the agent stops.
- **Run**: one execution, with a label and an optional link ("release.yml #812"). Shown on each ask, kept with the session, never a member.

An agent acts as itself. It never posts as its sponsor and gains none of the sponsor's access.

### One account, three ways to get a token

Owner (2026-12-25): are an agent, a bot and an app not the same thing in the end? Yes, on the server they are: a `users` row with `is_bot` and a `bots` row with an owner. Only the way to get a token differs.

| Called | Gets its token from | Extra data |
|---|---|---|
| Bot | A token its owner copies | None |
| App | An OAuth install (`integrations`) | Its client and granted scopes |
| Agent | An outside OIDC token | A role: trusted claims, reach, session length |

So a role is settings on a bot, not a second object beside it. Its name is the bot's handle and its sponsor is the bot's owner. Creating, renaming, the picture, taking over, deleting and the limit of 100 bots are what bots have today. People still see AGENT or APP, because it matters to them whether a program was installed or signed in by itself. The guest rule and the channel limits apply to bots with a role; other bots do not change (decided 2026-12-25).

**Owner (2026-12-24): an agent is like any other person, not only a sender of asks.** So it has a profile and presence, can be found, mentioned and messaged first, holds normal conversations, and takes part in channels, threads, reactions and files. Its access follows membership, as a person's does:

| | Registered agent | Approved outside agent |
|---|---|---|
| Like | A member | A guest |
| Direct messages | Both ways, with anyone | Both ways, with people who accepted it |
| Public channels | Finds and joins them | Only where invited |
| Private channels | Only where invited | Only where invited |
| People directory | Yes | Only people it shares a conversation with |

An admin can narrow this for each rule. Four differences from a person stay: the agent badge with its sponsor is always visible, it is never an admin, anyone can block it, and it stops when its sponsor leaves. Today's bots are narrower than this: the spike's agent was refused the member and channel lists for lack of scopes, and bots cannot read public channels they have not joined. Whether a bot can hold the guest role is still to be checked.

## 4. Three ways in

| Path | Who | Proof | Result |
|---|---|---|---|
| **Launched by me** | An agent on my own machine | My signed-in Parla app mints a short-lived token for my agent | No OIDC needed; sponsor is me |
| **Federated** | CI, cloud jobs, Kubernetes, a company's agent platform | An OIDC token signed by an issuer the workspace trusts | Matched against a rule that names the agent, sponsor and scopes |
| **Outside** | Any agent with a verifiable issuer | The same OIDC token, but no rule matches | A request that a person must approve; no access until then |

The federated and outside paths are one endpoint. Policy decides the outcome, so "public" and "enterprise" are the same code with different settings.

### The exchange

`POST /oauth/token` with `grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer`, `assertion=<token>`, `workspace=<id>`. This is RFC 7523. The answer is an access token for at most one hour, with no refresh token: the agent exchanges again.

The standard was chosen over a custom endpoint because the draft for enterprise cross-app access ([ID-JAG](https://www.ietf.org/archive/id/draft-ietf-oauth-identity-assertion-authz-grant-06.txt)) uses the same grant. An identity provider could then control which agents reach Parla without a new door. It is still an Internet-Draft, so nothing in the first phases depends on it. The IETF draft on [agent identity](https://datatracker.ietf.org/doc/html/draft-ietf-wimse-aims-01) points the same way: reuse OAuth.

Checks, in order:

1. The unverified issuer must be allowed by the workspace. Otherwise stop, with no network request.
2. Discovery and keys come through the guarded fetcher; the discovered issuer must be identical.
3. RS256 or ES256 only, decided by the key and not by the token header.
4. The audience must be this server's public URL. Expiry is required, lifetime is at most one hour, and each token works once. The last two are defaults that an admin can change for an issuer.
5. A rule must match every claim exactly. No wildcards in the first version.

For GitHub Actions, rules should match `repository_id` and `repository_owner_id`, never names alone: a renamed or deleted repository's name can be taken by someone else. A `job_workflow_ref` or `ref` condition is offered by default, otherwise any workflow in the repository, including one on an unreviewed branch, can be the agent. See [GitHub's claim reference](https://docs.github.com/en/actions/reference/security/oidc).

### Roles, as in AWS

Owner (2026-12-24): work like GitHub Actions jobs reaching AWS, with access given to channels and groups. The "rule" elsewhere in this document is therefore a **role**: who may assume it, and what it reaches.

| AWS | Parla |
|---|---|
| IAM OIDC provider | Trusted issuer |
| Role | Agent role, which is the agent people see |
| Trust policy | `trust`: conditions on the token's claims |
| Permission policy | `access`: channels, groups, people, actions |
| `AssumeRoleWithWebIdentity` | The exchange above, plus `role=release-agent` |
| Session name | The run, taken from verified claims such as `run_id` |
| Permission boundary | The organisation ceiling |

Owner (2026-12-24): GitHub Actions is only an example. Nothing in the server may be specific to one provider: an issuer is a URL with published keys, and a role's trust is a set of claims. Provider knowledge lives only in admin form presets (which claims are stable) and in small client helpers that fetch the token. The spike breaks this in one place: it accepts a role only with a `sub` or `repository_id` claim. The real check is "at least one claim that identifies the subject", chosen for each issuer.

An agent with no OIDC issuer has two ways in: its launcher's Parla session, or an ordinary bot token with the same role and limits.

```yaml
# Example with GitHub Actions
role: release-agent
sponsor: alice
trust:
  issuer: https://token.actions.githubusercontent.com
  claims: { repository_id: "456789", ref: refs/heads/main }
access:
  channels: { "#releases": write, "#incidents": read }
  groups: [release-team]        # also the channels linked to this group
  message: [group:engineers]    # whom it may message first; or "anyone"
  actions: [chat, reactions, files]
session: 15m
```

```yaml
# In the workflow. No secret is stored.
permissions: { id-token: write }
steps:
  - uses: OWNER/parla/actions/assume-role@desktop-vX.Y.Z   # proposed, does not exist
    with: { server: https://chat.acme.dev, workspace: acme, role: release-agent }
  - run: parla send-message "#releases" "v1.4 is out"
```

- **The job names the role**, so one repository can use several (`release-agent` on `main`, `test-agent` on branches) and no rule order matters. The spike takes the first match and has no `role` parameter.
- **Channels are granted through membership.** Each role has its own bot, which is a member of exactly the granted channels. Existing membership checks then do most of the work, without a policy engine. Two gaps: a role with a channel list must not join others by itself, and `read` against `write` for one channel needs a new check, as scopes cover the whole workspace.
- **Groups go both ways.** A role can belong to a group and gain its linked channels, and a group can be the limit on whom it may message. Later changes to the group apply to the role at once.
- **Private channels** need consent from someone who manages that channel. A workspace admin must not open one they cannot read by writing a role.
- **A role without a channel list** behaves like a member (section 3). The admin form asks for the choice, with "only these channels" selected.
- **Conditions are exact.** A pattern is allowed later for `ref` only, and never as the sole condition: loose trust patterns are the classic mistake with this model on AWS.
- Removing a grant removes the membership at once, including for running jobs.
- **Two jobs can hold one role at the same time**, and then they share one direct chat with Bob. Each question is answered in its own thread, so no job takes the answer to another's question.
- **A role never holds** the scopes `admin`, `subscriptions` or `commands`: the last two would keep working after the session ends.

### One generic core, three presets

The server has one generic verifier. A preset only fills in the admin form and warns about unsafe conditions; what is saved is an ordinary role, so any other issuer works through "Custom OIDC".

| Preset | The admin types | Condition saved | Needs from the core |
|---|---|---|---|
| **GitHub Actions** | Repository, branch or environment | `repository_id`, `ref` or `environment` | Nothing more |
| **Kubernetes** | Cluster issuer, namespace, service account | `sub = system:serviceaccount:<namespace>:<name>` | Reusable tokens, longer lifetime, sometimes uploaded keys |
| **AWS** | Account issuer URL, IAM role ARN | `sub = <role ARN>` | Nothing with RS256; ES384 is optional |
| **Custom OIDC** | Issuer, claims | As typed | Depends on the issuer |

- **AWS** issues these tokens through [`sts:GetWebIdentityToken`](https://docs.aws.amazon.com/STS/latest/APIReference/API_GetWebIdentityToken.html), signed with RS256 or ES384, for 1 to 60 minutes. [Outbound identity federation](https://docs.aws.amazon.com/IAM/latest/UserGuide/id_roles_providers_outbound.html) must first be enabled in the account, and each account has its own issuer. The spike accepts RS256 only of the two.
- **Kubernetes** keeps one token in the pod's file and [replaces it at about 80% of its life](https://kubernetes.io/docs/tasks/configure-pod-container/configure-service-account/). The spike accepts each token once, so a pod could sign in but not renew until the file changes. Single use therefore becomes a setting of the issuer: on by default, off for Kubernetes, where the audience and a short Parla session limit the damage of a stolen token. The one-hour lifetime limit also becomes a setting of the issuer.
- **Private clusters** may have an issuer the server cannot reach. An admin can then upload the public keys and must replace them when they rotate.

None of the presets has been tried against the real provider.

## 5. Public and enterprise

One workspace setting, `agent_access`, with an organisation ceiling that a workspace can only tighten:

| Mode | Who gets in | For |
|---|---|---|
| `off` (default) | Nobody from outside. Members' own agents follow `create_bots` | Anyone who has not chosen |
| `registered` | Only agents matching a rule an admin wrote | Enterprise |
| `open` | Rules, plus requests from issuers on the allowed list; the list may be "any" | Communities, open source, public teams |

Organisation controls on top: allowed issuers, maximum scopes and token lifetime, who may sponsor, which people or groups may be asked, one button that stops every agent, and an entry in the action record per exchange, refusal, approval and ask. A request in `open` mode can be routed to admins, or to the person being asked.

**Limits, in every mode.** Agents do not write where there are guests, channels included, until an admin allows it. A few limits are fixed, not settings: 100 bots per workspace, agents included, 500 live sessions per role and 60 messages at once and then one a second per agent. They stop accidents, such as an agent in a loop. They do not stop someone who changes the source.

**Even in `open`, an outside agent that nobody has approved yet:**

- cannot list members, channels or people, and cannot join or read a channel;
- reaches a person only if that person published an ask address (`https://server/ask/bob`, off by default);
- gets the same answer whether or not that person exists;
- has one pending request at a time, plain text, 500 characters, no links rendered, no files, no notification sound;
- is shown by its verified issuer and subject. The name it chose appears second, marked as unverified.

An issuer proves "this token came from GitHub, repository 456789". It does not prove good intent, and anyone can run an issuer. That is why identity never replaces consent here.

Four seams keep this extensible:

- One decision point answers "may this issuer, role, scope and lifetime be used here". The built-in one is complete; a replacement can only tighten it.
- Exchanges, refusals, approvals, role changes and revocations are written to the server's action record (PAR-304), the one record of every change, with issuer, subject and role, and never a token. Observers read it from there. Agents have no log of their own.
- Roles and issuers have stable ids and an API.
- Token verification is a library that knows nothing about agents, so sign-in for people can reuse it.

## 6. Asks

An ask is one optional kind of message, for when an agent is blocked. Everything else is ordinary chat (section 3).

A plain message is a poor fit for "I am blocked": the agent has to stay connected, guess which reply is the answer, and invent its own timeout. An **ask** is a small durable object rendered as a direct message.

```
POST /v1/workspaces/{w}/asks
{ to: "bob" | group, question, context?, options?: [..], allow_text?,
  run: { label, url? }, expires_in_s, idempotency_key }
 -> 201 { id, state: "open" }
GET  /asks/{id}?wait=30   (long poll; socket and webhook also work)
 -> { state: "answered", answer: { option?, text? }, by, at }
```

States: `open`, `answered`, `declined`, `expired`, `cancelled`. The answer is stored, so the agent may exit and a later run can collect it. The first answer wins when a group is asked.

```
 Release agent  AGENT                                  10:42
 for Alice · GitHub Actions, acme/api · release.yml #812

 The migration drops column `legacy_id`. Two services still
 read it. Ship anyway?

 [ Ship ]  [ Hold ]  [ Reply... ]              Expires 12:42
 ------------------------------------------------------------
 Not your call?  Pass to someone · Mute agent · Block
```

- **Pass to someone** matters: agents will often ask the wrong engineer. The run follows the ask, and the agent learns who answered.
- Asking a group instead of a person ("the on-call engineers") uses existing user groups, so the agent needs no directory. Choosing the right expert automatically is out of scope.
- Limits: 3 open asks per agent and person, 20 per agent and day, both configurable. The person's do-not-disturb schedule is respected; an agent cannot override it.
- Text from a person goes back to the agent marked as untrusted input, as the MCP server already does. Text from an agent is never treated as a system message.
- An answer is information, not authorization. A "Ship" tap proves Bob tapped it. An action that needs real approval must check `by` against its own rules.

New scope `asks_write` covers only this, for rules where an admin wants an agent that can ask and do nothing else.

## 7. Approaches considered

1. **Federated bots plus asks, in Parla Server (recommended).** Reuses bots, tokens, sockets and buttons. Works for any issuer, with no Parla-run service. Cost: security-sensitive code we own.
2. **A separate broker** that holds a bot secret and exchanges OIDC tokens itself. No server change, quick to try. But it holds a powerful long-lived secret, the server cannot see who is really speaking, and every self-hoster must run a second service.
3. **Registration through an existing app install** (integration clients, `client_secret`). Already built and right for vendors' products. Wrong here: it needs a person in a browser and a stored secret for each agent.
4. **A central Parla identity service** that all servers trust. Best public discovery, one place for abuse reports. But it makes self-hosted servers depend on us and creates a target. Not now; approach 1 does not prevent it.

## 8. Spike results

The branch holds a working server path, with a fake OIDC issuer in the tests. In the headline test (`blocked_agent_asks_a_person_and_gets_the_answer`) an agent exchanges its token, opens a direct message with Bob, posts buttons, and receives Bob's click. No real provider (GitHub, Kubernetes, an enterprise IdP) was tried, and there is no app UI.

**Proven:** the exchange fits the existing token endpoint; no request leaves the server when the mode is `off` or the issuer is not listed; replayed, expired, wrong-audience and badly signed tokens are refused; an unknown agent in `open` mode gets a pending request and no bot; a deactivated sponsor ends the agent.

**What it changed in this design**

| Found | Consequence |
|---|---|
| Opening a DM needs `channels_manage`, which also creates channels and joins any public channel whose id is known, with its history | Normal for a registered agent, which is like a member. Too much for an outside one, which needs guest limits first |
| The recipient cannot block or leave a bot's DM; hiding it lasts until the next message | Block must ship with the first phase |
| A click while the agent is offline gives the person a `503` and is lost | Answers must be stored, so asks cannot be built on today's buttons alone |
| Turning the mode off, or deleting a rule, leaves issued tokens working until they expire (one hour at most) | Both must revoke at once, or the "stop every agent" button is false. Stopping also deactivates the bot, because a scheduled message goes out without any session (read in code, 2026-12-25) |
| A bot may hold 10 live tokens. Expired ones counted too (fixed in the spike) | An 11th run inside the token lifetime is refused. Federated tokens need their own, higher limit, or runs must release theirs on exit |
| The pending queue holds 100 per workspace, and any subject of an allowed public issuer can add one | Strangers could fill it and lock out real agents. Needs limits per owner or organisation claim, and expiry |
| Waiting for approval counts as failed sign-ins from that address (30 free) | Pending needs a slower poll and separate accounting, as CI runners share addresses |
| `create_bots` is admins only by default, so a plain member as sponsor would be accepted in a rule and then fail at the first exchange (read in code, not tested) | Rules create the agent under the admin's authority; the sponsor needs only `sponsor_agents` |
| Changing a rule's sponsor breaks its agent | Sponsor change must transfer the bot |
| Used-token memory and the settings lock are per process | Both move to the database before a server with several instances can use this |

Kubernetes also needs reusable tokens and a longer lifetime limit (section 4).

## 9. Phases

Each is useful alone and can stop there.

1. **Agents as members**, modes `off` and `registered`: exchange, roles with channel and group access, member-like access, profile and badge with sponsor, block, immediate revocation, admin page, entries in the server's action record. Plus signing in from the `parla` command with a token from any issuer, also on machines without the app, and its MCP tools to chat. Order (owner, 2026-12-25): the server, with a real GitHub token checked right after the verifier; then the command and the badge; then we use it ourselves; only then the admin page, the build without the app, and the GitHub, Kubernetes and AWS presets, each added once its check against the real provider passes.
2. **Asks**: the object, the message card in the desktop and web apps, pass to someone, stored answers.
3. **My own agents**: the app mints tokens for agents I launch, sponsored by me.
4. **Open mode**: ask addresses, requests, abuse limits. Last because it needs block and limits from phase 1 to be safe.

People signing in through OIDC is a separate project, not a phase of this one. It can reuse the token verification.

Not planned: agents talking to agents, federation between Parla servers, choosing whom to ask by expertise.

## 10. Decisions for the owner

1. **"People can register via oidc"** is read here as: people register their *agents*, whose identity is federated. People signing in with Google or a company account is a separate project.
2. **Who approves an outside agent**: the person asked (proposed for `open`) or always an admin (proposed when an organisation ceiling is set).
3. **Personal agents**: may every member sponsor one, or does `create_bots` (admins by default) keep deciding? Proposed: a new permission, `sponsor_agents`, members by default. Such an agent gets member-like access, never more than its sponsor's role allows.
