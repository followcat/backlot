//! Focused tests for the actor studio-orientation section (S1-b): content,
//! cap and truncation, hash neutrality for approved notes, and role scoping.

use std::fs;
use std::path::Path;

use backlot_model::event::CheckDecl;
use backlot_model::testkit;

use crate::actor_orientation::{
    ApprovedNote, ORIENTATION_CAP_BYTES, load_approved_notes, render_section,
};
use crate::prompts;
use crate::reconcile::{RoleKind, Start};
use crate::test_support::TestDir;

fn declared_checks() -> Vec<CheckDecl> {
    let prefix = r#"RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR="$HOME/.cache/backlot-target" "$HOME/.cargo/bin/cargo""#;
    vec![
        CheckDecl::new("fmt", format!("{prefix} fmt --all -- --check"), 1200),
        CheckDecl::new(
            "clippy",
            format!(
                "{prefix} clippy -p backlot-model -p backlot-stage --all-targets -- -D warnings"
            ),
            1200,
        ),
        CheckDecl::new(
            "model-tests",
            format!("{prefix} test -p backlot-model"),
            1200,
        ),
    ]
}

fn note(body: &str) -> ApprovedNote {
    ApprovedNote {
        repo: "acme-shop".into(),
        entry_id: "dev-setup".into(),
        body: body.into(),
    }
}

#[test]
fn orientation_covers_entry_points_checks_conventions_and_all_four_traps() {
    let rendered = render_section(
        &declared_checks(),
        &[note("Use focused tests. Keep fixtures neutral.")],
    );
    let text = rendered.text;
    assert!(text.len() <= ORIENTATION_CAP_BYTES);
    for want in [
        "## Studio orientation",
        "acceptance file and requirement",
        "`backlot status`",
        "`backlot guide <topic>`",
        "small, in English, and conventional",
        "`fmt` (`backlot check-run fmt`)",
        "`clippy` (`backlot check-run clippy`)",
        "`model-tests` (`backlot check-run model-tests`)",
        "env-prefixed absolute-path cargo",
        "Command Code permission prompts",
        "RUSTUP_TOOLCHAIN=1.100.0",
        "failures appearing only on another toolchain are not evidence",
        "no private data in code, fixtures, docs, logs or reports",
        "no real studio, host or user names, home paths, tokens or emails",
        "`host-a`, `alice`, `/home/user`",
        "`CARGO_TARGET_DIR` such as `$HOME/.cache/backlot-target`",
        "stale rlibs across worktrees",
        "touch or refresh the relevant source and rebuild",
        "Never inspect or clean the shared cache directly",
        "- acme-shop/dev-setup: Use focused tests. Keep fixtures neutral.",
    ] {
        assert!(text.contains(want), "orientation misses `{want}`:\n{text}");
    }
}

#[test]
fn orientation_hard_cap_truncates_a_large_approved_notes_fixture() {
    let large = format!("{}é", "long neutral note ".repeat(400));
    let notes = vec![
        note(&large),
        ApprovedNote {
            repo: "acme-shop".into(),
            entry_id: "second-note".into(),
            body: "This entry is beyond the cap.".into(),
        },
    ];
    let text = render_section(&declared_checks(), &notes).text;
    assert!(
        text.len() <= ORIENTATION_CAP_BYTES,
        "orientation is {} bytes, cap {ORIENTATION_CAP_BYTES}",
        text.len()
    );
    assert!(text.contains("…[truncated]"), "{text}");
    assert!(text.contains("## Studio orientation"), "{text}");
    assert!(text.contains("stale rlibs across worktrees"), "{text}");
    assert!(!text.contains("This entry is beyond the cap."), "{text}");
}

#[test]
fn orientation_hard_cap_also_covers_long_dynamic_assignment_values() {
    let mut checks = declared_checks();
    checks[0].run = format!(
        "RUSTUP_TOOLCHAIN={} CARGO_TARGET_DIR={} cargo fmt --check",
        "1.100.".repeat(80),
        "/home/user/".repeat(120)
    );
    let text = render_section(&checks, &[note("alpha")]).text;
    assert!(
        text.len() <= ORIENTATION_CAP_BYTES,
        "orientation is {} bytes, cap {ORIENTATION_CAP_BYTES}",
        text.len()
    );
}

#[test]
fn orientation_truncation_is_utf8_safe_and_notes_cannot_inject_placeholders() {
    let unicode = render_section(&declared_checks(), &[note(&"é".repeat(1_000))]).text;
    assert!(unicode.len() <= ORIENTATION_CAP_BYTES);
    assert!(unicode.contains("…[truncated]"), "{unicode}");

    let injected = render_section(&declared_checks(), &[note("literal {work} and {studio}")]).text;
    assert!(
        injected.contains("literal (work) and (studio)"),
        "curly braces must not survive into the outer prompt substitution:\n{injected}"
    );
}

#[test]
fn orientation_hash_input_ignores_note_content_but_not_checks() {
    let checks = declared_checks();
    let alpha = render_section(&checks, &[note("alpha note")]);
    let beta = render_section(&checks, &[note("beta note")]);
    assert_ne!(alpha.text, beta.text);
    assert_eq!(
        alpha.hash_input, beta.hash_input,
        "approved-note content must stay hash-neutral"
    );

    let mut other_checks = checks.clone();
    other_checks[0].name = "fmt-other".into();
    let other = render_section(&other_checks, &[note("alpha note")]);
    assert_ne!(
        alpha.hash_input, other.hash_input,
        "declared-check data is not notice-backed and must move the hash input"
    );
}

fn actor_start(repo: &str) -> Start {
    Start {
        role: "actor-t1-c1".into(),
        kind: RoleKind::Actor,
        task: Some("t1".into()),
        terminal: "bl-acme-shop-actor-t1-c1".into(),
        actor: testkit::actor("a"),
        repo: repo.into(),
        members: Vec::new(),
        no_git: false,
        resume: None,
    }
}

fn fixture(
    base: &TestDir,
    checks: Vec<CheckDecl>,
) -> (
    String,
    backlot_model::state::StudioState,
    std::path::PathBuf,
) {
    let repo_dir = base.join("acme-shop");
    fs::create_dir_all(&repo_dir).unwrap();
    let repo = crate::args_studio::canonical_repo(repo_dir.to_str().unwrap());
    let mut state = testkit::base_state();
    let studio = state.studio.as_mut().unwrap();
    studio.repo = repo.clone();
    studio.checks = checks;
    let sdir = base.join("studios/acme-shop");
    fs::create_dir_all(&sdir).unwrap();
    (repo, state, sdir)
}

fn write_notes_file(base: &Path, repo: &str, contents: &str) {
    let notes_dir = base.join("repo-notes");
    fs::create_dir_all(&notes_dir).unwrap();
    let path = notes_dir.join(format!(
        "{}.md",
        backlot_model::repo_notes::repo_hash_prefix(repo)
    ));
    fs::write(path, contents).unwrap();
}

fn write_notes(base: &Path, repo: &str, body: &str) {
    write_notes_file(
        base,
        repo,
        &format!("# Repo Notes: {repo}\n\n## dev-setup\n<!-- card c1 -->\n{body}\n"),
    );
}

#[test]
fn approved_notes_come_from_member_sources_with_their_selected_entries() {
    let base = TestDir::new("backlot-orientation-note-selection-test");
    let alpha_src_dir = base.join("alpha-src");
    let beta_src_dir = base.join("beta-src");
    let alpha_work_dir = base.join("workspace/alpha");
    let beta_work_dir = base.join("workspace/beta");
    for dir in [
        &alpha_src_dir,
        &beta_src_dir,
        &alpha_work_dir,
        &beta_work_dir,
    ] {
        fs::create_dir_all(dir).unwrap();
    }
    let alpha_src = crate::args_studio::canonical_repo(alpha_src_dir.to_str().unwrap());
    let beta_src = crate::args_studio::canonical_repo(beta_src_dir.to_str().unwrap());
    let alpha_work = crate::args_studio::canonical_repo(alpha_work_dir.to_str().unwrap());
    let beta_work = crate::args_studio::canonical_repo(beta_work_dir.to_str().unwrap());

    let mut state = testkit::base_state();
    let studio = state.studio.as_mut().unwrap();
    studio.members = vec![alpha_work.clone(), beta_work.clone()];
    for (seq, name, path, source) in [
        (10, "alpha", alpha_work.clone(), alpha_src.clone()),
        (11, "beta", beta_work.clone(), beta_src.clone()),
    ] {
        state
            .member_additions
            .push(backlot_model::state::MemberAddedRecord {
                seq,
                name: name.into(),
                path,
                source: Some(source),
                git_ref: None,
                base_sha: String::new(),
                new_repo: false,
                reason: "test".into(),
                card: None,
            });
    }
    let sdir = base.join("studios/acme-shop");
    fs::create_dir_all(&sdir).unwrap();

    write_notes_file(
        &base,
        &alpha_src,
        &format!(
            "# Repo Notes: {alpha_src}\n\n## z-entry\n<!-- card c1 -->\nalpha z body\n\n## a-entry\n<!-- card c2 -->\nalpha a body\ncontinues here\n"
        ),
    );
    write_notes_file(
        &base,
        &beta_src,
        &format!("# Repo Notes: {beta_src}\n\n## beta-entry\n<!-- card c3 -->\nbeta body\n"),
    );
    write_notes(
        &base,
        &alpha_work,
        "workspace worktree decoy must not be selected",
    );
    write_notes(&base, "/home/user/unrelated", "unrelated repo decoy");

    let notes = load_approved_notes(&sdir, &state, "/home/user/fallback").unwrap();
    let flattened: Vec<(&str, &str, &str)> = notes
        .iter()
        .map(|n| (n.repo.as_str(), n.entry_id.as_str(), n.body.as_str()))
        .collect();
    assert_eq!(
        flattened,
        vec![
            ("alpha-src", "a-entry", "alpha a body continues here"),
            ("alpha-src", "z-entry", "alpha z body"),
            ("beta-src", "beta-entry", "beta body"),
        ],
        "member notes must come once from their real source repos, with each selected entry flattened"
    );
}

fn render_actor(
    base: &TestDir,
) -> (
    String,
    String,
    backlot_model::state::StudioState,
    std::path::PathBuf,
) {
    let (repo, state, sdir) = fixture(base, declared_checks());
    let file = prompts::prepare(&sdir, "acme-shop", &actor_start(&repo), &state).unwrap();
    let text = fs::read_to_string(file).unwrap();
    (repo, text, state, sdir)
}

#[test]
fn actor_prompt_inlines_flattened_notes_once_and_caps_the_section() {
    let base = TestDir::new("backlot-orientation-test");
    fs::create_dir_all(base.join("acme-shop")).unwrap();
    write_notes(
        &base,
        &crate::args_studio::canonical_repo(base.join("acme-shop").to_str().unwrap()),
        "Use focused tests.\nKeep fixtures neutral.",
    );
    let (_repo, text, _state, _sdir) = render_actor(&base);

    let start = text.find("## Studio orientation").unwrap();
    let next = text.find("- A task, a message").unwrap();
    assert!(
        start < next,
        "orientation is not before the actor rules:\n{text}"
    );
    let section = &text[start..next];
    assert!(
        section.len() <= ORIENTATION_CAP_BYTES,
        "orientation section is {} bytes",
        section.len()
    );
    assert!(
        section.contains("- acme-shop/dev-setup: Use focused tests. Keep fixtures neutral."),
        "note was not flattened inline:\n{section}"
    );
    assert!(!section.contains("# Repo Notes:"), "{section}");
    assert!(!section.contains("repo-notes.md"), "{section}");
    assert!(
        text[..start].ends_with("\n\n"),
        "prefix spacing changed:\n{text}"
    );
}

#[test]
fn actor_prompt_hash_ignores_note_edits_but_not_check_edits() {
    let base = TestDir::new("backlot-orientation-hash-test");
    let (repo, state, sdir) = fixture(&base, declared_checks());
    write_notes(&base, &repo, "alpha note");
    let first = prompts::prepare_hashed(&sdir, "acme-shop", &actor_start(&repo), &state).unwrap();

    write_notes(&base, &repo, "beta note with different bytes");
    let second = prompts::prepare_hashed(&sdir, "acme-shop", &actor_start(&repo), &state).unwrap();
    assert_eq!(
        first.hash, second.hash,
        "approved-note content must not move prompt_hash"
    );
    let visible = fs::read_to_string(&second.file).unwrap();
    assert!(
        visible.contains("beta note with different bytes"),
        "{visible}"
    );

    let mut changed = state.clone();
    changed.studio.as_mut().unwrap().checks[0].name = "fmt-other".into();
    let third = prompts::prepare_hashed(&sdir, "acme-shop", &actor_start(&repo), &changed).unwrap();
    assert_ne!(
        second.hash, third.hash,
        "declared-check data must still move prompt_hash"
    );
}

#[test]
fn machine_actor_view_reads_the_hub_note_store_and_renders_machine_paths() {
    let base = TestDir::new("backlot-orientation-machine-test");
    let (repo, state, sdir) = fixture(&base, declared_checks());
    write_notes(&base, &repo, "machine note alpha");
    let st = actor_start(&repo);
    let view = crate::prompts::machine_view(
        &sdir,
        "/home/user/machine/work/t1",
        "/home/user/machine/studio",
        &st,
        &state,
        None,
    );
    let text = crate::prompts::render_prompt("acme-shop", &st, &state, &view);
    assert!(
        text.contains("- acme-shop/dev-setup: machine note alpha"),
        "machine actor misses the hub's approved note:\n{text}"
    );
    assert!(text.contains("/home/user/machine/work/t1"), "{text}");
    assert!(!text.contains("repo-notes.md"), "{text}");
}

#[test]
fn non_actor_prompts_do_not_get_the_actor_orientation() {
    let base = TestDir::new("backlot-orientation-roles-test");
    let (_repo, state, sdir) = fixture(&base, declared_checks());
    for (kind, role) in [
        (RoleKind::Producer, "producer"),
        (RoleKind::Director, "director"),
        (RoleKind::Writer, "writer"),
    ] {
        let mut st = actor_start("/home/user/acme-shop");
        st.kind = kind;
        st.role = role.into();
        st.task = None;
        let file = prompts::prepare(&sdir, "acme-shop", &st, &state).unwrap();
        let text = fs::read_to_string(file).unwrap();
        assert!(
            !text.contains("## Studio orientation"),
            "{role} unexpectedly carries actor orientation:\n{text}"
        );
        assert!(
            !crate::prompts::template(kind).contains("{orientation}"),
            "{role}.md carries the actor orientation placeholder"
        );
    }
}
