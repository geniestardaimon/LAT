# Benchmarks

All numbers are produced locally with the release build and the bundled
`echo_server` example. They are reproducibility evidence, not a claim about
any third-party service.

## Setup

```powershell
cargo build --release
cargo run --release --example echo_server
```

The server binds `127.0.0.1:8099`.

## Closed loop throughput

```powershell
.\scripts\bench.ps1 -Baseline C:\path\to\lat-2.1.2.exe -Candidate .\target\release\lat.exe
```

The harness restarts the echo server for each side, discards a 5 s warmup, runs
5 rounds of 30 s in alternating order and prints the median with the IQR for
rate, p50, p99 and client CPU, plus the candidate delta. Use `-Raw` for raw mode
and `-Affinity 0x0F` to pin the client.
```

## Open loop rate accuracy

```powershell
lat http://127.0.0.1:8099/ --rate 5000 -d 10s --no-tui --json bench/open.json
```

Rate accuracy is `completed / (rate * seconds)`; the scorecard target is
within 0.5% over ten seconds.

## Local sharding

```powershell
lat http://127.0.0.1:8099/ --rate 20000 --unlimited --acknowledge-risk --shards 4 -d 10s --no-tui --json bench/sharded.json
```

Each child reports counters and HDR histograms, and the parent merges them, so
percentiles stay exact. Timeline rows are merged sample by sample.

## Raw mode

```powershell
lat http://127.0.0.1:8099/ -c 64 -d 10s --transport raw --no-tui
```

The raw transport preformats the request once, keeps a reused read buffer and
records only counters and a latency histogram, so it drops TTFB, corrected
latency, the timeline and per-step statistics. It supports `http://` targets in
closed-loop runs only.

## Poisson arrivals

```powershell
lat http://127.0.0.1:8099/ --rate 500 --poisson -d 30s --no-tui
```

Inter-arrival times are drawn from an exponential distribution around the
requested mean, which models independent clients better than evenly spaced
slots. The 1-second queue delay still feeds the corrected latency.

## Soak

```powershell
.\scripts\soak.ps1 -Rate 500 -Duration 1h -Out bench/soak.csv
```

```sh
sh scripts/soak.sh -r 500 -d 1h -o bench/soak.csv -j bench/soak.json
```

Both scripts sample resident memory every ten seconds, print the first-to-last
drift against the warmup baseline and the drift over the last five minutes, and
exit 1 above a 5% drift. `scripts/soak.sh` runs on any POSIX shell, including
Termux, where a native `aarch64` build is needed because no release asset targets
`aarch64-linux-android`.

## Measured on this machine (2026-12-06)

Windows desktop, release build, bundled `echo_server`, loopback, same host:

| Test | Command | Result |
|---|---|---|
| Closed loop | `-c 64 -d 10s` | 116,100 to 118,200 req/s, 0 errors, p50 0.52 ms, p99 1.26 ms |
| Closed loop raw | `-c 64 -d 10s --transport raw` | 176,900 to 178,700 req/s, 0 errors, p50 0.34 ms, p99 0.76 ms |
| Open loop | `--rate 5000 --unlimited --acknowledge-risk -d 10s` | 50,000 requests, 4,985 req/s (-0.3%), 0 errors |
| Sharded | `--rate 20000 --unlimited --acknowledge-risk --shards 4 -d 10s` | 200,000 requests, 19,971 req/s, 0 errors |
| Soak | `--rate 500 -d 1h` on a phone | 1,799,480 requests, 0.03% transport errors, last-five-minute RSS drift 0.34% |

The closed-loop figure is bound by the client and server on one machine; it is
not a statement about remote targets. Rate error is measured against wall-clock
elapsed time, so the 0.3% undershoot includes process start-up.


