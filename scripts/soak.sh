#!/usr/bin/env sh
# POSIX soak harness: runs `lat` against a loopback target and samples RSS.
# Mirrors scripts/soak.ps1: warmup baseline, cold drift, last-5-minute drift, peak.
set -eu

target="http://127.0.0.1:8099/"
rate="500"
duration="1h"
sample="10"
warmup="600"
out="bench/soak.csv"
json="bench/soak.json"

usage() {
    cat <<'EOF'
usage: scripts/soak.sh [-t URL] [-r RATE] [-d DURATION] [-s SAMPLES] [-w WARMUP_S] [-o CSV] [-j JSON]

  -t, --target     target URL              (default http://127.0.0.1:8099/)
  -r, --rate       open-loop request rate  (default 500)
  -d, --duration   run duration            (default 1h)
  -s, --sample     RSS sample interval     (default 10 seconds)
  -w, --warmup     warmup baseline seconds (default 300)
  -o, --out        CSV output path         (default bench/soak.csv)
  -j, --json       JSON summary path       (default bench/soak.json)
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        -t|--target) target="$2"; shift 2 ;;
        -r|--rate) rate="$2"; shift 2 ;;
        -d|--duration) duration="$2"; shift 2 ;;
        -s|--sample) sample="$2"; shift 2 ;;
        -w|--warmup) warmup="$2"; shift 2 ;;
        -o|--out) out="$2"; shift 2 ;;
        -j|--json) json="$2"; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "unknown argument: $1" >&2; usage >&2; exit 2 ;;
    esac
done

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
exe="$here/../target/release/lat"
if [ ! -x "$exe" ]; then
    echo "release binary missing; run: cargo build --release" >&2
    exit 1
fi

mkdir -p "$(dirname -- "$out")" "$(dirname -- "$json")"

"$exe" "$target" --rate "$rate" -d "$duration" --no-tui --unlimited --acknowledge-risk --json "$json" &
pid=$!

printf 'elapsed_s,rss_bytes\n' > "$out"
started=$(date +%s)
while kill -0 "$pid" 2>/dev/null; do
    rss=$(awk '/^VmRSS:/{print $2 * 1024}' "/proc/$pid/status" 2>/dev/null || true)
    if [ -n "${rss:-}" ]; then
        printf '%s,%s\n' "$(( $(date +%s) - started ))" "$rss" >> "$out"
    fi
    sleep "$sample"
done

if ! wait "$pid"; then
    echo "lat exited with a non-zero status" >&2
    exit 1
fi

awk -F, -v warm="$warmup" '
NR == 1 { next }
{
    n++
    t[n] = $1 + 0
    r[n] = $2 + 0
    if (n == 1 || r[n] > peak) peak = r[n]
}
END {
    if (n < 2) {
        print "not enough samples in the CSV" > "/dev/stderr"
        exit 2
    }
    last = r[n]
    first = r[1]
    base = first
    for (i = 1; i <= n; i++) {
        if (t[i] >= warm) { base = r[i]; break }
    }
    drift = (base > 0) ? (last - base) / base * 100 : 0

    tail_first = 0
    tail_time = t[n] - 300
    for (i = 1; i <= n; i++) {
        if (t[i] >= tail_time) { tail_first = r[i]; break }
    }
    tail = (tail_first > 0) ? (last - tail_first) / tail_first * 100 : 0

    printf "samples: %d, rss %d -> %d bytes\n", n, first, last
    printf "warmup baseline at %ds: %d bytes, drift %.2f%%\n", warm, base, drift
    printf "last 5 min drift %.2f%%, peak %d bytes\n", tail, peak
    if (drift < -5 || drift > 5) {
        printf "RSS drift exceeds the 5%% target\n" > "/dev/stderr"
        exit 1
    }
}' "$out"
