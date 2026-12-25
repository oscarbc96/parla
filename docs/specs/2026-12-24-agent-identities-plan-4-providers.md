# Agent Identities, Plan 4: Real Providers Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** GitHub Actions, Kubernetes and AWS are each tried for real, kept working by a repeatable check, and only then offered in the role form and named in the user docs.

**Architecture:** Task 1 is small and early: a real GitHub token against the verifier alone, as soon as plan 1 Task 1 is merged, because everything else rests on it. In the later tasks each check starts a throwaway Parla Server next to the job, creates a role through the admin API, signs in with `parla` and a token from the real provider, and posts one message. The server only needs to reach the issuer, so nothing has to be public on our side.

**Tech Stack:** GitHub Actions, `kind`, AWS CLI, `parla`, shell tasks under `mise-tasks/agent/`.

**Spec:** `docs/specs/2026-12-24-agent-identities-design.md` (section 4, "One generic core, three presets"). Task 1 needs only plan 1, Task 1. The others need plans 1, 2 and 3.

## Global Constraints

- The server code does not change for a provider. When a provider fails, the fix is in the generic verifier or in an issuer setting, with a test in `http/tests/oidc.rs` that uses the fake issuer.
- Tokens never appear in a log, an artifact, a ticket or a PR. Evidence is the claim names and the outcome. A token's claims can name private accounts: no real account id, cluster address or ARN in the repository.
- Live checks are started by hand or weekly, never on a pull request: a pull request from a fork must not get a token.
- Permissions of a workflow: `contents: read` and `id-token: write`, on that job only. Actions are pinned by commit hash, as in the other workflows.
- Provider facts come from the provider's own docs, read again when the task starts and linked in the PR. The values below were read in December 2026.
- No pull request on a repository that is not ours.
- Docs in English, `es` and `ca`; signed commits; no em dashes.

## Review Focus

1. A workflow started by `pull_request_target` or `workflow_run` may carry the `ref` of the main branch, and then a role limited to `main` accepts it. Not confirmed in GitHub's docs, so Task 2 reads the claims of a real run; the docs then state what was seen and advise an environment with approval (Task 2).
2. A pod signs in again before its token file is replaced: works with the Kubernetes preset (Task 3, `the_pod_signs_in_twice`).
3. A cluster changes its signing keys: with uploaded keys the sign-in stops, and the docs say what to do (Task 3, `new_keys_need_a_new_upload`).
4. AWS signs with ES384 when asked to: refused, and the docs name RS256 (Task 4).
5. The action runs on a self-hosted runner that keeps files between jobs: the session is ended and its file removed (Task 2, post step).

## The presets

Each provider's task adds its row to the role form of plan 3, in `settings_window/src/agent_presets.rs` (new in Task 2), with the texts in English, `es` and `ca` and a `settings-agent-form` scenario for it:

```rust
pub enum Preset { GitHubActions, Kubernetes, Aws, Custom }     // each variant arrives with its task; Custom is the form of plan 3
pub struct Filled { pub issuer: AgentIssuer, pub claims: BTreeMap<String, String> }
pub fn fill(p: Preset, input: &PresetInput) -> Result<Filled, FieldError>;
```

| Preset | Task | Asks for | Saves |
|---|---|---|---|
| GitHub Actions | 2 | Repository id, and a branch or an environment | Issuer `https://token.actions.githubusercontent.com`; `repository_id` and `ref = refs/heads/<branch>` or `environment` |
| Kubernetes | 3 | Issuer, namespace, service account, optional keys | `sub = system:serviceaccount:<ns>:<name>`; `single_use = false`, `max_lifetime_s = 7200` |
| AWS | 4 | Issuer URL of the account, role ARN | `sub = <ARN>` |

The values are what the live check of that task accepted; when it shows something else, the check wins and this table is corrected. The repository id is typed, with the command that prints it beside the field (`gh api repos/OWNER/REPO --jq .id`); the app makes no request to GitHub. The GitHub preset adds two warnings to `Warning`: `NameInsteadOfId` (only `repository`) and `AnyBranch` (only `repository_id`), and counts `repository_id` as a subject.

Tests in every task: `the_<provider>_preset_saves_these_claims` (exact values) and `editing_a_role_shows_custom_when_no_preset_matches`. Task 2 also has `a_branch_name_with_a_slash_works` and `warnings_name_the_unsafe_conditions`. A PR that touches the form gets a `design-reviewer` pass.

---

### Task 1: A real GitHub token against the verifier

**Files:** Create `.github/workflows/agent-live.yml`, `crates/server/http/tests/oidc_live.rs` (as `mod oidc_live;` in `it.rs`); modify `scripts/repo-config.test.ts`.

Nothing of roles, sessions or the command exists yet: this runs `Verifier::verify` of plan 1, Task 1, and nothing else. When it fails, the verifier is corrected with a fake-issuer test before anything is built on it.

- [ ] **Step 1:** Write the test `a_real_token_is_verified`, ignored by default. It takes the token and the audience from `PARLA_LIVE_OIDC_TOKEN` and `PARLA_LIVE_OIDC_AUDIENCE`, and asserts: accepted for that audience; refused for another audience; refused with one character of the payload changed; the lifetime is within the default of 3600 s. It prints claim names, never a value.
- [ ] **Step 2:** Write the workflow: `workflow_dispatch` only, `contents: read` and `id-token: write` on that job. It asks for a token with the audience `https://parla.invalid`, masks it, and runs the test. `mise run test:repo` checks that no pull request can start it.
- [ ] **Step 3:** After the merge, start it by hand from `main`. Expected: pass. Write the claim names and the outcome in the ticket.
- [ ] **Step 4:** Commit `test(server): check a real GitHub Actions token`.

### Task 2: GitHub Actions

**Files:** Create `actions/assume-role/action.yml`, `actions/assume-role/{main,post}.ts`, `mise-tasks/agent/live-server`, `settings_window/src/agent_presets.rs`; modify `.github/workflows/agent-live.yml`, `apps/cli/src/source.rs`, `scripts/repo-config.test.ts`, the role form and its catalogs, `site/content/docs/server/agents{,.es,.ca}.mdx`.

**Interfaces**

```yaml
- uses: OWNER/parla/actions/assume-role@desktop-vX.Y.Z      # this repository; no second one to maintain
  with: { server: https://chat.example.org, workspace: ID, role: release-agent }
- run: parla send-message "#releases" "v1.4 is out"
```

- `Source::GitHubActions` (`parla login --github-actions`): asks `ACTIONS_ID_TOKEN_REQUEST_URL` with `audience=<the server's public URL>`. It is renewable, sets the run label to "`<workflow>` #`<run number>`" and the run URL to the run's page.
- The action downloads the `parla-cli` archive of its own tag (Linux runners; on others it says so and stops), checks it against `SHA256SUMS`, adds it to `PATH`, sets `PARLA_ACCOUNTS_DIR` inside `RUNNER_TEMP` and masks the access token. The post step runs `logout`.
- `mise run agent:live-server` starts `parla-server` on a temporary directory with a given public URL, turns agents on, creates the issuer, a bot with the role from its arguments and `#live`, and prints the workspace id. Tasks 3 and 4 use it too.

- [ ] **Step 1: Failing tests** in `apps/cli`: `the_github_source_asks_for_the_server_audience`, `a_missing_permission_is_explained` ("Add `permissions: id-token: write` to the job."), `the_run_label_and_link_are_set`.
- [ ] **Step 2:** Implement the source, the action and the script. Expected: tests pass.
- [ ] **Step 3: Live check** in `agent-live.yml` (by hand, and weekly from now on). Expected: a role with this repository's `repository_id` and `ref` signs in and posts; the same role with another `ref`, another `repository_id`, and a token for another audience are all refused; the post step leaves no session file. A second run by `workflow_run` prints only its `ref`, `event_name` and `sub` claims, for Review Focus 1; read GitHub's claim reference for `pull_request_target`, which must not be enabled here.
- [ ] **Step 4:** Write the GitHub section: a full workflow, where to find the repository id, branch or environment, the warning about `pull_request_target` and `workflow_run` as measured, self-hosted runners.
- [ ] **Step 5:** Commit `feat(agent): sign in from GitHub Actions`.

### Task 3: Kubernetes

**Files:** Create `mise-tasks/agent/live-kubernetes`, `mise-tasks/agent/kubernetes/{pod,service-account}.yaml`; modify `.github/workflows/agent-live.yml`, the preset, the `agents` docs.

A pod mounts a projected token with the server's URL as its audience and runs `parla login --token-file`. The check uses `kind`, whose issuer is inside the cluster, so it covers uploaded keys (`kubectl get --raw /openid/v1/jwks`). A reachable issuer uses the same path as Task 2.

- [ ] **Step 1:** Write the script with one PASS or FAIL line for each: `the_pod_signs_in`, `the_pod_signs_in_twice` (same file), `another_service_account_is_refused`, `another_namespace_is_refused`, `the_default_token_is_refused` (wrong audience), `the_keys_cause_no_request`, `new_keys_need_a_new_upload` (a second cluster with the same names).
- [ ] **Step 2:** Run `mise run agent:live-kubernetes` on a Linux host. Expected: every line PASS. Record the token's real lifetime, and correct the preset's 7200 s if it does not fit.
- [ ] **Step 3:** Add it as a job of `agent-live.yml`.
- [ ] **Step 4:** Write the Kubernetes section: the manifest, how to read the issuer and the keys, what to do when the keys change, managed clusters with a public issuer.
- [ ] **Step 5:** Commit `feat(agent): sign in from a Kubernetes pod`.

### Task 4: AWS

**Files:** Create `mise-tasks/agent/live-aws`; modify the preset and the `agents` docs.

**Owner step first:** an AWS account for the test with outbound identity federation turned on, and a role allowed to call `sts:GetWebIdentityToken`. The call needs a regional STS endpoint. Credentials come through `op run`; the script takes a profile name and never prints a credential.

The sign-in uses the generic source, with nothing about AWS in our code:

```
parla login ... --token-command 'aws sts get-web-identity-token --audience https://chat.example.org --signing-algorithm RS256 --duration-seconds 300 --region eu-west-1 --query WebIdentityToken --output text'
```

- [ ] **Step 1:** Write the script with one PASS or FAIL line for each: `the_role_signs_in`, `another_role_is_refused`, `another_audience_is_refused`, `es384_is_refused`, `a_renewal_gets_a_new_token`.
- [ ] **Step 2:** Run it with the owner's profile. Expected: every line PASS. Check that `sub` is the role's ARN and not the session's; when it is not, correct the preset and the design.
- [ ] **Step 3:** Write the AWS section: turning federation on, the permission, where the account's issuer URL is, the command above, RS256.
- [ ] **Step 4:** Run `mise run lint` and `mise run site:check-translations`. Expected: pass.
- [ ] **Step 5:** Commit `feat(agent): sign in from AWS`.

## Delivery

One PR for each task. Task 1 right after plan 1 Task 1, and before plan 1 Task 4 merges. Task 2 after plans 2 and 3, because it brings the shared script; Tasks 3 and 4 are independent after it. A `reviewer` pass on Task 2: it is what people will copy. A provider whose check has not passed stays out of the form and the docs.
