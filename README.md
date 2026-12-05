# LDoST — Legal Denial of Service Tool

**Authorized load analysis. Measures, never crashes.**

LDoST is a high-performance HTTP load and stress testing engine written in Rust. It shows how a
service behaves under sustained load: request rate, throughput, error rates, status-code
distribution, and rigorous latency percentiles (p50, p90, p99, p99.9) built on HDR histograms.

It is not an attack tool. There is no distributed mode, no source-address spoofing, no
amplification, and no evasion. Public targets must be confirmed interactively (or explicitly
authorized for automation), and every run is logged locally.

## Features

- Two scheduling modes:
  - closed-loop: a fixed number of concurrent connections (`-c`)
  - open-loop: a fixed request rate (`-r`) with a bounded queue, so the requested rate is kept
    even when the server slows down
- Keep-alive connection pooling, HTTP/1.1, TLS via rustls (system root store)
- HDR histogram statistics in microseconds: p50/p90/p99/p99.9, min/mean/stdev/max
- TTFB and total latency measured separately
- Status-code breakdown, transport errors/timeouts, bytes and MiB/s
- Text report, JSON report (`--json`), append-only run log (`~/.ldost/runs.log`)
- Safety ceilings: 1000 rps, 50 connections, 256 workers, 600 s; `--unlimited` lifts them

## Build

```powershell
cargo build --release
```

## Usage

```powershell
# closed-loop against a local service
ldost http://127.0.0.1:8080/ -c 20 -d 30s

# open-loop, 200 req/s for one minute, JSON report
ldost https://staging.example.com/ --rate 200 --workers 64 -d 1m --json report.json

# POST with headers and body
ldost http://127.0.0.1:8080/api -m POST -H "Content-Type: application/json" -b '{"ping":true}' -d 10s
```

Public hosts require typing the host name back:

```
Target host 'example.com' is not a local address.
...
Type the host name exactly (example.com) to confirm:
```

`--assume-authorized` skips the prompt for authorized CI runs; it bypasses no other guardrail.

## Output

```
latency ms  p50 0.61  p90 1.02  p99 2.44  p99.9 4.10
            min 0.18  mean 0.72  stdev 0.41  max 6.02
ttfb ms     p50 0.40  p90 0.71  p99 1.90  p99.9 3.33
status      200=12034
```

## Guardrails

| Guard | Behaviour |
|---|---|
| Local targets | loopback, RFC1918, IPv6 ULA, link-local run without prompting |
| Public targets | the host name must be typed back before any request is sent |
| Unsafe addresses | `0.0.0.0`, broadcast, multicast, link-local are refused |
| Schemes | only `http` and `https` |
| Default ceilings | 1000 rps, 50 connections, 256 workers, 600 s |
| Redirects | not followed |
| Audit | every run appended to `~/.ldost/runs.log` |

## Legal

Use LDoST only against systems you own or are explicitly authorized in writing to test.
Unauthorized load against a system is a denial-of-service attack and is illegal in most
jurisdictions. The confirmation gate exists to make that boundary explicit; it is not a license
to test third-party services.
