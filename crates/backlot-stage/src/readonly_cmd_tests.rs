//! Table-driven tests for the provably read-only command classifier.

use std::fs;
use std::path::PathBuf;

use crate::readonly_cmd::{check_command, roots};
use crate::test_support::TestDir;

struct Fx {
    _dir: TestDir,
    cwd: PathBuf,
    roots: Vec<PathBuf>,
    home: PathBuf,
}

fn fixture() -> Fx {
    let dir = TestDir::new("backlot-readonly-test");
    let studio = dir.join("studio");
    let repo = dir.join("repo");
    let role = studio.join("roles/actor-t1-c1");
    let work = studio.join("work/t1");
    for d in [&studio, &repo, &role, &work] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(work.join("f.txt"), "x\n").unwrap();
    fs::write(repo.join("repo.txt"), "x\n").unwrap();
    fs::write(work.join("archive.tar"), b"").unwrap();
    Fx {
        roots: roots(&studio, &repo, &role, &work),
        cwd: work,
        home: dir.join("home"),
        _dir: dir,
    }
}

fn ok(fx: &Fx, line: &str) {
    assert!(
        check_command(line, &fx.cwd, &fx.roots, Some(&fx.home)).is_ok(),
        "want read-only: {line}"
    );
}

fn no(fx: &Fx, line: &str) {
    assert!(
        check_command(line, &fx.cwd, &fx.roots, Some(&fx.home)).is_err(),
        "want refused: {line}"
    );
}

#[test]
fn plain_read_only_programs_pass() {
    let fx = fixture();
    for line in [
        "ls",
        "ls -la .",
        "cat f.txt",
        "head -n 5 f.txt",
        "tail -n 5 f.txt",
        "wc -l f.txt",
        "rg needle",
        "rg needle f.txt",
        "grep needle f.txt",
        "fd needle",
        "find . -type f",
        "du .",
        "df .",
        "which ls",
        "test -f f.txt",
        "[ -f f.txt ]",
        "stat f.txt",
        "file f.txt",
        "tree .",
        "sha256sum f.txt",
        "jq . f.txt",
        "sort f.txt",
        "uniq f.txt",
        "cut -c1 f.txt",
        "tr a b",
        "echo hello",
        "printf hello",
        "nproc",
        "free",
        "ps",
        "tar tf archive.tar",
        "git log",
        "git show",
        "git diff",
        "git status",
        "git branch --list",
        "git rev-parse HEAD",
        "git ls-files",
        "git blame f.txt",
        "git describe",
        "git -C . status",
        "ls . | wc -l",
        "cat f.txt >/dev/null",
        "cat f.txt >>/dev/null",
        "cat f.txt >> /dev/null",
        "cat f.txt 2>/dev/null",
        "cat f.txt 2>&1",
    ] {
        ok(&fx, line);
    }
}

#[test]
fn exec_and_write_capable_flags_refuse() {
    let fx = fixture();
    for line in [
        "rg --pre cat needle",
        "fd -x echo",
        "fd --exec echo",
        "find . -exec echo x \\;",
        "find . -delete",
        "find . -fprint out",
        "find . -fls out",
        "find -L . -type f",
        "find . -follow",
        "rg -L needle",
        "fd -L needle",
        "grep -R needle .",
        "grep --dereference-recursive needle .",
        "printf -v CDPATH /",
        "printf -vPATH subdir",
        "sort -o out f.txt",
        "sort --compress-program gzip f.txt",
        "sort -T . f.txt",
        "sort --files0-from=list",
        "sha256sum -c sums",
        "file -f list",
        "tree --fromfile .",
        "tar tf archive.tar --to-command cat",
        "tar -Itf archive.tar",
        "git diff --ext-diff",
        "git show --output=out",
        "git -c x=y status",
        "tree -o out .",
        "uniq f.txt out",
        "sed -n '1e id' f.txt",
        "rg -eneedle f.txt",
        "tar -tfarchive.tar",
        "tar tf archive.tar --index-file out",
        "git --paginate log",
        "ps e",
        "ps auxe",
        "ps eww",
        "ps -o pid,env",
        "ps -o pid,env:8",
        "ps -o pid,environment",
        "ps -oenviron",
        "ps o pid,environ",
        "jq -n env",
        "jq -n '$ENV'",
        "jq 'env.X'",
    ] {
        no(&fx, line);
    }
}

#[test]
fn shell_shape_escape_hatches_refuse() {
    let fx = fixture();
    for line in [
        "./ls",
        "/bin/ls",
        "cat f.txt > out",
        "cat f.txt>out",
        "cat f.txt < input",
        "cat f.txt | tee out",
        "echo $(cat f.txt)",
        "echo `cat f.txt`",
        "cat <(printf x)",
        "cat f.txt &",
        "A=1 ls",
        "cat <<EOF\nx\nEOF",
        "unknown",
        "env ls",
        "echo $OPENAI_API_KEY",
        "printf '%s' \"$TOKEN\"",
        "cat ${HOME}/.zshrc",
        "cat {f.txt,/etc/passwd}",
        "cat ~other/.zshrc",
    ] {
        no(&fx, line);
    }
}

#[test]
fn paths_stay_inside_roots_and_secrets_refuse() {
    let fx = fixture();
    no(&fx, "cat /etc/passwd");
    no(&fx, "find -L /etc -type f");
    no(&fx, "cat ../../../../etc/passwd");
    fs::write(fx.cwd.join(".env"), "x").unwrap();
    no(&fx, "cat .env");
    let secret = fx.cwd.join(".ssh");
    fs::create_dir_all(&secret).unwrap();
    fs::write(secret.join("id"), "x").unwrap();
    no(&fx, "cat .ssh/id");
    no(&fx, "cat .ssh/*");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc/passwd", fx.cwd.join("outlink")).unwrap();
        no(&fx, "cat outlink");
    }
    ok(&fx, "cat missing-new-file");
}

#[test]
fn globs_expand_and_every_match_stays_inside_roots() {
    let fx = fixture();
    fs::write(fx.cwd.join("linka"), "x").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc/passwd", fx.cwd.join("linkout")).unwrap();
        no(&fx, "cat link*");
        fs::write(fx.cwd.join("qa"), "x").unwrap();
        std::os::unix::fs::symlink("/etc/passwd", fx.cwd.join("qb")).unwrap();
        no(&fx, "cat q?");
        no(&fx, "cat q[ab]");
        fs::remove_file(fx.cwd.join("qb")).unwrap();
    }
    fs::remove_file(fx.cwd.join("linkout")).unwrap();
    ok(&fx, "cat link*");
    ok(&fx, "cat q?");
    ok(&fx, "cat q[ab]");
    // A glob with no match is still checked as the literal word.
    ok(&fx, "cat no-such-*");
}

#[test]
fn relative_paths_resolve_against_the_real_cwd() {
    let fx = fixture();
    let repo = fx.roots[1].clone();
    assert!(
        check_command("cat ../escape", &repo, &fx.roots, Some(&fx.home)).is_err(),
        "the same relative spelling must escape from the repo cwd"
    );
    assert!(
        check_command("cat ../escape", &fx.cwd, &fx.roots, Some(&fx.home)).is_ok(),
        "from the role work area it stays inside the studio root"
    );
}

fn actor() -> backlot_model::ActorIdentity {
    backlot_model::ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: "m".into(),
        effort: None,
        permission_profile: "standard".into(),
    }
}

#[test]
fn auto_answer_coverage_accepts_readonly_and_refuses_secret() {
    let dir = TestDir::new("backlot-readonly-auto-test");
    let studio_dir = dir.join("studio");
    let repo = dir.join("repo");
    let work = studio_dir.join("work/integration");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    let mut state = backlot_model::state::StudioState::default();
    state.studio = Some(backlot_model::state::StudioConfig {
        title: "acme".into(),
        repo: repo.to_string_lossy().into_owned(),
        members: Vec::new(),
        no_git: false,
        mode: Default::default(),
        roles: backlot_model::event::RoleConfigs {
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
        checks: Vec::new(),
        task_budget_s: None,
        check_timeout_s: None,
        verify_auto_allow: false,
        readonly_roots: Vec::new(),
        protected_paths: Vec::new(),
        evidence_budget_per_req: None,
        limits: Default::default(),
        max_actors: backlot_model::event::default_max_actors(),
        push: Default::default(),
        design_gate: backlot_model::event::DesignGate::Off,
        machine: None,
        worker_dir: None,
        compaction: Default::default(),
        park_after_s: backlot_model::park::default_park_after_s(),
    });
    let mut env = crate::cli::Env::default();
    env.vars.insert(
        "HOME".into(),
        dir.join("home").to_string_lossy().into_owned(),
    );
    assert!(crate::permit_auto::readonly_shell(
        &state,
        "director",
        &studio_dir,
        "ls",
        Some(&work),
        &env,
    ));
    assert!(!crate::permit_auto::readonly_shell(
        &state,
        "director",
        &studio_dir,
        "ls",
        None,
        &env,
    ));
    assert!(!crate::permit_auto::readonly_shell(
        &state,
        "director",
        &studio_dir,
        "ls",
        Some(std::path::Path::new("/")),
        &env,
    ));
    // `repo` is itself a root, but the relative path escapes it. Using
    // the role work area instead would wrongly keep the path inside
    // the studio directory.
    assert!(!crate::permit_auto::readonly_shell(
        &state,
        "director",
        &studio_dir,
        "cat ../escape",
        Some(&repo),
        &env,
    ));
    std::fs::write(work.join(".env"), "x").unwrap();
    assert!(!crate::permit_auto::readonly_shell(
        &state,
        "director",
        &studio_dir,
        "cat .env",
        Some(&work),
        &env,
    ));
}

#[test]
fn check_segment_evaluates_single_argv_segments() {
    let fx = fixture();
    assert!(
        crate::readonly_cmd::check_segment(
            &["git".into(), "status".into()],
            &fx.cwd,
            &fx.roots,
            Some(&fx.home),
        )
        .is_ok()
    );
    assert!(
        crate::readonly_cmd::check_segment(
            &["cat".into(), "f.txt".into()],
            &fx.cwd,
            &fx.roots,
            Some(&fx.home),
        )
        .is_ok()
    );
    assert!(
        crate::readonly_cmd::check_segment(
            &["cat".into(), "/etc/passwd".into()],
            &fx.cwd,
            &fx.roots,
            Some(&fx.home),
        )
        .is_err()
    );
    assert!(
        crate::readonly_cmd::check_segment(
            &["rm".into(), "-rf".into(), "f.txt".into()],
            &fx.cwd,
            &fx.roots,
            Some(&fx.home),
        )
        .is_err()
    );
    assert!(
        crate::readonly_cmd::check_segment(
            &["pytest".into(), "-q".into()],
            &fx.cwd,
            &fx.roots,
            Some(&fx.home),
        )
        .is_err()
    );
}

fn claude_payload(cwd: &std::path::Path, cmd: &str) -> serde_json::Value {
    serde_json::json!({
        "hook_event_name": "PreToolUse",
        "cwd": cwd.to_string_lossy(),
        "tool_input": { "command": cmd },
    })
}

fn pi_payload(cwd: &std::path::Path, cmd: &str) -> serde_json::Value {
    serde_json::json!({
        "cwd": cwd.to_string_lossy(),
        "tool_call": {
            "name": "run_commands",
            "input": { "commands": [cmd] }
        },
    })
}

fn setup_verify_studio(
    verify_auto_allow: Option<bool>,
    readonly: bool,
) -> (
    crate::cli_testkit::Scratch,
    crate::cli::Env,
    PathBuf,
    PathBuf,
) {
    let (s, mut env) = crate::cli_testkit::scratch();
    let home = s.dir.join("home");
    fs::create_dir_all(&home).unwrap();
    env.vars
        .insert("HOME".into(), home.to_string_lossy().into_owned());
    let cast_str = match verify_auto_allow {
        None => crate::cli_testkit::CAST_TOML.to_string(),
        Some(flag) => format!(
            "verify_auto_allow = {flag}\n{}",
            crate::cli_testkit::CAST_TOML
        ),
    };
    let cast = crate::cli_testkit::fixture(&s, "cast-verify.toml", &cast_str);
    crate::cli_testkit::ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
    let sdir = crate::store::studio_dir(&s.dir, "acme-shop");
    let work = sdir.join("work/t1");
    fs::create_dir_all(work.join("tests")).unwrap();
    fs::create_dir_all(work.join("pkg")).unwrap();
    fs::create_dir_all(work.join("src")).unwrap();
    fs::write(work.join("tests/test_a.py"), "def test_ok(): pass\n").unwrap();
    fs::write(work.join("tsconfig.json"), "{}\n").unwrap();
    env.vars.insert("BACKLOT_ROLE".into(), "actor-t1-c1".into());
    if readonly {
        let st = crate::store::load_state(&sdir).unwrap();
        let mut actor = st.studio.unwrap().roles.writer;
        actor.permission_profile = "readonly".into();
        crate::store::append(&sdir, |_, _| {
            Ok::<_, std::convert::Infallible>(crate::store::Pending {
                event: backlot_model::NewEvent::new(
                    backlot_model::EventBy::role("stage"),
                    backlot_model::EventKind::RoleStarted {
                        role: "actor-t1-c1".into(),
                        terminal: Some("bl-acme-shop-t1".into()),
                        actor: Some(actor),
                        session_id: Some("s1".into()),
                        reason: None,
                        prompt_hash: None,
                        prompt_bytes: None,
                        compact_tokens: None,
                    },
                ),
                files: Vec::new(),
            })
        })
        .unwrap();
    }
    (s, env, sdir, work)
}

#[test]
fn hook_cwd_prefers_tool_call_and_resolves_relative_against_session() {
    let (s, env, _sdir, work) = setup_verify_studio(None, false);
    let pkg = work.join("pkg");
    fs::create_dir_all(&pkg).unwrap();
    let outside = s.dir.join("outside");
    fs::create_dir_all(&outside).unwrap();

    let auto_cwd = |payload: &serde_json::Value| -> String {
        let (_, sig) = crate::readonly_hook::decision("claude", payload, &env, 1)
            .unwrap_or_else(|| panic!("expected read-only allow: {payload}"));
        let line: serde_json::Value = serde_json::from_str(sig.trim()).unwrap();
        line["cwd"].as_str().unwrap().to_string()
    };

    // An absolute tool-call cwd wins over the session cwd.
    let mut payload = claude_payload(&work, "ls");
    payload["tool_input"]["cwd"] = serde_json::json!(pkg);
    assert_eq!(auto_cwd(&payload), pkg.to_string_lossy().as_ref());

    // A relative tool-call cwd resolves against the session cwd.
    let mut payload = claude_payload(&work, "ls");
    payload["tool_input"]["cwd"] = serde_json::json!("pkg");
    assert_eq!(auto_cwd(&payload), pkg.to_string_lossy().as_ref());

    // A tool-call cwd outside the roots cannot be auto-allowed.
    let mut payload = claude_payload(&work, "ls");
    payload["tool_input"]["cwd"] = serde_json::json!(outside);
    assert!(
        crate::readonly_hook::decision("claude", &payload, &env, 1).is_none(),
        "outside cwd must not auto-allow"
    );

    // A relative tool-call cwd without a session cwd is unproven.
    let mut payload = claude_payload(&work, "ls");
    payload["tool_input"]["cwd"] = serde_json::json!("pkg");
    payload.as_object_mut().unwrap().remove("cwd");
    assert!(
        crate::readonly_hook::decision("claude", &payload, &env, 1).is_none(),
        "a relative cwd alone must not auto-allow"
    );

    // An unproven cwd can never become a read-only allow.
    assert!(
        crate::readonly_hook::decision_at(
            "claude",
            &claude_payload(&work, "ls"),
            &crate::hook_cwd::HookCwd::Unproven,
            &env,
            1,
        )
        .is_none(),
        "unproven cwd must not auto-allow"
    );
}

#[test]
fn verify_allow_is_off_by_default_and_fail_closed_on_ledger_errors() {
    for setting in [None, Some(false)] {
        let (_s, env, _sdir, work) = setup_verify_studio(setting, false);
        // Baseline provably read-only commands still auto-allow.
        let (_, ro_sig) =
            crate::readonly_hook::decision("claude", &claude_payload(&work, "ls"), &env, 1)
                .expect("ls must stay allowed");
        assert!(ro_sig.contains("provably read-only command"), "{ro_sig}");

        for cmd in ["pytest", "ruff check", "mypy", "go test ./..."] {
            assert!(
                crate::readonly_hook::decision("claude", &claude_payload(&work, cmd), &env, 1)
                    .is_none(),
                "{setting:?}: claude `{cmd}` must stay None when verify_auto_allow is off"
            );
            assert!(
                crate::readonly_hook::decision("pi", &pi_payload(&work, cmd), &env, 1).is_none(),
                "{setting:?}: pi `{cmd}` must stay None when verify_auto_allow is off"
            );
        }
    }

    // Corrupt ledger fails closed even when cast had verify_auto_allow = true.
    {
        let (_s, env, sdir, work) = setup_verify_studio(Some(true), false);
        fs::write(sdir.join("events.jsonl"), "{corrupt json\n").unwrap();
        assert!(
            crate::readonly_hook::decision("claude", &claude_payload(&work, "pytest"), &env, 1)
                .is_none()
        );
        assert!(
            crate::readonly_hook::decision("pi", &pi_payload(&work, "pytest"), &env, 1).is_none()
        );
    }

    // Empty/missing studio state fails closed (state.studio == None).
    {
        let (_s, env, sdir, work) = setup_verify_studio(Some(true), false);
        fs::write(sdir.join("events.jsonl"), "").unwrap();
        assert!(
            crate::readonly_hook::decision("claude", &claude_payload(&work, "pytest"), &env, 1)
                .is_none()
        );
    }
}

#[test]
fn verify_allow_positive_worktree_shapes_across_ecosystems_and_pi() {
    let (_s, env, _sdir, work) = setup_verify_studio(Some(true), false);
    for cmd in [
        "pytest",
        "pytest tests/test_a.py::test_ok",
        "pytest -k 'a and (b or c)'",
        "python -m pytest",
        "python3 -m pytest -q",
        "uv run --offline pytest",
        "uv run --no-sync ruff check",
        "uv run --offline --frozen --extra dev ruff check -- .",
        "uv run --offline --group lint mypy",
        "uv run --offline -- ruff format --check",
        "ruff check",
        "ruff format --check",
        "mypy",
        "python -m mypy src",
        "python3 -m mypy",
        "pyright",
        "pyright -p tsconfig.json",
        "cargo test -p backlot-stage",
        "cargo clippy --all-targets -- -D warnings",
        "cargo check",
        "cargo fmt --check",
        "tsc --noEmit",
        "tsc --noEmit -p tsconfig.json",
        "npx --no vitest run",
        "npx --no -- tsc --noEmit",
        "npx --no eslint .",
        "eslint .",
        "vitest run",
        "go test ./...",
        "go test -count=1 -cover -run 'TestA|TestB' ./pkg/...",
        "go test -parallel=4 ./...",
        "go test -p 4 ./...",
        "go vet ./...",
    ] {
        let (json, sig) =
            crate::readonly_hook::decision("claude", &claude_payload(&work, cmd), &env, 1)
                .unwrap_or_else(|| panic!("expected claude allow for `{cmd}`"));
        assert!(json.contains("permissionDecision"), "{cmd}: {json}");
        assert!(json.contains("opt-in verify command"), "{cmd}: {json}");
        assert!(sig.contains("PermitAutoAllow"), "{cmd}: {sig}");
        assert!(sig.contains("opt-in verify command"), "{cmd}: {sig}");

        let (pi_json, pi_sig) =
            crate::readonly_hook::decision("pi", &pi_payload(&work, cmd), &env, 1)
                .unwrap_or_else(|| panic!("expected pi allow for `{cmd}`"));
        assert_eq!(pi_json, "{\"cancel\":false}", "{cmd}: {pi_json}");
        assert!(pi_sig.contains("opt-in verify command"), "{cmd}: {pi_sig}");
    }

    // Readonly profile allows explicitly read-only verify forms, while preserving ls.
    let (_s_ro, env_ro, _sdir_ro, work_ro) = setup_verify_studio(Some(true), true);
    for cmd in [
        "ruff check",
        "ruff format --check",
        "uv run --offline ruff format --check",
        "cargo fmt --check",
        "cargo fmt --all -- --check",
        "cargo test -p backlot-stage",
        "eslint .",
    ] {
        let (json, _) =
            crate::readonly_hook::decision("claude", &claude_payload(&work_ro, cmd), &env_ro, 1)
                .unwrap_or_else(|| panic!("expected readonly allow for `{cmd}`"));
        assert!(json.contains("opt-in verify command"), "{cmd}: {json}");
    }
    let (_, ro_sig) =
        crate::readonly_hook::decision("claude", &claude_payload(&work_ro, "ls"), &env_ro, 1)
            .expect("ls allowed on readonly");
    assert!(ro_sig.contains("provably read-only command"), "{ro_sig}");
}

#[test]
fn verify_allow_rejects_readonly_mutators_online_escapes_shell_and_containment() {
    // 1. Readonly mutators must return None.
    let (_s_ro, env_ro, _sdir_ro, work_ro) = setup_verify_studio(Some(true), true);
    for cmd in [
        "ruff format",
        "ruff format src -- --check",
        "uv run --offline ruff format",
        "uv run --offline ruff format src -- --check",
        "ruff check --fix",
        "ruff check --fix-only",
        "ruff check --unsafe-fixes",
        "ruff check --add-noqa",
        "ruff check --fix=true",
        "uv run --offline ruff check --fix",
        "cargo fmt",
        "cargo fmt -- -- --check",
        "cargo clippy --fix",
        "cargo clippy --fix-allow-dirty",
        "eslint --fix",
        "eslint --fix-dry-run",
        "eslint --fix-type layout",
        "eslint --fix=true",
    ] {
        assert!(
            crate::readonly_hook::decision("claude", &claude_payload(&work_ro, cmd), &env_ro, 1)
                .is_none(),
            "readonly role must reject `{cmd}`"
        );
    }

    // 2. Opt-in standard worktree role rejections.
    let (s, mut env, sdir, work) = setup_verify_studio(Some(true), false);
    let outside = s.dir.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("test_a.py"), "def test_x(): pass\n").unwrap();
    fs::write(outside.join("tsconfig.json"), "{}\n").unwrap();
    std::os::unix::fs::symlink(&outside, work.join("escape_link")).unwrap();
    std::os::unix::fs::symlink(outside.join("test_a.py"), work.join("escape_file.py")).unwrap();
    std::os::unix::fs::symlink(
        outside.join("tsconfig.json"),
        work.join("escape_tsconfig.json"),
    )
    .unwrap();
    std::os::unix::fs::symlink(&outside, work.join("-escape_link")).unwrap();
    std::os::unix::fs::symlink(&outside, work.join("escape_eq=1")).unwrap();

    for cmd in [
        // Online / wrong / bare tools
        "uv run pytest",
        "uv run pytest --offline",
        "uv run --offline --with evil pytest",
        "uv run --from evil pytest",
        "uv run --offline bash -c pytest",
        "uv run --offline python -m pytest",
        "uv run --offline pyright",
        "uv run --offline ruff",
        "uv run --offline --extra",
        "uv run --offline --extra -q pytest",
        "npx vitest run",
        "npx vitest run --no",
        "npx -y --no vitest run",
        "npx --yes --no vitest run",
        "npx --no ruff check",
        "npx --no vitest",
        "npx --no tsc",
        "python foo.py",
        "python3 -c 'print(1)'",
        "python -O -m pytest",
        "node -e '1'",
        "tsc",
        "tsc --noEmit -b",
        "tsc --build",
        "vitest",
        "ruff",
        "go run .",
        "cargo build",
        // Escape flags
        "pytest -c /tmp/x",
        "pytest -c/etc/pytest.ini",
        "pytest -o cache_dir=/tmp",
        "pytest -ox=1",
        "pytest -e",
        "pytest -Z",
        "pytest --confcutdir=/tmp",
        "pytest --override-ini=foo=bar",
        "pytest --config=/tmp/x",
        "ruff check --config /tmp/x",
        "mypy --config-file /tmp/x",
        "ruff check --pyproject=/tmp/p.toml",
        "eslint --plugin evil",
        "eslint --plugin=evil",
        "eslint --rulesdir /tmp",
        "eslint --resolve-plugins-relative-to /tmp",
        "cargo test --manifest-path=/tmp/Cargo.toml",
        "cargo test --target-dir /tmp",
        "pytest --rootdir=/tmp",
        "tsc --noEmit --outDir /tmp",
        "tsc --noEmit --outFile=/tmp/a.js",
        "tsc --noEmit --tsBuildInfoFile=/tmp/b",
        "pyright --python-executable=/usr/bin/python3",
        "mypy --custom-typeshed-dir=/tmp",
        "go test -exec id ./...",
        "go test -exec=id ./...",
        "go test -toolexec=id ./...",
        "go test -o /tmp/t.bin ./...",
        "go test -o/tmp/t.bin ./...",
        "pytest --exec",
        "pytest --exec=id",
        "go test --overlay overlay.json ./...",
        "go test --modfile alt.mod ./...",
        "go test --c ./...",
        "go test --o out.bin ./...",
        "go vet --o=out.bin ./...",
        "go test --e=1 ./...",
        "go test --Z=1 ./...",
        "tsc --noEmit false",
        "tsc --noEmit FALSE",
        "tsc --noEmit --noEmit false",
        "tsc --noEmit --noEmit=false",
        "npx --no tsc --noEmit false",
        "pytest -p /tmp/evil",
        "pytest -p",
        "pytest -p --",
        "tsc --noEmit -p ../outside",
        "tsc --noEmit -p escape_tsconfig.json",
        "tsc --noEmit --project=escape_tsconfig.json",
        "tsc --noEmit --project",
        "pyright -p escape_tsconfig.json",
        "pyright -p../outside",
        "pytest -p escape_link/plugin",
        // Shell chaining / substitutions / wrappers / paths
        "pytest && id",
        "pytest; id",
        "pytest;",
        "pytest | cat",
        "(pytest)",
        "pytest > out",
        "pytest < in",
        "pytest $(id)",
        "pytest `id`",
        "pytest $HOME",
        "pytest &",
        "pytest {../outside,a}",
        "pytest\nid",
        "pytest\rid",
        "FOO=1 pytest",
        "sh -c pytest",
        "env pytest",
        "./pytest",
        "/usr/bin/pytest",
        // Containment escapes
        "pytest ../outside",
        "pytest ~/secret",
        "pytest ~/secret::test_a",
        "pytest escape_link/test_a.py",
        "pytest escape_file.py::test_ok",
        "go test ../outside/...",
        "go test /...",
        "go test ..",
        "pytest --flag=../outside",
        "pytest --flag=~/secret",
        "pytest --/outside",
        "pytest -C/outside",
        "pytest -f../outside",
        "pytest -I~/secret",
        "pytest -rf/outside",
        "pytest -escape_link",
        "pytest -fescape_link=1",
        "pytest -escape_link=1",
        "pytest -fescape_eq=1",
        "pytest --flag=-c",
        "pytest --flag=escape_link/test_a.py",
        "pytest --flag=k=../outside",
        "pytest --flag=k=/etc/passwd",
        "pytest --flag=k=~/secret",
        "pytest --flag=k=escape_link/test_a.py",
        "go test -ldflags=all=-extld=/tmp/evil ./...",
        "tsc --noEmit -I~/secret",
    ] {
        assert!(
            crate::readonly_hook::decision("claude", &claude_payload(&work, cmd), &env, 1)
                .is_none(),
            "must reject `{cmd}`"
        );
    }

    // Outside cwd / missing cwd / relative cwd / symlinked cwd outside work_area.
    for bad_cwd in [
        outside.clone(),
        work.join("does_not_exist"),
        PathBuf::from("relative/path"),
        work.join("escape_link"),
    ] {
        assert!(
            crate::readonly_hook::decision("claude", &claude_payload(&bad_cwd, "pytest"), &env, 1)
                .is_none(),
            "bad cwd `{}` must be rejected",
            bad_cwd.display()
        );
    }

    // Machine role must stay blocked.
    env.vars.insert(
        "BACKLOT_MACHINE_BASE".into(),
        sdir.to_string_lossy().into_owned(),
    );
    assert!(
        crate::readonly_hook::decision("claude", &claude_payload(&work, "pytest"), &env, 1)
            .is_none(),
        "machine role must reject verify_allow"
    );
}

#[test]
fn sed_numeric_print_slices_only() {
    let fx = fixture();
    let outside = fx._dir.join("outside.txt");
    fs::write(&outside, "secret\n").unwrap();
    fs::write(fx.cwd.join(".env"), "K=V\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, fx.cwd.join("link.txt")).unwrap();

    ok(&fx, "sed -n '1,20p' f.txt");
    ok(&fx, "sed -n '42p' f.txt");
    ok(&fx, "sed -n '1,5p;10p;20,30p' f.txt");
    ok(&fx, "sed --quiet '1,10p' -- f.txt");
    ok(&fx, "cat f.txt | sed -n '1,5p'");

    for bad in [
        "sed '1,20p' f.txt",
        "sed -n",
        "sed -n '' f.txt",
        "sed -n '0p' f.txt",
        "sed -n '0,5p' f.txt",
        "sed -n '10,$p' f.txt",
        "sed -n '1e id' f.txt",
        "sed -n '1,5p;1e id' f.txt",
        "sed -n '1w out.txt' f.txt",
        "sed -n '1r /etc/passwd' f.txt",
        "sed -n 's/a/b/p' f.txt",
        "sed -n '/foo/p' f.txt",
        "sed -n '1,5p' -i f.txt",
        "sed -n '1,5p' -e '1e id' f.txt",
        "sed -i 's/x/y/' f.txt",
        "sed -n -e '1,5p' f.txt",
        "sed -n '1,5p' .env",
        "sed -n '1,5p' ../../../outside.txt",
        "sed -n '1,5p' link.txt",
        &format!("sed -n '1,5p' {}", outside.display()),
    ] {
        no(&fx, bad);
    }
}

#[test]
fn git_cat_file_strict_readonly_modes() {
    let fx = fixture();
    let outside = fx._dir.join("outside.txt");
    fs::write(&outside, "secret\n").unwrap();

    ok(&fx, "git cat-file -t HEAD");
    ok(&fx, "git cat-file -s HEAD");
    ok(&fx, "git cat-file -e abcdef12");
    ok(&fx, "git cat-file -p HEAD:f.txt");

    for bad in [
        "git cat-file",
        "git cat-file -p",
        "git cat-file -tp HEAD",
        "git cat-file -t -p HEAD",
        "git cat-file blob HEAD",
        "git cat-file -p HEAD extra",
        "git cat-file -p -- HEAD",
        "git cat-file --batch",
        "git cat-file --batch-check",
        "git cat-file --batch-command",
        "git cat-file --textconv HEAD:f.txt",
        "git cat-file --filters HEAD:f.txt",
        "git cat-file -p HEAD:.env",
        "git cat-file -p :0:.env",
        "git cat-file -p ../../../outside.txt",
        &format!("git cat-file -p {}", outside.display()),
    ] {
        no(&fx, bad);
    }
}

#[test]
fn cd_chained_strictly_with_and_inside_roots() {
    let fx = fixture();
    let sub = fx.cwd.join("sub");
    let deep = sub.join("deep");
    let outside = fx._dir.join("outside");
    fs::create_dir_all(&deep).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(sub.join("s.txt"), "ok\n").unwrap();
    fs::write(deep.join("d.txt"), "ok\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, fx.cwd.join("esc")).unwrap();

    ok(&fx, &format!("cd {} && ls", fx.cwd.display()));
    ok(&fx, "cd sub && cat s.txt");
    ok(&fx, "cd sub && cd deep && cat d.txt | head -n 1");
    ok(&fx, "cd sub/deep && cat ../s.txt");

    // Note: construct a fixture with root=work only so `..` from cwd escapes roots.
    let tight = vec![fx.cwd.clone()];
    assert!(check_command("cd sub && cat ../f.txt", &fx.cwd, &tight, Some(&fx.home)).is_ok());
    for bad in [
        "cd sub",
        "cd && ls",
        "cd - && ls",
        "cd sub extra && ls",
        "cd 's*' && ls",
        "cd sub; cat ../f.txt",
        "cd sub || cat ../outside",
        "cd sub && ls || cat ../outside",
        "cd sub && ls; cat ../outside",
        "cd sub | cat ../f.txt",
        "(cd sub && ls)",
        "cd (sub) && ls",
        "cd .. && ls",
        "cd esc && ls",
        "cd sub && cat ../../outside",
        &format!("cd {} && ls", outside.display()),
    ] {
        assert!(
            check_command(bad, &fx.cwd, &tight, Some(&fx.home)).is_err(),
            "must reject: {bad}"
        );
    }
}

#[test]
fn readonly_mid_arg_equals_and_basic_utilities() {
    let fx = fixture();
    let tight = vec![fx.cwd.clone()];
    for ok in [
        r#"rg -l "search_scope=user" f.txt"#,
        "pwd",
        "pwd -P",
        "date",
        "date -u +%Y-%m-%d",
        "date --iso-8601=seconds",
        "python3 --version",
        "python -V",
        "sh -n f.txt",
        "bash -n -- f.txt",
        "git merge-base --is-ancestor HEAD~1 HEAD",
        "git rev-list --count HEAD",
    ] {
        assert!(
            check_command(ok, &fx.cwd, &tight, Some(&fx.home)).is_ok(),
            "expected ok: {ok}"
        );
    }
    for bad in [
        "FOO=1 rg -l bar f.txt",
        "pwd /etc",
        "date -s 2026-01-01",
        "date --set=now",
        "date -f /etc/passwd",
        "python3 -c 'print(1)'",
        "python3 f.txt",
        "sh -c 'ls'",
        "bash -n /etc/profile",
        "sh -n -e f.txt",
        "git merge-base --output=/tmp/x HEAD HEAD",
    ] {
        assert!(
            check_command(bad, &fx.cwd, &tight, Some(&fx.home)).is_err(),
            "expected err: {bad}"
        );
    }
}

#[test]
fn verify_allow_uv_directory_and_readonly_tail_pipes() {
    let fx = fixture();
    std::fs::create_dir_all(fx.cwd.join("sub")).unwrap();
    for ok in [
        "uv run --no-sync --directory sub pytest -q",
        "uv run --no-sync --directory=sub ruff check .",
        "cargo check -p backlot-stage --all-targets 2>&1 | grep -E \"^error\" | head -40",
        "pytest -q 2>&1 | tail -20",
    ] {
        assert!(
            crate::readonly_hook::verify_allow::is_allowed(ok, &fx.cwd, &fx.cwd, false),
            "expected verify allow: {ok}"
        );
    }
    for bad in [
        "uv run --no-sync --directory ../outside pytest -q",
        "uv run --directory sub pytest -q",
        "pytest -q | cat",
        "pytest -q > out.log",
        "pytest -q || head -5",
        "pytest -q 2>&1 | tee out.log",
        "pytest -q 2>&1 | uniq a b",
    ] {
        assert!(
            !crate::readonly_hook::verify_allow::is_allowed(bad, &fx.cwd, &fx.cwd, false),
            "expected verify reject: {bad}"
        );
    }
}

#[test]
fn machine_guard_snapshot_supports_verify_auto_allow_and_readonly_roots() {
    use backlot_model::event::{ActorIdentity, RoleConfigs, StudioMode};
    use backlot_model::guard_snapshot::GuardSnapshot;
    use backlot_model::state::{RoleState, StudioConfig, StudioState};

    let tmp = TestDir::new("bl-ro-machine");
    let home = tmp.join("home");
    let mbase = home.join(".local/state/backlot/remote/acme");
    let work = mbase.join("work/t1");
    let rdir = mbase.join("roles/actor-t1-c1");
    let ext_ro = tmp.join("ext-ro");
    let other_dir = tmp.join("other-dir");
    for d in [&mbase, &work, &rdir, &ext_ro, &other_dir] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(work.join("f.txt"), "x\n").unwrap();
    fs::write(ext_ro.join("data.txt"), "needle\n").unwrap();
    fs::write(other_dir.join("secret.txt"), "secret\n").unwrap();
    crate::cli_testkit::git(&ext_ro, &["init", "-b", "main"]);
    crate::cli_testkit::git(&ext_ro, &["config", "user.email", "t@example.test"]);
    crate::cli_testkit::git(&ext_ro, &["config", "user.name", "t"]);
    crate::cli_testkit::git(&ext_ro, &["add", "data.txt"]);
    crate::cli_testkit::git(&ext_ro, &["commit", "-m", "init"]);

    let actor = || ActorIdentity {
        runner: "pi".into(),
        runner_version: None,
        model: "m".into(),
        effort: Some("max".into()),
        permission_profile: "standard".into(),
    };
    let make_snap = |verify_auto_allow: bool| {
        let mut st = StudioState {
            studio: Some(StudioConfig {
                title: "acme".into(),
                repo: tmp.join("studio-repo").to_string_lossy().into_owned(),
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
                checks: Vec::new(),
                task_budget_s: None,
                check_timeout_s: None,
                verify_auto_allow,
                readonly_roots: vec![ext_ro.to_string_lossy().into_owned()],
                protected_paths: Vec::new(),
                evidence_budget_per_req: None,
                limits: Default::default(),
                max_actors: 4,
                push: Default::default(),
                design_gate: backlot_model::event::DesignGate::Off,
                machine: Some("remote-a".into()),
                worker_dir: Some(mbase.to_string_lossy().into_owned()),
                compaction: Default::default(),
                park_after_s: backlot_model::park::default_park_after_s(),
            }),
            roles: [(
                "actor-t1-c1".into(),
                RoleState {
                    live: true,
                    actor: Some(actor()),
                    ..Default::default()
                },
            )]
            .into_iter()
            .collect(),
            ..Default::default()
        };
        let mut snap = GuardSnapshot::from_state("acme", &st).unwrap();
        snap.seq = 1;
        st.roles.clear();
        snap.declared_checks = vec!["cargo check".into()];
        snap
    };

    let snap_path = mbase.join("guard.json");
    fs::write(&snap_path, serde_json::to_vec(&make_snap(true)).unwrap()).unwrap();

    let mut env = crate::cli::Env::default();
    env.vars.insert(
        "PATH".into(),
        std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into()),
    );
    env.vars
        .insert("HOME".into(), home.to_string_lossy().into_owned());
    env.vars.insert(
        "BACKLOT_MACHINE_BASE".into(),
        mbase.to_string_lossy().into_owned(),
    );
    env.vars.insert(
        "BACKLOT_ROLE_DIR".into(),
        rdir.to_string_lossy().into_owned(),
    );
    env.vars.insert("BACKLOT_ROLE".into(), "actor-t1-c1".into());
    env.vars.insert("BACKLOT_STUDIO".into(), "acme".into());
    env.vars.insert("BACKLOT_ROLE_TOKEN".into(), "tok".into());
    env.vars.insert(
        "BACKLOT_GUARD_SNAPSHOT".into(),
        snap_path.to_string_lossy().into_owned(),
    );

    // verify_auto_allow = true works for machine roles too (both claude & pi).
    assert!(
        crate::readonly_hook::decision("claude", &claude_payload(&work, "pytest"), &env, 1)
            .is_some()
    );
    let (_, pi_sig) =
        crate::readonly_hook::decision("pi", &pi_payload(&work, "pytest"), &env, 1).unwrap();
    assert!(pi_sig.contains("opt-in verify command"), "{pi_sig}");

    // readonly_roots allows provably read-only inspection outside work_area.
    for cmd in [
        format!("ls {}", ext_ro.display()),
        format!("cat {}/data.txt", ext_ro.display()),
        format!("wc -l {}/data.txt", ext_ro.display()),
        format!("sha256sum {}/data.txt", ext_ro.display()),
    ] {
        let (_, sig) = crate::readonly_hook::decision("pi", &pi_payload(&work, &cmd), &env, 1)
            .unwrap_or_else(|| panic!("expected readonly allow for `{cmd}`"));
        assert!(sig.contains("provably read-only command"), "{sig}");
    }
    assert!(
        crate::readonly_hook::decision(
            "pi",
            &pi_payload(&work, &format!("cat {}/secret.txt", other_dir.display())),
            &env,
            1
        )
        .is_none()
    );

    // git guard: readonly_roots allows read-only git in ext_ro, refuses mutating git add.
    let ext_ro_s = ext_ro.to_string_lossy().into_owned();
    let (st_code, st_msg) = crate::guard::run_in_with_stdin(
        &[
            "git".into(),
            "--".into(),
            "-C".into(),
            ext_ro_s.clone(),
            "status".into(),
        ],
        &env,
        &work,
        false,
        "",
    );
    assert_eq!(st_code, std::process::ExitCode::SUCCESS, "{st_msg:?}");
    let (add_code, _) = crate::guard::run_in_with_stdin(
        &[
            "git".into(),
            "--".into(),
            "-C".into(),
            ext_ro_s,
            "add".into(),
            ".".into(),
        ],
        &env,
        &work,
        false,
        "",
    );
    assert_eq!(add_code, std::process::ExitCode::from(126));

    // verify_auto_allow = false & corrupt guard.json fail closed.
    fs::write(&snap_path, serde_json::to_vec(&make_snap(false)).unwrap()).unwrap();
    assert!(crate::readonly_hook::decision("pi", &pi_payload(&work, "pytest"), &env, 1).is_none());
    fs::write(&snap_path, "{broken").unwrap();
    assert!(crate::readonly_hook::decision("pi", &pi_payload(&work, "pytest"), &env, 1).is_none());
}

#[test]
fn sanitize_and_validate_readonly_roots_rejects_unsafe_paths() {
    let tmp = TestDir::new("bl-ro-sanitize");
    let home = tmp.join("home");
    let state_dir = home.join(".local/state/backlot");
    let sdir = state_dir.join("studios/acme");
    let valid_ext = home.join("Projects/ext-repo");
    let valid_file = home.join("Projects/file.txt");
    let ssh_dir = home.join(".ssh");
    let env_dir = tmp.join("project/.env");
    let sym_home = tmp.join("sym-home");
    for d in [&state_dir, &sdir, &valid_ext, &ssh_dir, &env_dir] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(&valid_file, "x\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&home, &sym_home).unwrap();

    let mut env = crate::cli::Env::default();
    env.vars.insert(
        "PATH".into(),
        std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into()),
    );
    env.vars
        .insert("HOME".into(), home.to_string_lossy().into_owned());
    env.vars.insert(
        "BACKLOT_STATE_DIR".into(),
        state_dir.to_string_lossy().into_owned(),
    );

    let sanitized = crate::guard::sanitize_readonly_roots(
        &[
            "/".into(),
            "/tmp".into(),
            "/etc".into(),
            home.to_string_lossy().into_owned(),
            sym_home.to_string_lossy().into_owned(),
            tmp.to_string_lossy().into_owned(),
            state_dir.to_string_lossy().into_owned(),
            sdir.to_string_lossy().into_owned(),
            ssh_dir.to_string_lossy().into_owned(),
            env_dir.to_string_lossy().into_owned(),
            home.join("Projects/nonexistent")
                .to_string_lossy()
                .into_owned(),
            valid_file.to_string_lossy().into_owned(),
            valid_ext.to_string_lossy().into_owned(),
            format!("{}/", valid_ext.display()),
        ],
        Some(&sdir),
        &env,
    );
    assert_eq!(sanitized, vec![fs::canonicalize(&valid_ext).unwrap()]);

    // Cast-time validation accepts non-existent remote path while rejecting unsafe ones.
    let future_remote = home.join("Projects/future-remote-repo");
    assert!(
        crate::guard::validate_cast_readonly_roots(
            &[future_remote.to_string_lossy().into_owned()],
            Some(&state_dir),
            &env,
        )
        .is_ok()
    );
    for bad in [
        "/".to_string(),
        "/etc".to_string(),
        "relative/path".to_string(),
        home.to_string_lossy().into_owned(),
        state_dir.to_string_lossy().into_owned(),
        ssh_dir.to_string_lossy().into_owned(),
        home.join("Projects/my/.env").to_string_lossy().into_owned(),
    ] {
        assert!(
            crate::guard::validate_cast_readonly_roots(
                std::slice::from_ref(&bad),
                Some(&state_dir),
                &env
            )
            .is_err(),
            "must reject {bad}"
        );
    }
}

#[test]
fn batch3_readonly_printf_cd_symlink_jq_and_find_hardening() {
    let fx = fixture();
    let deep = fx.cwd.join("a/b/c/d");
    fs::create_dir_all(&deep).unwrap();
    fs::write(fx.cwd.join("safe.jq"), ".\n").unwrap();
    fs::write(fx.cwd.join("evil.jq"), "env\n").unwrap();
    fs::write(fx.cwd.join("evil2.jq"), "$ENV.SECRET\n").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&deep, fx.cwd.join("lnk")).unwrap();
        std::os::unix::fs::symlink("/etc", fx.cwd.join("-link")).unwrap();
    }

    // C-06: printf -v and leading options refused; plain printf and `--` allowed.
    ok(&fx, "printf hello");
    ok(&fx, "printf '%s\\n' hi");
    ok(&fx, "printf -- -v");
    for bad in [
        r"printf -v CDPATH '\x2f' && cd etc && cat passwd",
        "printf -v PATH subdir && ls",
        "printf -vFOO bar",
    ] {
        no(&fx, bad);
    }

    // C-07: POSIX logical cd -L vs physical symlink divergence refused.
    ok(&fx, "cd a/b/c/d && ls");
    ok(&fx, "cd a/b/.. && ls");
    #[cfg(unix)]
    for bad in [
        "cd lnk/../../../.. && cat etc/passwd",
        "cd lnk/.. && ls",
        "cd lnk && ls",
        "cd lnk && cd .. && ls",
        &format!("cd {} && ls", fx.cwd.join("lnk").display()),
        &format!("cd {}/../../../.. && ls", fx.cwd.join("lnk").display()),
    ] {
        no(&fx, bad);
    }

    // M-04: jq -f validates filter file contents and fails closed on missing/env/-.
    ok(&fx, "jq -n -f safe.jq");
    ok(&fx, "jq -n --from-file safe.jq");
    for bad in [
        "jq -n -f evil.jq",
        "jq -n --from-file evil2.jq",
        "jq -n -f nonexistent.jq",
        "jq -n -f -",
    ] {
        no(&fx, bad);
    }

    // M-04: symlink-following flags and `find -- -link`.
    for bad in [
        "find -L . -type f",
        "find . -follow -type f",
        "rg -L needle",
        "rg -iL needle",
        "fd -L needle",
        "fd -HL needle",
        "grep -R needle .",
        "grep -iR needle .",
        "grep --dereference-recursive needle .",
        "find -- -link",
        "find -- -link -print",
    ] {
        no(&fx, bad);
    }
}

#[test]
fn batch3_verify_allow_h10_hardening() {
    let fx = fixture();
    let allow = |cmd: &str, ro: bool| {
        crate::readonly_hook::verify_allow::is_allowed(cmd, &fx.cwd, &fx.cwd, ro)
    };

    // Case-insensitive --noEmit positive forms stay allowed.
    assert!(allow("tsc --noEmit", false));
    assert!(allow("tsc --noemit", false));
    assert!(allow("tsc --noEmit=true", false));
    assert!(allow("pytest -q -ra", false));

    // Exec/plugin/short-cluster/case-insensitive/output-file bypasses rejected.
    for bad in [
        "go vet -vettool=/bin/sh ./...",
        "go vet --vettool=/bin/sh ./...",
        "go vet -vettool /bin/sh ./...",
        "go test -ldflags=-extld=/bin/sh ./...",
        "go test --ldflags=-extld=/bin/sh ./...",
        "eslint --parser ./evil.js .",
        "eslint --formatter ./evil.js .",
        "eslint --format ./evil.js .",
        "eslint -f ./evil.js .",
        "vitest run --setupFiles ./evil.js",
        "vitest run --globalSetup ./evil.js",
        "vitest run --reporter ./evil.js",
        "pytest -vo cache_dir=/tmp",
        "pytest -vc /tmp/x",
        "pytest -vp evil",
        "cargo test -qZ unstable-options",
        "ruff check -qc /tmp/x",
        "tsc --noEmit --noemit false",
        "tsc --noEmit --noemit=false",
        "tsc --NOEMIT false",
        "ruff check --output-file out.txt",
        "eslint --output-file out.txt .",
        "vitest run --outputFile out.json",
        "pytest --junitxml out.xml",
        "pytest --log-file out.log",
        "go test -coverprofile=c.out ./...",
        "go test -cpuprofile=c.prof ./...",
        "go test -memprofile=m.prof ./...",
        "go test -trace=t.out ./...",
        "go test -blockprofile=b.out ./...",
        "go test -mutexprofile=m.out ./...",
        "mypy --html-report out",
        "mypy --junit-xml out.xml",
        "mypy --txt-report out",
        "mypy --linecount-report out",
        "mypy --cobertura-xml-report out",
    ] {
        assert!(!allow(bad, false), "H-10 rw must reject `{bad}`");
        assert!(!allow(bad, true), "H-10 ro must reject `{bad}`");
    }
}
