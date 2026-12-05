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
  "ramp": {
    "stages": [
      { "duration": "10s", "concurrency": 2 },
      { "duration": "20s", "concurrency": 20 }
    ]
  }
}
```

Rules:

- `weight` is relative; steps are picked with a deterministic weighted choice per request.
- `think_time` applies between requests in closed-loop mode.
- `warmup` traffic is sent but excluded from statistics, timeline and per-step tables.
- `ramp.stages` use either `rps` (open loop, requires `--rate`) or `concurrency` (closed loop);
  mixing modes is rejected.
- `data` is a CSV beside the scenario; `{column}` placeholders are replaced per request, rows
  cycle. Unknown placeholders are left as-is.
- Default ceilings still apply to ramp targets unless `--unlimited` is set.

Run it:

```powershell
laost https://staging.example.com/ --rate 100 --scenario catalog.json --json run.json
laost https://staging.example.com/ --scenario catalog-closed.json -d 1m --no-tui
```

Per-step results appear in the text report and in the JSON `steps` array.
