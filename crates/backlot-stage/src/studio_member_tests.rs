//! End-to-end `studio member add` coverage: parsing, routing, validation,
//! materialization, rollback shape, ledger reduction and person-only gates.

use std::fs;
use std::path::Path;

use backlot_model::event::EventKind;

use crate::cli_testkit::*;
use crate::store;
use crate::studio_cast_tests::REAL_CAST;

fn repo(scratch: &Scratch, name: &str) -> String {
    repo_at(&scratch.files, name)
}

fn repo_at(root: &Path, name: &str) -> String {
    let p = root.join(name);
    fs::create_dir_all(&p).unwrap();
    git(&p, &["init", "-b", "main"]);
    fs::write(p.join("f"), "base\n").unwrap();
    git(&p, &["add", "."]);
    git(&p, &["commit", "-m", "base"]);
    p.to_string_lossy().into_owned()
}

fn workspace(scratch: &Scratch, env: &crate::cli::Env) -> String {
    let cast = fixture(
        scratch,
        "cast.toml",
        &format!("design_gate = \"off\"\n{REAL_CAST}"),
    );
    let a = repo(scratch, "alpha");
    ok(
        env,
        &format!("studio new --title Shop --member {a} --cast {cast}"),
    );
    a
}

fn sdir(scratch: &Scratch) -> std::path::PathBuf {
    store::studio_dir(&scratch.dir, "acme-shop")
}

#[test]
fn member_add_materializes_records_and_surfaces_one_member() {
    let (scratch, env) = scratch();
    workspace(&scratch, &env);
    let outside = crate::test_support::TestDir::new("backlot-member-src");
    let beta = repo_at(&outside, "beta");
    git(
        Path::new(&beta),
        &["remote", "add", "origin", "git@example.test:org/beta.git"],
    );
    let before = fs::read(sdir(&scratch).join("workspace.json")).unwrap();
    let out = ok(
        &env,
        &format!("studio member add --member {beta} --reason grow"),
    );
    assert!(out.contains("studio.member_added beta"), "{out}");
    let dir = sdir(&scratch);
    assert!(dir.join("workspace/beta/.git").is_file());
    assert!(dir.join("work/integration/beta").is_dir());
    assert_eq!(
        git(
            &dir.join("work/integration/beta"),
            &["branch", "--show-current"]
        ),
        "backlot/acme-shop/integration"
    );
    assert!(
        fs::read(dir.join("workspace.json"))
            .unwrap()
            .starts_with(b"{\n")
    );
    assert_ne!(fs::read(dir.join("workspace.json")).unwrap(), before);
    let state = store::load_state(&dir).unwrap();
    let cfg = state.studio.unwrap();
    assert_eq!(
        cfg.members.len(),
        2,
        "members {:?} additions {:?}",
        cfg.members,
        state.member_additions
    );
    assert!(cfg.members.iter().any(|p| p.ends_with("workspace/beta")));
    let events = store::load_events(&dir).unwrap().0;
    let Some(EventKind::StudioMemberAdded {
        name,
        path,
        push_remotes,
        ..
    }) = events.last().map(|e| &e.kind)
    else {
        panic!("last event {:?}", events.last())
    };
    assert_eq!(name, "beta");
    assert!(path.ends_with("workspace/beta"));
    assert!(
        push_remotes
            .iter()
            .all(|r| r.repo.as_deref() == Some(path.as_str()))
    );
    assert!(ok(&env, "status --full").contains("members alpha, beta"));
    let state = store::load_state(&dir).unwrap();
    let member_notices: Vec<_> = crate::notices::owed(&state, &dir)
        .into_iter()
        .filter(|n| n.label == "member")
        .collect();
    assert_eq!(
        member_notices
            .iter()
            .map(|n| n.to.as_str())
            .collect::<Vec<_>>(),
        ["producer", "director"]
    );
    assert!(
        member_notices
            .iter()
            .all(|n| n.source_seq == events.last().unwrap().seq)
    );
    assert!(member_notices[0].body.contains("grow"));
    let mut live_state = state.clone();
    live_state.roles.insert(
        "writer".into(),
        backlot_model::state::RoleState {
            live: true,
            ..Default::default()
        },
    );
    backlot_model::state::apply(
        &mut live_state,
        &backlot_model::testkit::ev(
            90,
            "director",
            backlot_model::testkit::task_created("t1", "feature", 1),
        ),
    );
    live_state.roles.insert(
        "actor-t1-c1".into(),
        backlot_model::state::RoleState {
            live: true,
            ..Default::default()
        },
    );
    let targets: Vec<_> = crate::notices::owed(&live_state, &dir)
        .into_iter()
        .filter(|n| n.label == "member")
        .map(|n| n.to)
        .collect();
    assert!(targets.contains(&"writer".into()));
    assert!(targets.contains(&"actor-t1-c1".into()));
    live_state.roles.get_mut("writer").unwrap().live = false;
    live_state.roles.get_mut("writer").unwrap().closed = true;
    let targets: Vec<_> = crate::notices::owed(&live_state, &dir)
        .into_iter()
        .filter(|n| n.label == "member")
        .map(|n| n.to)
        .collect();
    assert!(!targets.contains(&"writer".into()));

    let cast_file = fixture(
        &scratch,
        "cast-change.toml",
        &format!(
            "{REAL_CAST}\n[[candidates]]\nname = \"actor-c\"\nrunner = \"fake\"\nmodel = \"m\"\neffort = \"high\"\npermission_profile = \"worktree\"\n"
        ),
    );
    ok(&env, &format!("studio cast set --file {cast_file}"));
    let state = store::load_state(&dir).unwrap();
    let cfg = state.studio.unwrap();
    assert!(cfg.members.iter().any(|p| p.ends_with("workspace/beta")));
    assert!(cfg.push.remotes.iter().any(|r| {
        r.repo
            .as_deref()
            .is_some_and(|p| p.ends_with("workspace/beta"))
            && r.url == "git@example.test:org/beta.git"
    }));
}

#[test]
fn new_repo_and_dry_run_have_the_right_write_shapes() {
    let (scratch, env) = scratch();
    workspace(&scratch, &env);
    let dir = sdir(&scratch);
    let events_before = fs::read_to_string(dir.join("events.jsonl")).unwrap();
    let out = ok(
        &env,
        "studio member add --new-repo gamma --reason grow --dry-run --json",
    );
    assert!(out.contains("\"dry_run\": true"), "{out}");
    assert!(out.contains("gamma"), "{out}");
    assert!(!dir.join("workspace/gamma").exists());
    assert_eq!(
        fs::read_to_string(dir.join("events.jsonl")).unwrap(),
        events_before
    );
    let out = ok(&env, "studio member add --new-repo gamma --reason grow");
    assert!(out.contains("studio.member_added gamma"), "{out}");
    assert_eq!(
        git(&dir.join("workspace/gamma"), &["branch", "--show-current"]),
        "main"
    );
    assert!(dir.join("work/integration/gamma").is_dir());
}

#[test]
fn refusal_cases_are_person_facing() {
    let (scratch, env) = scratch();
    let cast = fixture(&scratch, "cast.toml", REAL_CAST);
    ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme --cast {cast}"),
    );
    let beta = repo(&scratch, "beta");
    let msg = refused(
        &env,
        &format!("studio member add --member {beta} --reason grow"),
    );
    assert!(msg.contains("finish it first"), "{msg}");
    assert!(usage(&env, "studio member add --reason grow").contains("exactly one"));
    assert!(
        usage(&env, &format!("studio member add --member {beta}")).contains("missing --reason")
    );
}

#[test]
fn duplicates_state_dir_non_git_and_branch_conflicts_write_nothing() {
    let (scratch, env) = scratch();
    let alpha = workspace(&scratch, &env);
    let before = fs::read(sdir(&scratch).join("workspace.json")).unwrap();
    let msg = refused(
        &env,
        &format!("studio member add --member {alpha} --reason again"),
    );
    assert!(msg.contains("duplicate"), "{msg}");
    let outside = crate::test_support::TestDir::new("backlot-member-src");
    let shared = outside.join("shared-alpha");
    git(
        Path::new(&alpha),
        &["worktree", "add", "--detach", shared.to_str().unwrap()],
    );
    let msg = refused(
        &env,
        &format!(
            "studio member add --member beta2={} --reason again",
            shared.display()
        ),
    );
    assert!(msg.contains("shares a git repository"), "{msg}");
    let plain = outside.join("plain");
    fs::create_dir_all(&plain).unwrap();
    let msg = refused(
        &env,
        &format!(
            "studio member add --member {} --reason grow",
            plain.display()
        ),
    );
    assert!(msg.contains("not a git repository"), "{msg}");
    let inside = scratch.files.join("inside");
    fs::create_dir_all(&inside).unwrap();
    git(&inside, &["init", "-b", "main"]);
    let msg = refused(
        &env,
        &format!(
            "studio member add --member {} --reason grow",
            inside.display()
        ),
    );
    assert!(msg.contains("inside the backlot state directory"), "{msg}");
    // A pre-existing integration branch makes the materialization itself fail;
    // the workspace member and manifest are rolled back.
    let beta = repo_at(&outside, "beta");
    git(
        Path::new(&beta),
        &["branch", "backlot/acme-shop/integration"],
    );
    let msg = refused(
        &env,
        &format!("studio member add --member {beta} --reason grow"),
    );
    assert!(msg.contains("already has branch"), "{msg}");
    let dir = sdir(&scratch);
    assert!(!dir.join("workspace/beta").exists());
    assert!(!dir.join("work/integration/beta").exists());
    assert_eq!(fs::read(dir.join("workspace.json")).unwrap(), before);
}

#[test]
fn a_directory_bound_workspace_gets_a_manifest_and_materialized_member() {
    let (scratch, env) = scratch();
    let outside = crate::test_support::TestDir::new("backlot-member-src");
    let mono = outside.join("mono");
    fs::create_dir_all(&mono).unwrap();
    repo_at(&mono, "alpha");
    let cast = fixture(&scratch, "cast.toml", REAL_CAST);
    ok(
        &env,
        &format!(
            "studio new --title Shop --repo {} --cast {cast}",
            mono.display()
        ),
    );
    let beta = repo_at(&outside, "beta");
    ok(
        &env,
        &format!("studio member add --member {beta} --reason grow"),
    );
    let dir = sdir(&scratch);
    assert!(dir.join("workspace.json").is_file());
    assert!(dir.join("workspace/beta/.git").is_file());
    let state = store::load_state(&dir).unwrap();
    assert_eq!(state.studio.unwrap().members.len(), 2);
}

#[test]
fn a_mid_apply_failure_rolls_back_only_the_added_member() {
    let (scratch, env) = scratch();
    workspace(&scratch, &env);
    let outside = crate::test_support::TestDir::new("backlot-member-src");
    let beta = repo_at(&outside, "beta");
    let dir = sdir(&scratch);
    let manifest = dir.join("workspace.json");
    let before = fs::read(&manifest).unwrap();
    fs::write(&manifest, b"not json\n").unwrap();
    let msg = refused(
        &env,
        &format!("studio member add --member {beta} --reason grow"),
    );
    assert!(msg.contains("corrupt"), "{msg}");
    assert!(!dir.join("workspace/beta").exists());
    assert!(!dir.join("work/integration/beta").exists());
    assert_eq!(fs::read(&manifest).unwrap(), b"not json\n");
    fs::write(&manifest, before).unwrap();
}

#[test]
fn no_git_finished_and_machine_studios_are_refused() {
    // no-git
    let (scratch, env) = scratch();
    let outside = crate::test_support::TestDir::new("backlot-member-src");
    let plain = outside.join("plain");
    fs::create_dir_all(&plain).unwrap();
    let cast = fixture(&scratch, "cast.toml", REAL_CAST);
    ok(
        &env,
        &format!(
            "studio new --title Shop --repo {} --no-git --cast {cast}",
            plain.display()
        ),
    );
    let beta = repo_at(&outside, "beta");
    let msg = refused(
        &env,
        &format!("studio member add --member {beta} --reason grow"),
    );
    assert!(msg.contains("no-git"), "{msg}");

    // A finished workspace grows only while it is calm: a live role
    // refuses, and with none the member is added.
    let (scratch, env) = crate::cli_testkit::scratch();
    workspace(&scratch, &env);
    ok(&env, "studio finish --force --as user");
    let outside = crate::test_support::TestDir::new("backlot-member-src");
    let beta = repo_at(&outside, "beta");
    let dir = sdir(&scratch);
    let live = EventKind::RoleStarted {
        role: "director".into(),
        terminal: None,
        actor: None,
        session_id: None,
        reason: None,
        prompt_hash: None,
        prompt_bytes: None,
        compact_tokens: None,
    };
    crate::store::append(&dir, move |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: backlot_model::NewEvent::new(backlot_model::EventBy::role("user"), live),
            files: Vec::new(),
        })
    })
    .unwrap();
    let msg = refused(
        &env,
        &format!("studio member add --member {beta} --reason grow"),
    );
    assert!(msg.contains("no role live, held or restarting"), "{msg}");
    let (scratch, env) = crate::cli_testkit::scratch();
    workspace(&scratch, &env);
    ok(&env, "studio finish --force --as user");
    let out = ok(
        &env,
        &format!("studio member add --member {beta} --reason grow"),
    );
    assert!(out.contains("studio.member_added beta"), "{out}");
    assert!(sdir(&scratch).join("workspace/beta").is_dir());

    // A machine workspace cannot be made through the parser, so seed the
    // ledger shape directly: the command must still refuse it.
    let (scratch, env) = crate::cli_testkit::scratch();
    let outside = crate::test_support::TestDir::new("backlot-member-src");
    let beta = repo_at(&outside, "beta");
    let mut created = backlot_model::testkit::studio_kind();
    if let EventKind::StudioCreated {
        members,
        machine,
        repo,
        ..
    } = &mut created
    {
        *repo = "/home/user/workspace".into();
        *members = vec!["/home/user/workspace/alpha".into()];
        *machine = Some("host-b".into());
    }
    let dir = sdir(&scratch);
    fs::create_dir_all(&dir).unwrap();
    crate::store::append(&dir, move |_, _| {
        Ok::<_, std::convert::Infallible>(crate::store::Pending {
            event: backlot_model::NewEvent::new(backlot_model::EventBy::role("user"), created),
            files: Vec::new(),
        })
    })
    .unwrap();
    let msg = refused(
        &env,
        &format!("studio member add --member {beta} --reason grow"),
    );
    assert!(msg.contains("--machine"), "{msg}");
}

#[test]
fn checks_are_refused_on_workspace_cast_changes() {
    let (scratch, env) = scratch();
    workspace(&scratch, &env);
    let with_check = fixture(
        &scratch,
        "cast-check.toml",
        &format!("{REAL_CAST}\n[[checks]]\nname = \"unit\"\nrun = \"cargo test\"\n"),
    );
    let msg = refused(&env, &format!("studio cast set --file {with_check}"));
    assert!(
        msg.contains("[[checks]] need a single git repository"),
        "{msg}"
    );
    let msg = refused(&env, "studio check add --name unit --run cargo-test");
    assert!(
        msg.contains("[[checks]] need a single git repository"),
        "{msg}"
    );
}

#[test]
fn proc_guard_and_runner_hook_refuse_member_add() {
    use crate::proc_guard::{CliVerb, check_cli_gate_with};
    let root = crate::test_support::TestDir::new("backlot-member-guard");
    let _ = root;
    let common = crate::args::Common::default();
    let env = crate::cli::Env {
        vars: [("BACKLOT_ROLE".into(), "producer".into())]
            .into_iter()
            .collect(),
    };
    let reader = |_| None;
    assert!(check_cli_gate_with(CliVerb::StudioMember, &common, &env, &reader, 100).is_err());
    assert!(
        crate::proc_guard::check_segment_self_approval(
            &[
                "backlot".into(),
                "studio".into(),
                "member".into(),
                "add".into(),
                "--member".into(),
                "x".into(),
                "--reason".into(),
                "r".into()
            ],
            Some("producer")
        )
        .is_some()
    );
    assert!(crate::skill::SKILL.contains("backlot studio member add"));
    let hook_root = crate::test_support::TestDir::new("backlot-member-cline");
    let script = crate::runners::cline_hook::script(&crate::runners::cline_hook::Spec {
        worktree: &hook_root.to_string_lossy(),
        signals: &hook_root.join("signals.jsonl"),
        allowed: &["backlot".into()],
        role: "actor-t1-c1",
    });
    let mut child = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(&script)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write as _;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            br#"{"toolName":"run_commands","parameters":{"commands":["backlot studio member add --member x --reason r"]}}"#,
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("\"cancel\":true"), "{stdout}");
    assert!(
        crate::proc_guard::check_segment_self_approval(
            &[
                "env".into(),
                "-i".into(),
                "backlot".into(),
                "studio".into(),
                "member".into(),
                "add".into(),
                "--member".into(),
                "x".into(),
                "--reason".into(),
                "r".into()
            ],
            Some("producer")
        )
        .is_some()
    );
}

#[test]
fn parser_binary_route_and_path_shim_recognize_member_add() {
    let (_, cmd) = crate::args::parse(&[
        "studio".into(),
        "member".into(),
        "add".into(),
        "--new-repo".into(),
        "gamma".into(),
        "--reason".into(),
        "grow".into(),
    ])
    .unwrap();
    assert!(matches!(cmd, crate::args::Cmd::StudioMemberAdd { .. }));
    assert!(crate::cli::COMMANDS.contains(&"studio"));
    let routed: Vec<String> = ["studio", "member", "add", "--help"]
        .map(String::from)
        .to_vec();
    assert_eq!(
        crate::cli::maybe_run(&routed),
        Some(std::process::ExitCode::SUCCESS)
    );
    let verdict = crate::guard_rules::classify_command(
        "backlot",
        &[
            "studio".into(),
            "member".into(),
            "add".into(),
            "--new-repo".into(),
            "gamma".into(),
            "--reason".into(),
            "grow".into(),
        ],
        &backlot_model::event::PushPolicy::default(),
        Path::new("/home/user"),
        &crate::cli::Env::default(),
    );
    assert!(matches!(
        verdict,
        crate::guard_rules::GuardVerdict::Refuse { .. }
    ));
}
