//! Fail-first tests for the `"worktree"` auto-approve mode (0.5.0
//! phase B2): codex's `-a never`, cmd's `permissions.defaultMode`,
//! and the guard that still refuses outward actions under each auto
//! mode.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use backlot_model::event::{ActorIdentity, PushPolicy};

use crate::cli::Env;
use crate::guard_git::{GitContext, classify_git};
use crate::guard_rules::GuardVerdict;
use crate::guard_shell::classify_command_line;
use crate::runners::{LaunchCtx, Prep, cmd, plan};
use crate::test_support::TestDir;

fn actor(runner: &str, profile: &str) -> ActorIdentity {
    ActorIdentity {
        runner: runner.into(),
        runner_version: None,
        model: "m".into(),
        effort: Some("high".into()),
        permission_profile: profile.into(),
    }
}

fn ctx<'a>(
    stage_env: &'a BTreeMap<String, String>,
    cwd: &'a str,
    studio: &'a str,
) -> LaunchCtx<'a> {
    LaunchCtx {
        terminal: "bl-acme-shop-t1",
        cwd,
        prompt: None,
        resume: None,
        studio_dir: studio,
        stage_env,
        role: "actor-t1-c1",
        checks: &[],
        answer_trust: true,
    }
}

fn approval(argv: &[String]) -> Option<&str> {
    let at = argv.iter().position(|a| a == "-a")?;
    argv.get(at + 1).map(String::as_str)
}

/// codex: `worktree` runs `-a never` inside the `workspace-write`
/// sandbox; `standard` keeps `-a on-request`, so the surfaces differ.
#[test]
fn codex_worktree_auto_approves_and_standard_stays_on_request() {
    let env = BTreeMap::new();
    let std = plan(
        &actor("codex", "standard"),
        &ctx(&env, "/home/user/work/t1", "/s"),
    )
    .unwrap();
    assert_eq!(approval(&std.argv), Some("on-request"));

    let wt = plan(
        &actor("codex", "worktree"),
        &ctx(&env, "/home/user/work/t1", "/s"),
    )
    .unwrap();
    assert_eq!(approval(&wt.argv), Some("never"));
    assert!(
        wt.argv.windows(2).any(|w| w == ["-s", "workspace-write"]),
        "the filesystem sandbox stays: {:?}",
        wt.argv
    );
}

/// cmd: `worktree` writes `permissions.defaultMode = "acceptEdits"` so
/// the actor's own edits in the worktree, the studio directory and its
/// per-worktree scratch directory run without a prompt; `standard`
/// carries no such key and keeps its pre-`worktree` bytes.
#[test]
#[cfg(unix)]
fn cmd_worktree_auto_approves_edits_and_standard_is_unchanged() {
    let dir = TestDir::new("cmd-wt-auto");
    let home = dir.join("home");
    let studio = dir.join("state/studios/acme-shop");
    let worktree = studio.join("work/t1");
    fs::create_dir_all(home.join(".commandcode")).unwrap();
    fs::create_dir_all(&worktree).unwrap();

    let scratch_base = dir.join("scratch");
    let mut env = BTreeMap::new();
    env.insert("HOME".into(), home.to_string_lossy().into_owned());
    env.insert(
        "COMMANDCODE_SCRATCHPAD_BASE".into(),
        scratch_base.to_string_lossy().into_owned(),
    );
    let wt = worktree.to_string_lossy().into_owned();
    let studio = studio.to_string_lossy().into_owned();

    let l = plan(&actor("cmd", "worktree"), &ctx(&env, &wt, &studio)).unwrap();
    let Some(Prep::Cmd(prep)) = l.prep else {
        panic!("expected CmdPrep")
    };
    assert_eq!(prep.default_mode.as_deref(), Some("acceptEdits"));
    cmd::prepare(&prep).unwrap();
    let parsed: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&prep.settings).unwrap()).unwrap();
    assert_eq!(parsed["permissions"]["defaultMode"], "acceptEdits");
    // The allowed directories stay the studio dir and the role's own
    // scratch dir — never `$HOME` or the shared scratch container.
    let dirs: Vec<&str> = parsed["permissions"]["additionalDirectories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    let scratch_base = scratch_base.to_string_lossy().into_owned();
    let home = home.to_string_lossy().into_owned();
    assert_eq!(dirs.len(), 2, "{dirs:?}");
    assert_eq!(dirs[0], studio.as_str());
    assert!(dirs[1].starts_with(&scratch_base), "{dirs:?}");
    assert!(!dirs.contains(&home.as_str()), "{dirs:?}");

    // standard keeps the three-key permissions object.
    let l = plan(&actor("cmd", "standard"), &ctx(&env, &wt, &studio)).unwrap();
    let Some(Prep::Cmd(prep)) = l.prep else {
        panic!("expected CmdPrep")
    };
    assert_eq!(prep.default_mode, None);
    cmd::prepare(&prep).unwrap();
    let parsed: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&prep.settings).unwrap()).unwrap();
    assert!(parsed["permissions"].get("defaultMode").is_none());
}

/// The guard still refuses the outward actions under every changed
/// runner's auto mode: an outward push, a `gh` write, `ssh`, and a
/// `git` read outside the work area. The auto mode is the runner's;
/// the boundary is backlot's.
#[test]
fn the_guard_refuses_outward_actions_under_each_worktree_auto_mode() {
    let dir = TestDir::new("wt-auto-guard");
    let work = dir.join("work/t1");
    let repo = dir.join("repo");
    let outside = dir.join("elsewhere");
    for d in [&work, &repo, &outside] {
        fs::create_dir_all(d).unwrap();
    }
    let env = BTreeMap::new();
    let guard = Env::default();
    let policy = PushPolicy::default();
    for runner in ["claude", "codex", "cmd"] {
        let l = plan(
            &actor(runner, "worktree"),
            &ctx(&env, "/home/user/work/t1", "/s"),
        )
        .unwrap();
        // The runner's own auto mode is on, so a prompt is not the
        // boundary any more.
        match runner {
            "claude" => {
                let at = l
                    .argv
                    .iter()
                    .position(|a| a == "--permission-mode")
                    .unwrap();
                assert_eq!(l.argv[at + 1], "acceptEdits", "{runner}");
            }
            "codex" => assert_eq!(approval(&l.argv), Some("never"), "{runner}"),
            "cmd" => {
                let Some(Prep::Cmd(p)) = &l.prep else {
                    panic!("expected CmdPrep")
                };
                assert_eq!(p.default_mode.as_deref(), Some("acceptEdits"));
            }
            _ => unreachable!(),
        }
        for line in [
            "git push origin main",
            "git push --force origin main",
            "gh pr comment 1 -b done",
            "ssh host-a uptime",
        ] {
            let verdict = classify_command_line(line, &policy, Path::new("."), &guard);
            assert!(
                !matches!(verdict, GuardVerdict::Allow),
                "{runner} auto mode let `{line}` through: {verdict:?}"
            );
        }
        // A git read that reaches outside the role's work area is
        // refused too — under the same auto mode.
        let git_ctx = GitContext {
            policy: &policy,
            cwd: &work,
            role_dir: None,
            work_area: Some(&work),
            repo_root: Some(&repo),
            members: &[],
            env: &guard,
            readonly: false,
            studio: None,
            audit_tasks: None,
        };
        let args = vec![
            "-C".to_string(),
            outside.to_string_lossy().into_owned(),
            "status".to_string(),
        ];
        let (verdict, _, _) = classify_git(&args, &git_ctx);
        assert!(
            matches!(verdict, GuardVerdict::Refuse { .. }),
            "{runner} auto mode let git outside the work area through: {verdict:?}"
        );
    }
}
