use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use backlot_model::event::{ActorIdentity, CheckDecl, EventKind, PermitKind, PermitScope};
use backlot_model::state::{StudioState, apply};
use backlot_model::testkit::{ev, studio_kind, studio_on_machine, task_created};

use super::*;
use crate::cli::{Caller, Env};
use crate::test_support::TestDir;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Alice")
        .env("GIT_AUTHOR_EMAIL", "alice@example.com")
        .env("GIT_COMMITTER_NAME", "Alice")
        .env("GIT_COMMITTER_EMAIL", "alice@example.com")
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}");
}

fn id(runner: &str, profile: &str) -> ActorIdentity {
    ActorIdentity {
        runner: runner.into(),
        runner_version: None,
        model: "m".into(),
        effort: Some("high".into()),
        permission_profile: profile.into(),
    }
}

fn sv(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

fn mk_studio(
    machine: Option<&str>,
    repo: &Path,
    runner: &str,
    checks: Vec<CheckDecl>,
) -> EventKind {
    let mut created = machine.map(studio_on_machine).unwrap_or_else(studio_kind);
    if let EventKind::StudioCreated {
        repo: r,
        roles,
        checks: c,
        ..
    } = &mut created
    {
        *r = repo.to_string_lossy().into_owned();
        roles.director = id(runner, "standard");
        *c = checks;
    }
    created
}

struct Fixture {
    _dir: TestDir,
    sdir: PathBuf,
    repo: PathBuf,
    outside: PathBuf,
    state: StudioState,
    seq: u64,
}

impl Fixture {
    fn new(machine: Option<&str>) -> Self {
        Self::new_checked(machine, Vec::new())
    }

    fn new_checked(machine: Option<&str>, checks_in: Vec<CheckDecl>) -> Self {
        let dir = TestDir::new("backlot-ask-run");
        let sdir = dir.join("studio");
        let base = machine.map_or_else(|| sdir.clone(), |_| dir.join("remote"));
        let repo = base.join("repo");
        let outside = dir.join("outside");
        for d in [&sdir, &repo, &outside, &base.join("work")] {
            fs::create_dir_all(d).unwrap();
        }
        fs::create_dir_all(sdir.join("roles/actor-t1-c1")).unwrap();
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["commit", "--allow-empty", "-m", "base"]);
        for (br, sub) in [
            ("feat/int", "work/integration"),
            ("feat/t1", "work/t1"),
            ("feat/t2", "work/t2"),
        ] {
            let wt = base.join(sub);
            git(&repo, &["worktree", "add", "-b", br, wt.to_str().unwrap()]);
        }
        let created = mk_studio(machine, &repo, "director", checks_in);
        let mut fx = Fixture {
            _dir: dir,
            sdir,
            repo,
            outside,
            state: StudioState::default(),
            seq: 0,
        };
        fx.reset(created);
        if machine.is_some() {
            let path = base.to_string_lossy().into_owned();
            fx.push("stage", EventKind::StudioWorker { path });
        }
        fx
    }

    fn reset(&mut self, created: EventKind) {
        self.state = StudioState::default();
        self.seq = 0;
        for kind in [
            created,
            task_created("t1", "feature", 1),
            task_created("t2", "audit", 1),
        ] {
            self.push("director", kind);
        }
    }

    fn push(&mut self, by: &str, kind: EventKind) {
        self.seq += 1;
        apply(&mut self.state, &ev(self.seq, by, kind));
    }

    fn cast(&mut self, task: &str, candidate: &str, runner: &str, profile: &str) {
        self.push(
            "director",
            EventKind::TaskCast {
                task: task.into(),
                candidate: candidate.into(),
                actor: id(runner, profile),
                reason: "test".into(),
                tier_override: false,
                priority: None,
            },
        );
    }

    fn rebuild(&mut self, director_runner: &str, checks: Vec<CheckDecl>) {
        let created = mk_studio(None, &self.repo, director_runner, checks);
        self.reset(created);
    }

    fn grant(&mut self, gid: &str, kind: PermitKind, rule: &str, role: Option<&str>) {
        let scope = role.map_or(PermitScope::Studio, |_| PermitScope::Role);
        self.push(
            "user",
            EventKind::PermitGranted {
                id: gid.into(),
                scope,
                role: role.map(str::to_string),
                permit_kind: kind,
                rule: rule.into(),
                outward: false,
                from: 1,
                runner: "test".into(),
            },
        );
    }
}

fn ask_in(
    fx: &Fixture,
    role: &str,
    task: Option<&str>,
    env: &Env,
    cwd: Option<&Path>,
    args: &[&str],
) -> Result<String, String> {
    let c = Caller {
        studio: "acme".into(),
        role: role.into(),
        task: task.map(String::from),
        session: None,
        via: None,
    };
    validate_ask_run(&fx.sdir, &fx.state, &c, env, cwd, &sv(args))
        .map(|(cmd, _)| cmd)
        .map_err(|e| e.message().to_string())
}

fn ask_err(fx: &Fixture, role: &str, task: Option<&str>, args: &[&str]) -> String {
    ask_in(fx, role, task, &Env::default(), None, args).unwrap_err()
}

fn t1_err(fx: &Fixture, args: &[&str]) -> String {
    ask_err(fx, "actor-t1-c1", Some("t1"), args)
}

fn allows(fx: &Fixture, args: &[&str]) -> bool {
    t1_err(fx, args).contains("already allowed without a card")
}

fn hub_m_err(fx: &Fixture, role: &str, env: &Env, cwd: Option<&Path>, args: &[&str]) -> String {
    let dir = cwd.and_then(Path::to_str);
    validate_ask_run_hub_machine(&fx.sdir, &fx.state, role, env, dir, &sv(args))
        .unwrap_err()
        .message()
        .to_string()
}

fn assert_prompt(msg: &str, ctx: &str) {
    assert!(msg.contains("backlot approve"), "{ctx}: {msg}");
    assert!(!msg.contains("already allowed"), "{ctx}: {msg}");
}

#[test]
fn unruled_allow_emits_three_way_runner_guidance() {
    let mut fx = Fixture::new(None);
    let mut chk = |runners: &[&str], wants: &[&str], forbid: &str| {
        for r in runners {
            fx.rebuild("pi", Vec::new());
            fx.cast("t1", "actor-a", r, "standard");
            let err = t1_err(&fx, &["pytest", "-q"]);
            assert!(err.contains("does not use an outward card"), "{r}: {err}");
            assert!(!err.contains("already allowed"), "{r}: {err}");
            assert!(!err.contains(forbid), "{r}: {err}");
            for w in wants {
                assert!(err.contains(w), "{r} missing {w}: {err}");
            }
        }
    };
    chk(
        &["pi", "omp", "claude"],
        &["shell tool", "backlot approve"],
        "already allowed",
    );
    chk(
        &["agy", "opencode"],
        &["interactive", "terminal"],
        "shell tool",
    );
    let cw = [
        "backlot check-run",
        "backlot tell director",
        "backlot ask --file",
    ];
    chk(&["cline"], &cw, "already allowed");
}

#[test]
fn readonly_audit_and_permit_roots_are_enforced_for_allow_and_git() {
    let mut fx = Fixture::new(None);
    fx.cast("t1", "actor-a", "pi", "readonly");
    fx.grant("g-sh", PermitKind::Shell, "touch *", Some("actor-a"));
    let ro = t1_err(&fx, &["touch", "x.tmp"]);
    assert!(!ro.contains("already allowed") && !ro.contains("shell tool"));
    assert!(ro.contains("read-only") || ro.contains("readonly"), "{ro}");
    assert!(allows(&fx, &["ls"]));

    fx.cast("t2", "actor-b", "pi", "standard");
    let au = ask_err(&fx, "actor-t2-c1", Some("t2"), &["touch", "x.tmp"]);
    assert!(!au.contains("already allowed") && (au.contains("read-only") || au.contains("audit")));
    assert!(ask_err(&fx, "actor-t2-c1", Some("t2"), &["ls"]).contains("already allowed"));

    fx.rebuild("pi", Vec::new());
    fx.cast("t1", "actor-a", "pi", "standard");
    let out = fx.outside.to_str().unwrap().to_string();
    assert!(t1_err(&fx, &["git", "-C", &out, "status"]).contains("cannot run via a card"));
    fx.grant("g-path", PermitKind::Path, &out, Some("actor-a"));
    assert!(allows(&fx, &["git", "-C", &out, "status"]));
}

#[test]
fn hard_deny_compound_guard_and_unpinned_cargo_behave_cleanly() {
    let c = vec![CheckDecl::new("test", "cargo test --locked", 600)];
    let mut fx = Fixture::new_checked(None, c);
    fx.cast("t1", "actor-a", "pi", "standard");
    for b in [
        &["cat", ".env"][..],
        &["env"],
        &["sh", "-c", "git status && cat .env"],
        &["sh", "-c", "git -C /etc status"],
        &["sh", "-c", "pytest -q && git push origin HEAD:main"],
    ] {
        let err = t1_err(&fx, b);
        assert!(err.contains("cannot run via a card") && err.contains("refused by backlot"));
    }
    let no_card = |args: &[&str]| {
        let msg = t1_err(&fx, args);
        assert!(!msg.contains("cannot run via a card"), "{msg}");
        assert_prompt(&msg, "no-card");
        msg
    };
    no_card(&[
        "python3",
        "tools/with space.py",
        "a && git push origin HEAD:main",
    ]);
    let q = no_card(&["python3", "tools/my script.py", "a'b"]);
    assert!(q.contains("python3 'tools/my script.py' 'a'\\''b'"));
    let un = t1_err(
        &fx,
        &["cargo", "test", "--manifest-path", "../other/Cargo.toml"],
    );
    assert!(!un.contains("pinned cargo"), "{un}");
    assert_prompt(&un, "pinned cargo");
    assert!(allows(&fx, &["echo", "hello; rm -rf /"]));
    assert!(allows(&fx, &["cargo", "test", "--locked"]));
}

#[test]
fn pre_allowed_rules_distinguish_pi_prompting_and_default_deny_runners() {
    let checks = vec![
        CheckDecl::new("py", "sh -c 'pytest -q'", 600),
        CheckDecl::new("locked", "cargo test --locked", 600),
    ];
    let mut fx = Fixture::new(None);
    for (r, allow_sh, allow_ro) in [
        ("pi", true, true),
        ("omp", true, true),
        ("claude", true, true),
        ("agy", false, true),
        ("opencode", false, false),
        ("cline", false, false),
    ] {
        fx.rebuild("pi", checks.clone());
        fx.cast("t1", "actor-a", r, "standard");
        fx.grant("g1", PermitKind::Shell, "npm test", Some("actor-a"));

        assert_eq!(allows(&fx, &["sh", "-c", "pytest -q"]), allow_sh, "{r}");
        assert_eq!(allows(&fx, &["npm", "test"]), allow_sh, "{r}");
        assert_eq!(allows(&fx, &["rg", "needle"]), allow_ro, "{r}");
        if matches!(r, "pi" | "omp" | "claude") {
            assert_prompt(&t1_err(&fx, &["sh", "-c", "pytest -q", "extra"]), r);
        }
        if matches!(r, "pi" | "claude" | "cline" | "omp") {
            assert!(allows(&fx, &["cargo", "test", "--locked"]), "{r}");
        }
    }

    // H-01: non-hollywood `pi` roles no longer statically prefix-allow `backlot`
    // in `pi-hook.sh`; read-only `backlot status` is pre-allowed via the
    // read-only hook, mutating `backlot progress` prompts on `pi`, while
    // `claude` keeps static `Bash(backlot *)` pre-allow.
    fx.rebuild("pi", Vec::new());
    let d_status = ask_err(&fx, "director", None, &["backlot", "status"]);
    assert!(
        d_status.contains("already allowed without a card"),
        "{d_status}"
    );
    let d_progress = ask_err(&fx, "director", None, &["backlot", "progress"]);
    assert_prompt(&d_progress, "pi");

    fx.rebuild("claude", Vec::new());
    let c_progress = ask_err(&fx, "director", None, &["backlot", "progress"]);
    assert!(
        c_progress.contains("already allowed without a card"),
        "{c_progress}"
    );
}

#[test]
fn legacy_runnerless_outward_card_refuse_and_hub_machine_behave_as_specified() {
    let mut fx = Fixture::new(None);
    let h = ask_err(&fx, "helper", None, &["pytest", "-q"]);
    assert_eq!(h, "'pytest -q' is already allowed without a card");
    assert!(!ask_err(&fx, "helper", Some("t2"), &["touch", "x.tmp"]).contains("already allowed"));

    fx.cast("t1", "actor-a", "pi", "standard");
    let env = Env::default();
    let push = ["git", "push", "origin", "HEAD:main"];
    let ok = ask_in(&fx, "actor-t1-c1", Some("t1"), &env, None, &push).unwrap();
    assert!(ok.contains("push"));
    assert!(t1_err(&fx, &["git", "-C", "/etc", "status"]).contains("cannot run via a card"));

    for (r, want) in [
        ("pi", "backlot approve"),
        ("agy", "terminal"),
        ("cline", "backlot check-run"),
    ] {
        let mut mfx = Fixture::new(Some("host-b"));
        mfx.cast("t1", "actor-a", r, "standard");
        let err = hub_m_err(&mfx, "actor-t1-c1", &env, None, &["pytest", "-q"]);
        assert!(err.contains(want), "{r}: {err}");
        assert!(!err.contains("already allowed"), "{r}: {err}");
    }
    let pin = "RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=\"$HOME/.cache/backlot-target\" \"$HOME/.cargo/bin/cargo\" test --locked";
    let pcheck = vec![CheckDecl::new("pin", pin, 600)];
    fx.rebuild("pi", pcheck.clone());
    fx.cast("t1", "actor-a", "pi", "standard");
    let mut mfx = Fixture::new_checked(Some("host-b"), pcheck);
    mfx.cast("t1", "actor-a", "pi", "standard");
    let lwork = fx.sdir.join("work/t1");
    let mwork = mfx.repo.parent().unwrap().join("work/t1");
    let mut penv = Env::default();
    penv.vars.insert("HOME".into(), "/home/user".into());
    penv.vars
        .insert("RUSTUP_TOOLCHAIN".into(), "1.100.0".into());
    penv.vars.insert(
        "CARGO_TARGET_DIR".into(),
        "/home/user/.cache/backlot-target".into(),
    );
    penv.vars
        .insert("PATH".into(), "/home/user/.cargo/bin:/usr/bin".into());
    let argv = ["cargo", "test", "-p", "other"];
    let ask = ask_in(&fx, "actor-t1-c1", Some("t1"), &penv, Some(&lwork), &argv).unwrap_err();
    assert!(ask.contains("already allowed"), "{ask}");
    let hm = hub_m_err(&mfx, "actor-t1-c1", &penv, Some(&mwork), &argv);
    assert!(!hm.contains("cannot run via a card"), "{hm}");
    assert_prompt(&hm, "hub-machine");
}
