use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn repo(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path)
}

/// Regenerate the reference exactly the way scripts/gen-cli-reference.ps1 does
/// and compare it with the committed file. Running the binary is the point:
/// comparing the file with itself (the previous test) never noticed drift.
#[test]
fn cli_reference_matches_the_binary() {
    let binary = env!("CARGO_BIN_EXE_lat");
    let blocks: [(&str, &[&str]); 6] = [
        ("lat --help", &["--help"]),
        ("lat agent --help", &["agent", "--help"]),
        ("lat compare --help", &["compare", "--help"]),
        ("lat import --help", &["import", "--help"]),
        ("lat import har --help", &["import", "har", "--help"]),
        (
            "lat import openapi --help",
            &["import", "openapi", "--help"],
        ),
    ];

    let mut expected = String::from(
        "# CLI reference\n\nGenerated from the binary. Do not edit by hand: run `scripts/gen-cli-reference.ps1`\nafter changing a flag. The docs job in CI regenerates the file and fails when it drifts.\n\n",
    );
    for (title, args) in blocks {
        let output = Command::new(binary)
            .args(args)
            .output()
            .expect("cannot run the lat binary for the CLI reference");
        assert!(output.status.success(), "{title} failed");
        let text = String::from_utf8(output.stdout).expect("help output is not utf-8");
        let text = text.trim_end().replace("lat.exe", "lat");
        expected.push_str(&format!("## {title}\n\n```text\n{text}\n```\n\n"));
    }

    let reference =
        fs::read_to_string(repo("docs/cli-reference.md")).expect("cli reference missing");
    assert_eq!(
        reference.replace("lat.exe", "lat"),
        expected,
        "docs/cli-reference.md is stale: regenerate it with scripts/gen-cli-reference.ps1"
    );
}

#[test]
fn scenario_schema_is_well_formed() {
    let raw = fs::read_to_string(repo("docs/scenario.schema.json")).expect("schema missing");
    let schema: serde_json::Value = serde_json::from_str(&raw).expect("schema is not json");
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    let properties = &schema["properties"];
    for key in ["name", "ramp", "steps"] {
        assert!(
            properties.get(key).is_some(),
            "schema has no {key} property"
        );
    }
    let step = &properties["steps"]["items"]["properties"];
    for key in ["path", "method", "expect", "capture", "thresholds"] {
        assert!(step.get(key).is_some(), "step schema has no {key} property");
    }
    assert_eq!(schema["additionalProperties"], false);
}

#[test]
fn docs_index_links_resolve() {
    let index = fs::read_to_string(repo("docs/README.md")).expect("docs index missing");
    for line in index.lines() {
        let mut rest = line;
        while let Some(start) = rest.find("](") {
            let after = &rest[start + 2..];
            let end = after.find(')').unwrap_or(0);
            let target = &after[..end];
            rest = &after[end.min(after.len())..];
            if target.starts_with("http") || target.starts_with('#') || target.is_empty() {
                continue;
            }
            let path = repo("docs").join(target.split('#').next().unwrap_or(target));
            assert!(
                path.exists(),
                "docs index links to a missing file: {target}"
            );
        }
    }
}
