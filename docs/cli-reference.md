# CLI reference

Generated from the binary. Do not edit by hand: run `scripts/gen-cli-reference.ps1`
after changing a flag. The docs job in CI regenerates the file and fails when it drifts.

## lat --help

```text
LAT - authorized load analysis. Measures, never crashes.

Usage: lat [OPTIONS] [TARGET] [COMMAND]

Commands:
  init     Write a starter config file and exit
  compare  Compare two JSON reports and flag regressions
  import   Convert a recorded document into a LAT scenario
  agent    Serve distributed jobs for a master running `lat --agents`
  help     Print this message or the help of the given subcommand(s)

Arguments:
  [TARGET]
          Target URL (http or https); omit it (or pass "tui") to open the interactive setup. Local addresses run directly; public hosts need confirmation

Options:
  -c, --concurrency <CONCURRENCY>
          Closed-loop mode: number of concurrent connections
          
          [default: 10]

  -r, --rate <RATE>
          Open-loop mode: target requests per second. When set, it takes precedence over -c/--concurrency

      --workers <WORKERS>
          Workers used to execute open-loop requests
          
          [default: 64]

      --poisson
          Draw open-loop arrivals from a Poisson process (exponential gaps around the target rate) instead of a fixed cadence. Requires -r/--rate

      --transport <TRANSPORT>
          Request transport: `hyper` (default, full features), `raw` (counters and latency only) or `fast` (raw loop with full analytics). Raw and fast reject rate, scenario, proxy, cookies, TLS and HTTP/2

          Possible values:
          - hyper: hyper client: HTTP/2, TLS, proxies, cookies, scenarios
          - raw:   Hand-written HTTP/1.1 keep-alive: counters and latency only
          - fast:  Hand-written HTTP/1.1 keep-alive with full analytics
          
          [default: hyper]

      --slo <SLO>
          Adaptive mode: steer the offered rate towards METRIC=LIMIT, for example `--slo p99=50ms`. Requires -r/--rate as the starting point

      --rate-min <RATE_MIN>
          Lower bound for the adaptive rate (requests per second)

      --rate-max <RATE_MAX>
          Upper bound for the adaptive rate (requests per second)

      --ws
          Talk to the target over WebSocket: one connection per worker, and every message send is measured as a round trip. Use a ws:// or wss:// target

      --ws-message <WS_MESSAGE>
          Message sent by each WebSocket round trip
          
          [default: ping]

      --sse
          Consume a Server-Sent Events stream and measure event inter-arrival latency instead of request latency. Use an http:// or https:// target

      --agents <ADDR,...>
          Spread the closed-loop run across remote agents: a comma-separated list of host:port addresses. Requires --agent-token and --agent-fingerprint

      --agent-fingerprint <HEX,...>
          Agent TLS certificate fingerprints (sha256 hex), one per agent or a single value shared by all. The agent prints its fingerprint at startup

      --agent-token <TOKEN,...>
          Agent token(s): one shared token or one per agent, comma-separated (or set LAT_AGENT_TOKEN for a single agent)

  -d, --duration <DURATION>
          Test duration, e.g. 10s, 500ms, 1m
          
          [default: 10s]

      --scenario <PATH>
          Declarative scenario JSON: weighted steps, ramp stages, think time, CSV data

      --config <PATH>
          JSON config file with defaults; explicit CLI flags win

  -m, --method <METHOD>
          HTTP method
          
          [default: GET]

  -H, --header <NAME: VALUE>
          Extra header, repeatable: -H "Accept: */*"

  -b, --body <BODY>
          Request body

      --timeout <TIMEOUT>
          Per-request timeout in seconds
          
          [default: 10]

      --http2
          Force HTTP/2 (prior knowledge on http://, ALPN on https://). Without it, HTTPS negotiates h2 or http/1.1 through ALPN

      --no-http2
          

      --no-cookie-jar
          

      --proxy <URL>
          Route traffic through an HTTP CONNECT proxy, e.g. http://user:pass@127.0.0.1:8080

      --insecure
          Disable TLS certificate verification. Only for controlled test targets

      --ca-cert <PATH>
          Extra PEM root certificate(s) to trust

      --client-cert <PATH>
          PEM client certificate for mutual TLS

      --client-key <PATH>
          PEM private key for mutual TLS

      --cookie-jar
          Keep cookies set by the target for the rest of the run

      --bearer <TOKEN>
          Send an Authorization header with a bearer token

      --basic <USER:PASS>
          Send an Authorization: Basic header derived from USER:PASS

      --json <PATH>
          Write the final report as JSON to this path ("-" for stdout)

      --junit <PATH>
          Write a JUnit XML report (CI test results) to this path

      --csv <PATH>
          Write the one-second timeline as CSV to this path

      --ndjson <PATH>
          Stream one JSON event per line to this file

      --html <PATH>
          Write a self-contained HTML report to this path

      --baseline <PATH>
          Compare this run against a previous JSON report

      --prometheus <ADDR>
          Serve live Prometheus metrics on ADDR (loopback only); requires --prometheus-token

      --completions <SHELL>
          Print shell completions to stdout and exit
          
          [possible values: bash, elvish, fish, powershell, zsh]

      --man
          Print a man page to stdout and exit

      --shards <N>
          Split the run across this many local processes and merge exact percentiles
          
          [default: 1]

      --unlimited
          Lift the built-in rate/concurrency/duration ceilings; requires --acknowledge-risk

      --assume-authorized
          Skip the interactive host confirmation; requires --acknowledge-risk

      --acknowledge-risk
          Acknowledge the safety property removed by --unlimited, --assume-authorized or --proxy

      --prometheus-token <TOKEN>
          Bearer token for the Prometheus endpoint; required with --prometheus

      --no-tui
          Disable the live dashboard and print only the final report

      --fail-on <METRIC=LIMIT>
          Fail with exit code 2 when a metric breaches the limit, e.g. --fail-on p99=500ms or --fail-on error-rate=1%. Repeatable

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## lat agent --help

```text
Serve distributed jobs for a master running `lat --agents`

Usage: lat agent [OPTIONS]

Options:
      --bind <BIND>      Address to bind the agent to [default: 127.0.0.1:7878]
      --token <TOKEN>    Shared token; required for every bind (or LAT_AGENT_TOKEN)
      --tls-cert <PATH>  TLS certificate PEM for the agent. Defaults to a generated certificate kept under the LAT data directory
      --tls-key <PATH>   TLS private key PEM for the agent
      --allow-public     Allow jobs that target public addresses (refused by default)
  -h, --help             Print help
```

## lat compare --help

```text
Compare two JSON reports and flag regressions

Usage: lat compare [OPTIONS] <BASE> <CURRENT>

Arguments:
  <BASE>     Baseline report (the older run)
  <CURRENT>  Current report (the newer run)

Options:
      --tolerance <TOLERANCE>  Allowed regression per metric, in percent [default: 5]
  -h, --help                   Print help
```

## lat import --help

```text
Convert a recorded document into a LAT scenario

Usage: lat import <COMMAND>

Commands:
  har      Import a HAR export
  openapi  Import an OpenAPI 3 document
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## lat import har --help

```text
Import a HAR export

Usage: lat import har [OPTIONS] <FILE>

Arguments:
  <FILE>  HAR file to read

Options:
      --out <OUT>     Write the scenario here instead of stdout
      --with-checks   Turn recorded response statuses into expect blocks
      --keep-headers  Keep credential-bearing headers (Authorization, Cookie, API keys)
      --keep-body     Keep recorded request bodies (they may contain passwords or tokens)
  -h, --help          Print help
```

## lat import openapi --help

```text
Import an OpenAPI 3 document

Usage: lat import openapi [OPTIONS] <FILE>

Arguments:
  <FILE>  OpenAPI file to read

Options:
      --out <OUT>  Write the scenario here instead of stdout
      --keep-body  Keep example request bodies (they may contain passwords or tokens)
  -h, --help       Print help
```

