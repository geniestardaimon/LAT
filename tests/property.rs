use std::time::Duration;

use laost::metrics::{summarize, WorkerStats};
use laost::threshold;
use proptest::prelude::*;

proptest! {
    #[test]
    fn percentile_ordering_holds(micros in prop::collection::vec(0u64..2_000_000, 1..200)) {
        let mut stats = WorkerStats::new();
        for value in micros {
            let latency = Duration::from_micros(value);
            stats.record_success(200, latency, latency / 2, 3, latency, Duration::ZERO);
        }
        let summary = summarize(stats, Duration::from_secs(1), 0);
        let latency = &summary.latency_ms;
        prop_assert!(latency.min <= latency.p50);
        prop_assert!(latency.p50 <= latency.p90);
        prop_assert!(latency.p90 <= latency.p99);
        prop_assert!(latency.p99 <= latency.p999);
        prop_assert!(latency.p999 <= latency.max);
        prop_assert!(latency.mean >= latency.min && latency.mean <= latency.max);
    }

    #[test]
    fn threshold_parsing_never_panics(metric in "[a-z0-9-]{0,8}", limit in "[0-9]{0,8}[a-z%]{0,3}") {
        let spec = format!("{metric}={limit}");
        let _ = threshold::parse_all(&[spec]);
    }
}
