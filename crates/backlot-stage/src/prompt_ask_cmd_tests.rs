//! `ask --prompt` through the local CLI: parsing, refusals, and the
//! attention seq recorded on the linked advice event.

use std::fs;
use std::path::Path;

use backlot_model::event::{ApprovalDecision, EventKind, PERMISSION_PROMPT};
use backlot_model::testkit as tk;
use backlot_model::{EventBy, NewEvent};

use crate::cli_testkit::*;
use crate::store::studio_dir;

fn write_log(dir: &Path, log: &[backlot_model::Event]) {
    let mut text = String::new();
    for e in log {
        text.push_str(&serde_json::to_string(e).unwrap());
        text.push('\n');
    }
    fs::write(dir.join("events.jsonl"), text).unwrap();
}

fn studio_at_prompt(scratch: &Scratch, with_prompt: bool) {
    let dir = studio_dir(&scratch.dir, "acme-shop");
    fs::create_dir_all(&dir).unwrap();
    let ev = |seq: u64, by: &str, kind: EventKind| {
        NewEvent::new(EventBy::role(by), kind).stamp(seq, seq * 1000)
    };
    let mut events = vec![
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
    ];
    if with_prompt {
        events.push(ev(
            5,
            "stage",
            EventKind::AttentionRaised {
                role: "actor-t1-c1".into(),
                reason: PERMISSION_PROMPT.into(),
                detail: "git push origin main".into(),
                needs_user: true,
                account: None,
                reset_at_ms: None,
            },
        ));
    }
    write_log(&dir, &events);
}

#[test]
fn prompt_advice_requires_advise_why_and_an_open_prompt() {
    let (scratch, env) = scratch();
    studio_at_prompt(&scratch, true);
    let err = usage(
        &env,
        "ask --prompt actor-t1-c1 --advise allow --as director",
    );
    assert!(err.contains("missing --why"), "{err}");
    let err = usage(
        &env,
        "ask --prompt actor-t1-c1 --advise maybe --why unsafe --as director",
    );
    assert!(err.contains("--advise must be allow or deny"), "{err}");
    let err = usage(&env, "ask --advise allow --why unsafe --as director");
    assert!(err.contains("--advise needs --prompt"), "{err}");

    let (empty, env) = crate::cli_testkit::scratch();
    studio_at_prompt(&empty, false);
    let err = refused(
        &env,
        "ask --prompt actor-t1-c1 --advise allow --why safe --as director",
    );
    assert!(
        err.contains("role 'actor-t1-c1' has no open permission prompt"),
        "{err}"
    );
}

#[test]
fn prompt_advice_records_the_open_attention_seq() {
    let (scratch, env) = scratch();
    studio_at_prompt(&scratch, true);
    let out = ok(
        &env,
        "ask --prompt actor-t1-c1 --advise allow --why worktree-only --as director",
    );
    assert!(out.contains("message.queued"), "{out}");
    let (events, _) = crate::store::load_events(&studio_dir(&scratch.dir, "acme-shop")).unwrap();
    let event = events.last().expect("the advice event");
    assert_eq!(event.by.role, "director");
    let EventKind::MessageQueued {
        to,
        purpose,
        prompt: Some(prompt),
        ..
    } = &event.kind
    else {
        panic!("expected linked ask advice, got {:?}", event.kind);
    };
    assert_eq!(to, "user");
    assert_eq!(purpose.as_deref(), Some("ask"));
    assert_eq!(prompt.role, "actor-t1-c1");
    assert_eq!(prompt.attention, 5);
    assert_eq!(prompt.advise, ApprovalDecision::Allow);
    assert_eq!(prompt.why, "worktree-only");
}

#[test]
fn the_prompted_role_cannot_advise_itself() {
    let (scratch, env) = scratch();
    studio_at_prompt(&scratch, true);
    let err = refused(
        &env,
        "ask --prompt actor-t1-c1 --advise deny --why self-review --as actor-t1-c1",
    );
    assert!(
        err.contains("cannot advise its own permission prompt"),
        "{err}"
    );
}
