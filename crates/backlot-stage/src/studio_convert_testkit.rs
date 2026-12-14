//! Shared scratch fixtures for finished-single-studio conversion tests.

use std::fs;
use std::path::{Path, PathBuf};

use backlot_model::event::{ActorIdentity, EventKind};
use backlot_model::{EventBy, NewEvent};

use crate::cli::Env;
use crate::cli_testkit::{Scratch, commit_in, fixture, git, ok};
use crate::store::{self, Pending};
use crate::studio_cast_tests::REAL_CAST;
use crate::test_support::TestDir;

pub(crate) struct ConvertFixture {
    pub outside: TestDir,
    pub alpha: PathBuf,
    pub beta: PathBuf,
    pub sdir: PathBuf,
    pub base_sha: String,
    pub tip_sha: String,
}

pub(crate) fn repo_at(root: &Path, name: &str) -> PathBuf {
    let p = root.join(name);
    fs::create_dir_all(&p).unwrap();
    git(&p, &["init", "-b", "main"]);
    fs::write(p.join("f"), format!("{name}\n")).unwrap();
    git(&p, &["add", "."]);
    git(&p, &["commit", "-m", "base"]);
    p
}

fn append_raw(dir: &Path, role: &str, kind: EventKind) {
    store::append(dir, move |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(EventBy::role(role), kind),
            files: Vec::new(),
        })
    })
    .unwrap();
}

fn close_with_session(dir: &Path, role: &str, session: &str) {
    let (model, effort, profile) = match role {
        "writer" => ("model-w", "medium", "standard"),
        "supervisor" => ("model-s", "high", "standard"),
        _ => ("model-a", "high", "worktree"),
    };
    let actor = ActorIdentity {
        runner: "fake".into(),
        runner_version: None,
        model: model.into(),
        effort: Some(effort.into()),
        permission_profile: profile.into(),
    };
    append_raw(
        dir,
        "stage",
        EventKind::RoleStarted {
            role: role.into(),
            terminal: Some(format!("bl-acme-shop-{role}")),
            actor: Some(actor),
            session_id: Some(session.into()),
            reason: Some("test start".into()),
            prompt_hash: Some(format!("hash-{role}")),
            prompt_bytes: None,
            compact_tokens: None,
        },
    );
    append_raw(
        dir,
        "stage",
        EventKind::RoleClosed {
            role: role.into(),
            reason: Some("test close".into()),
        },
    );
}

fn cast_toml(scratch: &Scratch) -> String {
    let with_supervisor = REAL_CAST.replacen(
        "\n[[candidates]]",
        "\n[supervisor]\nrunner = \"fake\"\nmodel = \"model-s\"\neffort = \"high\"\npermission_profile = \"standard\"\n\n[[candidates]]",
        1,
    );
    fixture(
        scratch,
        "cast.toml",
        &format!("design_gate = \"off\"\n{with_supervisor}"),
    )
}

fn add_worktree(repo: &Path, branch: &str, target: &Path, base: Option<&str>) {
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    let target_s = target.to_string_lossy().into_owned();
    let mut args = vec!["worktree", "add", "-b", branch, &target_s];
    if let Some(base) = base {
        args.push(base);
    }
    git(repo, &args);
}

/// A finished single-repository studio with one accepted, merged delivery,
/// clean terminal task worktrees, and closed writer/supervisor roles that
/// still carry resumable session ids. The conversion must preserve the
/// integration state and clear those resume handles.
pub(crate) fn finished_single(scratch: &Scratch, env: &Env) -> ConvertFixture {
    let outside = TestDir::new("backlot-convert-src");
    let alpha = repo_at(&outside, "alpha");
    let beta = repo_at(&outside, "beta");
    let bare = outside.join("alpha-remote.git");
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-b", "main"]);
    git(&alpha, &["remote", "add", "origin", bare.to_str().unwrap()]);
    let cast = cast_toml(scratch);
    ok(
        env,
        &format!(
            "studio new --title Shop --repo {} --cast {cast}",
            alpha.display()
        ),
    );
    let sdir = store::studio_dir(&scratch.dir, "acme-shop");
    let req = fixture(scratch, "req.md", "# req\n");
    ok(
        env,
        &format!("req revise --file {req} --summary s --as producer"),
    );
    let acc = fixture(scratch, "acc.md", "# acc\n");
    ok(
        env,
        &format!("task new --title one --kind feature --acceptance-file {acc} --as director"),
    );
    ok(env, "cast --task t1 --actor actor-a --as director");
    let integration_branch = "backlot/acme-shop/integration";
    let integration = sdir.join("work/integration");
    add_worktree(&alpha, integration_branch, &integration, None);
    let task_branch = "backlot/acme-shop/t1";
    let task = sdir.join("work/t1");
    add_worktree(&alpha, task_branch, &task, Some(integration_branch));
    let base_sha = git(&task, &["rev-parse", "HEAD"]);
    let tip_sha = commit_in(&task, "one");
    let report = fixture(scratch, "report.md", "# report\n");
    ok(
        env,
        &format!(
            "deliver --commits {base_sha}..{tip_sha} --report {report} --as actor-t1-c1 --task t1"
        ),
    );
    ok(
        env,
        "review --task t1 --delivery 1 --verdict accepted --conclusion done --as director",
    );
    git(&integration, &["merge", task_branch]);
    append_raw(
        &sdir,
        "stage",
        EventKind::SupervisionSkipped {
            task: "t1".into(),
            delivery: 1,
            audit_task: None,
            reason: "fixture terminal".into(),
        },
    );
    close_with_session(&sdir, "writer", "writer-session");
    close_with_session(&sdir, "supervisor", "supervisor-session");
    close_with_session(&sdir, "actor-t1-c1", "actor-session");
    ok(env, "studio finish --force --as user");
    ConvertFixture {
        outside,
        alpha,
        beta,
        sdir,
        base_sha,
        tip_sha,
    }
}

pub(crate) fn event_count(dir: &Path) -> usize {
    store::load_events(dir).unwrap().0.len()
}

pub(crate) fn convert(scratch: &Scratch, env: &Env, fx: &ConvertFixture) -> String {
    let _ = scratch;
    ok(
        env,
        &format!(
            "studio member add --member {} --reason grow",
            fx.beta.display()
        ),
    )
}
