//! Supply-chain guard: every GitHub Action must be pinned to a full commit SHA.
//!
//! GitHub resolves a mutable tag (or branch) each time a workflow runs, so a
//! tag reference silently changes what executes. The workflows and the
//! composite action therefore use 40-character commit SHAs only; this test
//! fails when a pin is malformed, shortened or missing.

use std::fs;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn yaml_files(dir: &Path, files: &mut Vec<PathBuf>) {
    let entries =
        fs::read_dir(dir).unwrap_or_else(|error| panic!("cannot read {}: {error}", dir.display()));
    for entry in entries {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            yaml_files(&path, files);
        } else if matches!(
            path.extension().and_then(std::ffi::OsStr::to_str),
            Some("yml" | "yaml")
        ) {
            files.push(path);
        }
    }
}

fn is_commit_sha(pin: &str) -> bool {
    pin.len() == 40
        && pin
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[test]
fn actions_are_pinned_to_full_commit_shas() {
    let root = repo().join(".github");
    let mut files = Vec::new();
    yaml_files(&root, &mut files);
    assert!(!files.is_empty(), "no workflow files found under .github");

    let mut problems = Vec::new();
    for file in &files {
        let text = fs::read_to_string(file).expect("workflow file is not utf-8");
        for (index, line) in text.lines().enumerate() {
            let line = line.trim_start();
            let reference = line
                .strip_prefix("- uses:")
                .or_else(|| line.strip_prefix("uses:"))
                .map(str::trim);
            let Some(reference) = reference else {
                continue;
            };
            if reference.starts_with("./") || reference.starts_with("docker://") {
                continue;
            }
            let Some((action, pin)) = reference.split_once('@') else {
                problems.push(format!(
                    "{}:{}: {reference} has no @pin",
                    file.display(),
                    index + 1
                ));
                continue;
            };
            if !is_commit_sha(pin) {
                problems.push(format!(
                    "{}:{}: {action} is pinned to {pin:?}, not a 40-character commit SHA",
                    file.display(),
                    index + 1
                ));
            }
        }
    }
    assert!(
        problems.is_empty(),
        "invalid action pins:\n{}",
        problems.join("\n")
    );
}
