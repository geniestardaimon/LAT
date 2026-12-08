use std::process::Command;

fn main() {
    // VERSION and Cargo.toml must agree; a release that bumps one and forgets
    // the other would ship a binary lying about itself.
    let version = std::fs::read_to_string("VERSION")
        .map(|text| text.trim().to_owned())
        .unwrap_or_default();
    let package = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    if !version.is_empty() && version != package {
        panic!("VERSION says {version} but Cargo.toml says {package}");
    }
    println!("cargo:rerun-if-changed=VERSION");

    let commit = std::env::var("LAT_BUILD_COMMIT")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty() && value.len() <= 40)
        .filter(|value| value.chars().all(|ch| ch.is_ascii_hexdigit()))
        .or_else(|| {
            Command::new("git")
                .args(["rev-parse", "--short", "HEAD"])
                .output()
                .ok()
                .filter(|output| output.status.success())
                .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=LAT_COMMIT={commit}");
    println!("cargo:rerun-if-changed=.git/HEAD");
    // On a branch .git/HEAD only contains "ref: refs/heads/..."; watch the
    // referenced file as well, otherwise LAT_COMMIT goes stale across commits.
    if let Ok(head) = std::fs::read_to_string(".git/HEAD") {
        if let Some(reference) = head.trim().strip_prefix("ref: ") {
            println!("cargo:rerun-if-changed=.git/{reference}");
        }
    }
    println!("cargo:rerun-if-changed=.git/packed-refs");
    println!("cargo:rerun-if-env-changed=LAT_BUILD_COMMIT");
}
