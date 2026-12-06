# Repository audit

Read-only inventory taken at commit `d8ca1bd` (LAT 2.4.0). This document is the
baseline for the 2.5.x cleanup line; every later claim in `CHANGELOG.md` should be
traceable to an entry here.

## 1. Repository size

| Item | Value |
|---|---|
| Pack size | 161.3 MiB |
| Loose object count | 61 |
| `.git` on disk | 161.6 MiB |
| Working tree | ~1 MiB of sources |

Cause: commit `45984c6` committed 1726 files from `target-tuned/` (release build
artifacts). Commit `055985b` untracked them, but the blobs remain in history.

The agreed threshold was 100 MiB, so the pruning path is approved: `git
filter-repo --path target-tuned --invert-paths`, force-push `main`, rewrite the 21
release tags to the new commits, keep the release assets (they are stored on the
release objects, not in the repository).

## 2. Source map

28 modules, roughly 8k lines outside tests.

| File | Lines |
|---|---|
| `src/form.rs` | 928 |
| `src/tui/app.rs` | 882 |
| `src/report.rs` | 769 |
| `src/scenario.rs` | 688 |
| `src/main.rs` | 686 |
| `src/tui/setup.rs` | 593 |
| `src/rawio.rs` | 497 |
| `src/agent.rs` | 454 |
| `src/guard.rs` | 451 |
| `src/import.rs` | 367 |

`form.rs`, `report.rs` and `tui/app.rs` are the three files where unrelated
responsibilities accumulate; they are the first split candidates.

## 3. Dependencies

`cargo tree -d` reports 31 duplicate dependency entries. Most come from the
`rustls`/`hyper`/`tokio` stacks pulling several semver ranges of the same crate
(for example two `base64` lines). Action: record the duplicates, try
`cargo update` and targeted `[patch]`/feature trimming, and keep `cargo deny`
in CI so new duplicates are visible.

## 4. Markers

| Marker | Count |
|---|---|
| `TODO` / `FIXME` / `XXX` in `src` and `tests` | 0 |
| `.unwrap()` in `src` | 120 |

The unwrap count includes test modules. The audit step is to separate production
unwraps from test unwraps and replace production ones with contextual errors.

## 5. Structural debt

1. **Transport duplication.** Six loops exist (`hyper` in `engine.rs`, `rawio.rs`
   counters-only worker, `rawio.rs` `worker_fast`, `wsio.rs`, `sse.rs`,
   `agent.rs`) with separate stats recording, deadline handling and retry rules.
2. **Limits scattered.** Ceilings live in `guard.rs`, `rawio.rs`, `sse.rs`,
   `wsio.rs`, `import.rs`, `scenario.rs`, `paths.rs` and `agent.rs`, and the docs
   restate them by hand.
3. **Flag conflict rules.** `guard::enforce_caps` is a long function of ad-hoc
   `if` statements with no table, and no test asserts each rule individually.
4. **Docs by hand.** README, `docs/*.md` and `bench/*.md` repeat the CLI surface;
   nothing fails when a flag is added and the docs are not updated.

## 6. Existing strengths

- 106 tests (85 unit, 3 main-binary, 2 property, 14 integration, 2 golden) and a
  clean `clippy -D warnings`.
- Release pipeline with provenance attestations, checksum verification and five
  targets.
- Measurement harness (`scripts/bench.ps1`) with interleaved A/B rounds, and a
  POSIX soak harness (`scripts/soak.sh`).

## 7. Next actions

| Priority | Action | Verification |
|---|---|---|
| P0 | History prune (`filter-repo`), force-push, re-point tags | `git count-objects -vH` under 10 MiB, tags resolve, releases keep assets |
| P1 | `limits.rs` as the single ceiling table, docs read from it | one source, docs drift test |
| P2 | Declarative flag-conflict matrix + one test per rule | `guard` tests |
| P3 | Exit-code tests (0, 1, 2, 64, 130) | integration tests |
| P4 | Split `form.rs` / `report.rs` / `tui/app.rs` responsibilities | no file over 600 lines |
| P5 | Generated CLI reference with CI drift check | `docs/cli-reference.md` |
| P6 | Property/fuzz coverage for `rawio`, `sse`, `import`, `scenario` | fuzz targets in CI (nightly) |
| P7 | Soak in CI (5 minutes) and the one-hour hardware run | drift under 5 percent |

The order above is a dependency chain: the history prune must land before tag
rewrites, and the limits table must land before the docs are generated.
