use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use backlot_model::event::{
    ActorIdentity, CheckDecl, Event, EventKind, PermitKind, PermitRecord, PermitScope, PushPolicy,
};
use backlot_model::hollywood::HOLLYWOOD;
use backlot_model::state::{StudioState, apply};
use backlot_model::testkit::{ev, studio_kind, task_created};

use super::{AskCallerCtx, diagnose_allow, hub_caller_ctx, machine_caller_ctx, rules};
use crate::cli::{Caller, Env};
use crate::guard::StudioGuardInfo;
use crate::guard_git::GitContext;
use crate::hcard_outward::validate_ask_run;
use crate::store;
use crate::test_support::TestDir;

const PINNED_CHECK: &str = "RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=\"$HOME/.cache/backlot-target\" \"$HOME/.cargo/bin/cargo\" test --locked";
const PINNED_OTHER: &str = "RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=\"$HOME/.cache/backlot-target\" \"$HOME/.cargo/bin/cargo\" test -p other";

fn sv(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

fn ask_fail(sdir: &Path, state: &StudioState, env: &Env, cwd: &Path, args: &[&str]) -> String {
    let c = Caller {
        studio: "acme".into(),
        role: "actor-t1-c1".into(),
        task: Some("t1".into()),
        session: None,
        via: None,
    };
    validate_ask_run(sdir, state, &c, env, Some(cwd), &sv(args))
        .unwrap_err()
        .message()
        .to_string()
}

fn pre(
    cmd: &str,
    work: &Path,
    ctx: &GitContext<'_>,
    caller: &AskCallerCtx,
    runner: &str,
    ro_cmd: bool,
) -> bool {
    rules::is_pre_allowed(cmd, work, ctx, caller, runner, ro_cmd, &[], None)
}

fn pre_pin(cmd: &str, work: &Path, ctx: &GitContext<'_>, c: &AskCallerCtx, home: &Path) -> bool {
    rules::is_pre_allowed(cmd, work, ctx, c, "claude", false, &[], Some(home))
}

fn pin_env(base: &Env, home: &str) -> Env {
    let mut vars = base.vars.clone();
    vars.insert("RUSTUP_TOOLCHAIN".into(), "1.100.0".into());
    vars.insert(
        "CARGO_TARGET_DIR".into(),
        format!("{home}/.cache/backlot-target"),
    );
    vars.insert("PATH".into(), format!("{home}/.cargo/bin:/usr/bin"));
    Env { vars }
}

fn assert_card_err(msg: &str, want: &str, ctx: &str) {
    assert!(
        msg.contains("cannot run via a card") && msg.contains(want),
        "{ctx}: {msg}"
    );
}

fn diag(args: &[&str], work: &Path, ctx: &GitContext<'_>, caller: &AskCallerCtx) -> String {
    diagnose_allow(&sv(args), work, ctx, caller)
        .message()
        .to_string()
}

fn assert_prompt(msg: &str, ctx: &str) {
    assert!(
        msg.contains("backlot approve")
            && !msg.contains("cannot run via a card")
            && !msg.contains("already allowed"),
        "{ctx}: {msg}"
    );
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Alice")
        .env("GIT_AUTHOR_EMAIL", "alice@example.com")
        .env("GIT_COMMITTER_NAME", "Alice")
        .env("GIT_COMMITTER_EMAIL", "alice@example.com")
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}");
}

fn setup_pinned_studio(td: &TestDir) -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf, StudioState) {
    let state_dir = td.join("state");
    let sdir = store::studio_dir(&state_dir, "acme");
    let repo = sdir.join("repo");
    let work = sdir.join("work/t1");
    let outside = td.join("outside");
    let rdir = sdir.join("roles/actor-t1-c1");
    for d in [&sdir, &repo, &outside, &rdir, &sdir.join("work")] {
        fs::create_dir_all(d).unwrap();
    }
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["commit", "--allow-empty", "-m", "base"]);
    git(
        &repo,
        &["worktree", "add", "-b", "feat/t1", work.to_str().unwrap()],
    );

    let mut created = studio_kind();
    if let EventKind::StudioCreated {
        repo: r, checks, ..
    } = &mut created
    {
        *r = repo.to_string_lossy().into_owned();
        *checks = vec![CheckDecl::new("pinned", PINNED_CHECK, 600)];
    }
    let cast = EventKind::TaskCast {
        task: "t1".into(),
        candidate: "actor-a".into(),
        actor: ActorIdentity {
            runner: "claude".into(),
            runner_version: None,
            model: "m".into(),
            effort: Some("high".into()),
            permission_profile: "standard".into(),
        },
        reason: "t".into(),
        tier_override: false,
        priority: None,
    };
    let mut state = StudioState::default();
    let mut lines = Vec::new();
    for (seq, kind) in [created, task_created("t1", "feature", 1), cast]
        .into_iter()
        .enumerate()
    {
        let e: Event = ev((seq + 1) as u64, "director", kind);
        apply(&mut state, &e);
        lines.push(serde_json::to_string(&e).unwrap());
    }
    fs::write(sdir.join("events.jsonl"), lines.join("\n") + "\n").unwrap();
    (state_dir, sdir, work, outside, rdir, state)
}

fn env_map(pairs: &[(&str, &str)]) -> Env {
    Env {
        vars: pairs
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect(),
    }
}

fn permit(id: &str, rule: &str) -> PermitRecord {
    PermitRecord {
        id: id.into(),
        scope: PermitScope::Role,
        role: Some("actor-a".into()),
        kind: PermitKind::Shell,
        rule: rule.into(),
        outward: false,
        from: 1,
        runner: "test".into(),
        seq: 10,
        ts_ms: 1000,
        max_uses: None,
        retry_after_fix: false,
        evidence_run: false,
        uses_consumed: 0,
    }
}

fn sample_info(role: &str, role_verified: bool, checks: Vec<&str>) -> StudioGuardInfo {
    StudioGuardInfo {
        policy: PushPolicy::default(),
        role_dir: Some(PathBuf::from("/tmp/r")),
        work_area: Some(PathBuf::from("/tmp/w")),
        repo_root: Some(PathBuf::from("/tmp/repo")),
        members: Vec::new(),
        readonly: false,
        studio: Some("acme".into()),
        audit_tasks: BTreeSet::new(),
        pending_supervision_tasks: BTreeSet::new(),
        permit_roots: Vec::new(),
        readonly_roots: Vec::new(),
        protected_paths: Vec::new(),
        verify_auto_allow: false,
        snapshot_error: None,
        remote_role_key: None,
        remote_hosts: BTreeSet::new(),
        remote_declined: BTreeSet::new(),
        shell_permits: vec![permit("g1", "pytest -q"), permit("g2", "echo ok")],
        declared_checks: checks.into_iter().map(String::from).collect(),
        runner: Some("claude".into()),
        role: Some(role.into()),
        is_audit: false,
        role_verified,
    }
}

fn withheld(c: &AskCallerCtx) -> bool {
    !c.role_verified
        && c.checks.is_empty()
        && c.declared_checks.is_empty()
        && c.shell_permits.is_empty()
}

#[test]
fn pinned_cargo_live_hook_and_fallback_match_readonly_hook() {
    let td = TestDir::new("backlot-ask-pinned");
    let home = td.join("home");
    let (state_dir, sdir, work, outside, rdir, state) = setup_pinned_studio(&td);
    let home_s = home.to_string_lossy().into_owned();
    let sd_s = state_dir.to_string_lossy().into_owned();

    let live_env = env_map(&[
        ("BACKLOT_STATE_DIR", &sd_s),
        ("BACKLOT_STUDIO", "acme"),
        ("BACKLOT_ROLE", "actor-t1-c1"),
        ("HOME", &home_s),
    ]);
    let live_pinned_env = pin_env(&live_env, &home_s);
    let hook_payload = serde_json::json!({
        "hook_event_name": "PreToolUse", "tool_name": "Bash",
        "tool_input": { "command": "cargo test -p other" }, "cwd": work.to_string_lossy(),
    });
    assert_eq!(
        crate::readonly_hook::pinned_cargo_refusal(
            "claude",
            &hook_payload,
            &crate::hook_cwd::HookCwd::Proven(work.clone()),
            &live_env,
        ),
        Some("plain cargo without the pinned launch environment"),
    );
    assert_eq!(
        crate::readonly_hook::pinned_cargo_refusal(
            "claude",
            &hook_payload,
            &crate::hook_cwd::HookCwd::Unproven,
            &live_env,
        ),
        Some("pinned cargo command without a proven working directory"),
    );

    let fb_env = env_map(&[("HOME", &home_s)]);
    let fb_pinned_env = pin_env(&fb_env, &home_s);
    let mut caller = hub_caller_ctx(&sdir, &state, "actor-t1-c1", Some("t1"), Some(&rdir), false);
    let out_policy = PushPolicy::default();
    let mut out_ctx = GitContext::bare(&out_policy, &outside, &fb_pinned_env);
    out_ctx.work_area = Some(&work);
    let af = |env, args| ask_fail(&sdir, &state, env, &work, args);

    let cargo_other = ["cargo", "test", "-p", "other"];
    for (mode, plain_env, ok_env) in [
        ("live", &live_env, &live_pinned_env),
        ("fallback", &fb_env, &fb_pinned_env),
    ] {
        let sel = af(
            plain_env,
            &["cargo", "test", "--manifest-path", "../other/Cargo.toml"],
        );
        assert_card_err(&sel, "selector", mode);
        assert_card_err(&af(plain_env, &cargo_other), "pinned launch", mode);
        out_ctx.env = ok_env;
        assert_card_err(
            &diag(&cargo_other, &outside, &out_ctx, &caller),
            "outside the actor work area",
            mode,
        );
        let ok = af(ok_env, &cargo_other);
        assert!(
            ok.contains("already allowed without a card"),
            "{mode}: {ok}"
        );
    }

    // Exact & -p other pinned pre-allow, --machine !is_machine_role, hub is_machine=true skips.
    let policy = PushPolicy::default();
    let mut ctx = GitContext::bare(&policy, &work, &fb_env);
    ctx.work_area = Some(&work);
    assert!(pre_pin(PINNED_CHECK, &work, &ctx, &caller, &home));
    assert!(pre_pin(PINNED_OTHER, &work, &ctx, &caller, &home));

    let machine_env = env_map(&[
        ("HOME", &home_s),
        ("BACKLOT_ROLE_TOKEN", "bltok_test"),
        ("BACKLOT_ROLE", "actor-t1-c1"),
    ]);
    ctx.env = &machine_env;
    assert_prompt(&diag(&cargo_other, &work, &ctx, &caller), "machine-env");

    ctx.env = &fb_env;
    let mut hub_machine =
        hub_caller_ctx(&sdir, &state, "actor-t1-c1", Some("t1"), Some(&rdir), true);
    assert!(hub_machine.is_machine);
    assert_prompt(&diag(&cargo_other, &work, &ctx, &hub_machine), "hub-m");
    assert!(!pre_pin(PINNED_OTHER, &work, &ctx, &hub_machine, &home));

    // Compound shell+pinned-cargo allows when is_machine=false and skips when is_machine=true.
    let perms = vec![permit("g-npm", "npm test")];
    caller.shell_permits = perms.clone();
    hub_machine.shell_permits = perms;
    ctx.env = &fb_pinned_env;
    let cmp = "npm test && cargo test -p other";
    for (want, c) in [(true, &caller), (false, &hub_machine)] {
        assert_eq!(pre_pin(cmp, &work, &ctx, c, &home), want);
    }
}

#[test]
fn unverified_role_withholds_checks_and_gates_permits_and_cargo() {
    let td = TestDir::new("backlot-ask-unverified");
    let (_, _, work, _, _, mut hub_state) = setup_pinned_studio(&td);
    let info = sample_info(HOLLYWOOD, false, vec!["cargo test --locked", PINNED_CHECK]);
    let env = Env::default();
    assert!(withheld(&machine_caller_ctx(&info, &env)));

    apply(
        &mut hub_state,
        &ev(
            4,
            "director",
            EventKind::PermitGranted {
                id: "g1".into(),
                scope: PermitScope::Role,
                role: Some("actor-a".into()),
                permit_kind: PermitKind::Shell,
                rule: "pytest -q".into(),
                outward: false,
                from: 1,
                runner: "test".into(),
            },
        ),
    );
    let hub = |r| hub_caller_ctx(&td, &hub_state, r, Some("t1"), None, false);
    for bad in [HOLLYWOOD, "", "actor-t9-c1"] {
        assert!(withheld(&hub(bad)), "{bad}");
    }
    let ok = hub("actor-t1-c1");
    assert!(
        ok.role_verified
            && !ok.checks.is_empty()
            && !ok.declared_checks.is_empty()
            && !ok.shell_permits.is_empty()
    );

    let policy = PushPolicy::default();
    let mut ctx = GitContext::bare(&policy, &work, &env);
    ctx.work_area = Some(&work);
    let mut manual = machine_caller_ctx(
        &sample_info(
            "actor-t1-c1",
            true,
            vec!["cargo test --locked", PINNED_CHECK],
        ),
        &env,
    );
    manual.role_verified = false;
    for argv in [
        &["cargo", "test", "--locked"][..],
        &["pytest", "-q"],
        &["sh", "-c", "pytest -q && echo ok"],
        &["cargo", "test", "--manifest-path", "../Cargo.toml"],
    ] {
        assert_prompt(&diag(argv, &work, &ctx, &manual), &format!("{argv:?}"));
    }
}

#[test]
fn readonly_and_audit_roles_skip_declared_checks_and_shell_grants() {
    let td = TestDir::new("backlot-ask-ro");
    let work = td.join("w");
    fs::create_dir_all(&work).unwrap();
    let env = Env::default();
    let policy = PushPolicy::default();
    let mut ctx = GitContext::bare(&policy, &work, &env);
    ctx.work_area = Some(&work);

    let mut caller =
        machine_caller_ctx(&sample_info("actor-t1-c1", true, vec!["git status"]), &env);
    caller.shell_permits = vec![permit("g1", "git status"), permit("g2", "pwd")];
    caller.runner = Some("codex".into());

    let compound = "git status && pwd";
    assert!(pre("git status", &work, &ctx, &caller, "codex", true));
    assert!(pre("pwd", &work, &ctx, &caller, "codex", false));
    assert!(pre(compound, &work, &ctx, &caller, "codex", false));

    for (ro, audit) in [(true, false), (false, true)] {
        caller.readonly = ro;
        caller.is_audit = audit;
        assert_prompt(&diag(&["git", "status"], &work, &ctx, &caller), "ro/audit");
        assert!(!pre("pwd", &work, &ctx, &caller, "codex", false));
        assert!(!pre(compound, &work, &ctx, &caller, "claude", false));
    }

    // Writable non-readonly git/gh push permitted by guard policy points callers
    // straight at running it directly instead of claiming outward cards never apply.
    let mut agy_writer = machine_caller_ctx(&sample_info("producer", true, vec![]), &env);
    agy_writer.runner = Some("agy".into());
    let git_msg = diag(&["git", "commit", "-m", "ok"], &work, &ctx, &agy_writer);
    assert!(
        git_msg.contains("does not use an outward card"),
        "{git_msg}"
    );
    assert!(
        git_msg.contains("guard policy permits it without a card"),
        "{git_msg}"
    );
    assert!(
        git_msg.contains("existing absolute repository path"),
        "{git_msg}"
    );
}
