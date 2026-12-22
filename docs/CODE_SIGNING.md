# Code signing policy

**Status:** Parla is applying to SignPath Foundation. Windows releases are not
signed yet. The sentence below applies to Windows releases once the application
is approved and signing is in place.

> Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org)

## What is signed

- The Windows app (`parla.exe`) and the Windows installers (`setup.exe`), for
  x86_64 and arm64.
- Only files built from this repository by GitHub Actions on GitHub-hosted
  runners ([release-build.yml](../.github/workflows/release-build.yml)).
- Each signing request is approved by hand.

macOS, Linux and update signatures do not use this certificate.

## Team

All team members must use multi-factor authentication for GitHub and SignPath.

| Role | Who |
| --- | --- |
| Authors (may change the source code) | [@oscarbc96](https://github.com/oscarbc96) |
| Reviewers (review changes from everyone else) | [@oscarbc96](https://github.com/oscarbc96) |
| Approvers (approve each signing request) | [@oscarbc96](https://github.com/oscarbc96) |

## Privacy

Parla sends no telemetry. It connects to other systems only as the
[privacy policy](../PRIVACY.md) describes, for example the chat service you sign
in to, update checks on GitHub and features you turn on. Those services have
their own privacy policies.

## Report a problem

To report a signed file that breaks this policy, follow
[SECURITY.md](../SECURITY.md).
