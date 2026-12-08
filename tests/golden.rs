use std::time::Duration;

use lat::metrics::{summarize, Percentiles, Sample, StepSummary, WorkerStats};

fn fixture_summary() -> lat::metrics::Summary {
    let mut stats = WorkerStats::new();
    for micros in [500u64, 900, 1200, 2500, 4000] {
        let latency = Duration::from_micros(micros);
        stats.record_success(200, latency, latency / 2, 2, latency, Duration::ZERO);
    }
    stats.record_failure();
    let mut summary = summarize(stats, Duration::from_secs(10), 0);
    summary.timeline = vec![Sample {
        second: 1.0,
        completed: 5,
        rps: 5.0,
        errors: 1,
        p50_ms: 1.2,
        p99_ms: 4.0,
        corrected_p50_ms: 1.2,
        corrected_p99_ms: 4.0,
    }];
    summary.steps = vec![StepSummary {
        name: "home".to_owned(),
        attempted: 6,
        completed: 5,
        errors: 1,
        http_errors: 0,
        ok: 5,
        checks_failed: 0,
        capture_errors: 0,
        bytes: 10,
        rps: 0.5,
        latency_ms: Percentiles {
            p50: 1.2,
            p90: 2.5,
            p99: 4.0,
            p999: 4.0,
            min: 0.5,
            max: 4.0,
            mean: 1.82,
            stdev: 1.2,
        },
        ttfb_ms: Percentiles {
            p50: 0.6,
            p90: 1.25,
            p99: 2.0,
            p999: 2.0,
            min: 0.25,
            max: 2.0,
            mean: 0.91,
            stdev: 0.6,
        },
    }];
    summary
}

#[test]
fn summary_json_matches_contract_fixture() {
    let json = serde_json::to_string_pretty(&fixture_summary()).unwrap();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/summary_v1.json"
    );
    if std::env::var_os("LAT_UPDATE_FIXTURES").is_some() {
        std::fs::create_dir_all(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures")).unwrap();
        std::fs::write(path, format!("{json}\n")).unwrap();
        return;
    }
    let expected = include_str!("fixtures/summary_v1.json");
    assert_eq!(format!("{json}\n"), expected.replace("\r\n", "\n"));
}

#[test]
fn csv_header_matches_contract_fixture() {
    let path = std::env::temp_dir().join("lat-contract.csv");
    lat::report::write_csv(path.to_str().unwrap(), &fixture_summary()).unwrap();
    let content = std::fs::read_to_string(&path).unwrap();
    let header = content.lines().next().unwrap();
    assert_eq!(
        header,
        "second,completed,rps,errors,p50_ms,p99_ms,corrected_p50_ms,corrected_p99_ms"
    );
}
