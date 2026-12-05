# Release process

1. Update `VERSION`, `Cargo.toml` and `CHANGELOG.md`; run `cargo fmt --check`,
   `cargo clippy --all-targets -- -D warnings` and `cargo test`.
2. Verify the soak and benchmark evidence under `bench/`.
3. Commit, then tag: `git tag -a vX.Y.Z -m "LAoST X.Y.Z"` and push the tag.
4. The `release` workflow builds five targets, attaches archives, `SHA256SUMS` and notes to the
   GitHub release.
5. Check the release page, download one archive, verify its checksum and run `--version`.
6. Install from the published release with both install scripts; confirm the checksum path.
7. Move the `v1` tag to the new release only after the assets are verified.

The publish job only runs on tags; `workflow_dispatch` builds artifacts without publishing.
