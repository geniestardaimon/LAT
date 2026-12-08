# LAT â€” Load Analysis Tool

**Authorized load analysis. Measures, never crashes.**

LAT is a high-performance HTTP load and stress testing engine written in Rust. It shows how a
service behaves under sustained load: request rate, throughput, error rates, status-code
distribution, and rigorous latency percentiles (p50, p90, p99, p99.9) built on HDR histograms.

Previously published as LDoST and LAoST. Existing data in `%USERPROFILE%\.ldost` or
`%USERPROFILE%\.laost` is migrated to `%USERPROFILE%\.lat` automatically on first run.

It is not an attack tool. There is no source-address spoofing, no amplification, and no
evasion; distributed runs exist only for your own agents and are TLS-pinned. Public targets must be confirmed interactively (or explicitly
authorized for automation), and every run is logged locally.

## Features

- Interactive setup: run `lat` with no arguments to fill in the target and parameters, then
  watch the live dashboard and open the results screen (`lat <url>` still runs directly)
- Two scheduling modes:
  - closed-loop: a fixed number of concurrent connections (`-c`)
  - open-loop: a fixed request rate (`-r`) with a bounded queue, so the requested rate is kept
    even when the server slows down
- Open-loop measurement rigor: each request carries its scheduled send time, queue wait is
  tracked, and coordinated-omission-corrected latency is reported next to the raw latency
- Poisson arrivals (`--poisson`) so open-loop inter-arrival times are exponentially distributed
  instead of evenly spaced
- Keep-alive connection pooling, HTTP/1.1 and HTTP/2 (ALPN on TLS; `--http2` forces h2 prior
  knowledge on cleartext targets)
- Raw throughput mode (`--transport raw`): a hand-written HTTP/1.1 keep-alive path with preformatted
  requests and counters-only bookkeeping for `http://` targets in closed-loop runs
- TLS via rustls: system roots, extra `--ca-cert` bundles, mutual TLS with `--client-cert` and
  `--client-key`, and an explicit `--insecure` switch for controlled targets
- Credentials and sessions: `--bearer`/`--basic` shortcuts and a per-run cookie jar (`--cookie-jar`)
- HTTP CONNECT proxy support (`--proxy`) and DNS pinning: addresses resolved during validation are
  reused for the whole run, so a DNS change cannot redirect load mid-test
- Live terminal dashboard: rate, errors, throughput, latency percentiles, a live req/s trend
  sparkline and progress (`--no-tui` switches to plain output, which is also the default when
  stdout is not a terminal)
- HDR histogram statistics in microseconds: p50/p90/p99/p99.9, min/mean/stdev/max
- TTFB and total latency measured separately
- Status-code breakdown, transport errors/timeouts, bytes and MiB/s
- One-second timeline with interval percentiles in the JSON report and as CSV (`--csv`)
- Profiles (`~/.lat/profiles.json`) and a per-run archive (`~/.lat/runs/`) with history and
  rerun screens; authorization and cookie headers are never written to profiles
- Threshold gates for CI: `--fail-on p99=500ms`, `--fail-on error-rate=1%` (exit code 2)
- Adaptive rate control: `--slo p99=50ms` with `--rate-min`/`--rate-max` steers the requested
  rate toward the target latency, reporting the settled and peak rate
- Response checks in scenarios (`expect`: status, contains, regex, JSON paths) with per-step
  thresholds and a JUnit XML report (`--junit`)
- Variable capture in scenarios (`capture` + `${name}` chaining) so a login token can feed
  authenticated steps
- Scenario import from recorded HAR captures and OpenAPI documents (`lat import har|openapi`)
- WebSocket load mode (`--ws` with `--ws-message`) and Server-Sent Events mode (`--sse`) that
  measure message round trips and event inter-arrival latency
- Text report, JSON report (`--json`), NDJSON event stream (`--ndjson`), HTML report (`--html`), append-only run log (`~/.lat/runs.log`)
- Live Prometheus endpoint (`--prometheus 127.0.0.1:9100`) with counters and latency gauges
- Baseline comparison against a previous JSON report (`--baseline run.json`)
- Measurement manifest: every report carries a SHA-256 fingerprint of the configuration
- Shell completions (`--completions bash|zsh|fish|powershell`) and a generated man page (`--man`)
- Local multi-process sharding (`--shards N`) with exact merged percentiles: children export HDR
  histograms and the parent combines counters, steps and the timeline
- Distributed runs (`lat agent` plus `--agents`/`--agent-token`/`--agent-fingerprint`): a master
  splits one closed-loop HTTP test across TLS-pinned agents and merges their HDR histograms
- Streaming response handling: bodies are counted frame by frame, never buffered
- Bench and soak harnesses (`scripts/bench.ps1`, `scripts/soak.ps1`, `scripts/soak.sh`) plus a
  bundled loopback server (`cargo run --release --example echo_server`)
- Safety ceilings: 1000 rps, 50 connections, 256 workers, 600 s; `--unlimited` lifts them

## Install

Release binaries are attached to every tag: https://github.com/geniestardaimon/LAT/releases

Windows (PowerShell):

```powershell
irm https://raw.githubusercontent.com/geniestardaimon/LAT/main/scripts/install.ps1 | iex
```

Linux and macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/geniestardaimon/LAT/main/scripts/install.sh | sh
```

The scripts download the latest release asset, verify it against `SHA256SUMS`, and install to
`%LOCALAPPDATA%\LAT` or `~/.local/bin` (`INSTALL_DIR` overrides the latter). Release binaries
are not code-signed, so macOS Gatekeeper and Windows SmartScreen may warn; build from source if
that is a problem.

## Build from source

```powershell
cargo build --release
cargo install --path . --locked   # installs lat into %USERPROFILE%\.cargo\bin
cargo build --release --features mimalloc   # optional system allocator
```

## Usage

```powershell
# interactive setup and live dashboard
lat
lat tui          # same, explicit

# closed-loop against a local service
lat http://127.0.0.1:8080/ -c 20 -d 30s

# open-loop, 200 req/s for one minute, JSON report
lat https://staging.example.com/ --rate 200 --workers 64 -d 1m --json report.json

# POST with headers and body
lat http://127.0.0.1:8080/api -m POST -H "Content-Type: application/json" -b '{"ping":true}' -d 10s

# JSON report plus a per-second CSV timeline
lat http://127.0.0.1:8080/ -c 20 -d 30s --json run.json --csv run.csv

# CI gate: exit 2 when p99 is above 500 ms or more than 1% of requests fail
lat http://127.0.0.1:8080/ -c 20 -d 1m --fail-on p99=500ms --fail-on error-rate=1%

# evidence bundle: JSON, NDJSON stream, HTML report, live metrics endpoint
lat http://127.0.0.1:8080/ --rate 200 -d 1m \
  --json run.json --ndjson run.ndjson --html run.html \
  --prometheus 127.0.0.1:9100 --prometheus-token "$LAT_METRICS_TOKEN"

# compare against the previous baseline
lat http://127.0.0.1:8080/ --rate 200 -d 1m --json after.json --baseline before.json

# regression gate between two saved reports (exit 2 on a regression)
lat compare before.json after.json --tolerance 5

# turn a recorded HAR or an OpenAPI document into a scenario
lat import har session.har --out catalog.json
lat import openapi openapi.json --out api.json

# CI evidence with response checks: exit 2 on a check failure
lat http://127.0.0.1:8080/ --scenario catalog.json --fail-on check-failure-rate=0% \
  --json run.json --junit junit.xml

# authenticated run with a session cookie
lat https://staging.example.com/ --bearer "$TOKEN" --cookie-jar -c 20 -d 1m

# HTTP/2 against a local h2c server
lat http://127.0.0.1:8080/ --http2 -c 10 -d 30s

# corporate proxy with credentials
lat https://staging.example.com/ --proxy http://user:pass@proxy.local:8080 -c 20 -d 1m

# private CA and mutual TLS
lat https://internal.example.com/ --ca-cert ca.pem --client-cert client.pem \
  --client-key client.key -c 10 -d 30s
```

## Configuration file

`lat init [path]` writes a starter `lat.json` (default `lat.json`, refuses to overwrite).
`--config PATH` loads it; explicit CLI flags win, then the file, then built-in defaults. A flag
left at its default value does not override the file.

```powershell
lat init
lat --config lat.json
lat --config lat.json --rate 500 -d 1m
```

The file mirrors the interactive form (target, mode, duration, headers, transport, scenario,
outputs, limits). Unknown keys are ignored and `_comment` is free text.

## Advanced transport

- HTTPS negotiates HTTP/2 or HTTP/1.1 through ALPN. `--http2` switches the client to
  HTTP/2-only mode and is required for cleartext h2c targets.
- Under HTTP/2 each `-c` worker keeps its own connection, so `-c 64` runs 64 independent
  HTTP/2 connections instead of collapsing them onto one. Sharing a single connection made
  throughput fall as concurrency grew (stream starvation); per-worker connections scale
  linearly (loopback h2c: 26k req/s at `-c 1`, 50k at `-c 2`, 88k at `-c 8`).
- `--proxy` accepts an `http://` CONNECT proxy. The proxy opens a tunnel to the target; TLS is
  still negotiated end to end with the target's certificate.
- `--cookie-jar` keeps `Set-Cookie` name/value pairs and honours `Domain`, `Path` and `Secure`
  attributes. It is a load-testing jar, not a browser: `HttpOnly`, `SameSite` and expiry beyond
  `Max-Age` are ignored.
- `--insecure` disables certificate verification. It prints the same warning as public targets
  and should only be used against systems you control.
- The addresses used by the guard for the local/public decision are pinned for the run. If the
  hostname resolves to nothing at startup, the connector falls back to the system resolver.

## Adaptive rate

```bash
lat https://api.example.com/search --rate 200 --slo p99=50ms --rate-max 5000 -d 2m
```

The run starts at 200 rps and the controller finds the highest rate that keeps p99 under
50 ms: it raises the rate 10% every second while the metric stays below 85% of the limit
and cuts it 15% when the limit is exceeded. `--rate-min`/`--rate-max` bound the search
(defaults 10 and 1,000,000 rps). Supported metrics are `p50`, `p90`, `p99`, `p99.9` and
`error-rate`. The final rate and the peak reached are printed when the run ends; the report
itself shows the traffic that actually ran. Adaptive runs need `-r/--rate`, cannot be
combined with `--transport raw`, and ignore scenario ramps because the controller owns pacing.

## Fast transport

`--transport fast` keeps the hand-written HTTP/1.1 keep-alive transport but records the
same analytics as the default engine: latency, time to first byte, status
codes and response bytes.

```sh
lat http://127.0.0.1:8099 -c 64 --transport fast
```

It is limited to plain `http://` targets in closed-loop mode. It refuses `--rate`, `--scenario`,
`--proxy`, `--http2`/`--no-http2` and the TLS flags rather than quietly
ignoring them. Use `--transport raw` when you only need counters, and the default engine
when you need scenarios, cookies, TLS, HTTP/2 or a proxy.

## Raw transport

`--transport raw` replaces the HTTP stack with a hand-written HTTP/1.1 keep-alive transport on
`tokio::TcpStream`. The request is formatted once, the response head and body are parsed in a
reused buffer, and only counters plus a latency histogram are recorded: no timeline samples,
per-step stats, TTFB or corrected latency.

- Closed-loop only (`-c`); `http://` targets only.
- Rejected together with `--rate`, `--scenario`, `--proxy`, `--cookie-jar`, `--http2`, TLS
  flags, `--prometheus`, `--ndjson`, `--csv` and `--html`.
- Loopback, 10 s, 64 workers: about 179k req/s in `--transport raw` against 118k req/s in the default
  mode on the same machine, p50 0.34 ms against 0.52 ms, no errors.

## WebSocket and SSE

Two protocol modes reuse the same counters, thresholds and reports:

- `--ws` connects once per worker to a `ws://` or `wss://` target and measures the round trip of
  every message. `--ws-message TEXT` sets the payload (default `ping`). Ping, pong and other
  control frames are skipped, and a closed socket reconnects.
- `--sse` consumes a `text/event-stream` on an `http://` or `https://` target and measures the
  inter-arrival latency of `data:` lines, so the histogram describes the event stream instead of
  a request.

```bash
lat ws://127.0.0.1:9001/feed --ws --ws-message '{"op":"ping"}' -c 32 -d 1m
lat http://127.0.0.1:9000/events --sse -c 8 -d 1m
```

Both modes are closed-loop only, reject `--rate`, `--scenario` and TLS/proxy options, and
report per-event or per-message throughput, bytes and errors in the usual output formats.

## Distributed runs

One master can drive several agents. Start an agent on every extra machine; it prints its
TLS certificate fingerprint at startup:

```bash
lat agent --bind 0.0.0.0:7878 --token "$LAT_AGENT_TOKEN"
# lat agent fingerprint sha256:0123...cdef
```

Then point a run at them. The master splits `-c` across the agents, verifies each pinned
fingerprint, and merges their counters, timelines and per-step histograms:

```bash
lat https://api.example.com -c 128 --agents 10.0.0.5:7878,10.0.0.6:7878 \
  --agent-token "$LAT_AGENT_TOKEN" \
  --agent-fingerprint 0123...cdef,4567...89ab \
  -d 5m --junit results.xml
```

- The protocol is newline-delimited JSON over TLS. The master sends an `AUTH` line first,
  then one signed job; the agent replies with one report over the same connection. The
  token never travels inside the job body.
- `--agent-token` (or `LAT_AGENT_TOKEN`) is required and compared in constant time. Give
  one shared value or one comma-separated value per agent.
- `--agent-fingerprint` is required: one 64-character SHA-256 hex value shared by all
  agents, or one per agent. The agent prints it at startup.
- Every job carries a timestamp, a random nonce and an HMAC-SHA256 signature; the agent
  rejects stale jobs (±5 minutes) and replays. Authentication is capped at 4 KiB and five
  seconds, before any job body is read.
- Agent identities are generated under the LAT data directory (`agent-tls.pem`) or supplied
  with `--tls-cert`/`--tls-key`. Use `--allow-public` to permit jobs against non-loopback
  targets.
- Distributed runs are closed-loop, HTTP(S) only, and reject `--rate`, `--scenario`, `--shards`,
  `--slo`, `--prometheus`, `--transport raw`, `--ws` and `--sse`. A failed agent makes the
  run exit 2 instead of silently passing thresholds on missing traffic.

## Scenarios

`--scenario FILE` replaces the single request with a declarative JSON plan: weighted steps,
stage ramps, think time, warmup and an optional CSV data feed. Steps must stay on the target
origin; the file carries data only, never code.

```json
{
  "name": "browse",
  "warmup": "5s",
  "think_time": "250ms",
  "data": "users.csv",
  "ramp": [
    { "duration": "10s", "rps": 100 },
    { "duration": "20s", "rps": 500 }
  ],
  "steps": [
    { "name": "home", "path": "/", "weight": 3 },
    { "name": "profile", "path": "/user/{id}", "weight": 1 },
    { "name": "login", "method": "POST", "path": "/login", "body": "user={user}" }
  ]
}
```

- In open mode (`--rate`) ramp stages use `rps`; in closed mode (`-c`) they use `concurrency`.
  Ramp duration replaces `-d`.
- `--poisson` draws open-loop arrivals from an exponential distribution around the target
  rate instead of a fixed cadence, so staged ramps produce bursty, realistic traffic.
- `--slo METRIC=LIMIT` turns a `-r/--rate` run adaptive: a controller re-tunes the offered
  rate every second, climbing while the metric stays under 85% of the limit and backing off
  when it exceeds it. `--rate-min`/`--rate-max` bound the search.
- `warmup` traffic is measured but excluded from the report; the timeline starts afterwards.
- `{column}` placeholders are filled from the CSV feed, cycling rows per worker.
- `think_time` is applied between requests in closed mode only; the open-loop feed owns pacing.
- Per-step counters, percentiles and errors appear in the text report and in JSON (`steps`).

## Interactive setup

Running `lat` with no target opens the setup screen. It is pre-filled from any flags you
passed, so `lat --rate 200 --json run.json` opens a form with those values.

![live dashboard](docs/assets/dashboard.svg)

| Screen | Keys |
|---|---|
| Setup | tab/up/down move, space toggle mode or ceilings, enter next, ctrl+s start, ctrl+o save profile, ctrl+p profiles, ctrl+h history, esc quit |
| Setup page 2 | pgup/pgdn switches page; scenario, HTTP/2, TLS, proxy, auth, exports and fail-on |
| Dashboard | q / ctrl-c stops the run |
| Results | j save JSON, c save CSV, r run again, n new setup, h history, q quit |
| Profiles | enter load, esc back |
| History | enter load the saved configuration, r load and run, esc back |

The headers field is a single line; separate multiple headers with `;`, for example
`Accept: */*; X-Test: 1`. A semicolon inside a value stays part of that value, so
`Cookie: session=abc; theme=dark` is sent as one header.

After you press start against a public host, the panel asks you to type the host name before
any request is sent. Cancelling returns to the setup screen. Profiles drop `Authorization`,
`Cookie`, `Set-Cookie` and `X-Api-Key` headers, bearer/basic credentials and proxy userinfo on
save and tell you that they did.

Press `Ctrl-C` during a plain run to stop early: the partial measurement is printed and the exit
code is `130`.

Every finished run is archived as JSON under `~/.lat/runs/` with the configuration and the
summary, which is what the history screen lists. Credentials, secret headers and request
bodies are redacted before they are stored; state files are created user-only (mode 0600 on
Unix). The results screen writes JSON/CSV to the
paths from the setup form; empty paths fall back to `lat-<timestamp>-report.json` and
`lat-<timestamp>-timeline.csv`.

The live dashboard starts automatically in an interactive terminal. Press `q` or `Ctrl-C` to
stop the run, or pass `--no-tui` for plain output. After the timer ends the final text report
is printed and the optional JSON/CSV files are written.

CSV columns:
`second,completed,rps,errors,p50_ms,p99_ms,corrected_p50_ms,corrected_p99_ms`. The timeline is
sampled every second with per-interval percentiles (only requests completed in that second), so
a run shorter than one second produces a single row.

Public hosts require typing the host name back:

```
Target host 'example.com' is not a local address.
...
Type the host name exactly (example.com) to confirm:
```

`--assume-authorized` skips the prompt for authorized CI runs; it requires `--acknowledge-risk` and bypasses no other guardrail.

## Output

```
latency ms  p50 0.61  p90 1.02  p99 2.44  p99.9 4.10
            min 0.18  mean 0.72  stdev 0.41  max 6.02
ttfb ms     p50 0.40  p90 0.71  p99 1.90  p99.9 3.33
corrected   p50 1.10  p90 1.80  p99 3.90  p99.9 6.40   (queue wait p50 0.40 ms)
status      200=12034
```

The `corrected` line appears for open-loop runs. It adds the time a request spent waiting in
LAT's own scheduling queue to its measured latency, which is the standard way to avoid
coordinated omission hiding slow responses during overload.

## Evidence and integrations

| Surface | Use |
|---|---|
| `--json PATH` | Full report: summary, timeline, per-step stats, manifest fingerprint |
| `--csv PATH` | One row per second for spreadsheets |
| `--ndjson PATH` | Line-delimited events for log pipelines; `{"type":"sample",...}` then a final `{"type":"summary",...}` |
| `--html PATH` | Self-contained report with tables and no external assets or scripts |
| `--prometheus ADDR` | Live `/metrics` on a loopback address while the run is active |
| `--prometheus-token TOKEN` | Bearer token for `/metrics`; required with `--prometheus` |
| `--acknowledge-risk` | Required with `--unlimited`, `--assume-authorized` or `--proxy` |
| `--baseline PATH` | Deltas for rps, p50, p99 and errors against an earlier JSON report |
| `--junit PATH` | JUnit XML report with one test case per step plus a thresholds case |
| `--completions SHELL` / `--man` | Shell completions and a roff man page on stdout |

The manifest hash covers target, mode, method, duration, timeout, header names, body size,
scenario shape, proxy/auth/cookie presence and the number of pinned addresses. Header values and
credentials are never included.

A self-hosted GitHub Action lives in `.github/actions/lat`. It builds the release binary, runs
the analysis with `--no-tui --assume-authorized`, writes JSON and HTML evidence and fails the job
on a p99 breach. Use it only for targets your workflow is authorized to test.

## Scale and sharding

`--shards N` starts `N` local `lat` processes and merges their evidence in the parent. Each
child exports counters plus serialized HDR histograms, so p50/p99 and per-step statistics stay
exact instead of being averaged. The merged timeline keeps one row per second.

```powershell
lat http://127.0.0.1:8099/ --rate 20000 --unlimited --acknowledge-risk --workers 64 --shards 4 -d 10s --no-tui --json run.json
```

Limits: sharding currently supports plain runs only. `--scenario`, `--ndjson` and `--prometheus`
are rejected in sharded mode, and the target is authorized once in the parent before children
start. `bench/README.md` documents the loopback methodology for throughput, rate accuracy and
soak drift.

## Guardrails

| Guard | Behaviour |
|---|---|
| Loopback targets | `127.0.0.0/8`, `::1` and `localhost` run without prompting |
| Private and public targets | RFC1918, IPv6 ULA, link-local and public hosts require typing the host name back |
| Unsafe addresses | `0.0.0.0`, broadcast, multicast, link-local are refused |
| Schemes | only `http` and `https` |
| Default ceilings | 1000 rps, 50 connections, 256 workers, 600 s |
| Redirects | not followed; 3xx responses are counted as status codes |
| Thresholds | `--fail-on` checks run after the report and exit with code 2 when breached |
| Audit | every run appended to `~/.lat/runs.log`; finished runs archived under `~/.lat/runs/` |

The local/public decision is made once, from the URL host and its resolution at startup. A
public hostname that resolves to a local address at that moment is treated as local, so do not
rely on this gate against DNS rebinding or a target you do not control; it is a confirmation
step for authorized testing, not a network boundary.

## Legal

Use LAT only against systems you own or are explicitly authorized in writing to test.
Unauthorized load against a system is a denial-of-service attack and is illegal in most
jurisdictions. The confirmation gate exists to make that boundary explicit; it is not a license
to test third-party services.

## Security

See [SECURITY.md](SECURITY.md) for the threat model, authorization gate, secret handling and vulnerability reporting.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

## License

Dual-licensed under either of:

- MIT: [LICENSE-MIT](LICENSE-MIT)
- Apache-2.0: [LICENSE-APACHE](LICENSE-APACHE)

You may choose either license.

