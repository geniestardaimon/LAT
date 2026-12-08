# Operations

## Local run

```bash
cargo build --release --locked
./target/release/lat http://127.0.0.1:8080 --rate 500 -d 60s --no-tui --json run.json
```

## Interleaved A/B benchmark

Single runs are noisy; always compare two binaries with the harness:

```powershell
./scripts/bench.ps1 -Target http://127.0.0.1:8099 -Baseline <old.exe> -Candidate <new.exe> -Rounds 5 -Seconds 30
./scripts/bench.ps1 -Target http://127.0.0.1:8099 -Baseline <old.exe> -Candidate <new.exe> -Raw
```

The harness restarts the echo server per side, discards a 5 s warmup, alternates the order
of the binaries and reports median and IQR for rps, p50, p99 and client CPU. Accept a
change only when the median improves and p99 does not regress.

## Soak

```bash
./scripts/soak.sh -t http://127.0.0.1:8099 -r 500 -d 1h -o bench/soak.csv -j bench/soak.json
```

The harness samples RSS every 10 s, takes a baseline after 600 s and exits non-zero when
the drift exceeds 5 %. Record the result in `bench/RESULTS.md`.

## Distributed run

```bash
lat agent --bind 0.0.0.0:7878 --token "$LAT_AGENT_TOKEN"
lat http://target/ -c 200 -d 60s --agents 10.0.0.5:7878,10.0.0.6:7878 \
  --agent-token "$LAT_AGENT_TOKEN" --agent-fingerprint "$LAT_AGENT_FINGERPRINTS"
```

Agents re-apply the same ceilings; the transport is plaintext TCP, so keep it on a trusted
network.

## Troubleshooting

| Symptom | Cause | Fix |
| --- | --- | --- |
| `cannot update the lock file` | `Cargo.toml` version bumped without refreshing `Cargo.lock` | run a plain `cargo build --release`, then `--locked` |
| exit 64 | usage error | read the message, fix the flags |
| `--transport raw runs in closed-loop mode only` | `--transport raw`/`--transport fast` with `--rate` | drop `--rate` |
| metrics endpoint not reachable | bind failed | the run aborts with the bind error |
