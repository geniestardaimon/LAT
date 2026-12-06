# Release process

1. Update `VERSION`, `Cargo.toml` and `CHANGELOG.md`; run `cargo fmt`, `cargo clippy
   --all-targets -- -D warnings` and `cargo test`.
2. Refresh the lock file, then prove a locked build: `cargo build --release` followed by
   `cargo build --release --locked`. A stale `lat` version in `Cargo.lock` fails the CI build
   step with "cannot update the lock file because --locked was passed".
3. Verify the soak and benchmark evidence under `bench/`.
4. Commit, then tag: `git tag -a vX.Y.Z -m "LAT X.Y.Z"` and push the tag.
5. The `release` workflow runs the verify job (fmt, clippy, tests, tag against `VERSION`), then
   builds five targets, attaches archives, `SHA256SUMS`, build-provenance attestations and notes
   to the GitHub release.
6. Check the release page, download one archive, verify its checksum, run
   `gh attestation verify <archive> --repo geniestardaimon/LAT` and check `--version`.
7. Install from the published release with both install scripts; confirm the checksum and, when
   `gh` is available, the attestation step.

The publish job only runs on tags; `workflow_dispatch` builds artifacts without publishing.
Tags and `main` are protected by rulesets, so moving a tag after a failed run needs an admin
bypass and a re-run.
