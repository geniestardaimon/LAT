# Security policy

## Supported versions

The latest 3.x release receives security fixes.

## Reporting a vulnerability

Open a private advisory at
https://github.com/geniestardaimon/LAT/security/advisories. Include reproduction steps and
the output of `lat --version`. Do not open a public issue for a vulnerability.

## Safety model

- Targets must be owned by you or explicitly authorized. Public hosts require typing the host
  name back; `--assume-authorized` exists for automation only.
- Local/public classification is decided once at startup, and resolved addresses are pinned for
  the whole run. Resolution failure is fatal, every resolved address is checked, and a name that
  mixes local and public answers is refused. With `--proxy` the target is resolved by the proxy,
  so classification is delegated to the proxy; the pinning guarantee does not apply there.
- Redirects are never followed, scenarios are same-origin data files, and scenario input is
  capped at 16 MiB and 1,000 steps.
- Credential-bearing headers (including `Authorization`, `Cookie`, `Set-Cookie`, and any name
  containing token/secret/password or ending in `-key`) are stripped from profiles and run
  archives; the archived target URL also drops its query string, fragment and userinfo.
  `runs.log` never stores tokens, headers or bodies. HAR/OpenAPI imports strip those headers
  and request bodies unless `--keep-headers`/`--keep-body` is passed. Imported URLs are kept as
  written because the scenario needs them; redact query-string secrets before importing an
  untrusted HAR or OpenAPI file.
- `--prometheus` binds loopback addresses only. `--insecure` prints a warning.
- Distributed runs (`lat agent`) are opt-in and single-operator. The protocol is
  newline-delimited JSON over TLS. The agent's self-signed certificate is generated under the
  LAT data directory (or supplied with `--tls-cert`/`--tls-key`) and pinned by SHA-256
  fingerprint on the master. The token is sent before the job, compared as SHA-256 digests in
  constant time, never stored in the job body, and read with a 4 KiB / 5 s authentication bound.
  Every job carries a timestamp, a random nonce and an HMAC-SHA256 signature; stale jobs
  (±5 minutes) and replays are rejected. An agent refuses any non-loopback target unless started
  with `--allow-public`, logs every accepted job target, and re-applies the same ceilings as a
  local run. Reports are capped at 16 MiB; a failed agent makes the run exit 2.
- `--ws` and `--sse` connect to the pinned address, honour `-H` and `--bearer`/`--basic`, and
  reject `--proxy` and `--cookie-jar`. `--ws` honours the TLS flags. Scenarios, agents and shard
  children re-apply the same gate; a shard child only trusts its parent when it also received
  `--assume-authorized`.
- `--proxy` delegates name resolution to the proxy, so address pinning and the local/public
  classification do not apply; it requires `--acknowledge-risk`.
- A repository-provided `--config` file cannot set `proxy`, `headers`, `bearer`, `basic` or TLS
  paths, and cannot choose `--json`/`--csv`/`--html` output paths; those stay on the command
  line so the operator sees them.
- No spoofing, amplification or arbitrary scripting are part of this project.

## Dependencies

`cargo deny check` runs in CI and gates on RustSec advisories, licenses, wildcard dependencies
and unknown registries.

## Release integrity

Install scripts download the archive and SHA256SUMS from the same GitHub release, so the
checksum protects against a corrupted download, not against a compromised release. Release
assets also carry a build-provenance attestation; both install scripts verify it with
`--repo geniestardaimon/LAT`, `--signer-workflow
geniestardaimon/LAT/.github/workflows/release.yml` and the tag's commit digest, so a different
workflow cannot sign an artifact. `SHA256SUMS` is generated before the attestation and is part
of the attested subject set. `LAT_SKIP_ATTESTATION=1` is an explicit opt-out.

## Residual boundaries

- Sharded runs hand credentials to child processes over a stdin pipe, not through arguments or
  the environment; children read them once at startup. Other processes running as the same user
  can still inspect the pipe, so run untrusted targets under a dedicated account.
- The Prometheus listener binds to loopback only and requires `--prometheus-token TOKEN`; `/metrics`
  accepts only that bearer token.
- `--unlimited` removes every rate, concurrency and duration ceiling and `--assume-authorized`
  removes the host confirmation; both require `--acknowledge-risk`, and `--proxy` requires it
  too. Use them only for targets you control.
