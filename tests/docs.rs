use std::fs;
use std::path::PathBuf;

fn repo(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path)
}

#[test]
fn cli_reference_covers_every_flag() {
    let help = fs::read_to_string(repo("docs/cli-reference.md")).expect("cli reference missing");
    let reference = include_str!("../docs/cli-reference.md");
    assert_eq!(help, reference, "cli reference is not valid utf-8 text");
    for flag in [
        "--raw", "--fast", "--slo", "--agents", "--shards", "--junit",
    ] {
        assert!(reference.contains(flag), "cli reference is missing {flag}");
    }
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
