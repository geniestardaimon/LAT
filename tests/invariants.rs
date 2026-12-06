use std::collections::BTreeMap;

use lat::capture::{substitute, Vars};
use lat::threshold;

#[test]
fn substitution_leaves_unknown_names_literal() {
    let vars = Vars::new();
    assert_eq!(substitute("no variables here", &vars), "no variables here");

    let mut vars = BTreeMap::new();
    vars.insert("token".to_owned(), "abc".to_owned());
    assert_eq!(substitute("/use/${token}", &vars), "/use/abc");
    assert_eq!(substitute("/use/${missing}", &vars), "/use/${missing}");
}

#[test]
fn thresholds_round_trip_their_limit() {
    for limit in [0.5, 1.0, 42.0, 999.0] {
        let raw = format!("p99={limit}ms");
        let check = threshold::parse(&raw).expect("a valid threshold");
        assert_eq!(check.limit, limit, "limit survived {raw}");
        assert_eq!(check.raw, raw);
    }
}

#[test]
fn invalid_thresholds_are_rejected() {
    for raw in ["", "p99", "p99=", "=10", "bogus-metric=1"] {
        assert!(threshold::parse(raw).is_err(), "{raw:?} must not parse");
    }
}
