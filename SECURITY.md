# Security policy

## Supported versions

The latest 2.x release receives security fixes.

## Reporting a vulnerability

Open a private advisory at
https://github.com/geniestardaimon/LAT/security/advisories. Include reproduction steps and
the output of `lat --version`. Do not open a public issue for a vulnerability.

## Safety model

- Targets must be owned by you or explicitly authorized. Public hosts require typing the host
  name back; `--assume-authorized` exists for automation only.
- Local/public classification is decided once at startup, and resolved addresses are pinned for
  the whole run.
- Redirects are never followed, scenarios are same-origin data files, and scenario input is
  capped at 16 MiB and 1,000 steps.
- `Authorization`, `Cookie`, `Set-Cookie` and `X-Api-Key` headers are stripped from profiles and
  run archives. `runs.log` never stores tokens, headers or bodies.
- `--prometheus` binds loopback addresses only. `--insecure` prints a warning.
- Distributed runs (`lat agent`) are opt-in and single-operator: agents listen on loopback
  unless you pass `--bind` with a token, compare tokens in constant time, and re-apply the same
  target authorization and ceilings as a local run. The protocol is newline-delimited JSON over
  plaintext TCP, so keep it on a trusted network or tunnel it.
- No spoofing, amplification or arbitrary scripting are part of this project.

## Dependencies

`cargo deny check` runs in CI and gates on RustSec advisories, licenses, wildcard dependencies
and unknown registries.

## Release integrity

Install scripts download the archive and SHA256SUMS from the same GitHub release, so the
checksum protects against a corrupted download, not against a compromised release. Release
assets also carry a build-provenance attestation; `gh attestation verify <archive> --repo
geniestardaimon/LAT` checks it, and both install scripts run that check when `gh` is available
(`LAT_SKIP_ATTESTATION=1` skips it).

## Residual boundaries

- Sharded runs hand credentials to child processes over a stdin pipe, not through arguments or
  the environment; children read them once at startup. Other processes running as the same user
  can still inspect the pipe, so run untrusted targets under a dedicated account.
- The Prometheus listener binds to loopback only. `--prometheus-token TOKEN` adds optional bearer
  authentication to `/metrics`.
- --unlimited combined with --assume-authorized removes every rate, concurrency and duration
  ceiling and the public-target confirmation; it now also requires --acknowledge-risk. Use it
  only for targets you control.
