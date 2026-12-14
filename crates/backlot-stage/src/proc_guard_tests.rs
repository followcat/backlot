//! Hole 3 tests: `BACKLOT_TERMINAL` stamping in launcher envs and CLI
//! ancestor-process-tree gating even when `BACKLOT_ROLE` is unset.

use std::collections::BTreeMap;

use backlot_model::event::ActorIdentity;

use crate::act::role_env;
use crate::args::Common;
use crate::cli::Env;
use crate::hlife::hrole_env;
use crate::proc_guard::{CliVerb, check_cli_gate_with};
use crate::reconcile::{RoleKind, Start};

fn dummy_start(role: &str) -> Start {
    Start {
        role: role.into(),
        kind: RoleKind::Actor,
        task: Some("t1".into()),
        terminal: "bl-acme-shop-t1".into(),
        actor: ActorIdentity {
            runner: "fake".into(),
            runner_version: None,
            model: "m".into(),
            effort: None,
            permission_profile: "standard".into(),
        },
        repo: "/home/user/acme-shop".into(),
        members: Vec::new(),
        no_git: false,
        resume: None,
    }
}

#[test]
fn role_env_and_hrole_env_stamp_backlot_terminal() {
    let adapter = BTreeMap::from([("HOME".into(), "/home/user".into())]);
    let r_env = role_env(
        "acme-shop",
        &dummy_start("actor-t1-c1"),
        "/state",
        "/exe",
        "/usr/bin",
        adapter,
        BTreeMap::new(),
    );
    assert_eq!(r_env["BACKLOT_ROLE"], "actor-t1-c1");
    assert_eq!(r_env["BACKLOT_TERMINAL"], "bl-acme-shop-actor-t1-c1");
    let actor_parts: Vec<&str> = r_env["PATH"].split(':').collect();
    assert_eq!(
        actor_parts[0],
        "/state/studios/acme-shop/roles/actor-t1-c1/bin"
    );
    let cargo_at = actor_parts
        .iter()
        .position(|p| *p == "/home/user/.cargo/bin")
        .unwrap();
    let usr_at = actor_parts.iter().position(|p| *p == "/usr/bin").unwrap();
    assert!(cargo_at < usr_at, "{actor_parts:?}");

    let mut fixed = dummy_start("director");
    fixed.kind = RoleKind::Director;
    fixed.task = None;
    let fixed_env = role_env(
        "acme-shop",
        &fixed,
        "/state",
        "/exe",
        "/usr/bin",
        BTreeMap::from([("HOME".into(), "/home/user".into())]),
        BTreeMap::new(),
    );
    assert!(
        !fixed_env["PATH"]
            .split(':')
            .any(|p| p.ends_with("/.cargo/bin"))
    );

    let h_env = hrole_env(
        BTreeMap::new(),
        BTreeMap::new(),
        "/state",
        "/exe",
        "/usr/bin",
    );
    assert_eq!(h_env["BACKLOT_ROLE"], "hollywood");
    assert_eq!(h_env["BACKLOT_TERMINAL"], "bl-hollywood");
}

#[test]
fn cli_ancestor_tree_blocks_unsetting_backlot_role_and_bad_approvals() {
    let reader = |pid: u32| -> Option<(u32, Vec<(String, String)>)> {
        match pid {
            300 => Some((200, vec![])), // simulated `env -u BACKLOT_ROLE` child
            200 => Some((
                100,
                vec![
                    ("BACKLOT_STUDIO".into(), "acme-shop".into()),
                    ("BACKLOT_ROLE".into(), "actor-t1-c1".into()),
                    ("BACKLOT_TERMINAL".into(), "bl-acme-shop-actor-t1-c1".into()),
                ],
            )),
            400 => Some((
                100,
                vec![
                    ("BACKLOT_STUDIO".into(), "acme-shop".into()),
                    ("BACKLOT_ROLE".into(), "director".into()),
                    ("BACKLOT_TERMINAL".into(), "bl-acme-shop-director".into()),
                ],
            )),
            600 => Some((
                100,
                vec![
                    ("BACKLOT_STUDIO".into(), "acme-shop".into()),
                    ("BACKLOT_ROLE".into(), "producer".into()),
                    ("BACKLOT_TERMINAL".into(), "bl-acme-shop-producer".into()),
                ],
            )),
            500 => Some((
                100,
                vec![("BACKLOT_TERMINAL".into(), "bl-hollywood".into())],
            )),
            100 => Some((1, vec![("HOME".into(), "/home/user".into())])),
            _ => None,
        }
    };

    let clean_env = Env::default(); // BACKLOT_ROLE intentionally unset
    let common = Common::default();

    // Actor ancestor blocks `card apply|cancel`, `perms revoke`, and `approve` even when BACKLOT_ROLE is unset.
    assert!(check_cli_gate_with(CliVerb::CardMutate, &common, &clean_env, &reader, 300).is_err());
    assert!(check_cli_gate_with(CliVerb::PermsRevoke, &common, &clean_env, &reader, 300).is_err());
    assert!(
        check_cli_gate_with(
            CliVerb::Approve {
                person: "actor-t1-c1"
            },
            &common,
            &clean_env,
            &reader,
            300
        )
        .is_err()
    );

    // Spoofing BACKLOT_ROLE=director from an actor ancestor is refused.
    let mut spoof_env = Env::default();
    spoof_env
        .vars
        .insert("BACKLOT_ROLE".into(), "director".into());
    assert!(
        check_cli_gate_with(
            CliVerb::Approve {
                person: "actor-t1-c1"
            },
            &common,
            &spoof_env,
            &reader,
            300
        )
        .is_err()
    );

    // Director ancestor: answering a prompt is the user's alone, so
    // every director shape refuses — unset BACKLOT_ROLE, `--as user`,
    // a matching role env, and the old successful actor approval.
    let approve = || CliVerb::Approve {
        person: "actor-t1-c1",
    };
    assert!(check_cli_gate_with(approve(), &common, &clean_env, &reader, 400).is_err());
    let mut dir_env = Env::default();
    dir_env
        .vars
        .insert("BACKLOT_ROLE".into(), "director".into());
    let bad_as = Common {
        role: Some("user".into()),
        ..Common::default()
    };
    assert!(check_cli_gate_with(approve(), &bad_as, &dir_env, &reader, 400).is_err());
    assert!(
        check_cli_gate_with(
            CliVerb::Approve { person: "director" },
            &common,
            &dir_env,
            &reader,
            400
        )
        .is_err()
    );
    // Fail-before: this matching director approval used to succeed.
    let err = check_cli_gate_with(approve(), &common, &dir_env, &reader, 400).unwrap_err();
    assert_eq!(
        err.message(),
        "answering the permission prompt on 'actor-t1-c1' is the user's alone — \
         BACKLOT_ROLE is set"
    );

    // A producer terminal is not a person either: refused.
    let mut prod_env = Env::default();
    prod_env
        .vars
        .insert("BACKLOT_ROLE".into(), "producer".into());
    let err = check_cli_gate_with(approve(), &common, &prod_env, &reader, 600).unwrap_err();
    assert!(err.message().contains("the user's alone"), "{err:?}");
    // `--as producer` from a person shell is refused by the same gate.
    let as_producer = Common {
        role: Some("producer".into()),
        ..Common::default()
    };
    assert!(check_cli_gate_with(approve(), &as_producer, &clean_env, &reader, 100).is_err());

    // Hollywood terminal-only ancestor blocks card mutate, perms revoke, and approve.
    assert!(check_cli_gate_with(CliVerb::CardMutate, &common, &clean_env, &reader, 500).is_err());
    assert!(
        check_cli_gate_with(
            CliVerb::Approve {
                person: "hollywood"
            },
            &common,
            &clean_env,
            &reader,
            500
        )
        .is_err()
    );

    // Outside any role ancestor (ppid 100), card apply, perms revoke, and
    // the person's own approval succeed.
    assert!(check_cli_gate_with(CliVerb::CardMutate, &common, &clean_env, &reader, 100).is_ok());
    assert!(check_cli_gate_with(CliVerb::PermsRevoke, &common, &clean_env, &reader, 100).is_ok());
    assert!(check_cli_gate_with(approve(), &common, &clean_env, &reader, 100).is_ok());
    let as_user = Common {
        role: Some("user".into()),
        ..Common::default()
    };
    assert!(check_cli_gate_with(approve(), &as_user, &clean_env, &reader, 100).is_ok());
}

#[test]
fn server_control_is_refused_from_a_role_terminal_and_allowed_for_the_person() {
    let reader = |pid: u32| -> Option<(u32, Vec<(String, String)>)> {
        match pid {
            300 => Some((200, vec![])), // simulated `env -u BACKLOT_ROLE` child
            200 => Some((
                100,
                vec![
                    ("BACKLOT_STUDIO".into(), "acme-shop".into()),
                    ("BACKLOT_ROLE".into(), "producer".into()),
                    ("BACKLOT_TERMINAL".into(), "bl-acme-shop-producer".into()),
                ],
            )),
            100 => Some((1, vec![("HOME".into(), "/home/user".into())])),
            _ => None,
        }
    };
    let clean_env = Env::default();
    let common = Common::default();

    // A role ancestor blocks `backlot server …` even with BACKLOT_ROLE unset.
    let err =
        check_cli_gate_with(CliVerb::ServerControl, &common, &clean_env, &reader, 300).unwrap_err();
    assert!(err.message().contains("role terminal ancestor"), "{err:?}");

    // BACKLOT_ROLE alone is enough.
    let mut role_env = Env::default();
    role_env
        .vars
        .insert("BACKLOT_ROLE".into(), "producer".into());
    let err =
        check_cli_gate_with(CliVerb::ServerControl, &common, &role_env, &reader, 100).unwrap_err();
    assert!(err.message().contains("BACKLOT_ROLE is set"), "{err:?}");

    // The person's own shell (no role env, no role ancestry) is unaffected.
    assert!(check_cli_gate_with(CliVerb::ServerControl, &common, &clean_env, &reader, 100).is_ok());

    // Hollywood control (switch / setup) is blocked under a role ancestor or BACKLOT_ROLE.
    let err = check_cli_gate_with(CliVerb::HollywoodControl, &common, &clean_env, &reader, 300)
        .unwrap_err();
    assert!(err.message().contains("role terminal ancestor"), "{err:?}");
    let err = check_cli_gate_with(CliVerb::HollywoodControl, &common, &role_env, &reader, 100)
        .unwrap_err();
    assert!(err.message().contains("BACKLOT_ROLE is set"), "{err:?}");
    assert!(
        check_cli_gate_with(CliVerb::HollywoodControl, &common, &clean_env, &reader, 100).is_ok()
    );
    assert!(
        crate::proc_guard::check_segment_self_approval(
            &[
                "backlot".into(),
                "hollywood".into(),
                "switch".into(),
                "--runner".into(),
                "fake".into(),
                "--model".into(),
                "m".into(),
            ],
            Some("hollywood"),
        )
        .is_some()
    );
    assert!(
        crate::proc_guard::check_segment_self_approval(
            &["backlot".into(), "hollywood".into(), "setup".into()],
            Some("hollywood"),
        )
        .is_some()
    );
}

#[test]
fn design_sign_is_refused_from_role_terminal_and_allowed_for_user() {
    let reader = |pid: u32| -> Option<(u32, Vec<(String, String)>)> {
        match pid {
            // `env -u BACKLOT_ROLE` child under a producer role terminal
            300 => Some((200, vec![])),
            200 => Some((
                100,
                vec![
                    ("BACKLOT_STUDIO".into(), "acme-shop".into()),
                    ("BACKLOT_ROLE".into(), "producer".into()),
                    ("BACKLOT_TERMINAL".into(), "bl-acme-shop-producer".into()),
                ],
            )),
            // `env -u BACKLOT_ROLE` child under an actor role terminal
            301 => Some((201, vec![])),
            201 => Some((
                100,
                vec![
                    ("BACKLOT_STUDIO".into(), "acme-shop".into()),
                    ("BACKLOT_TERMINAL".into(), "bl-acme-shop-actor-t1-c1".into()),
                ],
            )),
            100 => Some((1, vec![("HOME".into(), "/home/user".into())])),
            _ => None,
        }
    };
    let clean_env = Env::default();
    let common = Common::default();

    for child_pid in [300, 301] {
        let err = check_cli_gate_with(CliVerb::DesignSign, &common, &clean_env, &reader, child_pid)
            .unwrap_err();
        assert!(err.message().contains("role terminal ancestor"), "{err:?}");
    }

    for r in ["producer", "writer", "director", "actor", "hollywood"] {
        let mut role_env = Env::default();
        role_env.vars.insert("BACKLOT_ROLE".into(), r.into());
        let err =
            check_cli_gate_with(CliVerb::DesignSign, &common, &role_env, &reader, 100).unwrap_err();
        assert!(err.message().contains("BACKLOT_ROLE is set"), "{err:?}");
    }

    let as_producer = Common {
        role: Some("producer".into()),
        ..Default::default()
    };
    let err = check_cli_gate_with(CliVerb::DesignSign, &as_producer, &clean_env, &reader, 100)
        .unwrap_err();
    assert!(err.message().contains("user"), "{err:?}");

    assert!(check_cli_gate_with(CliVerb::DesignSign, &common, &clean_env, &reader, 100).is_ok());

    let as_user = Common {
        role: Some("user".into()),
        ..Default::default()
    };
    assert!(check_cli_gate_with(CliVerb::DesignSign, &as_user, &clean_env, &reader, 100).is_ok());

    assert!(
        crate::proc_guard::check_segment_self_approval(
            &["backlot".into(), "design".into(), "sign".into()],
            Some("producer"),
        )
        .is_some()
    );
    assert!(
        crate::proc_guard::check_segment_self_approval(
            &[
                "backlot".into(),
                "design".into(),
                "sign".into(),
                "--as".into(),
                "user".into(),
                "--skip".into(),
                "--reason".into(),
                "none".into(),
            ],
            Some("writer"),
        )
        .is_some()
    );
    assert!(
        crate::proc_guard::check_segment_self_approval(
            &["backlot".into(), "design".into(), "show".into()],
            Some("producer"),
        )
        .is_none()
    );
    // H-08: leading redirections, brace grouping, wrapper noise, and env -i stay blocked.
    for seg in [
        vec!["{", "backlot", "card", "apply", "c1"],
        vec!["<", "/dev/null", "backlot", "card", "apply", "c1"],
        vec!["<", "/dev/null", "env", "-i", "backlot", "card", "apply", "c1"],
        vec!["time", "-p", "{", "backlot", "approve", "--person", "actor-t1-c1", "--decision", "allow"],
    ] {
        let owned: Vec<String> = seg.into_iter().map(String::from).collect();
        assert!(
            crate::proc_guard::check_segment_self_approval(&owned, Some("actor-t1-c1")).is_some(),
            "H-08 must block {owned:?}"
        );
    }
}
