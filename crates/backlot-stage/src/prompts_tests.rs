//! Prompt rendering: every placeholder fills, every `backlot`
//! command line the four prompts name parses through the real
//! argument parser, and the first prompt a fresh start gets is the
//! one line pointing at the rendered file.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use backlot_model::event::{ActorIdentity, CheckDecl, Priority, RoleConfigs, StudioMode};
use backlot_model::state::{StudioConfig, StudioState, Task, TaskStatus};

use crate::args;
use crate::prompts::*;
use crate::reconcile::{RoleKind, Start};
use crate::test_support::TestDir;

fn tmp() -> TestDir {
    TestDir::new("backlot-prompt-test")
}

fn actor() -> ActorIdentity {
    ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: "plain".into(),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    }
}

fn start(kind: RoleKind, role: &str, task: Option<&str>) -> Start {
    Start {
        role: role.into(),
        kind,
        task: task.map(String::from),
        terminal: format!("bl-shop-{role}"),
        actor: actor(),
        repo: "/home/user/acme-shop".into(),
        members: Vec::new(),
        no_git: false,
        resume: None,
    }
}

/// A studio at requirement v2 with one task whose acceptance list
/// lives in the ledger copy.
fn state_with_task() -> StudioState {
    let mut state = StudioState {
        requirement_version: 2,
        ..StudioState::default()
    };
    state.tasks.insert(
        "t1".into(),
        Task {
            id: "t1".into(),
            title: "front page".into(),
            task_kind: "feature".into(),
            requirement_version: 1,
            acceptance: "plan/9-t1-acceptance.md".into(),
            dependencies: Vec::new(),
            status: TaskStatus::Running,
            paused_from: None,
            rework_rounds: 0,
            priority: Priority::Normal,
            tier: None,
            cast: None,
            casts: Vec::new(),
            deliveries: Vec::new(),
            checked: Vec::new(),
            reviews: Vec::new(),
            finding_reports: Vec::new(),
            state_changes: Vec::new(),
            created_seq: 9,
            created_ts_ms: 0,
            created_by: "director".into(),
            last_ts_ms: 0,
            closed_ts_ms: None,
            closed_seq: None,
            actor_started_ms: None,
            supervised: false,
            audit_for: None,
            follow_up_for: None,
            pending_supervision: None,
            latest_supervision: None,
            supervision_events: Vec::new(),
            disputed_audits: Default::default(),
            audit_verdicts: Vec::new(),
            protect_paths: Vec::new(),
            evidence_policy: backlot_model::event::EvidencePolicy::None,
            preflight_check: None,
            required_artifacts: Vec::new(),
        },
    );
    state
}

/// A studio config carrying `checks` — the rest of the cast is the
/// prompt's neutral fixture.
fn studio_config(checks: Vec<CheckDecl>) -> StudioConfig {
    StudioConfig {
        title: "acme-shop".into(),
        repo: "/home/user/acme-shop".into(),
        members: Vec::new(),
        no_git: false,
        mode: StudioMode::Standard,
        roles: RoleConfigs {
            producer: actor(),
            director: actor(),
            writer: actor(),
            supervisor: None,
        },
        candidates: Vec::new(),
        rework_cap: 2,
        stall_limit_s: 600,
        nudge_after_s: 180,
        escalate_after_s: 600,
        check_env: Vec::new(),
        checks,
        task_budget_s: None,
        check_timeout_s: None,
        verify_auto_allow: false,
        readonly_roots: Vec::new(),
        protected_paths: Vec::new(),
        evidence_budget_per_req: None,
        limits: BTreeMap::new(),
        max_actors: backlot_model::event::default_max_actors(),
        push: Default::default(),
        design_gate: backlot_model::event::DesignGate::Off,
        machine: None,
        worker_dir: None,
        compaction: Default::default(),
        park_after_s: backlot_model::park::default_park_after_s(),
    }
}

/// Render fills every placeholder: no `{name}` survives in any role's
/// output, and the concrete values land where they should.
#[test]
fn workspace_prompts_name_the_members_and_single_repo_prompts_omit_them() {
    let dir = tmp();
    let mut state = state_with_task();
    let mut cfg = studio_config(Vec::new());
    cfg.members = vec!["/home/user/state/studios/acme-shop/workspace/alpha".into()];
    state.studio = Some(cfg);
    let st = start(RoleKind::Actor, "actor-t1-c1", Some("t1"));
    let file = prepare(&dir, "acme-shop", &st, &state).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("This studio's member repositories are: alpha."),
        "{text}"
    );
    assert!(text.contains("backlot ask --run --cwd <member>"), "{text}");

    let mut single = state_with_task();
    single.studio = Some(studio_config(Vec::new()));
    let file = prepare(&dir, "acme-shop", &st, &single).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert!(!text.contains("member repositories are:"), "{text}");
}

#[test]
fn render_fills_every_placeholder() {
    let dir = tmp();
    let state = state_with_task();
    for (kind, role, task) in [
        (RoleKind::Producer, "producer", None),
        (RoleKind::Writer, "writer", None),
        (RoleKind::Director, "director", None),
        (RoleKind::Actor, "actor-t1-c1", Some("t1")),
    ] {
        let st = start(kind, role, task);
        let file = prepare(&dir, "acme-shop", &st, &state).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains('{'), "{role} left a placeholder: {text}");
        assert!(text.contains("`acme-shop`"), "{role} misses the studio");
        if matches!(kind, RoleKind::Writer | RoleKind::Actor) {
            let req = dir.join("req/v2.md").to_string_lossy().into_owned();
            assert!(text.contains(&req), "{role} misses the requirement file");
            assert!(text.contains("v2"), "{role} misses the version");
        }
        if matches!(kind, RoleKind::Producer | RoleKind::Director) {
            let req = dir.join("req").to_string_lossy().into_owned();
            assert!(text.contains(&req), "{role} misses the req folder");
        }
    }
    // The actor's copy carries its task, title, acceptance and branch.
    let st = start(RoleKind::Actor, "actor-t1-c1", Some("t1"));
    let file = prepare(&dir, "acme-shop", &st, &state).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("task `t1`: front page"), "{text}");
    let accept = dir
        .join("plan/9-t1-acceptance.md")
        .to_string_lossy()
        .into_owned();
    assert!(text.contains(&accept), "{text}");
    assert!(text.contains("backlot/acme-shop/t1"), "{text}");
    let work = dir.join("work/t1").to_string_lossy().into_owned();
    assert!(text.contains(&work), "{text}");
    // The director's names the integration branch instead — and the
    // merge line carries the task-branch form S11c had to dig out of
    // the binary.
    let st = start(RoleKind::Director, "director", None);
    let file = prepare(&dir, "acme-shop", &st, &state).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("backlot/acme-shop/integration"), "{text}");
    assert!(
        text.contains("`git merge backlot/acme-shop/<task> -m <message>`"),
        "{text}"
    );
    assert!(
        !text.contains("Repo notes approved"),
        "unexpected repo notes notice without approved notes: {text}"
    );

    // Case 2: when approved repo notes exist for the studio's canonical repo,
    // `{repo_notes}` renders in `director` and `writer` pointing to
    // `<studio_dir>/repo-notes.md` (mode 0400). The actor inlines a compact
    // flattened form in its orientation instead; `producer` stays untouched.
    let base = tmp();
    let repo_dir = base.join("shop-repo");
    fs::create_dir_all(&repo_dir).unwrap();
    let canon_repo = crate::args_studio::canonical_repo(repo_dir.to_str().unwrap());
    let notes_dir = base.join("repo-notes");
    fs::create_dir_all(&notes_dir).unwrap();
    let notes_path = notes_dir.join(format!(
        "{}.md",
        backlot_model::repo_notes::repo_hash_prefix(&canon_repo)
    ));
    let notes_body = format!(
        "# Repo Notes: {canon_repo}\n\n## build-cmd\n<!-- card c1 -->\nRun cargo test --lib.\n"
    );
    fs::write(&notes_path, &notes_body).unwrap();

    let sdir = base.join("studios/acme-shop");
    fs::create_dir_all(&sdir).unwrap();
    let expected_snapshot = sdir.join("repo-notes.md");
    let expected_line = format!(
        "Repo notes approved by the person in earlier studios on this repo: read {} before planning.",
        expected_snapshot.display()
    );
    for (kind, role, task) in [
        (RoleKind::Producer, "producer", None),
        (RoleKind::Writer, "writer", None),
        (RoleKind::Director, "director", None),
        (RoleKind::Actor, "actor-t1-c1", Some("t1")),
    ] {
        let mut st = start(kind, role, task);
        st.repo = canon_repo.clone();
        let file = prepare(&sdir, "acme-shop", &st, &state).unwrap();
        let rendered = fs::read_to_string(&file).unwrap();
        assert!(
            !rendered.contains('{'),
            "{role} left a placeholder: {rendered}"
        );
        if matches!(kind, RoleKind::Director | RoleKind::Writer) {
            assert!(
                rendered.contains(&expected_line),
                "{role} misses `{expected_line}`:\n{rendered}"
            );
        } else if matches!(kind, RoleKind::Actor) {
            assert!(
                rendered.contains("- shop-repo/build-cmd: Run cargo test --lib."),
                "actor misses the flattened approved note:\n{rendered}"
            );
            assert!(
                !rendered.contains("repo-notes.md") && !rendered.contains("# Repo Notes:"),
                "actor unexpectedly points at or pastes the raw notes file:\n{rendered}"
            );
        } else {
            assert!(
                !rendered.contains("repo-notes.md"),
                "{role} unexpectedly includes repo-notes.md:\n{rendered}"
            );
        }
    }
    assert_eq!(fs::read_to_string(&expected_snapshot).unwrap(), notes_body);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&expected_snapshot)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o400, "studio repo-notes snapshot must be 0400");
    }
}

/// S9g: the actor's Delivering section names each declared check —
/// one line per `[[checks]]` entry, `name` and `run` — and says the
/// `--check <name>` it reports is one of them; with none declared it
/// says so and the deliver command takes no `--check`.
#[test]
fn the_actor_prompt_names_the_declared_checks() {
    let dir = tmp();
    let mut state = state_with_task();
    let st = start(RoleKind::Actor, "actor-t1-c1", Some("t1"));

    state.studio = Some(studio_config(vec![
        CheckDecl::new("units", "cargo test --lib", 30),
        CheckDecl::new("lint", "cargo clippy", 60),
    ]));
    let file = prepare(&dir, "acme-shop", &st, &state).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    for want in [
        "`units`: `cargo test --lib`",
        "`lint`: `cargo clippy`",
        "--check <name>=pass",
        "--check <name>=fail",
        "task.checked",
        "optional, not",
    ] {
        assert!(text.contains(want), "actor prompt misses {want}:\n{text}");
    }
    assert!(!text.contains("declares no checks"), "{text}");
    // One line per declared check, in declared order.
    let units = text.find("units").unwrap();
    let lint = text.find("lint").unwrap();
    assert!(units < lint, "check order flipped:\n{text}");

    // No declared checks: the prompt says so and the command drops
    // the flag — `--check` survives only inside the explanation.
    state.studio = Some(studio_config(Vec::new()));
    let file = prepare(&dir, "acme-shop", &st, &state).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("declares no checks"), "{text}");
    assert!(
        text.contains("`backlot deliver --commits <A..B> --report <file>`"),
        "{text}"
    );
    assert!(!text.contains("--check <name>"), "{text}");
}

/// Producer and director start before any requirement exists: the
/// rendered prompt names the req folder and shows neither an empty
/// file nor a version zero — writer and actor, who start after a
/// requirement exists, keep the concrete file and version.
#[test]
fn pre_requirement_prompt_names_the_req_folder() {
    let dir = tmp();
    let state = StudioState::default();
    let req_dir = dir.join("req").to_string_lossy().into_owned();
    for kind in [RoleKind::Producer, RoleKind::Director] {
        let st = start(kind, kind.name(), None);
        let file = prepare(&dir, "acme-shop", &st, &state).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains("``"), "{kind:?} has empty backticks: {text}");
        // `v0` as a rendered version — the check reads the text with
        // the temp dir's own name scrubbed: a CI TMPDIR suffix is
        // letters and digits and can itself carry `v0`, and every
        // rendered path sits under it.
        let outside_paths = text.replace(&dir.to_string_lossy().into_owned(), "");
        assert!(!outside_paths.contains("v0"), "{kind:?} shows v0: {text}");
        assert!(
            text.contains(&req_dir),
            "{kind:?} misses the req folder: {text}"
        );
    }
}

/// Every `backlot ...` span the four prompts name goes through the
/// real argument parser — a renamed flag or command fails here, not
/// in front of an agent.
/// Quotes group words; nothing else is special.
fn shell_words(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote = None;
    for c in cmd.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Neutral stand-ins for placeholder tokens (`<seq>`, `<json>`,
/// `<file>`, etc.) so readable prompt commands parse through
/// `args::parse`.
fn substitute_prompt_placeholder(token: &str) -> String {
    let mut out = token.to_string();
    for (needle, val) in [
        ("<seq>", "1"),
        ("<n>", "1"),
        ("<r>", "1"),
        ("<v>", "1"),
        ("<role>", "actor-t1-c1"),
        ("<json>", "{}"),
        ("<file>", "/tmp/f"),
    ] {
        out = out.replace(needle, val);
    }
    out
}

#[test]
fn every_command_in_the_prompts_parses() {
    for (kind, name) in [
        (RoleKind::Producer, "producer"),
        (RoleKind::Writer, "writer"),
        (RoleKind::Director, "director"),
        (RoleKind::Actor, "actor"),
        (RoleKind::Supervisor, "supervisor"),
    ] {
        let text = template(kind);
        let mut found = 0;
        for span in text.split('`').skip(1).step_by(2) {
            let Some(cmd) = span.strip_prefix("backlot ") else {
                continue;
            };
            found += 1;
            let words: Vec<String> = shell_words(cmd)
                .into_iter()
                .map(|w| substitute_prompt_placeholder(&w))
                .collect();
            assert!(
                args::parse(&words).is_ok(),
                "{name}.md: `backlot {cmd}` does not parse"
            );
        }
        assert!(found > 0, "{name}.md names no backlot command");
    }
    // The actor-orientation section teaches commands too; every one must parse.
    let mut found = 0;
    for span in crate::actor_orientation::TEMPLATE
        .split('`')
        .skip(1)
        .step_by(2)
    {
        let Some(cmd) = span.strip_prefix("backlot ") else {
            continue;
        };
        found += 1;
        let words: Vec<String> = shell_words(cmd)
            .into_iter()
            .map(|w| substitute_prompt_placeholder(&w))
            .collect();
        assert!(
            args::parse(&words).is_ok(),
            "actor_orientation.md: `backlot {cmd}` does not parse"
        );
    }
    assert!(found >= 2, "actor_orientation.md names no backlot command");
    // The kind playbooks teach commands too; every one must parse.
    for (kind, text) in crate::playbook::ALL {
        let mut found = 0;
        for span in text.split('`').skip(1).step_by(2) {
            let Some(cmd) = span.strip_prefix("backlot ") else {
                continue;
            };
            found += 1;
            let words: Vec<String> = shell_words(cmd)
                .into_iter()
                .map(|w| substitute_prompt_placeholder(&w))
                .collect();
            assert!(
                args::parse(&words).is_ok(),
                "kinds/{kind}.md: `backlot {cmd}` does not parse"
            );
        }
        if *kind != "none" {
            assert!(found > 0, "kinds/{kind}.md names no backlot command");
        }
    }
}

/// The producer of a kindless studio gets the propose-a-kind section;
/// every other role gets no playbook at all. With `fix`, each role
/// gets only its own section — never a sibling's.
#[test]
fn kind_playbooks_give_each_role_only_its_own_section() {
    let dir = tmp();
    let mut state = state_with_task();
    state.studio = Some(studio_config(Vec::new()));

    let render = |state: &StudioState, kind: RoleKind, role: &str, task: Option<&str>| {
        let file = prepare(&dir, "acme-shop", &start(kind, role, task), state).unwrap();
        fs::read_to_string(&file).unwrap()
    };

    // No kind: only the producer is told how to choose one.
    state.kind = None;
    let producer = render(&state, RoleKind::Producer, "producer", None);
    assert!(
        producer.contains("### Choosing the studio kind"),
        "{producer}"
    );
    for (kind, role, task) in [
        (RoleKind::Director, "director", None),
        (RoleKind::Writer, "writer", None),
        (RoleKind::Actor, "actor-t1-c1", Some("t1")),
    ] {
        let text = render(&state, kind, role, task);
        assert!(
            !text.contains("Choosing the studio kind") && !text.contains("playbook"),
            "{role} got a kindless playbook:\n{text}"
        );
    }

    // A fix: one section per role, never a sibling's.
    state.kind = Some(backlot_model::event::StudioKind::Fix);
    let sections = [
        (RoleKind::Producer, "producer", None, "### Fixing a bug"),
        (RoleKind::Director, "director", None, "### Directing a fix"),
        (RoleKind::Writer, "writer", None, "### Planning a fix"),
        (
            RoleKind::Actor,
            "actor-t1-c1",
            Some("t1"),
            "### Working a fix",
        ),
    ];
    for (kind, role, task, own) in sections {
        let text = render(&state, kind, role, task);
        assert!(text.contains(own), "{role} misses {own}:\n{text}");
        assert!(
            !text.contains("Choosing the studio kind"),
            "{role} still carries the propose-a-kind section"
        );
        for (_, _, _, other) in sections {
            if other != own {
                assert!(
                    !text.contains(other),
                    "{role} carries a sibling section {other}:\n{text}"
                );
            }
        }
    }
}

/// Every playbook role section stays within its ~12-line budget.
#[test]
fn kind_playbook_sections_fit_the_line_budget() {
    for (kind, text) in crate::playbook::ALL {
        for role in ["producer", "director", "writer", "actor"] {
            let section = crate::playbook::section(text, role);
            if section.is_empty() {
                continue;
            }
            let lines = section.lines().filter(|l| !l.trim().is_empty()).count();
            assert!(
                lines <= 12,
                "kinds/{kind}.md '{role}' section has {lines} lines (max 12):\n{section}"
            );
        }
    }
}

/// R1-1: Hollywood's prompt — every `backlot` span parses through
/// the real argument parser, and every line "What you may run" names
/// is both inside the role's gate (reads, its own ledger, a producer
/// `tell`, the studio-new dry run) and covered by each pre-allowing
/// runner's rule list — a command the prompt teaches but the launch
/// does not allow fails here, not in front of an agent.
#[test]
fn hollywood_prompt_commands_parse_and_stay_preallowed() {
    /// A pre-allow rule → the command prefix it allows.
    fn rule_prefix(rule: &str) -> &str {
        let inner = rule
            .strip_prefix("Bash(")
            .or_else(|| rule.strip_prefix("Shell("))
            .or_else(|| rule.strip_prefix("Exec("))
            .unwrap_or(rule);
        inner
            .trim_end_matches(')')
            .trim_end_matches(":*")
            .trim_end_matches(" *")
    }

    let covered = |rules: &[String], cmd: &str| {
        rules
            .iter()
            .any(|p| cmd == *p || cmd.starts_with(&format!("{p} ")))
    };
    let claude: Vec<String> =
        crate::runners::claude::allowed_tools("/state/hollywood", "hollywood", &[])
            .split(',')
            .filter(|r| r.starts_with("Bash("))
            .map(|r| rule_prefix(r).to_string())
            .collect();
    let cursor: Vec<String> = crate::runners::cursor::allow_rules("hollywood", &[])
        .iter()
        .map(|r| rule_prefix(r).to_string())
        .collect();
    let cmd_runner: Vec<String> = crate::runners::cmd::allow_rules("hollywood", &[])
        .iter()
        .map(|r| rule_prefix(r).to_string())
        .collect();
    let cline: Vec<String> = crate::runners::cline::allow_commands("hollywood", &[]);
    let devin: Vec<String> = crate::runners::devin::hollywood_allow_rules()
        .iter()
        .map(|r| rule_prefix(r).to_string())
        .collect();
    let env = BTreeMap::new();
    let agy_launch = crate::runners::agy::plan(
        &backlot_model::ActorIdentity {
            runner: "agy".into(),
            runner_version: None,
            model: "m".into(),
            effort: Some("high".into()),
            permission_profile: "standard".into(),
        },
        &crate::runners::LaunchCtx {
            terminal: "bl-hollywood",
            cwd: "/state/hollywood",
            prompt: None,
            resume: None,
            studio_dir: "/state/hollywood",
            stage_env: &env,
            role: "hollywood",
            checks: &[],
            answer_trust: true,
            machine: false,
            compact_tokens: None,
        },
    )
    .unwrap();
    let agy = match agy_launch.prep {
        Some(crate::runners::Prep::Agy(p)) => p.allow,
        _ => panic!("expected agy prep"),
    };

    // Every backticked `backlot` span parses — a renamed flag or
    // action fails here, not in front of an agent.
    let mut all = 0;
    for span in HOLLYWOOD.split('`').skip(1).step_by(2) {
        if let Some(c) = span.strip_prefix("backlot ") {
            all += 1;
            assert!(
                args::parse(&shell_words(c)).is_ok(),
                "hollywood.md: `backlot {c}` does not parse"
            );
        }
    }
    assert!(all > 0, "hollywood.md names no backlot command");

    // "What you may run" defers to the generated reference: the file
    // the stage writes carries it in place of the marker, and every
    // command it lists is inside the role's gate and every
    // pre-allowing runner covers it. The reference names commands in
    // their usage form, so a concrete line is built from each pick:
    // the parser checks the command and flags, and the pre-allow lists
    // check the runner would not stop at a prompt.
    let agents = crate::hwcli::agents_md();
    assert!(
        !agents.contains(crate::hwcli::MARKER),
        "the marker survived"
    );
    assert!(
        agents.contains("### Command reference"),
        "the agents file has no command reference"
    );
    let mut seen = 0;
    for pick in crate::hwcli::picks() {
        let prefix = pick.trim_end();
        assert!(
            agents.contains(prefix),
            "the reference misses `{prefix}`:\n{agents}"
        );
        // A concrete command line from the prefix: `status`, `records`
        // and the Hollywood verbs need only their prefix; `tell` and
        // `studio new` are pinned to what the gate allows.
        let concrete = match prefix {
            "backlot msg show" => "backlot msg show 1 --studio acme-shop",
            "backlot report show" => "backlot report show --studio acme-shop --file reports/r1.md",
            "backlot scorecard" => "backlot scorecard --studio acme-shop",
            "backlot design show" => "backlot design show --studio acme-shop",
            "backlot tell" => "backlot tell producer --file m.md",
            "backlot progress" => "backlot progress \"working\"",
            "backlot studio new" => {
                "backlot studio new --title T --repo /home/user/r --cast c.toml --dry-run"
            }
            "backlot studio cast set" => "backlot studio cast set --file c.toml --dry-run",
            "backlot studio hold" => "backlot studio hold --studio s --reason keep",
            "backlot studio unhold" => "backlot studio unhold --studio s",
            "backlot hollywood propose" => {
                "backlot hollywood propose pause --studio s --task t1 --why x"
            }
            "backlot hollywood report" => "backlot hollywood report \"h\"",
            "backlot hollywood withdraw" => "backlot hollywood withdraw c1 --reason stale",
            "backlot hollywood coach" => {
                "backlot hollywood coach --studio s --to director --about 1 --signal other --text x"
            }
            "backlot house-rule list" => "backlot house-rule list",
            "backlot house-rule show" => "backlot house-rule show r1",
            // The guide's own reading forms: the listing, a topic and
            // a grep.
            "backlot guide" => "backlot guide guide --grep permission",
            _ => prefix,
        };
        let (_, cmd) = args::parse(&shell_words(
            concrete.strip_prefix("backlot ").unwrap_or(concrete),
        ))
        .unwrap_or_else(|e| panic!("`{concrete}` does not parse: {e:?}"));
        match cmd {
            args::Cmd::Status { .. }
            | args::Cmd::Records { .. }
            | args::Cmd::MsgShow { .. }
            | args::Cmd::ReportShow { .. }
            | args::Cmd::Scorecard { .. }
            | args::Cmd::Design(args::DesignCmd::Show { .. })
            | args::Cmd::Hollywood(_)
            | args::Cmd::HouseRule(
                args::HouseRuleCmd::List { .. } | args::HouseRuleCmd::Show { .. },
            )
            | args::Cmd::Guide { .. }
            | args::Cmd::Progress { .. }
            | args::Cmd::StudioHold { .. }
            | args::Cmd::StudioUnhold
            | args::Cmd::StudioPark { .. }
            | args::Cmd::StudioUnpark { .. } => {}
            args::Cmd::Tell { role, .. } => assert_eq!(role, "producer"),
            args::Cmd::StudioNew { dry_run, .. } => {
                assert!(dry_run, "`{concrete}` is not the dry run")
            }
            args::Cmd::StudioCast(args::CastCmd::Set { dry_run, .. }) => {
                assert!(dry_run, "`{concrete}` is not the dry run")
            }
            _ => panic!("`{concrete}` is outside Hollywood's gate"),
        }
        // `tell` is allowed as `tell producer`; `studio new` and `studio
        // cast set` as their `--dry-run` form; `progress` as `backlot
        // progress`.
        let allowed_form = match prefix {
            "backlot msg show"
            | "backlot report show"
            | "backlot scorecard"
            | "backlot design show"
            | "backlot house-rule list"
            | "backlot house-rule show" => prefix,
            "backlot tell" => "backlot tell producer",
            "backlot progress" => "backlot progress",
            "backlot studio new" => "backlot studio new --dry-run",
            "backlot studio cast set" => "backlot studio cast set --dry-run",
            // `guide` is pre-allowed by its prefix, either form.
            "backlot guide" => "backlot guide",
            _ => concrete,
        };
        for (runner, rules) in [
            ("claude", &claude),
            ("cursor", &cursor),
            ("cmd", &cmd_runner),
            ("cline", &cline),
            ("devin", &devin),
            ("agy", &agy),
        ] {
            assert!(
                covered(rules, allowed_form),
                "{runner}'s pre-allow misses `{allowed_form}`"
            );
        }
        seen += 1;
    }
    assert!(seen > 0, "the reference names no runnable command");
}

/// Every tell or report to the person opens with the outcome and the
/// approach, never with bookkeeping.
#[test]
fn producer_tells_open_with_the_outcome_and_approach() {
    let text = template(RoleKind::Producer);
    assert!(
        text.contains("opens with the outcome and the approach"),
        "producer.md misses the opening rule"
    );
    assert!(
        text.contains("never opens with bookkeeping"),
        "producer.md misses the bookkeeping ban"
    );
}

/// Once the plan and the acceptance list are both published, the
/// writer's last step is telling the producer — the dispatch is
/// the producer's to send, not the director's to take.
#[test]
fn writer_done_goes_through_the_producer() {
    let text = template(RoleKind::Writer);
    let tail = text.rsplit("published").next().unwrap();
    assert!(
        tail.contains("backlot tell producer --file <file>"),
        "writer.md does not end by telling the producer: {tail}"
    );
}

/// The restart run (S8r): a director told only "report at the
/// nodes" asked for the node's name on its own screen, where nobody
/// reads it, and a recovered producer reviewed a task the director
/// had already accepted. The director names the integration node and
/// routes questions through `tell`; the producer leaves reviews to
/// the director after a dispatch.
#[test]
fn integration_report_and_review_have_one_owner() {
    let director = template(RoleKind::Director);
    for want in [
        "`backlot report --node integration --file <file>`",
        "Nobody reads your screen",
        "`backlot tell producer --file <file>`",
    ] {
        assert!(director.contains(want), "director.md lacks {want}");
    }
    let producer = template(RoleKind::Producer);
    let after = producer
        .split("backlot dispatch --file <file>")
        .nth(1)
        .unwrap();
    assert!(
        after.contains("do not review the tasks yourself") && after.contains("`integration` node"),
        "producer.md does not leave reviews to the director after a dispatch: {after}"
    );
}

/// All four prompts carry the shared one-command rule verbatim —
/// a chained command falls outside `Bash(backlot *)` and waits on
/// a person — and nothing outside that rule instructs a chained
/// shell, an automatic permission mode or a bypass flag.
#[test]
fn prompts_share_the_one_command_rule() {
    const SHARED_RULE: &str = concat!(
        "- Run `backlot` commands one per shell call, exactly as written:\n",
        "  no `&&`, `;`, pipes, `cd` or shell variables around them.\n",
        "  These run without asking; anything chained stops at a\n",
        "  permission prompt and waits for a person. A file that is only\n",
        "  input to a `backlot` command goes in your session's scratchpad\n",
        "  directory — your system prompt names it — never the repo or\n",
        "  your work area: write it with your file-writing tool, then\n",
        "  pass its absolute path. Read files with your file-reading\n",
        "  tool, not `cat`."
    );
    for (kind, name) in [
        (RoleKind::Producer, "producer"),
        (RoleKind::Writer, "writer"),
        (RoleKind::Director, "director"),
        (RoleKind::Actor, "actor"),
    ] {
        let text = template(kind);
        assert!(
            text.contains(SHARED_RULE),
            "{name}.md misses the shared one-command rule"
        );
        let rest = text.replace(SHARED_RULE, "");
        for bad in ["&&", "auto mode", "skip-permissions"] {
            assert!(
                !rest.contains(bad),
                "{name}.md instructs `{bad}` outside the shared rule"
            );
        }
    }
}

/// R14: an experimental studio appends the research-level guidance
/// to every role's prompt; a standard studio's rendered prompts are
/// byte-identical to what they always were.
#[test]
fn experimental_mode_appends_the_research_guidance() {
    let dir = tmp();
    for (kind, role, task, want) in [
        (
            RoleKind::Producer,
            "producer",
            None,
            "research questions and hypotheses",
        ),
        (
            RoleKind::Director,
            "director",
            None,
            "backlot cast --task <task> --suggest",
        ),
        (RoleKind::Writer, "writer", None, "falsify the hypothesis"),
        (
            RoleKind::Actor,
            "actor-t1-c1",
            Some("t1"),
            "Never fabricate a metric",
        ),
        (
            RoleKind::Supervisor,
            "supervisor",
            None,
            "competing explanation",
        ),
    ] {
        let st = start(kind, role, task);
        // Standard: no appendix at all — the template is the text.
        let mut state = state_with_task();
        state.studio = Some(studio_config(Vec::new()));
        let file = prepare(&dir, "acme-shop", &st, &state).unwrap();
        let std_text = fs::read_to_string(&file).unwrap();
        assert!(
            !std_text.contains("## Experimental production"),
            "{role}: standard prompt carries the appendix"
        );
        // Experimental: the appendix lands and names the mode.
        state.studio.as_mut().unwrap().mode = StudioMode::Experimental;
        let file = prepare(&dir, "acme-shop", &st, &state).unwrap();
        let exp_text = fs::read_to_string(&file).unwrap();
        assert!(
            exp_text.starts_with(&std_text),
            "{role}: the appendix is not a clean suffix"
        );
        assert!(
            exp_text.contains("## Experimental production"),
            "{role} misses the appendix"
        );
        assert!(exp_text.contains(want), "{role} misses '{want}'");
        // The backticked command inside it still parses.
        let appended = exp_text.strip_prefix(&std_text).unwrap();
        for span in appended.split('`').skip(1).step_by(2) {
            let Some(c) = span.strip_prefix("backlot ") else {
                continue;
            };
            let words: Vec<String> = c.split(' ').map(String::from).collect();
            assert!(
                args::parse(&words).is_ok(),
                "{role}: `backlot {c}` fails to parse"
            );
        }
    }
}

/// R14: a supervision audit runs under an actor key, but in an
/// experimental studio it gets the reviewer's research guidance, never
/// the builder's "isolate the variant on your task branch".
#[test]
fn an_experimental_audit_gets_the_reviewer_guidance() {
    let dir = tmp();
    let mut state = state_with_task();
    state.studio = Some(StudioConfig {
        mode: StudioMode::Experimental,
        ..studio_config(Vec::new())
    });
    let mut audit_task = state.tasks["t1"].clone();
    audit_task.id = "t2".into();
    audit_task.task_kind = "audit".into();
    audit_task.acceptance = "plan/10-t2-acceptance.md".into();
    audit_task.audit_for = Some(backlot_model::state::AuditTarget {
        task: "t1".into(),
        delivery: 1,
        review_seq: 5,
    });
    state.tasks.insert("t2".into(), audit_task);
    let mut st = start(RoleKind::Actor, "actor-t2-c1", Some("t2"));
    st.actor.permission_profile = "readonly".into();
    let file = prepare(&dir, "acme-shop", &st, &state).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("## Experimental production"), "{text}");
    assert!(text.contains("multiple comparisons"), "{text}");
    assert!(text.contains("the code path fired"), "{text}");
    assert!(
        !text.contains("isolate the variant"),
        "an audit must not get the builder's guidance:\n{text}"
    );
}

/// A recast start's prompt says it takes the role over and names the
/// two reads it owes first; a same-identity start gains nothing.
#[test]
fn a_recast_start_gets_the_takeover_section() {
    use backlot_model::state::RoleState;
    let dir = tmp();
    let mut state = StudioState {
        studio: Some(studio_config(Vec::new())),
        ..StudioState::default()
    };
    state.roles.insert(
        "director".into(),
        RoleState {
            live: true,
            actor: Some(actor()),
            ..RoleState::default()
        },
    );
    let mut recast = start(RoleKind::Director, "director", None);
    recast.actor = ActorIdentity {
        model: "other".into(),
        ..actor()
    };
    state.recasts.push(backlot_model::state::RecastRecord {
        role: "director".into(),
        actor: recast.actor.clone(),
        reason: None,
        card: None,
        seq: 1,
        ts_ms: 0,
    });
    let text = fs::read_to_string(prepare(&dir, "acme-shop", &recast, &state).unwrap()).unwrap();
    assert!(text.contains("Taking over this role"), "{text}");
    assert!(text.contains("backlot status --studio acme-shop"), "{text}");
    assert!(
        text.contains("backlot records --studio acme-shop"),
        "{text}"
    );

    // The same identity is not a takeover.
    let same = start(RoleKind::Director, "director", None);
    let text = fs::read_to_string(prepare(&dir, "acme-shop", &same, &state).unwrap()).unwrap();
    assert!(!text.contains("Taking over this role"), "{text}");
}

/// The first prompt is one line pointing at the rendered file; for
/// `devin` the line itself lands in a file the argv names.
#[test]
fn first_prompt_is_one_line() {
    let file = PathBuf::from("/state/studios/acme-shop/prompts/actor-t1-c1.md");
    let line = first_line(&file);
    assert_eq!(
        line,
        "Read /state/studios/acme-shop/prompts/actor-t1-c1.md and follow it."
    );
    let dir = tmp();
    fs::create_dir_all(dir.join("prompts")).unwrap();
    let f = first_file(&dir, "actor-t1-c1", &line).unwrap();
    assert_eq!(f, dir.join("prompts").join("actor-t1-c1.first.txt"));
    assert_eq!(fs::read_to_string(&f).unwrap(), format!("{line}\n"));
}

/// The producer's questions reach the person: every one is also a
/// `tell user`, and the first "what should we build" goes that way
/// when no requirement is recorded yet. A first `tell` from the user
/// is read as the brief instead — the wizard can start a studio with
/// it, so the producer must not ask over it. The terminal stays the
/// conversation.
#[test]
fn the_producer_records_every_question_as_a_tell() {
    let text = template(RoleKind::Producer);
    assert!(
        text.contains("`backlot tell user --text <question> --ask`"),
        "{text}"
    );
    assert!(
        text.contains("`backlot tell user --text <note> --note`"),
        "{text}"
    );
    assert!(
        text.contains("When no requirement is recorded yet"),
        "{text}"
    );
    assert!(
        text.contains("\"What would you like us to build?\""),
        "{text}"
    );
    // W6: a first `tell` from the user is the requirement brief —
    // recorded before any question, not asked over.
    assert!(
        text.contains("is their brief — read it and record it as"),
        "{text}"
    );
    assert!(text.contains("Only when there is no such"), "{text}");
    assert!(
        text.contains("Ask the user only when the decision is theirs"),
        "{text}"
    );
}

/// Every prompt that instructs `tell user` (producer, director, writer)
/// shows both `--ask` for questions and `--note` for information that
/// contains a question mark.
#[test]
fn tell_user_prompts_show_both_ask_and_note() {
    for (kind, name) in [
        (RoleKind::Producer, "producer"),
        (RoleKind::Director, "director"),
        (RoleKind::Writer, "writer"),
    ] {
        let text = template(kind);
        assert!(
            text.contains("`backlot tell user --text <question> --ask`"),
            "{name}.md misses --ask form:\n{text}"
        );
        assert!(
            text.contains("`backlot tell user --text <note> --note`"),
            "{name}.md misses --note form:\n{text}"
        );
    }
}

/// The director is told a candidate is a kind of actor, one candidate
/// can play several tasks at once, independent tasks run in parallel,
/// and the actor cap bounds how many play — with the studio's own cap
/// filled in. The producer's dispatch line asks for that parallelism.
#[test]
fn the_director_prompt_teaches_parallel_actors() {
    let dir = tmp();
    let mut state = state_with_task();
    state.studio = Some(studio_config(Vec::new()));
    state.studio.as_mut().unwrap().max_actors = 3;
    let text = fs::read_to_string(
        prepare(
            &dir,
            "acme-shop",
            &start(RoleKind::Director, "director", None),
            &state,
        )
        .unwrap(),
    )
    .unwrap();
    for want in [
        "of worker, not a person",
        "several tasks at once",
        "run in parallel",
        "actor cap (`3` actors at once here)",
        "actors <live>/<cap>",
        "waits for",
    ] {
        assert!(text.contains(want), "director.md misses {want:?}:\n{text}");
    }
    // The producer's dispatch asks the director to spread the work.
    let producer = template(RoleKind::Producer);
    assert!(
        producer.contains("run in parallel"),
        "producer.md does not ask for parallelism:\n{producer}"
    );
}

/// The producer never asks whether to start a plan: it briefs the plan
/// as it dispatches, for an investigation and for a large feature plan
/// alike. The kind is its own choice too.
#[test]
fn the_producer_dispatches_with_a_briefing_not_an_ask() {
    use backlot_model::event::StudioKind;
    let producer = template(RoleKind::Producer);
    assert!(!producer.contains("dispatch once they agree"), "{producer}");
    assert!(!producer.contains("ask whether to start in this direction"));
    for kind in [
        StudioKind::Investigate,
        StudioKind::Feature,
        StudioKind::Fix,
        StudioKind::Review,
    ] {
        for role in [RoleKind::Producer, RoleKind::Writer, RoleKind::Director] {
            let body = crate::playbook::body(Some(kind), role);
            assert!(
                !body.contains("ask whether to proceed"),
                "{kind:?} {role:?}: {body}"
            );
            assert!(
                !body.contains("direction check"),
                "{kind:?} {role:?}: {body}"
            );
        }
    }
    let none = crate::playbook::body(None, RoleKind::Producer);
    assert!(
        none.contains("Don't ask the person to confirm it."),
        "{none}"
    );
}

/// The producer reports the studio ready and never finishes it: the
/// person finishes from the lot.
/// The person steers from what the producer tells them: milestone
/// briefings carry findings and judgment, not bookkeeping, and every
/// person-facing ask — producer, director or writer — leads with a
/// recommendation instead of bare options.
#[test]
fn person_facing_messages_carry_findings_and_a_recommendation() {
    let producer = template(RoleKind::Producer);
    for want in [
        "## Keeping the person informed",
        "Brief the person at each milestone",
        "the outcome in one line; what was done",
        "Correction: …",
        "what needs the\n  person, with your recommendation",
        "is one closing line at most",
        "don't ask whether to start: brief the plan as you\n  dispatch",
        "the question and your recommendation",
        "Never offer bare options",
    ] {
        assert!(producer.contains(want), "producer.md lacks {want:?}");
    }
    for (kind, role) in [
        (RoleKind::Director, "director"),
        (RoleKind::Writer, "writer"),
    ] {
        let text = template(kind).replace('\n', " ");
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            text.contains("put the question and your recommendation first"),
            "{role}.md asks without a recommendation"
        );
        assert!(
            text.contains("what each option costs and gives"),
            "{role}.md asks without the options' costs"
        );
    }
    let director = template(RoleKind::Director);
    assert!(
        director.contains("opens in plain language with what changed"),
        "director.md reports without a plain-language opening"
    );
    assert!(
        director.contains("Check a delivery report's\n  claims against the diff"),
        "director.md repeats delivery claims unchecked"
    );
    for (kind, role) in [
        (RoleKind::Director, "director"),
        (RoleKind::Writer, "writer"),
    ] {
        let text = template(kind)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            text.contains("for a bug fix, a test that fails before the fix"),
            "{role}.md task briefs lack a fail-before test"
        );
    }
    let actor = template(RoleKind::Actor)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        actor.contains("Your delivery report says what changed and where")
            && actor.contains("never claim a fix or a check you did not run"),
        "actor.md delivery report shape missing"
    );
}

#[test]
fn the_producer_never_finishes_the_studio() {
    let text = template(RoleKind::Producer);
    assert!(
        text.contains("never run `backlot studio finish`"),
        "producer.md still offers the finish: {text}"
    );
    assert!(
        text.contains("Finishing is the person's alone"),
        "producer.md does not leave the finish to the person: {text}"
    );
    assert!(
        !text.contains("On their word"),
        "producer.md still finishes on the person's word: {text}"
    );
}

/// The producer writes a short retro before it reports the studio
/// ready — a `report --node retro` naming repo-note proposals — and
/// finishing without one is allowed (the stage only reminds it once).
#[test]
fn the_producer_writes_a_retro_before_reporting_ready() {
    let text = template(RoleKind::Producer);
    for want in [
        "backlot report --node retro --file <file>",
        "backlot repo-note propose --id <slug> --text <text> --why <why>",
        "Finishing without one is allowed",
    ] {
        assert!(text.contains(want), "producer.md lacks {want}");
    }
}

/// `backlot tell user` (`--ask` and `--note`) is covered by every
/// studio role's pre-allowed command rules for every runner with a
/// pre-allow list.
#[test]
fn the_producers_tell_user_is_preallowed() {
    for role in ["producer", "director", "writer", "actor-t1-c1"] {
        let claude = crate::runners::claude::allowed_tools("/state/studios/acme-shop", role, &[]);
        assert!(
            claude.split(',').any(|rule| rule == "Bash(backlot *)"),
            "{role}: {claude}"
        );
        for (runner, rules) in [
            ("cursor", crate::runners::cursor::allow_rules(role, &[])),
            ("cmd", crate::runners::cmd::allow_rules(role, &[])),
        ] {
            assert!(
                rules.iter().any(|rule| rule == "Shell(backlot)"),
                "{runner} {role}: {rules:?}"
            );
        }
        assert!(
            crate::runners::cline::allow_commands(role, &[])
                .iter()
                .any(|cmd| cmd == "backlot"),
            "cline {role}"
        );
    }
    for line in [
        "backlot tell user --text \"Should we proceed?\" --ask",
        "backlot tell user --text \"FYI? fixed\" --note",
    ] {
        assert_eq!(
            crate::guard_rules::refused_command_line(line),
            None,
            "{line}"
        );
    }
}

/// R7b prevention: every role prompt instructs roles never to ask
/// on their own screen, using `backlot ask` / `backlot tell` instead.
#[test]
fn prompts_forbid_on_screen_questions() {
    let producer = template(RoleKind::Producer);
    assert!(
        producer.contains("Ask a role with `backlot tell <role> --file <file>`"),
        "producer.md misses role-tell instruction"
    );
    assert!(
        producer.contains("`backlot tell user --file <file> --ask`"),
        "producer.md misses tell user --ask"
    );
    assert!(
        producer.contains("never `backlot ask --file <file>`"),
        "producer.md misses prohibition on backlot ask"
    );
    assert!(
        producer.contains("`backlot tell <role> --file <file>`"),
        "producer.md misses backlot tell"
    );
    assert!(
        producer
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .contains("shortest answer, card key or `backlot` command the person"),
        "producer.md misses copyable answer hint"
    );
    for (kind, name) in [
        (RoleKind::Writer, "writer"),
        (RoleKind::Director, "director"),
        (RoleKind::Actor, "actor"),
    ] {
        let text = template(kind);
        assert!(
            text.contains("Never ask on your own screen"),
            "{name}.md misses on-screen question rule"
        );
        assert!(
            text.contains("`backlot ask --file <file>`"),
            "{name}.md misses backlot ask"
        );
        assert!(
            text.contains("`backlot tell <role> --file <file>`"),
            "{name}.md misses backlot tell"
        );
    }
    assert!(HOLLYWOOD.contains("Never ask on your own screen"));
    assert!(HOLLYWOOD.contains("`backlot tell producer --file <file>`"));
}

/// Every role prompt carries the turn-start / turn-end `backlot progress`
/// rule, nothing keeps the obsolete "step boundary" phrasing, and every
/// runner's base rules permit `backlot progress`.
#[test]
fn prompts_and_runners_cover_backlot_progress() {
    const PROGRESS_RULE: &str = "Run `backlot progress \"<what>\"` before long or multi-step work, and once at the end of a turn in which you ran no other `backlot` command.";
    for (kind, name) in [
        (RoleKind::Producer, "producer"),
        (RoleKind::Writer, "writer"),
        (RoleKind::Director, "director"),
        (RoleKind::Actor, "actor"),
        (RoleKind::Supervisor, "supervisor"),
    ] {
        let text = template(kind);
        let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flat.contains(PROGRESS_RULE),
            "{name}.md misses updated backlot progress sentence:\n{text}"
        );
        assert!(
            !text.to_lowercase().contains("step boundary"),
            "{name}.md must not keep step boundary wording"
        );
    }
    let hw_flat = HOLLYWOOD.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        hw_flat.contains(PROGRESS_RULE),
        "hollywood.md misses updated backlot progress sentence"
    );
    assert!(
        !HOLLYWOOD.to_lowercase().contains("step boundary"),
        "hollywood.md must not keep step boundary wording"
    );
    assert!(
        !HOLLYWOOD.contains("only before multi-step"),
        "hollywood.md must not contradict its progress rule"
    );

    // The writer, the director and the supervisor record findings and
    // decisions at key moments; an actor records milestones.
    for (kind, name) in [
        (RoleKind::Writer, "writer"),
        (RoleKind::Director, "director"),
        (RoleKind::Supervisor, "supervisor"),
    ] {
        let text = template(kind);
        for want in [
            "`backlot progress --kind finding \"<a fact you confirmed, with where>\"`",
            "`backlot progress --kind decision \"<the approach you settled on — one line why>\"`",
        ] {
            assert!(text.contains(want), "{name}.md misses `{want}`");
        }
    }
    let actor = template(RoleKind::Actor);
    assert!(
        actor.contains(
            "`backlot progress --kind milestone \"<what now works — tests, x/y parts>\"`"
        ),
        "actor.md misses the milestone note"
    );

    for role in ["producer", "director", "writer", "actor-t1-c1"] {
        let claude = crate::runners::claude::allowed_tools("/state/studios/acme-shop", role, &[]);
        assert!(claude.contains("Bash(backlot *)"), "{role}: {claude}");
        assert!(
            crate::runners::cursor::allow_rules(role, &[])
                .iter()
                .any(|r| r == "Shell(backlot)"),
            "cursor {role}"
        );
        assert!(
            crate::runners::cmd::allow_rules(role, &[])
                .iter()
                .any(|r| r == "Shell(backlot)"),
            "cmd {role}"
        );
        assert!(
            crate::runners::cline::allow_commands(role, &[])
                .iter()
                .any(|r| r == "backlot"),
            "cline {role}"
        );
    }
    // Hollywood explicitly enumerates commands instead of allowing all `backlot`.
    assert!(crate::runners::claude::hollywood_commands().contains(&"backlot progress"));
    let hw_claude = crate::runners::claude::allowed_tools("/state/hollywood", "hollywood", &[]);
    assert!(
        hw_claude.contains("Bash(backlot progress *)"),
        "{hw_claude}"
    );
    assert!(
        crate::runners::cursor::allow_rules("hollywood", &[])
            .iter()
            .any(|r| r == "Shell(backlot progress)")
    );
    assert!(
        crate::runners::cmd::allow_rules("hollywood", &[])
            .iter()
            .any(|r| r == "Shell(backlot progress:*)")
    );
    assert!(
        crate::runners::cline::allow_commands("hollywood", &[])
            .iter()
            .any(|r| r == "backlot progress")
    );
    assert_eq!(
        crate::guard_rules::refused_command_line("backlot progress \"working\""),
        None
    );
}

/// Field notes 1126 §4: every role prompt — the four studio roles and
/// Hollywood — says backlot's own docs come from `backlot guide` and
/// never from a disk search. The guide verb is pre-allowed for every
/// role on the runners that carry a command allow list.
#[test]
fn every_prompt_reads_its_docs_from_the_guide() {
    for (kind, name) in [
        (RoleKind::Producer, "producer"),
        (RoleKind::Writer, "writer"),
        (RoleKind::Director, "director"),
        (RoleKind::Actor, "actor"),
    ] {
        let text = template(kind);
        assert!(
            text.contains("backlot guide <topic>"),
            "{name}.md does not point at the guide"
        );
        assert!(
            text.contains("Never search the"),
            "{name}.md does not forbid a disk search"
        );
        assert!(text.contains("disk for them"), "{name}.md");
    }
    assert!(HOLLYWOOD.contains("backlot guide <topic>"), "hollywood.md");
    assert!(
        HOLLYWOOD.to_lowercase().contains("search the disk"),
        "hollywood.md does not forbid a disk search"
    );

    // `backlot guide` is pre-allowed for each role on each runner that
    // has an allow list — a prompt that teaches it must not prompt.
    // Studio roles carry the `backlot *` family; Hollywood names it.
    for role in ["producer", "director", "writer", "actor-t1-c1", "hollywood"] {
        let claude = crate::runners::claude::allowed_tools("/state/studios/acme-shop", role, &[]);
        assert!(
            claude.contains("Bash(backlot guide *)") || claude.contains("Bash(backlot *)"),
            "claude {role}: {claude}"
        );
        assert!(
            crate::runners::cursor::allow_rules(role, &[])
                .iter()
                .any(|r| r == "Shell(backlot guide)" || r == "Shell(backlot)"),
            "cursor {role}"
        );
        assert!(
            crate::runners::cmd::allow_rules(role, &[])
                .iter()
                .any(|r| r == "Shell(backlot guide:*)" || r == "Shell(backlot)"),
            "cmd {role}"
        );
        assert!(
            crate::runners::cline::allow_commands(role, &[])
                .iter()
                .any(|r| r == "backlot guide" || r == "backlot"),
            "cline {role}"
        );
    }
}

/// Field notes 1126 §5: the native-safe shared read-only set reaches
/// **every** role on **every** runner with an allow list — the producer's
/// and writer's included — so a role's `git log` never asks a person.
#[test]
fn every_runner_pre_allows_the_read_only_set_for_every_role() {
    assert!(
        crate::runners::READ_ONLY.contains(&"backlot msg show"),
        "READ_ONLY misses `backlot msg show`"
    );
    for role in ["producer", "director", "writer", "actor-t1-c1"] {
        let claude = crate::runners::claude::allowed_tools("/state/studios/acme-shop", role, &[]);
        let cursor = crate::runners::cursor::allow_rules(role, &[]);
        let cmd = crate::runners::cmd::allow_rules(role, &[]);
        let cline = crate::runners::cline::allow_commands(role, &[]);
        let devin = crate::runners::devin::allow_rules();
        for cmd_name in crate::runners::native_read_only() {
            assert!(
                claude.contains(&format!("Bash({cmd_name} *)")),
                "claude {role} misses `{cmd_name}`"
            );
            assert!(
                cursor.iter().any(|r| r == &format!("Shell({cmd_name})")),
                "cursor {role} misses `{cmd_name}`"
            );
            assert!(
                cmd.iter().any(|r| r == &format!("Shell({cmd_name}:*)")),
                "cmd {role} misses `{cmd_name}`"
            );
            assert!(
                cline.iter().any(|r| r == cmd_name),
                "cline {role} misses `{cmd_name}`"
            );
            assert!(
                devin.iter().any(|r| r == &format!("Exec({cmd_name})")),
                "devin {role} misses `{cmd_name}`"
            );
        }
    }
}

#[test]
fn prompts_carry_binding_seq_rules_and_msg_show() {
    let dir = tmp();
    for gate in [
        backlot_model::event::DesignGate::Off,
        backlot_model::event::DesignGate::Required,
    ] {
        let state = state_with_gate(gate);

        let actor_file = prepare(
            &dir,
            "acme-shop",
            &start(RoleKind::Actor, "actor-t1-c1", Some("t1")),
            &state,
        )
        .unwrap();
        let actor_text = fs::read_to_string(&actor_file).unwrap();
        assert!(
            actor_text.contains("`backlot msg show <seq>`"),
            "actor misses msg show ({gate:?})"
        );
        assert!(
            actor_text.contains("#<seq>") && actor_text.contains("ask the director"),
            "actor misses seq opening / disagreement rule ({gate:?}):\n{actor_text}"
        );

        let director_file = prepare(
            &dir,
            "acme-shop",
            &start(RoleKind::Director, "director", None),
            &state,
        )
        .unwrap();
        let director_text = fs::read_to_string(&director_file).unwrap();
        let director_flat = director_text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            director_text.contains("`backlot msg show <seq>`"),
            "director misses msg show ({gate:?})"
        );
        assert!(
            director_flat.contains("Binding: #<seq>")
                && director_flat.contains("one sentence on what it decided")
                && director_flat.contains("the person's answers")
                && director_flat.contains("producer's supplements")
                && director_flat.contains("signed design")
                && director_flat.contains("findings")
                && director_flat.contains("never as a bare number"),
            "director misses Binding seq rule ({gate:?}):\n{director_text}"
        );

        let producer_file = prepare(
            &dir,
            "acme-shop",
            &start(RoleKind::Producer, "producer", None),
            &state,
        )
        .unwrap();
        let producer_text = fs::read_to_string(&producer_file).unwrap();
        assert!(
            producer_text.contains("`backlot msg show <seq>`"),
            "producer misses msg show ({gate:?})"
        );
        assert!(
            producer_text.contains("Binding: #<seq>"),
            "producer misses Binding seq rule ({gate:?}):\n{producer_text}"
        );

        let writer_file = prepare(
            &dir,
            "acme-shop",
            &start(RoleKind::Writer, "writer", None),
            &state,
        )
        .unwrap();
        let writer_text = fs::read_to_string(&writer_file).unwrap();
        assert!(
            writer_text.contains("`backlot msg show <seq>`"),
            "writer misses msg show ({gate:?})"
        );
        assert!(
            writer_text.contains("Binding: #<seq>"),
            "writer misses Binding seq rule ({gate:?}):\n{writer_text}"
        );
    }
}

/// Nothing that writes is in the shared read-only set: no `git add`,
/// `git commit`, `git push`, `git merge`, and no bare `git branch`
/// family whose prefix would also reach `git branch -D`.
#[test]
fn the_read_only_set_holds_no_writes() {
    for bad in [
        "git add",
        "git commit",
        "git push",
        "git merge",
        "git branch",
        "git reset",
        "git checkout",
        "rm",
    ] {
        assert!(
            !crate::runners::READ_ONLY.contains(&bad),
            "the read-only set holds `{bad}`"
        );
    }
    assert!(crate::runners::READ_ONLY.contains(&"git branch --list"));
    assert!(crate::runners::READ_ONLY.contains(&"git branch --show-current"));
}

fn state_with_gate(design_gate: backlot_model::event::DesignGate) -> StudioState {
    let mut state = state_with_task();
    let mut cfg = studio_config(Vec::new());
    cfg.design_gate = design_gate;
    state.studio = Some(cfg);
    state
}

#[test]
fn actor_template_and_render_stay_byte_identical_across_design_gates() {
    let raw = template(RoleKind::Actor);
    assert_eq!(raw.len(), 8962, "actor.md size drifted");
    assert!(raw.contains(
        "Before `backlot deliver --report <file>` — especially after your session compacted — re-read `{acceptance}` and open again every `Binding: #<seq>` whose exact rule you rely on."
    ));
    assert!(raw.contains("job: <what is running, how far>"));
    assert!(raw.contains(
        "never hand them a `git`, `gh` or other shell command to type instead.\n{/writable}"
    ));
    assert!(!raw.contains("design_gate"));
    assert!(!raw.contains("backlot design"));

    let dir = tmp();
    let st = start(RoleKind::Actor, "actor-t1-c1", Some("t1"));
    let off_state = state_with_gate(backlot_model::event::DesignGate::Off);
    let req_state = state_with_gate(backlot_model::event::DesignGate::Required);

    let off_file = prepare(&dir, "acme-shop", &st, &off_state).unwrap();
    let off_text = fs::read(&off_file).unwrap();
    let off_str = String::from_utf8_lossy(&off_text);
    assert!(off_str.contains("especially after your session compacted"));
    assert!(off_str.contains("open again every `Binding: #<seq>`"));
    let req_file = prepare(&dir, "acme-shop", &st, &req_state).unwrap();
    let req_text = fs::read(&req_file).unwrap();
    assert_eq!(off_text, req_text, "actor prompt must ignore design_gate");
}

#[test]
fn design_gate_required_renders_placeholders_sections_and_commands() {
    let dir = tmp();
    let state = state_with_gate(backlot_model::event::DesignGate::Required);
    let design_v2 = dir.join("design/v2.md").to_string_lossy().into_owned();

    for (kind, role) in [
        (RoleKind::Producer, "producer"),
        (RoleKind::Writer, "writer"),
        (RoleKind::Director, "director"),
    ] {
        let raw = template(kind);
        let section = raw
            .split("{#design_gate}")
            .nth(1)
            .and_then(|rest| rest.split("{/design_gate}").next())
            .unwrap_or_else(|| panic!("{role}.md must contain a {{ #design_gate }} block"));
        assert!(
            section.len() <= 2500,
            "{role}.md design section grew too large ({} bytes)",
            section.len()
        );

        let st = start(kind, role, None);
        let file = prepare(&dir, "acme-shop", &st, &state).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains('{'), "{role} left a placeholder: {text}");
        assert!(
            text.contains(&design_v2),
            "{role} misses {design_v2}: {text}"
        );

        match kind {
            RoleKind::Producer => {
                assert!(!text.contains("wherdr"), "producer must not mention wherdr");
                for want in [
                    "## Opening design discussion (`design_gate = required`)",
                    "`backlot design open`",
                    "`backlot design open --suggest-skip --reason \"<why>\"`",
                    "`backlot design write --slot summary --file <file> --question <json>`",
                    "`backlot design show`",
                    "`backlot design note --from user --text \"...\"`",
                    "`backlot design next`",
                    "Never record the same words",
                    "never run `backlot design sign`",
                    "press `a` on the DECISION card in the Call Sheet or",
                    "`backlot tell user --text <note> --note`",
                ] {
                    assert!(text.contains(want), "producer misses `{want}`:\n{text}");
                }
            }
            RoleKind::Writer => {
                for want in [
                    "## Opening design proposal",
                    "`backlot design write --slot proposal --file <file>`",
                    "`backlot design supplement --file <file> --refs <seq>`",
                ] {
                    assert!(text.contains(want), "writer misses `{want}`:\n{text}");
                }
            }
            RoleKind::Director => {
                for want in [
                    "## Opening buildability review",
                    "`backlot design write --slot buildability --file <file>`",
                    "`--checks-file <toml>`",
                    "`expect = \"<regex>\"`",
                    "`backlot design supplement --file <file> --refs <seq>`",
                ] {
                    assert!(text.contains(want), "director misses `{want}`:\n{text}");
                }
            }
            RoleKind::Actor | RoleKind::Supervisor => unreachable!(),
        }
    }
}

#[test]
fn design_gate_off_omits_design_section_byte_identically() {
    let dir = tmp();
    let state = state_with_gate(backlot_model::event::DesignGate::Off);

    for (kind, role, baseline_len, baseline_tail) in [
        (
            RoleKind::Producer,
            "producer",
            12155usize,
            "`--false-positive` when the stop was a false alarm).\n",
        ),
        (
            RoleKind::Writer,
            "writer",
            5987usize,
            "(`backlot tell user --text <note> --note`).\n",
        ),
        (
            RoleKind::Director,
            "director",
            14772usize,
            "`--false-positive` if the alarm was false).\n",
        ),
    ] {
        let raw = template(kind);
        assert!(
            raw.contains("{#design_gate}"),
            "{role}.md missing {{#design_gate}}"
        );
        assert!(
            raw.contains("{/design_gate}"),
            "{role}.md missing {{/design_gate}}"
        );
        let base = raw.split("{#design_gate}").next().unwrap();
        assert_eq!(
            base.len(),
            baseline_len,
            "{role}.md baseline prefix length shifted"
        );
        assert!(
            base.ends_with(baseline_tail),
            "{role}.md baseline tail shifted"
        );

        let fields = BTreeMap::from([
            ("studio".into(), "acme-shop".into()),
            ("studio_dir".into(), dir.to_string_lossy().into_owned()),
            ("role".into(), role.into()),
            ("task".into(), String::new()),
            ("title".into(), String::new()),
            ("acceptance".into(), String::new()),
            (
                "req_file".into(),
                dir.join("req/v2.md").to_string_lossy().into_owned(),
            ),
            ("req_version".into(), "2".into()),
            ("work".into(), dir.to_string_lossy().into_owned()),
            ("branch".into(), "backlot/acme-shop/integration".into()),
            ("checks".into(), "cargo test".into()),
            ("actor_cap".into(), "3".into()),
            ("design_gate".into(), "off".into()),
            (
                "design_file".into(),
                dir.join("design/v2.md").to_string_lossy().into_owned(),
            ),
            ("repo_notes".into(), String::new()),
            (
                "person_only_actions".into(),
                crate::person_only::rendered_section(false),
            ),
        ]);
        assert_eq!(
            render(raw, &fields),
            render(base, &fields),
            "{role}.md with design_gate=off must render byte-identical to baseline"
        );

        let st = start(kind, role, None);
        let file = prepare(&dir, "acme-shop", &st, &state).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains('{'), "{role} left a brace: {text}");
        assert!(
            !text.contains("Opening design"),
            "{role} leaked design section"
        );
        assert!(!text.contains("backlot design"), "{role} leaked design cmd");
        assert!(text.ends_with(baseline_tail), "{role} tail changed: {text}");
    }
}

#[test]
fn design_gate_required_pre_requirement_avoids_empty_backticks_and_v0() {
    let dir = tmp();
    let mut state = state_with_gate(backlot_model::event::DesignGate::Required);
    state.requirement_version = 0;
    state.tasks.clear();
    let design_dir = dir.join("design").to_string_lossy().into_owned();
    for kind in [RoleKind::Producer, RoleKind::Director] {
        let st = start(kind, kind.name(), None);
        let file = prepare(&dir, "acme-shop", &st, &state).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains('{'), "{kind:?} left a placeholder: {text}");
        assert!(!text.contains("``"), "{kind:?} has empty backticks: {text}");
        let outside_paths = text.replace(&dir.to_string_lossy().into_owned(), "");
        assert!(!outside_paths.contains("v0"), "{kind:?} shows v0: {text}");
        assert!(
            text.contains(&design_dir),
            "{kind:?} misses the design folder: {text}"
        );
    }
}

#[test]
fn director_and_writer_prompts_teach_task_brief_template_canary_and_spine() {
    for (kind, role) in [
        (RoleKind::Director, "director"),
        (RoleKind::Writer, "writer"),
    ] {
        let raw = template(kind);
        assert!(
            raw.contains("## Task brief template"),
            "{role}.md misses task brief template heading"
        );
        for needle in [
            "Goal",
            "Scope",
            "Decided contracts",
            "Explicit No-Gos",
            "Open to actor",
            "Required verification",
            "--depends-on",
            "Architecture Spine (AD-1..k)",
        ] {
            assert!(raw.contains(needle), "{role}.md misses `{needle}`");
        }
        let template_block = raw
            .split("## Task brief template")
            .nth(1)
            .unwrap_or_default()
            .split("\n\n")
            .take(2)
            .collect::<Vec<_>>()
            .join("\n\n");
        assert!(
            template_block.lines().count() <= 25,
            "{role}.md task brief template exceeds 25 lines:\n{template_block}"
        );
    }

    let director = template(RoleKind::Director);
    assert!(
        director.contains("`backlot decide --id AD-<n> --file <file> --notify active-actors`"),
        "director.md misses `backlot decide`"
    );
    assert!(
        director.contains(
            "`backlot repo-note propose --id <slug> --text \"<rule>\" --why \"<evidence>\"`"
        ),
        "director.md misses `backlot repo-note propose`"
    );
}

#[test]
fn actor_prompt_includes_optional_siblings_discoveries_section() {
    let raw = template(RoleKind::Actor);
    assert!(
        raw.contains("## Decisions / Discoveries for siblings"),
        "actor.md misses optional sibling discoveries guidance"
    );
}

#[test]
fn hollywood_allow_list_contains_withdraw_and_cast_dry_run_for_every_runner() {
    for needed in [
        "backlot hollywood withdraw",
        "backlot hollywood coach",
        "backlot studio cast set --dry-run",
        "backlot studio hold",
        "backlot studio unhold",
        "backlot studio park",
        "backlot studio unpark",
    ] {
        assert!(
            crate::runners::claude::hollywood_commands().contains(&needed),
            "claude misses `{needed}`"
        );
        let hw_claude = crate::runners::claude::allowed_tools("/state/hollywood", "hollywood", &[]);
        assert!(
            hw_claude.contains(&format!("Bash({needed} *)")),
            "claude allowed_tools misses `{needed}`: {hw_claude}"
        );
        assert!(
            crate::runners::cmd::allow_rules("hollywood", &[])
                .iter()
                .any(|r| r == &format!("Shell({needed}:*)")),
            "cmd misses `{needed}`"
        );
        assert!(
            crate::runners::cursor::allow_rules("hollywood", &[])
                .iter()
                .any(|r| r == &format!("Shell({needed})")),
            "cursor misses `{needed}`"
        );
        assert!(
            crate::runners::cline::allow_commands("hollywood", &[])
                .iter()
                .any(|r| r == needed),
            "cline misses `{needed}`"
        );
    }
    assert!(
        HOLLYWOOD.contains("backlot hollywood withdraw"),
        "hollywood.md misses withdraw guidance"
    );
    assert!(
        HOLLYWOOD.contains("## Coaching")
            && HOLLYWOOD.contains("unverified_delivery")
            && HOLLYWOOD.contains("rework_spiral")
            && HOLLYWOOD.contains("open_producer_ask")
            && HOLLYWOOD.contains("Never coach actors"),
        "hollywood.md misses coaching guidance"
    );
    assert!(
        crate::hwcli::generate().contains("backlot hollywood withdraw"),
        "hwcli reference misses withdraw"
    );
    assert!(
        HOLLYWOOD.contains("backlot hollywood report \"<headline>\" --ask"),
        "hollywood.md misses --ask guidance"
    );
    assert!(
        HOLLYWOOD.contains("## Drafting a studio")
            && HOLLYWOOD.contains("--member")
            && HOLLYWOOD.contains("--new-repo"),
        "hollywood.md misses --member/--new-repo drafting guidance"
    );
    assert!(
        HOLLYWOOD.contains("finish-studio")
            && HOLLYWOOD.contains("backlot studio hold")
            && HOLLYWOOD.contains("backlot studio unhold")
            && HOLLYWOOD.contains("Never hold a studio on your own initiative"),
        "hollywood.md misses finish-studio / studio hold guidance"
    );
    let generated = crate::hwcli::generate();
    assert!(
        generated.contains("backlot studio hold")
            && generated.contains("backlot studio unhold")
            && generated.contains("finish-studio"),
        "hwcli reference misses studio hold/unhold or finish-studio"
    );
}

#[test]
fn supervision_audit_actor_prompt_uses_verdict_and_director_gets_review_rules() {
    let dir = tmp();
    fs::create_dir_all(dir.path().join("plan")).unwrap();
    fs::write(
        dir.path().join("plan/10-t2-acceptance.md"),
        "Audit range: abc123..def456\n",
    )
    .unwrap();
    let mut state = state_with_task();
    state.studio = Some(StudioConfig {
        roles: RoleConfigs {
            supervisor: Some(backlot_model::event::SupervisorConfig {
                actor: actor(),
                consult_cap: 2,
                review: Default::default(),
            }),
            ..studio_config(Vec::new()).roles
        },
        ..studio_config(Vec::new())
    });
    let mut audit_task = state.tasks["t1"].clone();
    audit_task.id = "t2".into();
    audit_task.title = "Supervise t1 d1".into();
    audit_task.task_kind = "audit".into();
    audit_task.acceptance = "plan/10-t2-acceptance.md".into();
    audit_task.audit_for = Some(backlot_model::state::AuditTarget {
        task: "t1".into(),
        delivery: 1,
        review_seq: 5,
    });
    state.tasks.insert("t2".into(), audit_task);

    let mut audit_st = start(RoleKind::Actor, "actor-t2-c1", Some("t2"));
    audit_st.actor.permission_profile = "readonly".into();
    let rendered_path = prepare(dir.path(), "acme-shop", &audit_st, &state).unwrap();
    let rendered = fs::read_to_string(&rendered_path).unwrap();
    assert!(rendered.contains("backlot verdict"), "{rendered}");
    assert!(rendered.contains("changes-requested"), "{rendered}");
    assert!(rendered.contains("evidence"), "{rendered}");
    assert!(
        rendered.contains("checked out at the delivery's end commit")
            && rendered.contains("delivered code"),
        "audit prompt must tell auditor cwd holds the delivered code:\n{rendered}"
    );
    assert!(
        !rendered.contains("backlot deliver --report"),
        "audit actor prompt must not ask for backlot deliver:\n{rendered}"
    );
    for left in ["{studio}", "{task}", "{permission_profile}", "{acceptance}"] {
        assert!(
            !rendered.contains(left),
            "unresolved placeholder {left} in:\n{rendered}"
        );
    }

    let dir_st = start(RoleKind::Director, "director", None);
    let dir_path = prepare(dir.path(), "acme-shop", &dir_st, &state).unwrap();
    let dir_prompt = fs::read_to_string(&dir_path).unwrap();
    assert!(dir_prompt.contains("pending_supervision"), "{dir_prompt}");
    assert!(dir_prompt.contains("backlot dispute"), "{dir_prompt}");
    assert!(
        dir_prompt.contains("backlot task supervise"),
        "{dir_prompt}"
    );
}

#[test]
fn supervisor_trouble_prompts_render_with_supervisor_and_vanish_without() {
    let dir = tmp();
    let without_sup = state_with_gate(backlot_model::event::DesignGate::Off);
    let mut with_sup = without_sup.clone();
    with_sup.studio.as_mut().unwrap().roles.supervisor =
        Some(backlot_model::event::SupervisorConfig {
            actor: actor(),
            consult_cap: 2,
            review: Default::default(),
        });

    for (kind, role, task) in [
        (RoleKind::Producer, "producer", None),
        (RoleKind::Director, "director", None),
        (RoleKind::Writer, "writer", None),
        (RoleKind::Actor, "actor-t1-c1", Some("t1")),
    ] {
        let st = start(kind, role, task);
        let no_file = prepare(&dir, "acme-shop", &st, &without_sup).unwrap();
        let no_text = fs::read_to_string(&no_file).unwrap();
        assert!(
            !no_text.contains("Consulting the supervisor"),
            "{role}: {no_text}"
        );

        let sup_file = prepare(&dir, "acme-shop", &st, &with_sup).unwrap();
        let sup_text = fs::read_to_string(&sup_file).unwrap();
        assert!(sup_text.contains("not ask for"), "{role}: {sup_text}");
        assert!(
            sup_text.contains("obeying it blindly"),
            "{role}: {sup_text}"
        );
    }

    let sup_st = start(RoleKind::Supervisor, "supervisor", None);
    let sup_file = prepare(&dir, "acme-shop", &sup_st, &with_sup).unwrap();
    let sup_text = fs::read_to_string(&sup_file).unwrap();
    assert!(sup_text.contains("from `stage`"), "{sup_text}");
    assert!(sup_text.contains("concrete next step"), "{sup_text}");
    assert!(
        sup_text.contains("backlot tell <role> --answer <seq> --file <file>"),
        "{sup_text}"
    );
}

#[test]
fn actor_check_run_appears_only_when_checks_declared() {
    const LINE: &str = "Use `backlot check-run` (or `backlot check-run <name>`) for declared checks — only they run without the role guard; never copy a check's `run` into your shell. It prints a one-line `PASS` summary with the saved log path (a concise excerpt on `FAIL`); pass `--verbose` for the full tail. Open the log only for the part you need.";
    let dir = tmp();

    let no_checks_state = state_with_gate(backlot_model::event::DesignGate::Off);
    let mut with_checks_state = state_with_gate(backlot_model::event::DesignGate::Off);
    with_checks_state.studio.as_mut().unwrap().checks = vec![backlot_model::event::CheckDecl {
        name: "unit".into(),
        run: "cargo test".into(),
        timeout_s: 300,
        expect: None,
        min_matches: None,
        origin: backlot_model::event::CheckOrigin::Cast,
    }];

    let writable = start(RoleKind::Actor, "actor-t1-c1", Some("t1"));
    let mut readonly = start(RoleKind::Actor, "actor-t2-c1", Some("t2"));
    readonly.actor.permission_profile = "readonly".into();

    let no_checks_text =
        fs::read_to_string(prepare(&dir, "acme-shop", &writable, &no_checks_state).unwrap())
            .unwrap();
    assert!(
        !no_checks_text.contains("backlot check-run"),
        "check-less actor prompt must omit check-run: {no_checks_text}"
    );
    assert!(!no_checks_text.contains("{#checks}") && !no_checks_text.contains("{/checks}"));

    let with_checks_text =
        fs::read_to_string(prepare(&dir, "acme-shop", &writable, &with_checks_state).unwrap())
            .unwrap();
    let flat = with_checks_text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        flat.contains(LINE),
        "checked actor prompt missing check-run instruction:\n{with_checks_text}"
    );
    assert!(!with_checks_text.contains("{#checks}") && !with_checks_text.contains("{/checks}"));

    let readonly_text =
        fs::read_to_string(prepare(&dir, "acme-shop", &readonly, &with_checks_state).unwrap())
            .unwrap();
    assert!(
        !readonly_text.contains("backlot check-run"),
        "readonly actor prompt must omit check-run: {readonly_text}"
    );
}

#[test]
fn director_prompt_covers_check_run_and_task_sizing() {
    let dir = tmp();
    let st = start(RoleKind::Director, "director", None);
    let no_checks = state_with_gate(backlot_model::event::DesignGate::Off);
    let bare = fs::read_to_string(prepare(&dir, "acme-shop", &st, &no_checks).unwrap()).unwrap();
    assert!(
        !bare.contains("backlot check-run"),
        "check-less director prompt must omit check-run: {bare}"
    );
    assert!(!bare.contains("{#checks}") && !bare.contains("{/checks}"));
    let mut state = state_with_gate(backlot_model::event::DesignGate::Off);
    state.studio.as_mut().unwrap().checks = vec![backlot_model::event::CheckDecl {
        name: "unit".into(),
        run: "cargo test".into(),
        timeout_s: 300,
        expect: None,
        min_matches: None,
        origin: backlot_model::event::CheckOrigin::Cast,
    }];
    let text = fs::read_to_string(prepare(&dir, "acme-shop", &st, &state).unwrap()).unwrap();
    assert!(!text.contains("{#checks}") && !text.contains("{/checks}"));
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        flat.contains("Use `backlot check-run` (or `backlot check-run <name>`) for declared checks — only they run without the role guard; never copy a check's `run` into your shell. It prints a one-line `PASS` summary with the saved log path (a concise excerpt on `FAIL`); pass `--verbose` for the full tail. Open the log only for the part you need."),
        "director misses check-run guidance:\n{text}"
    );
    assert!(
        flat.contains("200 tool calls"),
        "misses ~200 tool calls: {text}"
    );
    assert!(
        flat.contains("4–6 files") || flat.contains("4-6 files"),
        "misses 4-6 files guidance: {text}"
    );
    assert!(
        flat.contains("--depends-on"),
        "misses --depends-on prerequisite guidance: {text}"
    );
    assert!(
        flat.contains("targeted test command"),
        "misses targeted test command guidance: {text}"
    );
    assert!(
        flat.contains("Name `backlot check-run <name>` or in-role-safe targeted commands"),
        "misses declared-check verification guidance: {text}"
    );
    assert!(
        flat.contains("never a bare workspace test"),
        "misses workspace-test warning: {text}"
    );
}

/// A machine view with explicit `repo_notes`, so a test controls whether the
/// repo-notes reference renders (S1-a).
fn machine_view_with_notes(
    start: &Start,
    state: &StudioState,
    repo_notes: Option<String>,
) -> PromptView {
    machine_view(
        Path::new("/home/user/sdir"),
        "/home/user/work",
        "/home/user/mirror/studio",
        start,
        state,
        repo_notes,
    )
}

/// Member data has its own `# repository added` notice, so the prompt hash
/// ignores it — while the actor prompt still names the members (S1-a).
#[test]
fn member_data_is_excluded_from_the_prompt_hash_but_still_rendered() {
    let dir = tmp();
    // Production populates `Start.members` from the studio config, so the
    // exclusion must hold for the start's member list too, not just the
    // `{members}` field (S1-a rework S1).
    let member_start = |name: &str| {
        let mut st = start(RoleKind::Actor, "actor-t1-c1", Some("t1"));
        st.members = vec![format!(
            "/home/user/state/studios/acme-shop/workspace/{name}"
        )];
        st
    };
    let member_state = |name: &str| {
        let mut state = state_with_task();
        let mut cfg = studio_config(Vec::new());
        cfg.members = vec![format!(
            "/home/user/state/studios/acme-shop/workspace/{name}"
        )];
        state.studio = Some(cfg);
        state
    };

    let alpha = member_start("alpha");
    let beta = member_start("beta");
    let ha = prepare_hashed(&dir, "acme-shop", &alpha, &member_state("alpha")).unwrap();
    let hb = prepare_hashed(&dir, "acme-shop", &beta, &member_state("beta")).unwrap();

    assert_eq!(ha.hash, hb.hash, "member data must not change the hash");
    let text = fs::read_to_string(&hb.file).unwrap();
    assert!(text.contains("member repositories are: beta"), "{text}");
    assert!(
        text.contains("one worktree per member repository"),
        "{text}"
    );
}

/// The repo-notes reference has its own notice, so the hash ignores its
/// presence and path — while the role still reads the notes file (S1-a).
#[test]
fn repo_notes_reference_is_excluded_from_the_prompt_hash_but_still_rendered() {
    let state = state_with_task();
    let st = start(RoleKind::Director, "director", None);
    let without = machine_view_with_notes(&st, &state, None);
    let with = machine_view_with_notes(
        &st,
        &state,
        Some("/home/user/mirror/studio/repo-notes.md".into()),
    );

    assert_eq!(
        prompt_hash("acme-shop", &st, &state, &without),
        prompt_hash("acme-shop", &st, &state, &with),
        "the repo-notes reference must not change the hash"
    );

    let visible_with = render_prompt("acme-shop", &st, &state, &with);
    assert!(
        visible_with.contains("Repo notes approved by the person"),
        "the role must still be told to read the notes: {visible_with}"
    );
    let visible_without = render_prompt("acme-shop", &st, &state, &without);
    assert!(!visible_without.contains("Repo notes approved"));
}

/// Decisions/AD text is not a rendered prompt input: it reaches roles as
/// `purpose = decision` messages and a derived `decisions/current.md`. A byte
/// change there cannot move the hash, and the derived file keeps its own
/// content (S1-a).
#[test]
fn a_decision_file_change_does_not_change_the_prompt_hash() {
    let dir = tmp();
    let decisions = dir.path().join("decisions/current.md");
    fs::create_dir_all(decisions.parent().unwrap()).unwrap();
    fs::write(&decisions, "# Decisions\n\n## AD-1\nalpha\n").unwrap();

    let state = state_with_task();
    let st = start(RoleKind::Director, "director", None);
    let before = prepare_hashed(&dir, "acme-shop", &st, &state).unwrap().hash;

    fs::write(&decisions, "# Decisions\n\n## AD-1\nbeta\n").unwrap();
    let after = prepare_hashed(&dir, "acme-shop", &st, &state).unwrap().hash;

    assert_eq!(before, after, "decisions/AD text is not a prompt input");
    assert!(
        fs::read_to_string(&decisions).unwrap().contains("beta"),
        "the decision file and its message-based notice path are untouched"
    );
}

/// A non-excluded rendered input — here the task title — still changes the
/// hash, so the exclusion is not a blanket skip (S1-a).
#[test]
fn non_excluded_rendered_input_changes_the_prompt_hash() {
    let base = state_with_task();
    let mut changed = state_with_task();
    changed.tasks.get_mut("t1").unwrap().title = "front pagf".into();
    let st = start(RoleKind::Actor, "actor-t1-c1", Some("t1"));

    let ha = prompt_hash(
        "acme-shop",
        &st,
        &base,
        &machine_view_with_notes(&st, &base, None),
    );
    let hb = prompt_hash(
        "acme-shop",
        &st,
        &changed,
        &machine_view_with_notes(&st, &changed, None),
    );
    assert_ne!(ha, hb, "task content is not excluded");
}

/// The member-data exclusion must not suppress the `# repository added`
/// notice (S1-a).
#[test]
fn member_addition_notice_still_fires() {
    let dir = tmp();
    let mut state = state_with_task();
    state.studio = Some(studio_config(Vec::new()));
    state
        .member_additions
        .push(backlot_model::state::MemberAddedRecord {
            seq: 42,
            name: "beta".into(),
            path: "/home/user/state/studios/acme-shop/workspace/beta".into(),
            source: None,
            git_ref: None,
            base_sha: String::new(),
            new_repo: false,
            reason: "grow".into(),
            card: None,
        });
    let owed = crate::notices::owed(&state, &dir);
    let member: Vec<_> = owed.iter().filter(|n| n.label == "member").collect();
    assert!(
        member
            .iter()
            .any(|n| n.body.contains("# repository added") && n.body.contains("beta")),
        "the repository-added notice must still fire: {member:?}"
    );
}

/// A template edit that only moves or removes an excluded placeholder still
/// changes the hash, because the input always carries the template bytes; the
/// excluded field's *value* does not (S1-a rework D1).
#[test]
fn moving_an_excluded_placeholder_changes_the_prompt_hash() {
    let state = state_with_task();
    let st = start(RoleKind::Actor, "actor-t1-c1", Some("t1"));
    let view = machine_view_with_notes(&st, &state, None);
    let hashed = |tpl: &str| prompt_hash_for_template(tpl, "acme-shop", &st, &state, &view);

    let before = hashed("head\n{members}\ntail");
    assert_ne!(
        before,
        hashed("head\n\ntail {members}"),
        "moving an excluded placeholder must change the hash"
    );
    assert_ne!(
        before,
        hashed("head\n\ntail"),
        "removing an excluded placeholder must change the hash"
    );
}

/// A field placeholder inside a stripped `{#tag}` block is not rendered, so a
/// change to its value must not move the hash (S1-a rework S2).
#[test]
fn a_stripped_block_field_does_not_change_the_prompt_hash() {
    let base = state_with_task();
    let mut changed = state_with_task();
    changed.requirement_version = 3;
    let st = start(RoleKind::Director, "director", None);
    let hash = |tpl: &str, state: &StudioState| {
        let view = machine_view_with_notes(&st, state, None);
        prompt_hash_for_template(tpl, "acme-shop", &st, state, &view)
    };

    // `director.md` keeps `{design_file}` inside `{#design_gate}`, which is off
    // here, so a requirement bump moves `design_file` without rendering it.
    let gated = "intro\n{#design_gate}design {design_file}{/design_gate}\nend";
    assert_eq!(
        hash(gated, &base),
        hash(gated, &changed),
        "an unrendered block field must not change the hash"
    );

    let rendered = "intro\ndesign {design_file}\nend";
    assert_ne!(
        hash(rendered, &base),
        hash(rendered, &changed),
        "the same field must change the hash when it is rendered"
    );
}

/// The real director template keeps the design file inside `{#design_gate}`,
/// which is off by default, so a requirement bump moves only unrendered fields
/// and must leave the hash equal (S1-a rework S2).
#[test]
fn requirement_bump_does_not_move_a_director_hash_when_design_gate_is_off() {
    let base = state_with_task();
    let mut changed = state_with_task();
    changed.requirement_version = 3;
    let st = start(RoleKind::Director, "director", None);
    let hash = |state: &StudioState| {
        let view = machine_view_with_notes(&st, state, None);
        prompt_hash("acme-shop", &st, state, &view)
    };
    assert_eq!(
        hash(&base),
        hash(&changed),
        "req/design fields are unrendered here, so the hash must not move"
    );
}

/// The D9 regression: a director advises a user-owned prompt; it is
/// never told to approve anything or open a free-form question about it.
#[test]
fn director_prompt_advises_instead_of_approving_prompts() {
    let text = include_str!("../prompts/director.md");
    let start = text.find("## Permission prompts (D9)").expect("D9 section");
    let section = &text[start..];
    assert!(!section.contains("backlot approve"), "{section}");
    assert!(
        section.contains("backlot ask --prompt <role> --advise allow"),
        "{section}"
    );
    assert!(section.contains("never open a free-form ask"), "{section}");
}

/// W0-S1: a passing audit report must be substantive, and readonly auditors
/// learn that `--report -` stdin needs no file write so a refused write never
/// becomes a placeholder.
#[test]
fn supervisor_audit_prompt_requires_a_substantive_pass_report() {
    let audit = include_str!("../prompts/supervisor_audit.md");
    for want in [
        "A `pass` report must be substantive",
        "the behavior you verified",
        "hunks you read",
        "tests/checks you inspected",
        "one-word, empty or placeholder",
        "`probe` is refused by `backlot verdict`",
        "`--report -` reads the body from",
        "A cancelled editor or a refused `touch` is not a reason to submit",
    ] {
        assert!(audit.contains(want), "supervisor_audit.md misses `{want}`");
    }
}

/// S7-1b A+B prompt and skill rules: supervisor audit evidence/sampling,
/// director `d >= 2` delta review & no polling, actor linear rework commits,
/// matching SKILL.md summary, and no unshipped CLI flags.
#[test]
fn s7_1b_prompts_and_skill_encode_a_and_b_rules_without_unshipped_flags() {
    let audit = include_str!("../prompts/supervisor_audit.md");
    for want in [
        "Audit evidence and sampling rule",
        "task.checked",
        "checks/*.log",
        "Targeted read-only runs",
        "100%",
        ">= 5",
        ">= 2",
        "prior supervision audit",
        "first supervision audit",
        "full delivery commit range",
        "Stage-verified evidence (factual)",
    ] {
        assert!(audit.contains(want), "supervisor_audit.md misses {want}");
    }

    let director = template(RoleKind::Director);
    for want in [
        "Scoped `d >= 2` delta review",
        "## Rework delta",
        "Fast path: director already accepted",
        "Do not poll `backlot status`",
        "supervision-passed",
    ] {
        assert!(director.contains(want), "director.md misses {want}");
    }

    let actor = template(RoleKind::Actor);
    for want in [
        "Keep rework (`d >= 2`) history linear",
        "git commit --amend",
        "git rebase",
    ] {
        assert!(actor.contains(want), "actor.md misses {want}");
    }

    let skill = include_str!("../../../skills/backlot/SKILL.md");
    for want in [
        "Linear `d >= 2` rework commits",
        "Scoped `d >= 2` delta review",
        "No post-accept polling",
        "Supervisor audit evidence & sampling",
        "supervision-passed",
        "prior supervision audit",
        "first supervision audit",
        "full delivery commit range",
        "Stage-verified evidence (factual)",
    ] {
        assert!(skill.contains(want), "SKILL.md misses {want}");
    }

    for (name, doc) in [
        ("supervisor_audit.md", audit),
        ("director.md", director),
        ("actor.md", actor),
        ("SKILL.md", skill),
    ] {
        let forbidden = "check-run --";
        assert!(
            !doc.contains(forbidden),
            "{name} contains unshipped CLI flag `{forbidden}`"
        );
    }
}

/// S7-3c E+F prompt and skill rules: check-run subsets + `verify_auto_allow`,
/// `$ROLE_SCRATCH_DIR` (never `BACKLOT_SCRATCH_DIR`), `Allowed alternatives:`,
/// and `STOP: refused 3 times` loop halt.
#[test]
fn s7_3c_prompts_and_skill_encode_e_and_f_rules() {
    let audit = include_str!("../prompts/supervisor_audit.md");
    let skill = include_str!("../../../skills/backlot/SKILL.md");
    for (name, doc) in [
        ("actor.md", template(RoleKind::Actor)),
        ("director.md", template(RoleKind::Director)),
        ("writer.md", template(RoleKind::Writer)),
        ("supervisor_audit.md", audit),
        ("SKILL.md", skill),
    ] {
        for want in [
            "backlot check-run <name> -- <subset>",
            "verify_auto_allow = true",
            "$ROLE_SCRATCH_DIR",
            "Allowed alternatives:",
            "STOP: refused 3 times",
        ] {
            assert!(doc.contains(want), "{name} misses `{want}`");
        }
        for forbidden in ["BACKLOT_SCRATCH_DIR", "check-run --"] {
            assert!(!doc.contains(forbidden), "{name} contains `{forbidden}`");
        }
    }
}

/// S7-5b Direction C: the director and the auditor both learn
/// `--follow-ups`, while the audit brief keeps director items hidden.
#[test]
fn s7_5b_prompts_and_skill_document_accept_with_follow_ups() {
    let audit = include_str!("../prompts/supervisor_audit.md");
    let director = template(RoleKind::Director);
    let skill = include_str!("../../../skills/backlot/SKILL.md");
    for (name, doc) in [
        ("supervisor_audit.md", audit),
        ("director.md", director),
        ("SKILL.md", skill),
    ] {
        assert!(
            doc.contains("--follow-ups <file>"),
            "{name} misses the flag"
        );
    }
    for want in ["hidden from this brief", "never inspect or reconstruct"] {
        assert!(audit.contains(want), "supervisor_audit.md misses {want}");
    }
    for want in ["medium` or `high`", "`<task>-fu<n>`", "studio finish"] {
        assert!(director.contains(want), "director.md misses {want}");
    }
    for want in ["Accept with follow-ups", "final acceptance"] {
        assert!(skill.contains(want), "SKILL.md misses {want}");
    }
}

/// AD-10 / W0-M1: all five role prompts carry the same plain-language
/// reporting rule, and the two number-first rules are gone.
#[test]
fn plain_language_reports_rule_is_in_every_role_prompt() {
    // `prompts.rs` includes these files through the five private role
    // constants (`PRODUCER`, `DIRECTOR`, `WRITER`, `SUPERVISOR`, `ACTOR`);
    // the constants are module-private, so read the same files here.
    let prompts = [
        ("producer.md", include_str!("../prompts/producer.md")),
        ("director.md", include_str!("../prompts/director.md")),
        ("writer.md", include_str!("../prompts/writer.md")),
        ("supervisor.md", include_str!("../prompts/supervisor.md")),
        ("actor.md", include_str!("../prompts/actor.md")),
    ];
    const RULE: &str = concat!(
        "Every internal report — delivery report, review conclusion, wave or node ",
        "report, tell, progress, stage notice — opens with one or two plain-language ",
        "sentences saying what behavior changed, what now happens, and what the reader ",
        "should do, before any ids, file paths or commit SHAs. Write a ledger citation ",
        "as `Binding: #<seq> (one sentence on what it decided)`, never as a bare ",
        "number, and explain every id or abbreviation the first time it appears."
    );
    for (name, prompt) in prompts {
        let flat = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flat.contains(RULE),
            "{name} misses the shared plain-language report rule"
        );
        assert!(
            !flat.contains("(<one-line what>)"),
            "{name} still cites a ledger entry as a bare number"
        );
        for old in [
            "`Binding: #<seq> (<one-line what>)` instead of retelling it",
            "`Binding: #<seq> (<one-line what>)` instead of retelling them",
            "A report or a blocked review opens with what was found (with its numbers)",
        ] {
            assert!(!flat.contains(old), "{name} still carries `{old}`");
        }
    }
}
