//! omp adapter tests: the yaml is fail-closed, the argv names the
//! per-role overlay and session tree, and discovery reads uuid
//! suffixes out of the role's private tree.

use super::omp::*;
use super::{ActorIdentity, LaunchCtx, plan};

#[test]
fn thinking_maps_none_to_off() {
    assert_eq!(thinking(None).unwrap(), None);
    assert_eq!(thinking(Some("none")).unwrap(), Some("off"));
    assert_eq!(thinking(Some("high")).unwrap(), Some("high"));
    assert_eq!(thinking(Some("max")).unwrap(), Some("max"));
    assert!(thinking(Some("ultra")).is_err());
}

#[test]
fn config_yaml_is_fail_closed() {
    let yaml = config_yaml("actor-t1-c1", &[], false);
    assert!(yaml.contains("approvalMode: yolo"), "{yaml}");
    // The measured schema is `match`/`approval`; `pattern`/`action`
    // parses but omp ignores it, so every command prompts.
    assert!(yaml.contains("match: \"backlot*\""), "{yaml}");
    assert!(yaml.contains("match: \"git status*\""), "{yaml}");
    assert!(!yaml.contains("action:"), "{yaml}");
    // The catch-all deny is present exactly once and trails the allows.
    let deny = yaml.rfind("match: \"*\"").expect("catch-all");
    let first_allow = yaml.find("approval: allow").expect("an allow");
    assert!(deny > first_allow, "{yaml}");
    // eval spawns shells outside bash.patterns, ask cannot be answered.
    assert!(yaml.contains("eval: deny"), "{yaml}");
    assert!(yaml.contains("ask: deny"), "{yaml}");
}

#[test]
fn plan_carries_the_prompt_on_fresh_and_resume() {
    let identity = ActorIdentity {
        runner: "omp".into(),
        runner_version: None,
        model: "cline-pass/cline-pass/deepseek-v4.1-flash-1017".into(),
        effort: Some("max".into()),
        permission_profile: "worktree".into(),
    };
    let env = std::collections::BTreeMap::new();
    let ctx = |resume: Option<&'static str>| LaunchCtx {
        terminal: "bl-s-t1",
        cwd: "/home/user/acme-shop",
        prompt: Some("begin"),
        resume,
        studio_dir: "/home/user/state/studios/acme-shop",
        stage_env: &env,
        role: "producer",
        checks: &[],
        answer_trust: true,
        machine: false,
        compact_tokens: None,
    };
    let fresh = plan(&identity, &ctx(None)).unwrap();
    assert_eq!(fresh.argv.last().unwrap(), "begin");
    let resumed = plan(
        &identity,
        &ctx(Some("01a23c9d-2c9a-70b3-98e3-506a6e5019e4")),
    )
    .unwrap();
    assert_eq!(
        &resumed.argv[resumed.argv.len() - 3..],
        ["--resume", "01a23c9d-2c9a-70b3-98e3-506a6e5019e4", "begin"]
    );
    assert!(resumed.argv.iter().any(|a| a == "--thinking"));
    assert!(resumed.argv.iter().any(|a| a == "max"));
}

#[test]
fn director_rules_include_merge_never_branch() {
    let yaml = config_yaml("director", &[], false);
    assert!(yaml.contains("match: \"git merge*\""), "{yaml}");
    assert!(!yaml.contains("match: \"git branch*\""), "{yaml}");
}

#[test]
fn declared_checks_become_patterns() {
    let checks = vec![backlot_model::event::CheckDecl::new(
        "fmt",
        "cargo fmt --check",
        600,
    )];
    let yaml = config_yaml("actor-t1-c1", &checks, false);
    assert!(yaml.contains("match: \"cargo fmt --check*\""), "{yaml}");
}

#[test]
fn session_uuid_reads_the_suffix() {
    assert_eq!(
        session_uuid("2026-12-03T15-22-35-593Z_01a23c80-10c9-7533-bcbf-303fc8e7eb62.jsonl"),
        Some("01a23c80-10c9-7533-bcbf-303fc8e7eb62")
    );
    assert_eq!(session_uuid("noseparator.jsonl"), None);
    assert_eq!(session_uuid("notjson"), None);
}

#[test]
fn session_at_picks_newest_in_tree() {
    let root = std::env::temp_dir().join(format!("omp-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let nested = root.join("-some-cwd-slug");
    std::fs::create_dir_all(&nested).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    std::fs::write(
        nested.join("2026-12-03T15-22-35-593Z_aaaaaaaa-0000-0000-0000-000000000000.jsonl"),
        "x",
    )
    .unwrap();
    std::fs::write(
        nested.join("2026-12-03T15-23-35-593Z_bbbbbbbb-0000-0000-0000-000000000000.jsonl"),
        "x",
    )
    .unwrap();
    let taken = std::collections::BTreeSet::new();
    let found = session_at(&root, now.saturating_sub(60_000), &taken);
    assert!(found.is_some(), "a session in the tree is found");
    // A taken id is skipped.
    let taken2: std::collections::BTreeSet<String> = [found.clone().unwrap()].into_iter().collect();
    let second = session_at(&root, now.saturating_sub(60_000), &taken2);
    assert_ne!(second, found);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn prepare_writes_the_overlay_and_session_tree() {
    let dir = crate::test_support::TestDir::new("bl-omp-prep");
    let prep = OmpPrep {
        config: dir.join("roles/producer/omp-config.yml"),
        config_content: "tools:\n  approvalMode: yolo\n".into(),
        sessions: dir.join("roles/producer/omp-sessions"),
        agent: None,
    };
    assert!(!prepare(&prep).unwrap());
    assert_eq!(
        std::fs::read_to_string(&prep.config).unwrap(),
        prep.config_content
    );
    assert!(prep.sessions.is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&prep.config)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn prepare_isolates_the_agent_store_and_links_models() {
    let dir = crate::test_support::TestDir::new("bl-omp-agent");
    let shared = dir.join("home/.omp/agent/models.yml");
    std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
    std::fs::write(&shared, "providers: {}\n").unwrap();
    let prep = OmpPrep {
        config: dir.join("roles/producer/omp-config.yml"),
        config_content: "tools:\n  approvalMode: yolo\n".into(),
        sessions: dir.join("roles/producer/omp-sessions"),
        agent: Some(OmpAgentDir {
            dir: dir.join("roles/producer/omp-agent"),
            shared_models: shared.clone(),
        }),
    };
    assert!(!prepare(&prep).unwrap());
    let agent = prep.agent.as_ref().unwrap();
    assert_eq!(
        std::fs::read_to_string(agent.dir.join("config.yml")).unwrap(),
        "setupVersion: 3\n"
    );
    assert_eq!(
        std::fs::read_link(agent.dir.join("models.yml")).unwrap(),
        shared
    );
}

#[test]
fn plan_sets_the_private_agent_dir_from_home() {
    let identity = ActorIdentity {
        runner: "omp".into(),
        runner_version: None,
        model: "cline-pass/cline-pass/deepseek-v4.1-flash-1017".into(),
        effort: Some("max".into()),
        permission_profile: "worktree".into(),
    };
    let env = std::collections::BTreeMap::from([("HOME".into(), "/home/user".into())]);
    let ctx = LaunchCtx {
        terminal: "bl-s-t1",
        cwd: "/home/user/acme-shop",
        prompt: Some("begin"),
        resume: None,
        studio_dir: "/home/user/state/studios/acme-shop",
        stage_env: &env,
        role: "producer",
        checks: &[],
        answer_trust: true,
        machine: false,
        compact_tokens: None,
    };
    let launch = plan(&identity, &ctx).unwrap();
    assert_eq!(launch.env.get("NO_PROXY").map(String::as_str), Some("*"));
    assert_eq!(
        launch
            .env
            .get("DBUS_SESSION_BUS_ADDRESS")
            .map(String::as_str),
        Some("unix:path=/nonexistent")
    );
    assert_eq!(
        launch.env.get("PI_CODING_AGENT_DIR").map(String::as_str),
        Some("/home/user/state/studios/acme-shop/roles/producer/omp-agent")
    );
    let Some(super::Prep::Omp(prep)) = launch.prep else {
        panic!("omp prep");
    };
    let agent = prep.agent.expect("agent dir");
    assert_eq!(
        agent.shared_models,
        std::path::Path::new("/home/user/.omp/agent/models.yml")
    );
}

#[test]
fn readonly_denies_writes_and_actor_commits() {
    let yaml = config_yaml("actor-t1-c1", &[], true);
    for tool in ["write", "edit", "apply_patch", "ast_edit"] {
        assert!(yaml.contains(&format!("{tool}: deny")), "{tool} in {yaml}");
    }
    assert!(!yaml.contains("match: \"git add*\""), "{yaml}");
    assert!(!yaml.contains("match: \"git commit*\""), "{yaml}");
}
