//! S9b part 1 — prompts that reach for `BACKLOT_*` or the
//! environment-clearing flags are the user's, end to end through
//! the CLI: the director cannot record the answer, `status` marks
//! the attention as the user's, and only the user's approval lands.

use std::fs;
use std::path::Path;

use backlot_model::event::{EventKind, PERMISSION_PROMPT};
use backlot_model::testkit as tk;
use backlot_model::{EventBy, NewEvent};

use crate::cli_testkit::*;
use crate::store::studio_dir;

/// A studio whose actor on t1 sits at a permission prompt — the
/// `needs_user` flag is `flagged`.
fn studio_at_prompt(scratch: &Scratch, role: &str, flagged: bool) {
    let dir = studio_dir(&scratch.dir, "acme-shop");
    fs::create_dir_all(&dir).unwrap();
    let ev = |seq: u64, by: &str, kind: EventKind| {
        NewEvent::new(EventBy::role(by), kind).stamp(seq, seq * 1000)
    };
    write_log(
        &dir,
        &[
            ev(1, "user", tk::studio_kind()),
            ev(
                2,
                "producer",
                EventKind::ReqVersion {
                    version: 1,
                    file: "req/v1.md".into(),
                    summary: "first".into(),
                },
            ),
            ev(3, "director", tk::task_created("t1", "feature", 1)),
            ev(4, "director", tk::cast("t1", "actor-a", "a")),
            ev(
                5,
                "stage",
                EventKind::AttentionRaised {
                    role: role.into(),
                    reason: PERMISSION_PROMPT.into(),
                    detail: "needs the user; screen saved to attention/5.txt".into(),
                    needs_user: flagged,
                    account: None,
                    reset_at_ms: None,
                },
            ),
        ],
    );
}

/// Answering a prompt is the person's alone on every path: the
/// once-only `approve` refuses a director and a producer with the same
/// rule the scoped path uses, and the user still records the decision.
#[test]
fn a_prompt_is_the_users_to_answer() {
    let (scratch, env) = scratch();
    studio_at_prompt(&scratch, "actor-t1-c1", true);
    for role in ["director", "producer"] {
        let msg = refused(
            &env,
            &format!("approve --person actor-t1-c1 --decision allow --as {role}"),
        );
        assert_eq!(
            msg,
            format!(
                "answering the permission prompt on 'actor-t1-c1' is the user's alone — \
                 cannot run --as '{role}'"
            )
        );
    }
    ok(
        &env,
        "approve --person actor-t1-c1 --decision allow --as user",
    );
    let json = ok(&env, "status --json --full");
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let approvals = v["approvals"].as_array().unwrap();
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0]["by"], "user");
    // The ledger keeps the flag: a replayed `needs_user` attention
    // marks itself in the state.
    assert_eq!(v["attention"][0]["needs_user"], true);
}

/// The scoped `--scope role|studio` path shares the once-only rule: a
/// director refuses before any grant is remembered, and the user passes
/// the gate (the missing saved prompt refuses for its own reason).
#[test]
fn a_scoped_approval_is_only_the_users() {
    use crate::args::ApprovalScope;
    use crate::cli::Caller;

    let (scratch, env) = scratch();
    studio_at_prompt(&scratch, "actor-t1-c1", false);
    let caller = |role: &str| Caller {
        studio: "acme-shop".into(),
        role: role.into(),
        task: None,
        session: None,
        via: None,
    };
    let err = crate::permit_cmd::approve_scoped_caller(
        &scratch.dir,
        &env,
        &caller("director"),
        "actor-t1-c1",
        backlot_model::event::ApprovalDecision::Allow,
        ApprovalScope::Role,
    )
    .unwrap_err();
    assert_eq!(
        err.message(),
        "role 'director' cannot answer a permission prompt; only the user can"
    );
    let err = crate::permit_cmd::approve_scoped_caller(
        &scratch.dir,
        &env,
        &caller("user"),
        "actor-t1-c1",
        backlot_model::event::ApprovalDecision::Allow,
        ApprovalScope::Role,
    )
    .unwrap_err();
    assert!(err.message().contains("once-only"), "{err:?}");
}

/// The director never could answer a non-actor's prompt — D9
/// delegates only an actor's — and the strict gate refuses it for
/// every prompt, non-actor included.
#[test]
fn a_non_actors_prompt_is_the_users_too() {
    let (scratch, env) = scratch();
    studio_at_prompt(&scratch, "writer", false);
    let msg = refused(
        &env,
        "approve --person writer --decision allow --as director",
    );
    assert_eq!(
        msg,
        "answering the permission prompt on 'writer' is the user's alone — \
         cannot run --as 'director'"
    );
    ok(&env, "approve --person writer --decision deny --as user");
}

/// No role answers an ordinary actor prompt either — the same strict
/// gate — and `status` shows a user-owned prompt as the user's.
#[test]
fn an_ordinary_actor_prompt_is_the_users_too() {
    let (scratch, env) = scratch();
    studio_at_prompt(&scratch, "actor-t1-c1", false);
    let msg = refused(
        &env,
        "approve --person actor-t1-c1 --decision allow --as director",
    );
    assert!(msg.contains("the user's alone"), "{msg}");
    ok(
        &env,
        "approve --person actor-t1-c1 --decision allow --as user",
    );
    // …while a flagged one marks itself in `status`.
    let (scratch2, env) = crate::cli_testkit::scratch();
    studio_at_prompt(&scratch2, "actor-t1-c1", true);
    let out = ok(&env, "status");
    assert!(
        out.contains("actor-t1-c1: permission prompt — needs the user"),
        "{out}"
    );
}

/// Serialize the events one per line — the log's own format.
fn write_log(dir: &Path, log: &[backlot_model::Event]) {
    let mut text = String::new();
    for e in log {
        text.push_str(&serde_json::to_string(e).unwrap());
        text.push('\n');
    }
    fs::write(dir.join("events.jsonl"), text).unwrap();
}
