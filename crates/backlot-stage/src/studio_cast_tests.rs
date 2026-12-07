//! `backlot studio cast show|set` through the real CLI on a scratch
//! state dir ("Changing a studio after it starts"): the show → set →
//! show round trip, the diff a dry run prints, every runnable refusal,
//! and "nothing changes".

use crate::cli::Env;
use crate::cli_testkit::*;
use crate::store;

/// A cast whose runners all resolve on this machine — `studio cast set`
/// checks that every named runner has an adapter and launches, the same
/// runnable check `studio new --dry-run` runs. `CAST_TOML`'s placeholder
/// runner names are fine for `studio new` (which does not check them),
/// but `set` does.
pub(crate) const REAL_CAST: &str = r#"
rework_cap = 2

[producer]
runner = "fake"
model = "model-p"
effort = "high"
permission_profile = "standard"

[director]
runner = "fake"
model = "model-d"
effort = "high"
permission_profile = "standard"

[writer]
runner = "fake"
model = "model-w"
effort = "medium"
permission_profile = "standard"

[[candidates]]
name = "actor-a"
runner = "fake"
model = "model-a"
effort = "high"
permission_profile = "worktree"

[[candidates]]
name = "actor-b"
runner = "fake"
model = "model-b"
effort = "low"
permission_profile = "worktree"
"#;

fn studio(scratch: &Scratch, env: &Env) {
    let cast = fixture(scratch, "cast.toml", REAL_CAST);
    ok(
        env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
}

fn events(scratch: &Scratch) -> Vec<backlot_model::Event> {
    store::load_events(&store::studio_dir(&scratch.dir, "acme-shop"))
        .unwrap()
        .0
}

/// `REAL_CAST` with one extra candidate on `fake`, so `set` accepts it.
fn with_candidate(scratch: &Scratch, name: &str) -> String {
    fixture(
        scratch,
        "cast-set.toml",
        &format!(
            r#"{REAL_CAST}

[[candidates]]
name = "{name}"
runner = "fake"
model = "m"
effort = "high"
permission_profile = "worktree"
"#
        ),
    )
}

/// show → set → show: the printed cast is a cast file, setting the same
/// file back records nothing, and setting a changed one rounds back.
#[test]
fn show_set_show_round_trips() {
    let (scratch, env) = scratch();
    studio(&scratch, &env);
    let before = ok(&env, "studio cast show");
    // The printed cast parses through `studio new`'s rules: it is a
    // well-formed cast file.
    let path = fixture(&scratch, "shown.toml", &before);
    let parsed =
        crate::commands::read_cast(std::path::Path::new(&path)).expect("show prints a cast file");
    assert_eq!(parsed.producer.runner, "fake");
    assert_eq!(parsed.candidates.len(), 2);
    // Setting an unchanged file is refused — nothing changes.
    let msg = refused(&env, &format!("studio cast set --file {path}"));
    assert!(msg.contains("nothing changes"), "{msg}");
    // A changed file records one studio.cast and shows back.
    let changed = with_candidate(&scratch, "actor-c");
    let out = ok(&env, &format!("studio cast set --file {changed}"));
    assert!(out.contains("studio.cast"), "{out}");
    let after = ok(&env, "studio cast show");
    assert!(after.contains("name = \"actor-c\""), "{after}");
    let kinds: Vec<&str> = events(&scratch).iter().map(|e| e.kind.name()).collect();
    assert_eq!(kinds.last(), Some(&"studio.cast"), "{kinds:?}");
}

/// The dry run prints the diff and records nothing.
#[test]
fn the_dry_run_prints_the_diff_and_records_nothing() {
    let (scratch, env) = scratch();
    studio(&scratch, &env);
    let before = events(&scratch).len();
    let changed = with_candidate(&scratch, "actor-c");
    let out = ok(&env, &format!("studio cast set --file {changed} --dry-run"));
    assert!(out.contains("dry run"), "{out}");
    assert!(
        out.contains("candidate + actor-c (fake/m/high (worktree))"),
        "{out}"
    );
    assert_eq!(
        events(&scratch).len(),
        before,
        "the dry run recorded an event"
    );
    // `--json` prints the same structured.
    let json = ok(
        &env,
        &format!("studio cast set --file {changed} --dry-run --json"),
    );
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["diff"]["candidates"][0]["name"], "actor-c");
    assert_eq!(v["dry_run"], true);
}

/// `show --json` is the settings structured.
#[test]
fn show_json_is_the_settings() {
    let (scratch, env) = scratch();
    studio(&scratch, &env);
    let json = ok(&env, "studio cast show --json");
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["roles"]["producer"]["runner"], "fake");
    assert_eq!(v["candidates"][0]["name"], "actor-a");
    assert_eq!(v["rework_cap"], 2);
}

/// Every runnable refusal reads the way `studio new --dry-run` does.
#[test]
fn the_runnable_refusals_hold() {
    let (scratch, env) = scratch();
    studio(&scratch, &env);
    // A zero limit is a usage error — the cast file's own rule, read
    // before anything is recorded.
    let zero = fixture(
        &scratch,
        "zero.toml",
        &format!("{REAL_CAST}\n[limits]\nfake = 0\n"),
    );
    let msg = usage(&env, &format!("studio cast set --file {zero}"));
    assert!(msg.contains("limits.fake must be at least 1"), "{msg}");
    // An unsupported runner is refused before the ledger is read —
    // `check_runners` answers it, the same rule `studio new --dry-run`
    // runs.
    let bad = fixture(
        &scratch,
        "bad.toml",
        &REAL_CAST.replace(
            "name = \"actor-b\"\nrunner = \"fake\"",
            "name = \"actor-b\"\nrunner = \"runner-zzz\"",
        ),
    );
    let msg = refused(&env, &format!("studio cast set --file {bad}"));
    assert!(
        msg.contains("runner 'runner-zzz' is not supported"),
        "{msg}"
    );
    // A cap that cannot seat the fixed roles — the file parser's own
    // usage error, the same rule `studio new` applies.
    let unseated = fixture(
        &scratch,
        "unseated.toml",
        &format!("{REAL_CAST}\n[limits]\nfake = 2\n"),
    );
    let msg = usage(&env, &format!("studio cast set --file {unseated}"));
    assert!(
        msg.contains("leaves no slot for the writer, the supervisor or an actor"),
        "{msg}"
    );
    // Nothing was recorded.
    let kinds: Vec<&str> = events(&scratch).iter().map(|e| e.kind.name()).collect();
    assert!(!kinds.contains(&"studio.cast"), "{kinds:?}");
}

/// A usage error for each bad invocation.
#[test]
fn the_usage_lines_name_the_flags() {
    let (_scratch, env) = scratch();
    let help = ok(&env, "studio cast show --help");
    assert!(help.contains("studio cast show"), "{help}");
    assert!(help.contains("studio cast set --file"), "{help}");
    let msg = usage(&env, "studio cast set");
    assert!(msg.contains("missing --file"), "{msg}");
    let msg = usage(&env, "studio cast nope");
    assert!(msg.contains("unknown studio cast subcommand"), "{msg}");
}

/// A role terminal cannot change the cast.
#[test]
fn a_role_terminal_is_refused() {
    let (scratch, env) = scratch();
    studio(&scratch, &env);
    let changed = with_candidate(&scratch, "actor-c");
    let mut vars = env.vars.clone();
    vars.insert("BACKLOT_ROLE".into(), "producer".into());
    let role_env = Env { vars };
    let msg = refused(&role_env, &format!("studio cast set --file {changed}"));
    assert!(msg.contains("BACKLOT_ROLE is set"), "{msg}");
}

/// A dry run writes nothing, so a role may run it — Hollywood's rules
/// want the diff before a cast card. Applying still refuses it, and the
/// dry run records nothing.
#[test]
fn a_role_terminal_may_dry_run_a_cast_change_but_not_apply_it() {
    let (scratch, env) = scratch();
    studio(&scratch, &env);
    let changed = with_candidate(&scratch, "actor-c");
    let mut vars = env.vars.clone();
    vars.insert("BACKLOT_ROLE".into(), "hollywood".into());
    vars.remove("BACKLOT_STUDIO");
    let role_env = Env { vars };
    let before = events(&scratch).len();
    let out = ok(
        &role_env,
        &format!("studio cast set --studio acme-shop --file {changed} --dry-run"),
    );
    assert!(
        out.contains("candidate + actor-c (fake/m/high (worktree))"),
        "{out}"
    );
    assert_eq!(
        events(&scratch).len(),
        before,
        "the dry run recorded an event"
    );
    // Applying is still the user's.
    let msg = refused(
        &role_env,
        &format!("studio cast set --studio acme-shop --file {changed}"),
    );
    assert!(msg.contains("BACKLOT_ROLE is set"), "{msg}");
}

/// A finished studio refuses a cast change.
#[test]
fn a_finished_studio_is_refused() {
    let (scratch, env) = scratch();
    studio(&scratch, &env);
    ok(&env, "studio finish --reason done --force --as user");
    let changed = with_candidate(&scratch, "actor-c");
    let msg = refused(&env, &format!("studio cast set --file {changed}"));
    assert!(msg.contains("finished"), "{msg}");
}

/// A fixed role that changes identity in the file is recast the same
/// way `backlot recast` does — one `role.recast` for that role, in the
/// same apply, before the `studio.cast`.
#[test]
fn a_moved_fixed_identity_becomes_a_recast() {
    let (scratch, env) = scratch();
    studio(&scratch, &env);
    // The director moves onto `fake` with a new model; nothing else
    // changes.
    let moved = REAL_CAST.replace("model = \"model-d\"", "model = \"new-d\"");
    assert_ne!(moved, REAL_CAST);
    let file = fixture(&scratch, "moved.toml", &moved);
    let out = ok(&env, &format!("studio cast set --file {file}"));
    assert!(out.contains("recast director"), "{out}");
    let kinds: Vec<&str> = events(&scratch).iter().map(|e| e.kind.name()).collect();
    let tail = &kinds[kinds.len() - 2..];
    assert_eq!(tail, ["role.recast", "studio.cast"], "{kinds:?}");
    // The effective cast shows the new director.
    let shown = ok(&env, "studio cast show");
    assert!(
        shown.contains("[director]\nrunner = \"fake\"\nmodel = \"new-d\""),
        "{shown}"
    );
}

/// The actor cap is part of the cast: `show` prints `max_actors`, `set`
/// records a new value, and a value below one is refused.
#[test]
fn the_actor_cap_travels_in_the_cast() {
    let (scratch, env) = scratch();
    studio(&scratch, &env);
    // The default prints as `max_actors = 4`.
    let shown = ok(&env, "studio cast show");
    assert!(shown.contains("max_actors = 4"), "{shown}");
    let json = ok(&env, "studio cast show --json");
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["max_actors"], 4);
    // A new value records one `studio.cast` and shows back.
    let capped = fixture(
        &scratch,
        "capped.toml",
        &format!("max_actors = 2\n{REAL_CAST}"),
    );
    let out = ok(&env, &format!("studio cast set --file {capped}"));
    assert!(out.contains("max_actors 4 → 2"), "{out}");
    let shown = ok(&env, "studio cast show");
    assert!(shown.contains("max_actors = 2"), "{shown}");
    // Below one is a usage error — a studio with no actor slot can
    // never cast.
    let zero = fixture(
        &scratch,
        "zero-actors.toml",
        &format!("max_actors = 0\n{REAL_CAST}"),
    );
    let msg = usage(&env, &format!("studio cast set --file {zero}"));
    assert!(msg.contains("max_actors must be at least 1"), "{msg}");
}

/// A supervisor added to, retuned in or removed from a running studio's
/// cast is a change: the dry run names it, `set` records it, and `show`
/// prints it back.
#[test]
fn the_supervisor_seat_can_be_added_tuned_and_removed() {
    let (scratch, env) = scratch();
    studio(&scratch, &env);
    let seat = "\n[supervisor]\nrunner = \"fake\"\nmodel = \"model-s\"\neffort = \"high\"\npermission_profile = \"standard\"\n";
    let with = fixture(
        &scratch,
        "with-supervisor.toml",
        &format!("{REAL_CAST}{seat}"),
    );
    let dry = ok(&env, &format!("studio cast set --file {with} --dry-run"));
    assert!(dry.contains("supervisor none → fake"), "{dry}");
    assert!(dry.contains("supervisor.consult_cap none → 2"), "{dry}");
    ok(&env, &format!("studio cast set --file {with}"));
    let shown = ok(&env, "studio cast show");
    assert!(shown.contains("[supervisor]"), "{shown}");
    assert!(shown.contains("model = \"model-s\""), "{shown}");
    let tuned = fixture(
        &scratch,
        "tuned-supervisor.toml",
        &format!("{REAL_CAST}{seat}consult_cap = 3\n"),
    );
    let out = ok(&env, &format!("studio cast set --file {tuned}"));
    assert!(out.contains("supervisor.consult_cap 2 → 3"), "{out}");
    let without = fixture(&scratch, "without-supervisor.toml", REAL_CAST);
    let out = ok(&env, &format!("studio cast set --file {without}"));
    assert!(out.contains("supervisor fake"), "{out}");
    let shown = ok(&env, "studio cast show");
    assert!(!shown.contains("[supervisor]"), "{shown}");
}

#[test]
fn design_gate_parses_validates_and_diffs_in_cast_toml() {
    let (scratch, env) = scratch();
    studio(&scratch, &env);
    let shown = ok(&env, "studio cast show");
    assert!(shown.contains("design_gate = \"required\""), "{shown}");

    let off_toml = fixture(
        &scratch,
        "off.toml",
        &format!("design_gate = \"off\"\n{REAL_CAST}"),
    );
    let parsed_off = crate::commands::read_cast(std::path::Path::new(&off_toml)).unwrap();
    assert_eq!(
        parsed_off.design_gate,
        Some(backlot_model::event::DesignGate::Off)
    );
    let dry_off = ok(
        &env,
        &format!("studio cast set --file {off_toml} --dry-run"),
    );
    assert!(dry_off.contains("design_gate required → off"), "{dry_off}");
    let out_off = ok(&env, &format!("studio cast set --file {off_toml}"));
    assert!(out_off.contains("design_gate required → off"), "{out_off}");
    let shown_off = ok(&env, "studio cast show");
    assert!(shown_off.contains("design_gate = \"off\""), "{shown_off}");

    let required_toml = fixture(
        &scratch,
        "required.toml",
        &format!("design_gate = \"required\"\n{REAL_CAST}"),
    );
    let parsed = crate::commands::read_cast(std::path::Path::new(&required_toml)).unwrap();
    assert_eq!(
        parsed.design_gate,
        Some(backlot_model::event::DesignGate::Required)
    );

    let dry = ok(
        &env,
        &format!("studio cast set --file {required_toml} --dry-run"),
    );
    assert!(dry.contains("design_gate off → required"), "{dry}");

    let out = ok(&env, &format!("studio cast set --file {required_toml}"));
    assert!(out.contains("design_gate off → required"), "{out}");
    let shown_after = ok(&env, "studio cast show");
    assert!(
        shown_after.contains("design_gate = \"required\""),
        "{shown_after}"
    );

    // Omitting `design_gate` in `studio cast set` defaults to `required`.
    ok(&env, &format!("studio cast set --file {off_toml}"));
    let bare_toml = fixture(&scratch, "bare.toml", REAL_CAST);
    let bare_out = ok(&env, &format!("studio cast set --file {bare_toml}"));
    assert!(
        bare_out.contains("design_gate off → required"),
        "{bare_out}"
    );

    let invalid = fixture(
        &scratch,
        "bad-gate.toml",
        &format!("design_gate = \"sometimes\"\n{REAL_CAST}"),
    );
    let err = usage(&env, &format!("studio cast set --file {invalid}"));
    assert!(err.contains("unknown variant"), "{err}");
}

#[test]
fn long_job_candidate_round_trips_toggles_and_keeps_old_cast_compatible() {
    let (scratch, env) = scratch();
    studio(&scratch, &env);

    // Old cast files omit `long_job`; `show` stays free of false defaults.
    let initial = ok(&env, "studio cast show");
    assert!(!initial.contains("long_job"), "{initial}");

    // Enable `long_job = true` on `actor-a` while leaving `actor-b` default.
    let with_long_job = REAL_CAST.replace(
        "name = \"actor-a\"\n",
        "name = \"actor-a\"\nlong_job = true\n",
    );
    let long_toml = fixture(&scratch, "long-job.toml", &with_long_job);

    let dry = ok(
        &env,
        &format!("studio cast set --file {long_toml} --dry-run"),
    );
    assert!(dry.contains("actor-a"), "{dry}");
    assert!(dry.contains("long_job"), "{dry}");

    let applied = ok(&env, &format!("studio cast set --file {long_toml}"));
    assert!(applied.contains("studio.cast"), "{applied}");
    let shown = ok(&env, "studio cast show");
    assert!(shown.contains("long_job = true"), "{shown}");
    assert!(!shown.contains("long_job = false"), "{shown}");
    let parsed = crate::commands::read_cast(std::path::Path::new(&fixture(
        &scratch,
        "shown-long.toml",
        &shown,
    )))
    .expect("printed cast with long_job parses cleanly");
    assert_eq!(parsed.candidates.len(), 2);

    // Toggle `long_job` off again by applying the original cast file.
    let orig_toml = fixture(&scratch, "orig.toml", REAL_CAST);
    let off = ok(&env, &format!("studio cast set --file {orig_toml}"));
    assert!(off.contains("long_job →"), "{off}");
    let shown_off = ok(&env, "studio cast show");
    assert!(!shown_off.contains("long_job"), "{shown_off}");
}

#[test]
fn compaction_round_trips_diffs_warns_refuses_and_never_recasts() {
    let (scratch, env) = scratch();
    studio(&scratch, &env);

    // Absent `[compaction]` stays absent in `studio cast show`.
    let initial = ok(&env, "studio cast show");
    assert!(!initial.contains("[compaction]"), "{initial}");

    // Unknown kind and out-of-range thresholds fail cleanly without mutating the ledger.
    let bad_kind = fixture(
        &scratch,
        "bad-compaction-kind.toml",
        &format!("{REAL_CAST}\n[compaction]\nhollywood = 200000\n"),
    );
    let err_kind = usage(&env, &format!("studio cast set --file {bad_kind}"));
    assert!(
        err_kind.contains("unknown compaction role kind") && err_kind.contains("hollywood"),
        "{err_kind}"
    );

    for bad_val in [63_999u32, 1_000_001] {
        let bad = fixture(
            &scratch,
            &format!("bad-compaction-{bad_val}.toml"),
            &format!("{REAL_CAST}\n[compaction]\nactor = {bad_val}\n"),
        );
        let err = usage(&env, &format!("studio cast set --file {bad}"));
        assert!(
            err.contains("64000") && err.contains("1000000"),
            "{bad_val}: {err}"
        );
    }

    // Dry run prints compaction diff + unsupported-runner note without writing events.
    let before_count = events(&scratch).len();
    let with_compaction = format!("{REAL_CAST}\n[compaction]\nactor = 64000\ndirector = 1000000\n");
    let comp_toml = fixture(&scratch, "compaction.toml", &with_compaction);
    let dry = ok(
        &env,
        &format!("studio cast set --file {comp_toml} --dry-run"),
    );
    assert!(dry.contains("compaction + actor 64000"), "{dry}");
    assert!(dry.contains("compaction + director 1000000"), "{dry}");
    assert!(dry.contains("no compaction control"), "{dry}");
    assert_eq!(events(&scratch).len(), before_count);

    // Apply: records `studio.cast` and ZERO `role.recast` events, shows note on set.
    let applied = ok(&env, &format!("studio cast set --file {comp_toml}"));
    assert!(applied.contains("studio.cast"), "{applied}");
    assert!(applied.contains("no compaction control"), "{applied}");
    assert!(
        !events(&scratch)
            .iter()
            .any(|e| matches!(e.kind, backlot_model::EventKind::RoleRecast { .. })),
        "changing [compaction] must never emit role.recast"
    );

    // `cast show` includes `[compaction]` + unsupported comment and re-parses cleanly;
    // `cast show --json` includes `"compaction"`.
    let shown = ok(&env, "studio cast show");
    assert!(shown.contains("[compaction]"), "{shown}");
    assert!(
        shown.contains("actor = 64000 # no compaction control on actor-a (fake), actor-b (fake)"),
        "{shown}"
    );
    assert!(
        shown.contains("director = 1000000 # no compaction control on director (fake)"),
        "{shown}"
    );
    let parsed = crate::commands::read_cast(std::path::Path::new(&fixture(
        &scratch,
        "shown-compaction.toml",
        &shown,
    )))
    .expect("printed cast with [compaction] parses cleanly");
    assert_eq!(parsed.compaction.get("actor").copied(), Some(64_000));
    assert_eq!(parsed.compaction.get("director").copied(), Some(1_000_000));

    let shown_json: serde_json::Value =
        serde_json::from_str(&ok(&env, "studio cast show --json")).unwrap();
    assert_eq!(shown_json["compaction"]["actor"], 64_000);
    assert_eq!(shown_json["compaction"]["director"], 1_000_000);
}
