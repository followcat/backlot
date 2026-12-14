//! E1-F1/E1-F6 grant-policy tables: the semantic command set each
//! runner renderer produces, independent of its rule dialect, and the
//! shared unknown-profile refusal.
//!
//! The table is deliberately fail-first: before the extraction each
//! renderer composed its own policy, so a readonly actor received
//! declared checks from claude/cline/cursor/cmd and omp's overseer set
//! was widened past the exact list. These tests pin the single policy.

use std::collections::{BTreeMap, BTreeSet};

use backlot_model::event::{ActorIdentity, CheckDecl};
use backlot_model::state::actor_task;

use super::profile::Profile;
use super::{LaunchCtx, Prep, WORKTREE_DIAGNOSTICS, claude, cline, omp, pi, pi_hook, plan};

const CWD: &str = "/home/user/state/studios/acme-shop/work/t1";
const STUDIO: &str = "/home/user/state/studios/acme-shop";
const CHECK_RUN: &str = "cargo test --lib";

fn check() -> CheckDecl {
    CheckDecl::new("unit", CHECK_RUN, 600)
}

fn identity(runner: &str, profile: &str) -> ActorIdentity {
    ActorIdentity {
        runner: runner.into(),
        runner_version: None,
        model: match runner {
            "cline" => "cline-pass/sonnet".into(),
            "pi" => pi::MODELS[0].into(),
            _ => "m".into(),
        },
        effort: Some("high".into()),
        permission_profile: profile.into(),
    }
}

fn ctx<'a>(
    env: &'a BTreeMap<String, String>,
    role: &'a str,
    checks: &'a [CheckDecl],
) -> LaunchCtx<'a> {
    LaunchCtx {
        terminal: "bl-acme-shop-t1",
        cwd: CWD,
        prompt: None,
        resume: None,
        studio_dir: STUDIO,
        stage_env: env,
        role,
        checks,
        answer_trust: true,
        machine: false,
        compact_tokens: None,
    }
}

/// Every renderer's rules for one role/profile/check set, before any
/// dialect normalization.
fn rendered(role: &str, profile: &str, checks: &[CheckDecl]) -> Vec<(&'static str, Vec<String>)> {
    let readonly = profile == "readonly";
    let env = BTreeMap::from([("HOME".to_string(), "/home/user".to_string())]);
    let c = ctx(&env, role, checks);

    let claude = plan(&identity("claude", profile), &c).unwrap();
    let at = claude
        .argv
        .iter()
        .position(|a| a == "--allowedTools")
        .unwrap();
    let claude_rules: Vec<String> = claude.argv[at + 1].split(',').map(str::to_string).collect();

    let cursor_launch = plan(&identity("cursor", profile), &c).unwrap();
    let Some(Prep::Cursor(cursor)) = cursor_launch.prep else {
        panic!("cursor prep")
    };
    let cmd_launch = plan(&identity("cmd", profile), &c).unwrap();
    let Some(Prep::Cmd(cmd)) = cmd_launch.prep else {
        panic!("cmd prep")
    };
    let devin_launch = plan(&identity("devin", profile), &c).unwrap();
    let Some(Prep::Devin(devin)) = devin_launch.prep else {
        panic!("devin prep")
    };

    vec![
        ("claude", claude_rules),
        ("cline", cline::allow_commands_for(role, checks, readonly)),
        ("cursor", cursor.allow),
        ("cmd", cmd.allow),
        ("omp", omp::allow_commands_for(role, checks, readonly)),
        ("pi", pi_hook::allow_commands_for(role, checks, readonly)),
        ("devin", devin.allow),
    ]
}

/// One rule reduced to the command it grants, or `None` for a rule that
/// is not a command grant (claude's path reads).
fn command_of(renderer: &str, rule: &str) -> Option<String> {
    let inner = match renderer {
        "claude" => rule.strip_prefix("Bash(")?.strip_suffix(')')?,
        "cursor" | "cmd" => rule.strip_prefix("Shell(")?.strip_suffix(')')?,
        "devin" => rule.strip_prefix("Exec(")?.strip_suffix(')')?,
        "cline" | "pi" | "omp" => rule,
        _ => return None,
    };
    let inner = match renderer {
        "claude" => inner.strip_suffix(" *").unwrap_or(inner),
        "cmd" => inner.strip_suffix(":*").unwrap_or(inner),
        "omp" => inner.strip_suffix('*').unwrap_or(inner),
        _ => inner,
    };
    (!inner.is_empty()).then(|| inner.to_string())
}

/// The semantic command set: each dialect reduced to the same commands,
/// with renderer-local extra rules (worktree diagnostics and scoped
/// `cd` / `git -C` reads) removed.
fn semantic(renderer: &str, rules: &[String]) -> BTreeSet<String> {
    rules
        .iter()
        .filter_map(|rule| command_of(renderer, rule))
        .filter(|cmd| {
            !WORKTREE_DIAGNOSTICS.contains(&cmd.as_str())
                && !cmd.starts_with("cd ")
                && !cmd.starts_with("git -C ")
        })
        .collect()
}

/// The policy's core set for a renderer: its own omissions are the
/// intentional runner differences (pi delegates all non-hollywood shell
/// commands to `backlot hook pi`; devin's smart mode owns writes, merge and
/// checks).
fn expected_core(
    renderer: &str,
    role: &str,
    checks: &[CheckDecl],
    readonly: bool,
) -> BTreeSet<String> {
    if matches!(renderer, "pi" | "omp") {
        return BTreeSet::new();
    }
    let mut set = BTreeSet::from(["backlot".to_string()]);
    set.extend(super::native_read_only().map(str::to_string));
    if renderer != "devin" {
        let is_actor = actor_task(role).is_some();
        if is_actor && !readonly {
            set.extend(["git add".to_string(), "git commit".to_string()]);
        }
        if role == "director" && !readonly {
            set.insert("git merge".to_string());
        }
        if (is_actor || role == "director") && !readonly {
            set.extend(checks.iter().map(|c| c.run.clone()));
        }
    }
    set
}

fn expected_hollywood() -> BTreeSet<String> {
    claude::hollywood_commands()
        .iter()
        .map(|cmd| (*cmd).to_string())
        .collect()
}

/// The table: the same role, check set and readonly flag must produce
/// the same semantic grant set across every renderer.
#[test]
fn semantic_grants_match_across_renderers() {
    let checks = [check()];
    for (role, profile) in [
        ("actor-t1-c1", "standard"),
        ("actor-t1-c1", "readonly"),
        ("producer", "standard"),
        ("director", "standard"),
        ("director", "readonly"),
    ] {
        let rendered = rendered(role, profile, &checks);
        for (renderer, rules) in rendered {
            let got = semantic(renderer, &rules);
            let expected = expected_core(renderer, role, &checks, profile == "readonly");
            assert_eq!(
                got, expected,
                "{renderer} drifted for {role}/{profile}: {rules:?}"
            );
        }
    }
}

/// Hollywood's allow list is the overseer's exact set in every dialect;
/// no other group leaks in.
#[test]
fn hollywood_is_the_exact_overseer_set() {
    for (renderer, rules) in rendered("hollywood", "standard", &[check()]) {
        let got = semantic(renderer, &rules);
        let expected = expected_hollywood();
        assert_eq!(got, expected, "{renderer} widened hollywood: {rules:?}");
    }
}

/// pi's delegation invariant (H-01): non-hollywood roles emit no static shell
/// allow prefixes in `pi-hook.sh` so every shell command delegates to
/// `backlot hook pi`.
#[test]
fn pi_readonly_keeps_only_backlot() {
    let checks = [check()];
    for (role, profile) in [
        ("actor-t1-c1", "readonly"),
        ("actor-t1-c1", "standard"),
        ("director", "standard"),
        ("director", "readonly"),
        ("producer", "standard"),
    ] {
        let rules = rendered(role, profile, &checks)
            .into_iter()
            .find(|(renderer, _)| *renderer == "pi")
            .map(|(_, rules)| rules)
            .expect("pi renderer");
        assert!(
            semantic("pi", &rules).is_empty(),
            "non-hollywood pi {role}/{profile} must not static-allow shell commands: {rules:?}"
        );
    }
}

/// The security boundary from the plan: a readonly/audit seat never gets
/// a declared-check allow that could write `target/`.
#[test]
fn readonly_and_audit_profiles_never_get_a_declared_check_allow() {
    let checks = [check()];
    for role in ["actor-t1-c1", "actor-t9-c2", "reviewer", "producer"] {
        for (renderer, rules) in rendered(role, "readonly", &checks) {
            let got = semantic(renderer, &rules);
            assert!(
                !got.contains(CHECK_RUN),
                "{renderer} granted the declared check to readonly {role}: {rules:?}"
            );
        }
    }
    // The same table grants it to a writable actor, so the assertion
    // above is not vacuous.
    let writable = rendered("actor-t1-c1", "standard", &checks);
    assert!(
        writable.iter().any(|(renderer, rules)| *renderer != "devin"
            && semantic(renderer, rules).contains(CHECK_RUN)),
        "no writable renderer granted the declared check: {writable:?}"
    );
    assert_eq!(Profile::parse("readonly").unwrap(), Profile::Readonly);
}

/// Every adapter accepts the shared parse and rejects an unknown profile
/// with the same attention reason.
#[test]
fn every_adapter_shares_the_unknown_profile_refusal() {
    let env = BTreeMap::from([("HOME".to_string(), "/home/user".to_string())]);
    let c = ctx(&env, "producer", &[]);
    for runner in [
        "fake", "claude", "codex", "devin", "opencode", "cursor", "cmd", "cline", "omp", "pi",
        "agy",
    ] {
        let e = plan(&identity(runner, "nowhere"), &c).unwrap_err();
        assert_eq!(e.reason, super::PROFILE_NOT_SUPPORTED, "{runner}");
        assert!(e.detail.contains("nowhere"), "{runner}: {e:?}");
    }
}

/// omp's delegation invariant matches pi: non-hollywood roles emit no static
/// shell allow prefixes in `omp-hook.sh` so every shell command delegates to
/// `backlot hook omp`.
#[test]
fn omp_delegates_non_hollywood_shell_to_hook() {
    let checks = [check()];
    for (role, profile) in [
        ("actor-t1-c1", "readonly"),
        ("actor-t1-c1", "standard"),
        ("director", "standard"),
        ("director", "readonly"),
        ("producer", "standard"),
    ] {
        let rules = omp::allow_commands_for(role, &checks, profile == "readonly");
        assert!(
            rules.is_empty(),
            "non-hollywood omp {role}/{profile} must not static-allow shell commands: {rules:?}"
        );
    }
    let hw = omp::allow_commands_for("hollywood", &checks, false);
    assert!(!hw.is_empty(), "hollywood retains its overseer allowlist");
}
