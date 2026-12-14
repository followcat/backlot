//! The effective compaction threshold recorded as `compact_tokens`
//! telemetry (AD-73): what the launch's final environment actually
//! applies, or `None` when the runner has no compaction control.

use std::collections::BTreeMap;

use backlot_model::event::ActorIdentity;

use super::effective_compact_tokens;

fn actor(runner: &str, model: &str) -> ActorIdentity {
    ActorIdentity {
        runner: runner.into(),
        runner_version: None,
        model: model.into(),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    }
}

fn env(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
    entries
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// agy carries a token count in `AGY_CLI_AUTO_COMPACT_OVERRIDE`: the
/// adapter writes the default, `[runner_env.agy]` may overwrite it, and
/// an explicit `[compaction]` value wins over both.
#[test]
fn agy_records_the_token_count_from_its_environment() {
    let a = actor("agy", "m");
    let key = "AGY_CLI_AUTO_COMPACT_OVERRIDE";
    assert_eq!(
        effective_compact_tokens(&a, 160_000, &env(&[(key, "160000")])),
        Some(160_000)
    );
    assert_eq!(
        effective_compact_tokens(&a, 120_000, &env(&[(key, "120000")])),
        Some(120_000)
    );
    assert_eq!(
        effective_compact_tokens(&a, 160_000, &env(&[(key, "90000")])),
        Some(90_000)
    );
    assert_eq!(
        effective_compact_tokens(&a, 160_000, &env(&[(key, "abc")])),
        None
    );
    assert_eq!(effective_compact_tokens(&a, 160_000, &env(&[])), None);
}

/// codex carries the threshold as an argv flag, so the resolved count is
/// what it applies.
#[test]
fn codex_records_the_resolved_token_count() {
    let a = actor("codex", "m");
    assert_eq!(
        effective_compact_tokens(&a, 150_000, &BTreeMap::new()),
        Some(150_000)
    );
}

/// claude carries a percentage: the stage's resolved percentage means
/// the threshold applies, while an external value or a missing one does
/// not.
#[test]
fn claude_records_tokens_only_for_its_own_percentage() {
    let a = actor("claude", "m");
    let key = "CLAUDE_AUTOCOMPACT_PCT_OVERRIDE";
    assert_eq!(
        effective_compact_tokens(&a, 160_000, &env(&[(key, "80")])),
        Some(160_000)
    );
    assert_eq!(
        effective_compact_tokens(&a, 160_000, &env(&[(key, "70")])),
        None
    );
    assert_eq!(effective_compact_tokens(&a, 160_000, &env(&[])), None);
}

/// A runner with no compaction control, or an unknown runner, records
/// nothing, since no threshold reaches it.
#[test]
fn runners_without_compaction_control_record_none() {
    for runner in ["devin", "opencode", "cursor", "cmd", "cline"] {
        assert_eq!(
            effective_compact_tokens(&actor(runner, "m"), 160_000, &BTreeMap::new()),
            None,
            "{runner}"
        );
    }
    assert_eq!(
        effective_compact_tokens(&actor("pi", "opendesign/m"), 160_000, &BTreeMap::new()),
        Some(160_000),
        "pi applies compaction through settings.json"
    );
    assert_eq!(
        effective_compact_tokens(
            &actor("omp", "cline-pass/cline-pass/deepseek-v4.1-flash-1017"),
            160_000,
            &BTreeMap::new()
        ),
        Some(160_000),
        "omp applies compaction through omp-config.yml"
    );
    assert_eq!(
        effective_compact_tokens(&actor("unknown-runner", "m"), 160_000, &BTreeMap::new()),
        None
    );
}
