# Quickstart

## Install

Windows:

```powershell
irm https://raw.githubusercontent.com/geniestardaimon/LAT/main/scripts/install.ps1 | iex
```

Linux and macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/geniestardaimon/LAT/main/scripts/install.sh | sh
```

From source: `cargo install --path . --locked`.

## First run

Start a local target you control, then:

```powershell
lat http://127.0.0.1:8099/ -c 20 -d 30s
```

The dashboard shows rps, percentiles, TTFB, corrected latency, status codes and a trend line.
`q` stops the run.

Open-loop instead of fixed concurrency:

```powershell
lat http://127.0.0.1:8099/ --rate 500 -d 1m --json run.json --csv run.csv
```

## Faster and more realistic runs

```powershell
lat http://127.0.0.1:8099/ -c 64 -d 10s --transport raw          # counters-only transport
lat http://127.0.0.1:8099/ --rate 200 --slo p99=5ms -d 1m   # adaptive rate
lat ws://127.0.0.1:8099/ws --ws -c 8 -d 30s            # WebSocket round trips
lat http://127.0.0.1:8099/events --sse -c 4 -d 30s     # SSE event latency
lat agent --bind 127.0.0.1:7878 --token secret         # start an agent
lat agent --bind 127.0.0.1:7878 --token secret   # prints sha256:<fingerprint>
lat http://127.0.0.1:8099/ -c 64 -d 30s --agents 127.0.0.1:7878 \
  --agent-token secret --agent-fingerprint <fingerprint>
```

`--transport raw` only supports `http://` targets in closed-loop runs; WS, SSE and distributed runs are
closed-loop as well. See the README sections for the full restrictions.

## Interactive setup

`lat` with no arguments opens the setup form. `ctrl+s` starts, `ctrl+o` saves a profile,
`ctrl+p` lists profiles, `ctrl+h` lists past runs, `pgup/pgdn` reaches the transport page.

Public hosts require typing the host name back before any traffic is sent; local addresses run
directly.

## CI gate

```powershell
lat https://staging.example.com/ --rate 200 -d 1m `
  --fail-on p99=500ms --fail-on error-rate=1% --json run.json --html run.html
```

Exit codes: `0` clean, `1` runtime error, `2` threshold breach, `64` usage error, `130`
interrupted.

## Next

- [Scenarios](scenarios.md) for multi-step plans, data feeds and ramps.
- [Benchmarks](benchmarks.md) for the measured loopback numbers.
- [Measurement contract](measurement-contract.md) for the stable report schema.
