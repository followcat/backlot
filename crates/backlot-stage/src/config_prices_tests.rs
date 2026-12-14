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

#[test]
fn pi_models_prices_loads_nonzero_entries_and_skips_zero_placeholders() {
    let bytes = br#"{
      "providers": {
        "opendesign": {
          "models": [
            {"id": "deepseek-v4.1-flash-eco", "cost": {"input": 0.3, "output": 1.2, "cacheRead": 0.006, "cacheWrite": 0}}
          ]
        },
        "ark": {
          "models": [
            {"id": "ark-code-latest", "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0}}
          ]
        }
      }
    }"#;
    let map = crate::config_prices::pi_models_prices(bytes);
    let p = map["pi/deepseek-v4.1-flash-eco"];
    assert_eq!(p.input, 0.3);
    assert_eq!(p.output, 1.2);
    assert_eq!(p.cache_read, Some(0.006));
    assert_eq!(p.cache_write, Some(0.0));
    assert_eq!(map["pi/opendesign/deepseek-v4.1-flash-eco"], p);
    assert!(!map.contains_key("pi/ark-code-latest"));
}

#[test]
fn omp_models_prices_parses_inline_and_block_yaml_and_skips_zeroes() {
    let yaml = r#"
providers:
  cline-pass:
    baseUrl: https://api.cline.bot/api/v1
    models:
      - id: cline-pass/deepseek-v4.1-flash-1017
        cost:
          input: 0.25
          output: 1.0
          cacheRead: 0.025
          cacheWrite: 0.05
  ark:
    models:
      - id: ark-code-latest
        cost: {input: 0, output: 0, cacheRead: 0, cacheWrite: 0}
      - id: deepseek-v4-flash
        cost: {input: 0.4, output: 1.6, cacheRead: 0.04}
"#;
    let map = crate::config_prices::omp_models_prices(yaml);
    let p = map["omp/cline-pass/deepseek-v4.1-flash-1017"];
    assert_eq!(p.input, 0.25);
    assert_eq!(p.output, 1.0);
    assert_eq!(p.cache_read, Some(0.025));
    assert_eq!(p.cache_write, Some(0.05));
    assert_eq!(map["omp/cline-pass/cline-pass/deepseek-v4.1-flash-1017"], p);
    let f = map["omp/deepseek-v4-flash"];
    assert_eq!(f.input, 0.4);
    assert_eq!(f.output, 1.6);
    assert_eq!(f.cache_read, Some(0.04));
    assert_eq!(f.cache_write, Some(0.04));
    assert_eq!(map["omp/ark/deepseek-v4-flash"], f);
    assert!(!map.contains_key("omp/ark-code-latest"));
}
