//! `studio.cast` — a studio's cast after creation: the reducer takes the
//! newest settings, the append rule is the cast file's runnable half, and
//! the diff and the printed cast file round-trip.

use std::collections::BTreeMap;

use crate::cast::{self, CastDiff, CastSettings};
use crate::event::*;
use crate::state::{StudioState, replay};
use crate::testkit::*;
use crate::validate::{Refusal, validate};

/// The cast a `studio_kind()` studio plays, as settings.
fn base() -> CastSettings {
    let state = replay(&base_events());
    CastSettings::of(&state).expect("a studio")
}

/// A copy of the base cast with the director on a new identity.
fn director_moved() -> CastSettings {
    let mut s = base();
    s.roles.director = actor("dir2");
    s
}

/// The newest `studio.cast` wins: roles, candidates, limits and timings
/// move, and earlier events keep what they recorded.
#[test]
fn the_newest_cast_settings_win_and_the_past_is_untouched() {
    let mut events = base_events();
    let mut next = base();
    next.candidates = vec![candidate("actor-c", "c")];
    next.rework_cap = 4;
    next.task_budget_s = Some(60);
    next.limits = BTreeMap::from([("runner-a".to_string(), 2)]);
    events.push(ev(10, "user", next.event_kind(None)));
    let state = replay(&events);
    let cfg = state.studio.as_ref().unwrap();
    assert_eq!(cfg.candidates, vec![candidate("actor-c", "c")]);
    assert_eq!(cfg.rework_cap, 4);
    assert_eq!(cfg.task_budget_s, Some(60));
    assert_eq!(cfg.limits["runner-a"], 2);
    // The studio's binding is not cast: the repo stays as created.
    assert_eq!(cfg.repo, "/home/user/acme-shop");
    assert_eq!(cfg.mode, StudioMode::Standard);
    // Earlier events keep what they recorded — the `studio.created`
    // line still carries the original cast.
    match &events[0].kind {
        EventKind::StudioCreated { rework_cap, .. } => assert_eq!(*rework_cap, 2),
        k => panic!("expected studio.created, got {k:?}"),
    }
    // The settings event's seq is the newest cast.
    assert_eq!(state.cast_seq, Some(10));
}

/// A `studio.cast` from a role terminal is refused: it is the person's.
#[test]
fn a_role_terminal_cannot_change_the_cast() {
    let state = replay(&base_events());
    let kind = base().event_kind(None);
    for role in ["producer", "director", "writer", "actor-t1-c1"] {
        assert_eq!(
            validate(&state, &new_ev(role, kind.clone())),
            Err(Refusal::RoleBound {
                role: role.into(),
                who: "the user",
            }),
            "{role}"
        );
    }
}

/// Nothing changes is refused, and the effective cast — a recast role
/// included — is what "nothing" means.
#[test]
fn an_unchanged_cast_is_refused() {
    let state = replay(&base_events());
    assert_eq!(cast::check(&state, &base()), Err(Refusal::CastUnchanged));
    // A fixed role the file spells as its newest recast changed nothing.
    let mut events = base_events();
    events.push(ev(
        10,
        "user",
        EventKind::RoleRecast {
            role: "director".into(),
            actor: actor("dir2"),
            reason: None,
            card: None,
        },
    ));
    let state = replay(&events);
    let mut same = base();
    same.roles.director = actor("dir2");
    assert_eq!(
        cast::check(&state, &same),
        Err(Refusal::CastUnchanged),
        "the file spells the identity the role already plays"
    );
}

/// A zero limit, a bad effort and an unseated cap are the runnable
/// refusals — nothing else stops a cast change.
#[test]
fn the_runnable_refusals_hold() {
    let state = replay(&base_events());
    let mut zero = director_moved();
    zero.limits = BTreeMap::from([("runner-a".to_string(), 0)]);
    assert_eq!(
        cast::check(&state, &zero),
        Err(Refusal::CastBadLimit {
            runner: "runner-a".into()
        })
    );

    let mut no_effort = director_moved();
    no_effort.roles.director.effort = None;
    assert!(matches!(
        cast::check(&state, &no_effort),
        Err(Refusal::EffortRequired { .. })
    ));

    // caps at the fixed count while a candidate shares the runner.
    let mut unseated = base();
    unseated.candidates = vec![candidate("actor-c", "c")];
    unseated.roles.producer.runner = "fake".into();
    unseated.roles.director.runner = "fake".into();
    unseated.roles.director.effort = Some("high".into());
    unseated.candidates[0].runner = "fake".into();
    unseated.limits = BTreeMap::from([("fake".to_string(), 2)]);
    assert_eq!(
        cast::check(&state, &unseated),
        Err(Refusal::LimitsUnseated {
            runner: "fake".into(),
            cap: 2
        })
    );
}

/// A finished studio takes no cast change.
#[test]
fn a_finished_studio_refuses_a_cast_change() {
    let state = state_with(
        &base_events(),
        vec![(
            "user",
            EventKind::StudioFinished {
                reason: "done".into(),
            },
        )],
    );
    assert_eq!(
        cast::check(&state, &director_moved()),
        Err(Refusal::AlreadyFinished)
    );
}

/// The diff names the moved role, the added and removed candidate, the
/// limit and the timing — in a stable order a person reads.
#[test]
fn the_diff_reads_the_changes() {
    let mut next = director_moved();
    next.candidates = vec![candidate("actor-a", "a"), candidate("actor-c", "c")];
    next.limits = BTreeMap::from([("runner-a".to_string(), 3)]);
    next.rework_cap = 5;
    let d = cast::diff(&base(), &next);
    let lines = d.lines();
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("director: ") && l.contains("→ runner-dir2/model-dir2/high")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("candidate - actor-b")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("candidate + actor-c")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l == "limits + runner-a 3"),
        "{lines:?}"
    );
    assert!(lines.iter().any(|l| l == "rework_cap 2 → 5"), "{lines:?}");
    assert_eq!(
        d.moved_roles().collect::<Vec<_>>(),
        vec![("director", &actor("dir2"))]
    );
    assert!(CastDiff::default().is_empty());
}

/// The printed cast file carries every field, and printing twice is the
/// same text. (The round trip through `studio new`'s parser is the
/// stage's test — the model crate has no TOML reader.)
#[test]
fn the_printed_cast_carries_every_field() {
    let mut s = base();
    s.candidates = vec![candidate("actor-c", "c")];
    s.limits = BTreeMap::from([("runner-a".to_string(), 2)]);
    s.task_budget_s = Some(30);
    s.check_env = vec!["CI".into()];
    s.checks = vec![check_decl("units", "cargo test --lib", 120)];
    s.push.protected_branches = vec!["main".into(), "release*".into()];
    let text = cast::to_toml(&s);
    for needle in [
        "rework_cap = 2",
        "task_budget_s = 30",
        "check_env = [\"CI\"]",
        "[limits]",
        "runner-a = 2",
        "[producer]",
        "[director]",
        "[writer]",
        "[[candidates]]",
        "name = \"actor-c\"",
        "[[checks]]",
        "run = \"cargo test --lib\"",
        "timeout_s = 120",
        "[push]",
        "protected_branches = [\"main\", \"release*\"]",
    ] {
        assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
    }
    assert_eq!(cast::to_toml(&s), text, "print is stable");
}

/// An actor-key recast keeps the key and moves the task's cast identity;
/// the deliveries and the budget clock stay.
#[test]
fn an_actor_recast_moves_the_cast_identity_and_keeps_the_record() {
    let mut events = base_events();
    events.push(ev(10, "director", cast("t1", "actor-a", "a")));
    events.push(ev(11, "actor-t1-c1", delivered("t1", 1, "a", 1)));
    let key = "actor-t1-c1".to_string();
    let new = ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: "new".into(),
        effort: Some("high".into()),
        permission_profile: "worktree".into(),
    };
    events.push(ev(
        12,
        "user",
        EventKind::RoleRecast {
            role: key.clone(),
            actor: new.clone(),
            reason: Some("quota".into()),
            card: None,
        },
    ));
    let state = replay(&events);
    let t = &state.tasks["t1"];
    assert_eq!(
        t.cast.as_ref().unwrap().actor,
        new,
        "the current cast moved"
    );
    assert_eq!(t.casts.len(), 1, "no new cast record — the key stays");
    assert_eq!(
        t.deliveries[0].actor,
        actor("a"),
        "the delivery keeps its actor"
    );
    assert_eq!(t.rework_rounds, 0);
}

/// An actor key that is not the task's newest cast is refused.
#[test]
fn a_stale_actor_key_is_refused() {
    let mut events = base_events();
    events.push(ev(10, "director", cast("t1", "actor-a", "a")));
    events.push(ev(11, "director", cast("t1", "actor-b", "b")));
    let state = replay(&events);
    let mut new = actor("x");
    new.runner = "cmd".into();
    new.effort = None;
    let err = crate::recast::check(&state, "actor-t1-c1", &new).unwrap_err();
    assert_eq!(err, Refusal::NotCurrentActor("actor-t1-c1".into()));
    // The current key works.
    assert!(crate::recast::check(&state, "actor-t1-c2", &new).is_ok());
}

/// An old log with no `studio.cast` loads exactly as before.
#[test]
fn an_old_ledger_without_a_cast_change_loads() {
    let state: StudioState = replay(&base_events());
    assert_eq!(state.cast_seq, None);
    assert_eq!(state.studio.as_ref().unwrap().rework_cap, 2);
}

#[test]
fn long_job_candidate_floors_diff_and_toml() {
    let base_s = base();
    assert!(!base_s.candidates[0].long_job);
    let base_toml = cast::to_toml(&base_s);
    assert!(!base_toml.contains("long_job"), "{base_toml}");

    let mut next = base_s.clone();
    next.candidates[0].long_job = true;
    assert!(!base_s.same_cast(&next));

    let diff_lines = cast::diff(&base_s, &next).lines();
    assert!(
        diff_lines
            .iter()
            .any(|l| l.contains("actor-a:") && l.contains("long_job")),
        "{diff_lines:?}"
    );
    let next_toml = cast::to_toml(&next);
    assert_eq!(
        next_toml.matches("long_job = true").count(),
        1,
        "{next_toml}"
    );

    // Old candidate JSON without `long_job` still deserializes as `false`.
    let old_cand: Candidate = serde_json::from_str(
        r#"{"name":"legacy","runner":"fake","model":"m","permission_profile":"standard"}"#,
    )
    .unwrap();
    assert!(!old_cand.long_job);

    // Per-role floors apply 10x only to tasks cast from a `long_job = true`
    // candidate, and follow `studio.cast` changes dynamically.
    let mut events = base_events();
    let mut c_long = candidate("actor-long", "a");
    c_long.long_job = true;
    let c_short = candidate("actor-short", "b");
    if let EventKind::StudioCreated { candidates, .. } = &mut events[0].kind {
        *candidates = vec![c_long.clone(), c_short.clone()];
    }
    events.push(ev(4, "director", task_created("t1", "feature", 1)));
    events.push(ev(5, "director", cast("t1", "actor-long", "a")));
    events.push(ev(6, "director", task_created("t2", "feature", 1)));
    events.push(ev(7, "director", cast("t2", "actor-short", "b")));

    let state = replay(&events);
    let s_base = u64::from(state.stall_limit_s()) * 1000;
    let n_base = u64::from(state.nudge_after_s()) * 1000;
    let e_base = u64::from(state.escalate_after_s()) * 1000;

    assert!(state.is_long_job_role("actor-t1-c1"));
    assert!(!state.is_long_job_role("actor-t2-c1"));
    assert!(!state.is_long_job_role("producer"));

    assert_eq!(state.stall_limit_ms("actor-t1-c1"), s_base * 10);
    assert_eq!(state.nudge_after_ms("actor-t1-c1"), n_base * 10);
    assert_eq!(state.escalate_after_ms("actor-t1-c1"), e_base * 10);
    assert_eq!(state.stall_limit_ms("actor-t2-c1"), s_base);
    assert_eq!(state.nudge_after_ms("actor-t2-c1"), n_base);
    assert_eq!(state.escalate_after_ms("actor-t2-c1"), e_base);
    assert_eq!(state.stall_limit_ms("producer"), s_base);

    // Recasting keeps the candidate's `long_job` flag; `studio.cast`
    // toggling `long_job` off updates live floors back to 1x.
    events.push(ev(
        8,
        "director",
        EventKind::RoleRecast {
            role: "actor-t1-c1".into(),
            actor: actor("x"),
            reason: Some("swap".into()),
            card: None,
        },
    ));
    assert!(replay(&events).is_long_job_role("actor-t1-c1"));

    let mut toggled = CastSettings::of(&state).unwrap();
    toggled.candidates[0].long_job = false;
    events.push(ev(9, "user", toggled.event_kind(None)));
    let after = replay(&events);
    assert!(!after.is_long_job_role("actor-t1-c1"));
    assert_eq!(after.stall_limit_ms("actor-t1-c1"), s_base);
}

#[test]
fn compaction_parses_validates_renders_diffs_and_never_recasts() {
    use crate::compaction;

    // Sparse default: absent `[compaction]` stays empty in state and TOML output.
    let base_cast = base();
    assert!(base_cast.compaction.is_empty());
    let base_toml = cast::to_toml(&base_cast);
    assert!(!base_toml.contains("[compaction]"), "{base_toml}");

    // Role-kind defaults & explicit resolution.
    assert_eq!(compaction::role_kind("actor-t1-c1"), "actor");
    assert_eq!(compaction::role_kind("writer"), "writer");
    assert_eq!(compaction::role_kind("supervisor"), "supervisor");
    assert_eq!(compaction::role_kind("director"), "director");
    assert_eq!(compaction::role_kind("producer"), "producer");
    assert_eq!(compaction::role_kind("hollywood"), "hollywood");
    assert_eq!(compaction::DEFAULT_ACTOR_TOKENS, 160_000);
    assert_eq!(compaction::DEFAULT_WRITER_TOKENS, 180_000);
    assert_eq!(compaction::DEFAULT_SUPERVISOR_TOKENS, 180_000);
    assert_eq!(compaction::DEFAULT_DIRECTOR_TOKENS, 220_000);
    assert_eq!(compaction::DEFAULT_PRODUCER_TOKENS, 220_000);
    assert_eq!(compaction::DEFAULT_HOLLYWOOD_TOKENS, 220_000);
    assert_eq!(compaction::default_for_role("actor-t9-c2"), 160_000);
    assert_eq!(compaction::default_for_role("writer"), 180_000);
    assert_eq!(compaction::default_for_role("supervisor"), 180_000);
    assert_eq!(compaction::default_for_role("director"), 220_000);
    assert_eq!(compaction::default_for_role("producer"), 220_000);
    assert_eq!(compaction::default_for_role("hollywood"), 220_000);

    // Explicit entries resolve cleanly, round-trip into StudioConfig, and emit TOML.
    let mut events = base_events();
    let mut next = base_cast.clone();
    next.compaction = BTreeMap::from([("actor".into(), 140_000), ("producer".into(), 260_000)]);
    assert!(cast::diff(&base_cast, &next).moved_roles().next().is_none());
    let d = cast::diff(&base_cast, &next);
    let lines = d.lines();
    assert!(
        lines.iter().any(|l| l == "compaction + actor 140000"),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l == "compaction + producer 260000"),
        "{lines:?}"
    );

    events.push(ev(4, "user", next.event_kind(None)));
    let state = replay(&events);
    let stored = state.studio.as_ref().unwrap();
    assert_eq!(stored.compaction, next.compaction);
    assert_eq!(
        compaction::explicit_for_role(&stored.compaction, "actor-t1-c1"),
        Some(140_000)
    );
    assert_eq!(
        compaction::explicit_for_role(&stored.compaction, "director"),
        None
    );
    // Explicit entries beat the built-in defaults; absent entries fall back.
    assert_eq!(
        compaction::resolve_for_role(&stored.compaction, "actor-t1-c1"),
        140_000
    );
    assert_eq!(
        compaction::resolve_for_role(&stored.compaction, "producer"),
        260_000
    );
    assert_eq!(
        compaction::resolve_for_role(&stored.compaction, "director"),
        220_000
    );

    // Unsupported-runner comment appears when a `[compaction]` key targets an
    // unsupported runner (`devin`), and stays absent when all named roles support it (`agy`).
    let mut devin_cast = next.clone();
    devin_cast.roles.producer.runner = "devin".into();
    devin_cast.roles.director.runner = "agy".into();
    devin_cast.roles.writer.runner = "agy".into();
    for c in &mut devin_cast.candidates {
        c.runner = "agy".into();
    }
    let rendered = cast::to_toml(&devin_cast);
    assert!(rendered.contains("[compaction]"), "{rendered}");
    assert!(
        rendered.contains("producer = 260000 # no compaction control on producer (devin)"),
        "{rendered}"
    );
    assert!(
        rendered.contains("actor = 140000\n"),
        "supported actor has no comment: {rendered}"
    );

    // Modify & remove diffs.
    let mut updated = next.clone();
    updated.compaction.insert("actor".into(), 190_000);
    updated.compaction.remove("producer");
    let lines2 = cast::diff(&next, &updated).lines();
    assert!(
        lines2
            .iter()
            .any(|l| l == "compaction actor 140000 → 190000"),
        "{lines2:?}"
    );
    assert!(
        lines2.iter().any(|l| l == "compaction - producer 260000"),
        "{lines2:?}"
    );

    // Validation & boundary enforcement: 64_000..=1_000_000, valid kinds only.
    let mut valid_bounds = base_cast.clone();
    valid_bounds.compaction =
        BTreeMap::from([("actor".into(), 64_000), ("supervisor".into(), 1_000_000)]);
    assert_eq!(
        validate(&state, &new_ev("user", valid_bounds.event_kind(None))),
        Ok(())
    );

    for bad_kind in ["stage", "hollywood", "unknown"] {
        let mut bad = base_cast.clone();
        bad.compaction = BTreeMap::from([(bad_kind.into(), 180_000)]);
        assert_eq!(
            validate(&state, &new_ev("user", bad.event_kind(None))),
            Err(Refusal::CastBadCompactionKind {
                kind: bad_kind.into()
            }),
            "{bad_kind}"
        );
    }
    for bad_val in [0, 63_999, 1_000_001] {
        let mut bad = base_cast.clone();
        bad.compaction = BTreeMap::from([("actor".into(), bad_val)]);
        assert_eq!(
            validate(&state, &new_ev("user", bad.event_kind(None))),
            Err(Refusal::CastBadCompactionValue {
                kind: "actor".into(),
                tokens: bad_val,
            }),
            "{bad_val}"
        );
    }
}

#[test]
fn park_after_s_validates_diffs_and_round_trips() {
    let state = replay(&base_events());
    let base_cast = base();
    assert_eq!(base_cast.park_after_s, crate::park::DEFAULT_PARK_AFTER_S);

    // 0 and both ends of the non-zero range are valid cast settings.
    for seconds in [0, 300, 86_400] {
        let mut next = base_cast.clone();
        next.park_after_s = seconds;
        assert_eq!(
            validate(&state, &new_ev("user", next.event_kind(None))),
            Ok(()),
            "{seconds}"
        );
    }
    for seconds in [1, 299, 86_401] {
        let mut bad = base_cast.clone();
        bad.park_after_s = seconds;
        assert_eq!(
            validate(&state, &new_ev("user", bad.event_kind(None))),
            Err(Refusal::CastBadParkAfter { seconds }),
            "{seconds}"
        );
    }

    // The scalar diff is what `studio cast set --dry-run` prints.
    let mut off = base_cast.clone();
    off.park_after_s = 0;
    let lines = cast::diff(&base_cast, &off).lines();
    assert!(
        lines.iter().any(|l| l == "idle.park_after_s 1800 → 0"),
        "{lines:?}"
    );
    assert!(cast::diff(&base_cast, &off).moved_roles().next().is_none());

    // The effective cast file carries the table explicitly.
    let rendered = cast::to_toml(&off);
    assert!(rendered.contains("[idle]\npark_after_s = 0"), "{rendered}");
}

#[test]
fn check_timeout_s_and_verify_auto_allow_validate_diff_and_round_trip() {
    let state = replay(&base_events());
    let base_cast = base();
    assert_eq!(base_cast.check_timeout_s, None);
    assert!(!base_cast.verify_auto_allow);
    assert!(cast::validate_check_timeout_s(None));
    assert!(!cast::validate_check_timeout_s(Some(0)));
    assert!(!cast::validate_check_timeout_s(Some(3601)));

    for seconds in [1_u64, 600, 3600] {
        let mut next = base_cast.clone();
        next.check_timeout_s = Some(seconds);
        assert_eq!(
            validate(&state, &new_ev("user", next.event_kind(None))),
            Ok(()),
            "{seconds}"
        );
    }
    for seconds in [0_u64, 3601] {
        let mut bad = base_cast.clone();
        bad.check_timeout_s = Some(seconds);
        assert_eq!(
            validate(&state, &new_ev("user", bad.event_kind(None))),
            Err(Refusal::CastBadCheckTimeout { seconds }),
            "{seconds}"
        );
        let mut bad_created = studio_kind();
        if let EventKind::StudioCreated {
            check_timeout_s, ..
        } = &mut bad_created
        {
            *check_timeout_s = Some(seconds);
        }
        assert_eq!(
            validate(
                &StudioState::default(),
                &new_ev("user", bad_created.clone())
            ),
            Err(Refusal::CastBadCheckTimeout { seconds }),
            "{seconds}"
        );
        // Existing studio returns StudioExists before validating check_timeout_s.
        assert_eq!(
            validate(&state, &new_ev("user", bad_created)),
            Err(Refusal::StudioExists),
            "{seconds}"
        );
    }

    let mut next = base_cast.clone();
    next.check_timeout_s = Some(120);
    next.verify_auto_allow = true;
    next.readonly_roots = vec!["/opt/reference-a".into(), "/data/shared-corpus".into()];
    assert_eq!(
        validate(&state, &new_ev("user", next.event_kind(None))),
        Ok(())
    );
    for bad_root in [
        "",
        " /opt/reference-a",
        "relative/path",
        "/",
        "/home",
        "/etc",
        "/etc/nginx",
        "/proc/self",
        "/tmp",
        "/opt/../etc",
        "/opt/*",
        "/opt/$HOME",
        "/home/user/.ssh",
        "/home/user/repo/.git",
        "/home/user/app/.env",
    ] {
        let mut bad = base_cast.clone();
        bad.readonly_roots = vec![bad_root.into()];
        assert!(
            matches!(
                validate(&state, &new_ev("user", bad.event_kind(None))),
                Err(Refusal::CastBadReadonlyRoot { .. })
            ),
            "expected CastBadReadonlyRoot for {bad_root:?}"
        );
    }
    let mut dup = base_cast.clone();
    dup.readonly_roots = vec!["/opt/ref".into(), "/opt/ref/".into()];
    assert!(matches!(
        validate(&state, &new_ev("user", dup.event_kind(None))),
        Err(Refusal::CastBadReadonlyRoot { .. })
    ));

    let lines = cast::diff(&base_cast, &next).lines();
    assert!(
        lines.iter().any(|l| l == "check_timeout_s none → 120"),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l == "verify_auto_allow false → true"),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l == "readonly_roots (none) → /opt/reference-a, /data/shared-corpus"),
        "{lines:?}"
    );

    let default_toml = cast::to_toml(&base_cast);
    assert!(!default_toml.contains("check_timeout_s"), "{default_toml}");
    assert!(
        !default_toml.contains("verify_auto_allow"),
        "{default_toml}"
    );
    assert!(!default_toml.contains("readonly_roots"), "{default_toml}");
    let custom_toml = cast::to_toml(&next);
    assert!(
        custom_toml.contains("check_timeout_s = 120"),
        "{custom_toml}"
    );
    assert!(
        custom_toml.contains("verify_auto_allow = true"),
        "{custom_toml}"
    );
    assert!(
        custom_toml.contains("readonly_roots = [\"/opt/reference-a\", \"/data/shared-corpus\"]"),
        "{custom_toml}"
    );

    // Unset values omit keys in JSON and deserialize cleanly from legacy JSON.
    let legacy_json = serde_json::to_string(&studio_kind()).unwrap();
    assert!(!legacy_json.contains("check_timeout_s"), "{legacy_json}");
    assert!(!legacy_json.contains("verify_auto_allow"), "{legacy_json}");
    assert!(!legacy_json.contains("readonly_roots"), "{legacy_json}");
    let round: EventKind = serde_json::from_str(&legacy_json).unwrap();
    assert_eq!(round, studio_kind());

    let cast_json = serde_json::to_string(&base_cast).unwrap();
    assert!(!cast_json.contains("check_timeout_s"), "{cast_json}");
    assert!(!cast_json.contains("verify_auto_allow"), "{cast_json}");
    assert!(!cast_json.contains("readonly_roots"), "{cast_json}");
    let parsed_cast: CastSettings = serde_json::from_str(&cast_json).unwrap();
    assert_eq!(parsed_cast, base_cast);

    let cast_kind = base_cast.event_kind(None);
    let cast_kind_json = serde_json::to_string(&cast_kind).unwrap();
    assert!(
        !cast_kind_json.contains("check_timeout_s"),
        "{cast_kind_json}"
    );
    assert!(
        !cast_kind_json.contains("verify_auto_allow"),
        "{cast_kind_json}"
    );
    assert!(
        !cast_kind_json.contains("readonly_roots"),
        "{cast_kind_json}"
    );
    let round_cast_kind: EventKind = serde_json::from_str(&cast_kind_json).unwrap();
    assert_eq!(round_cast_kind, cast_kind);

    let next_kind = next.event_kind(None);
    let next_kind_json = serde_json::to_string(&next_kind).unwrap();
    let round_next_kind: EventKind = serde_json::from_str(&next_kind_json).unwrap();
    assert_eq!(round_next_kind, next_kind);
}
