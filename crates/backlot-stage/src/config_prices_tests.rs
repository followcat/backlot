//! Tests for `[prices]` parsing.

use crate::config_prices::prices_in;

#[test]
fn prices_parse_runner_model_tables() {
    let prices = prices_in(
        r##"
[prices."cmd/provider/model-a"]
input = 1.5
output = 2
cache = 0.25
cache_write = 0.8

[prices."devin/model-b"]
input = 3
"##,
    )
    .unwrap();
    let cmd = prices["cmd/provider/model-a"];
    assert_eq!(cmd.input, 1.5);
    assert_eq!(cmd.output, 2.0);
    assert_eq!(cmd.cache_read, Some(0.25));
    assert_eq!(cmd.cache_write, Some(0.8));
    let devin = prices["devin/model-b"];
    assert_eq!(devin.input, 3.0);
    assert_eq!(devin.output, 0.0);
    assert_eq!(devin.cache_read, None);
    assert_eq!(devin.cache_write, None);
}

#[test]
fn missing_prices_is_empty_and_bad_values_are_rejected() {
    assert!(
        prices_in("[hollywood]\nrunner = \"agy\"\n")
            .unwrap()
            .is_empty()
    );
    assert!(prices_in("[prices.\"cmd/model\"]\ninput = -1\n").is_err());
    assert!(prices_in("[prices.\"cmd/model\"]\ninput = \"x\"\n").is_err());
}

#[test]
fn malformed_price_config_reports_position_not_contents() {
    let err = prices_in("[prices.\"cmd/model\"]\ninput = \"private secret\"\n]").unwrap_err();
    assert!(!err.contains("private secret"));
}
