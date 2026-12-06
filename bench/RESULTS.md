# LAT benchmark results

Host: Intel Core i3-12100F, 16 GB RAM, Windows desktop.
Target: `examples/echo_server` (axum) on `127.0.0.1:8099`.
Binary: release build, `--unlimited`, no TLS, no proxy, 10 s per run, fresh server per run.

| Scenario | Result | Notes |
|---|---|---|
| Closed loop, `-c 64`, default transport | 116.1k to 118.2k req/s, p50 0.52 ms, p99 1.22 to 1.26 ms | full analysis per request |
| Closed loop, `-c 64`, `--raw` | 176.9k to 178.7k req/s, p50 0.34 ms, p99 0.74 to 0.76 ms | counters-only HTTP/1.1 path |
| Open loop, `--rate 5000` | 50,000 requests, 4,985 req/s (-0.3%), 0 errors | scheduler accuracy |
| Open loop, `--rate 500 --poisson` | 2,547 requests in 5 s, 508.5 req/s, 0 errors | exponential arrivals |
| Sharded, `--rate 20000 --shards 4` | 200,000 requests, 19,971 req/s | exact HDR merge |

The `--raw` row is not an apples-to-apples replacement: it skips TTFB, corrected latency, the
per-second timeline and per-step statistics, and it only supports `http://` targets in
closed-loop runs. The default transport keeps the full measurement contract.

## Soak status

A one-hour soak at 500 req/s finished on an Android phone (SM-A155F, Termux, native
`aarch64` build, `scripts/soak.sh`, 10 s RSS sampling):

- 1,799,997 attempted, 1,799,480 completed, 0.03% transport errors, 499.9 req/s sustained.
- RSS 28.6 MiB at the 300 s baseline, 38.8 MiB peak, **0.34% drift over the last five minutes**.
- The harness exits 1 on this run because its 5% rule compares against the 300 s baseline, which
  still sits inside warmup allocation growth. The final plateau, not that flag, is the signal.

The 2.0.x soak is pending operator approval and will be added here with its release evidence
before it is quoted as proof of a flat long-run profile. Raw CSV/JSON samples are local
artifacts under `bench/` and are not committed.

## Soak status - 2.5.1

A second one-hour soak ran on the same Android device (SM-A155F, Termux, native `aarch64`
build of 2.5.1, `scripts/soak.sh -r 500 -d 1h`, 10 s RSS sampling):

- 1,799,995 completed requests, every response `200`, 0 transport and 0 HTTP errors,
  500.0 req/s sustained.
- Latency p50 0.29 ms, p99 1.58 ms, p99.9 2.05 ms (corrected p50 1.57 ms, p99 3.24 ms).
- RSS 15.4 MiB at start, 21.3 MiB after 300 s, 26.9 MiB peak. Drift over the last five
  minutes was 1.14 %, so the profile plateaus instead of climbing.
- The harness still exits 1: its 5 % rule compares against the 300 s baseline (26.1 %),
  which sits inside warmup allocation growth. The default warmup in `scripts/soak.sh`
  and `scripts/soak.ps1` is now 600 s so later runs compare against the plateau.
- A 3.0.0 rebuild and rerun with the longer warmup is deferred; the 2.5.1 run stands as
  the long-run evidence for this line.
