//! Token metrics tests over neutral numeric fixtures (AD-3).

use std::collections::BTreeMap;

use crate::event::{ActorIdentity, EventKind};
use crate::metrics::{
    MetricsInput, RoleSignalCounts, RoleUsageLine, StudioEventsInput, TokenPrice, compute_metrics,
};
use crate::testkit::{ev, studio_kind};

fn identity(runner: &str, model: &str) -> ActorIdentity {
    ActorIdentity {
        runner: runner.into(),
        runner_version: None,
        model: model.into(),
        effort: None,
        permission_profile: "standard".into(),
    }
}

fn role_started(role: &str, runner: &str, model: &str, session: &str) -> EventKind {
    EventKind::RoleStarted {
        role: role.into(),
        terminal: None,
        actor: Some(identity(runner, model)),
        session_id: Some(session.into()),
        reason: None,
        prompt_hash: None,
        prompt_bytes: None,
        compact_tokens: None,
    }
}

fn fixture_events() -> Vec<crate::event::Event> {
    vec![
        ev(1, "user", studio_kind()),
        ev(
            2,
            "stage",
            role_started("director", "cmd", "cmd-model", "s-cmd"),
        ),
        ev(
            3,
            "stage",
            role_started("producer", "agy", "agy-model", "s-agy"),
        ),
    ]
}

fn input(usage: Option<Vec<RoleUsageLine>>, prices: BTreeMap<String, TokenPrice>) -> MetricsInput {
    MetricsInput {
        studios: vec![StudioEventsInput {
            studio: "acme-shop".into(),
            events: fixture_events(),
            signals: Some(vec![
                RoleSignalCounts {
                    role: "director".into(),
                    tool_calls: 3,
                    turns: 1,
                    activity: 1,
                },
                RoleSignalCounts {
                    role: "producer".into(),
                    tool_calls: 2,
                    turns: 1,
                    activity: 1,
                },
            ]),
            usage,
        }],
        hollywood_events: Vec::new(),
        hollywood_include_unscoped: false,
        hollywood_signals: None,
        prices,
        since_ms: None,
        now_ms: 10_000,
    }
}

fn usage_line() -> RoleUsageLine {
    RoleUsageLine {
        role: "director".into(),
        ts_ms: 4_000,
        session: "s-cmd".into(),
        model: "cmd-model".into(),
        input_tokens: 100,
        output_tokens: 20,
        cache_read_tokens: Some(7),
        cache_write_tokens: Some(3),
        llm_calls: None,
    }
}

#[test]
fn tokens_are_per_role_and_priced_without_inventing_missing_zeros() {
    let mut prices = BTreeMap::new();
    prices.insert(
        "cmd/cmd-model".into(),
        TokenPrice {
            input: 1.0,
            output: 2.0,
            cache_read: Some(0.5),
            cache_write: Some(0.5),
        },
    );
    let report = compute_metrics(&input(Some(vec![usage_line()]), prices));
    let tokens = report.studios[0].tokens.as_ref().unwrap();

    let director = &tokens.roles["director"];
    assert_eq!(director.input_tokens, Some(100));
    assert_eq!(director.output_tokens, Some(20));
    assert_eq!(director.cache_read_tokens, Some(7));
    assert_eq!(director.cache_write_tokens, Some(3));
    assert_eq!(director.total_tokens, Some(130));
    assert_eq!(director.turns, 1);
    // 100*1 + 20*2 + (7+3)*0.5 micro-dollars, rounded.
    assert_eq!(director.cost_micros_usd, Some(145));

    let producer = &tokens.roles["producer"];
    assert_eq!(producer.input_tokens, None);
    assert_eq!(producer.output_tokens, None);
    assert_eq!(producer.total_tokens, None);
    assert_eq!(producer.roles_missing, 1);

    assert_eq!(tokens.director.input_tokens, Some(100));
    assert_eq!(tokens.producer.input_tokens, None);
    assert_eq!(tokens.total.input_tokens, Some(100));
    assert_eq!(tokens.total.roles_missing, 1);
    assert_eq!(tokens.total.cost_micros_usd, None);
}

#[test]
fn unpriced_usage_has_token_totals_but_null_cost() {
    let report = compute_metrics(&input(Some(vec![usage_line()]), BTreeMap::new()));
    let tokens = report.studios[0].tokens.as_ref().unwrap();
    assert_eq!(tokens.director.input_tokens, Some(100));
    assert_eq!(tokens.director.cost_micros_usd, None);
    assert_eq!(tokens.director.unpriced_turns, 1);
}

#[test]
fn usage_outside_the_window_is_excluded_and_stays_null_not_zero() {
    let mut inp = input(Some(vec![usage_line()]), BTreeMap::new());
    inp.since_ms = Some(5_000);
    let report = compute_metrics(&inp);
    let tokens = report.studios[0].tokens.as_ref().unwrap();
    assert_eq!(tokens.roles["director"].input_tokens, None);
    assert_eq!(tokens.roles["director"].roles_missing, 1);
    assert_eq!(tokens.director.input_tokens, None);
}

#[test]
fn unavailable_usage_files_are_null_not_empty_zeroes() {
    let report = compute_metrics(&input(None, BTreeMap::new()));
    assert!(report.studios[0].tokens.is_none());
    assert!(report.all.tokens.is_none());
}

#[test]
fn metrics_json_contains_no_runner_text_fields() {
    let report = compute_metrics(&input(Some(vec![usage_line()]), BTreeMap::new()));
    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains("session"));
    assert!(!json.contains("cmd-model"));
}

#[test]
fn active_hookless_roles_are_missing_and_block_complete_cost() {
    let mut prices = BTreeMap::new();
    prices.insert(
        "cmd/cmd-model".into(),
        TokenPrice {
            input: 1.0,
            output: 2.0,
            cache_read: Some(0.5),
            cache_write: Some(0.5),
        },
    );
    let mut inp = input(Some(vec![usage_line()]), prices);
    // Producer is active in the ledger (`RoleStarted`) but has no signals
    // file at all; a cmd/codex-style Stop-only role is represented by the
    // director signal count below. Either kind of activity makes usage
    // expected without requiring UserPromptSubmit.
    inp.studios[0].signals = Some(vec![RoleSignalCounts {
        role: "director".into(),
        tool_calls: 0,
        turns: 0,
        activity: 1,
    }]);
    let report = compute_metrics(&inp);
    let tokens = report.studios[0].tokens.as_ref().unwrap();
    assert_eq!(tokens.roles["producer"].roles_missing, 1);
    assert_eq!(tokens.roles["producer"].input_tokens, None);
    assert_eq!(tokens.total.cost_micros_usd, None);
    assert_eq!(tokens.director.cost_micros_usd, Some(145));
}

#[test]
fn nonzero_cache_without_a_cache_price_is_unpriced_not_zero_cost() {
    let mut prices = BTreeMap::new();
    prices.insert(
        "cmd/cmd-model".into(),
        TokenPrice {
            input: 1.0,
            output: 2.0,
            cache_read: None,
            cache_write: None,
        },
    );
    let report = compute_metrics(&input(Some(vec![usage_line()]), prices));
    let director = &report.studios[0].tokens.as_ref().unwrap().director;
    assert_eq!(director.input_tokens, Some(100));
    assert_eq!(director.cost_micros_usd, None);
    assert_eq!(director.unpriced_turns, 1);
}
