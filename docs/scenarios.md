# Scenarios

A scenario is a declarative JSON file. It never contains code; steps must stay on the target
origin (path or absolute URL) and the file is capped at 16 MiB and 1,000 steps.

```json
{
  "name": "catalog",
  "think_time": "20ms",
  "warmup": "5s",
  "data": "ids.csv",
  "steps": [
    { "name": "home", "method": "GET", "path": "/", "weight": 8 },
    { "name": "item", "method": "GET", "path": "/item/{id}", "weight": 2 }
  ],
  "ramp": [
    { "duration": "10s", "concurrency": 2 },
    { "duration": "20s", "concurrency": 20 }
  ]
}
```

Rules:

- `weight` is relative; steps are picked with a deterministic weighted choice per request.
- `think_time` applies between requests in closed-loop mode.
- `warmup` traffic is sent but excluded from statistics, timeline and per-step tables.
- `ramp` is an array of stages; each stage uses either `rps` (open loop, requires `--rate`)
  or `concurrency` (closed loop); mixing modes is rejected.
- `data` is a CSV beside the scenario; `{column}` placeholders are replaced per request, rows
  cycle. Unknown placeholders are left as-is.
- Default ceilings still apply to ramp targets unless `--unlimited` is set.

Run it:

```powershell
lat https://staging.example.com/ --rate 100 --scenario catalog.json --json run.json
lat https://staging.example.com/ --scenario catalog-closed.json -d 1m --no-tui
```

Per-step results appear in the text report and in the JSON `steps` array.

## Response expectations

A step may validate every response it receives. When `expect` is present the response body is
captured (first 1 MiB) and checked; a mismatch is counted as a **check failure** — the request
keeps its latency and status, but the run exits with code 2 once `check-failure-rate` or a
step threshold is breached.

```json
{
  "name": "login",
  "method": "POST",
  "path": "/login",
  "body": "{\"user\":\"demo\"}",
  "expect": {
    "status": [200, 201],
    "contains": "\"token\"",
    "regex": "\"token\":\"[A-Za-z0-9._-]+\"",
    "json": { "$.ok": "true", "$.user.name": "demo" }
  },
  "thresholds": ["p99=250ms", "check-failure-rate=0%"]
}
```

- `status` — accepted codes; empty means any.
- `contains` — the body must contain this literal text.
- `regex` — the body must match this regular expression.
- `json` — path/value pairs; `$.a.b.0` walks objects and arrays, values compare as strings.
- `thresholds` — per-step `--fail-on` expressions (`p50`, `p90`, `p99`, `p99.9`,
  `error-rate`, `transport-error-rate`, `http-error-rate`, `check-failure-rate`). Breaches are
  reported per step and exit with code 2.

Global gates accept `check-failure-rate` as well:

```powershell
lat https://staging.example.com/ --scenario catalog.json --fail-on check-failure-rate=0.5% \
  --json run.json --junit junit.xml
```

`--junit PATH` writes a JUnit XML report (one test case per step plus a `thresholds` case) so
CI systems can render the result without parsing JSON.

## Importing a scenario

Recorded traffic and API descriptions can be turned into a scenario instead of written by
hand:

```powershell
lat import har session.har --out catalog.json
lat import openapi openapi.json --out api.json
```

- `lat import har FILE` reads the HAR `log.entries` array, keeps the request method, path
  (with query), headers and body, merges identical requests into one step with a `weight`,
  and drops credential headers (`Authorization`, `Cookie`, `Proxy-Authorization`,
  `X-Api-Key`, `X-Auth-Token`) unless `--keep-headers` is passed.
- `--with-checks` adds an `expect` block from each recorded response status, so replayed
  requests fail when the API changes shape.
- `lat import openapi FILE` walks `paths`, keeps the standard HTTP methods, fills
  `{parameter}` placeholders from `example` or `schema.example` (falling back to `1`), and
  uses the first `application/json` example as the request body.
- Both importers write to stdout without `--out`, cap the document at 32 MiB and the
  scenario at 1,000 steps, and write the output file with private permissions.

## Variable capture

A step can lift values out of a response and reuse them in later steps:

```json
{
  "steps": [
    {
      "name": "login",
      "path": "/login",
      "method": "POST",
      "body": "{\"user\":\"demo\",\"pass\":\"demo\"}",
      "capture": { "token": "json:$.access_token", "session": "header:X-Session-Id" }
    },
    {
      "name": "profile",
      "path": "/me",
      "headers": { "Authorization": "Bearer ${token}" },
      "expect": { "status": [200], "json": { "$.user.name": "demo" } }
    }
  ]
}
```

- `json:<path>` reads a JSON body path (`$.a.b.0`). Numbers and booleans are stored as text.
- `regex:<pattern>` stores the first capture group (or the whole match when there is none).
- `header:<name>` stores a response header value.

Variables are per worker, survive for the rest of the run, and expand as `${name}` in paths,
bodies and step headers. Unknown names are left untouched so a missing capture surfaces as a
failed request instead of silently hitting the wrong URL. A capture that cannot be extracted
counts as a check failure, so `check-failure-rate` gates catch broken chains.

