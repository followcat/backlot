//! Regression tests for the environment `backlot check-run` hands to
//! declared checks: no role PATH shim, and no role-owned git hook config.

use std::fs;
use std::path::PathBuf;

use crate::cli::Env;
use crate::cli_testkit::{CAST_TOML, Scratch, fixture, ok, scratch};
use crate::store;

fn with_path(mut env: Env) -> Env {
    if let Ok(path) = std::env::var("PATH") {
        env.vars.insert("PATH".into(), path);
    }
    env
}

fn setup_studio(checks_toml: &str) -> (Scratch, Env) {
    let (scratch, env) = scratch();
    let env = with_path(env);
    let cast = fixture(
        &scratch,
        "cast.toml",
        &format!("design_gate = \"off\"\n{CAST_TOML}\n{checks_toml}"),
    );
    ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
    let req = fixture(&scratch, "req.md", "# requirement\nbuild the shop\n");
    ok(
        &env,
        &format!("req revise --file {req} --summary first-cut --as producer"),
    );
    ok(&env, "plan request --as producer");
    let plan = fixture(&scratch, "plan.md", "# plan\n");
    ok(
        &env,
        &format!("plan publish --kind plan --file {plan} --as writer"),
    );
    let acc = fixture(&scratch, "acc.md", "# acceptance\n");
    ok(
        &env,
        &format!("plan publish --kind acceptance --file {acc} --as writer"),
    );
    let disp = fixture(&scratch, "dispatch.md", "director: go\n");
    ok(&env, &format!("dispatch --file {disp} --as producer"));
    ok(
        &env,
        &format!("task new --title cart --kind feature --acceptance-file {acc} --as director"),
    );
    ok(
        &env,
        "cast --task t1 --actor actor-a --reason strongest --as director",
    );
    (scratch, env)
}

fn task_work_area(scratch: &Scratch, task: &str) -> PathBuf {
    let work = store::studio_dir(&scratch.dir, "acme-shop")
        .join("work")
        .join(task);
    fs::create_dir_all(&work).unwrap();
    work
}

fn only_log(scratch: &Scratch, role: &str) -> String {
    let dir = store::studio_dir(&scratch.dir, "acme-shop")
        .join("roles")
        .join(role)
        .join("check-runs");
    let logs: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    assert_eq!(logs.len(), 1, "expected one check log: {logs:?}");
    fs::read_to_string(&logs[0]).unwrap()
}

fn write_fake_git_shim(scratch: &Scratch) -> PathBuf {
    let bin = scratch.files.join("role-shim-bin");
    fs::create_dir_all(&bin).unwrap();
    let git = bin.join("git");
    fs::write(
        &git,
        "#!/bin/sh\n# backlot-guard-shim\necho 'role.refused: git path outside work area' >&2\nexit 1\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&git).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&git, perms).unwrap();
    }
    bin
}

#[test]
fn check_run_strips_guard_shim_dirs_from_path() {
    let (scratch, mut env) = setup_studio(
        r#"
[[checks]]
name = "envprobe"
run = '''printf 'path=%s\n' "$PATH"; printf 'git_config_count=%s\n' "${GIT_CONFIG_COUNT:-unset}"; git -C /home/user/x status 2>&1 || true'''
timeout_s = 30
"#,
    );
    let shim = write_fake_git_shim(&scratch);
    let inherited = env
        .vars
        .get("PATH")
        .cloned()
        .unwrap_or_else(|| "/usr/bin:/bin".to_string());
    env.vars.insert(
        "PATH".into(),
        format!("{}:{inherited}", shim.to_string_lossy()),
    );
    env.vars.insert("GIT_CONFIG_COUNT".into(), "1".into());
    env.vars
        .insert("GIT_CONFIG_KEY_0".into(), "core.hooksPath".into());
    env.vars.insert(
        "GIT_CONFIG_VALUE_0".into(),
        store::studio_dir(&scratch.dir, "acme-shop")
            .join("roles/actor-t1-c1/git-hooks")
            .to_string_lossy()
            .into_owned(),
    );
    let work = task_work_area(&scratch, "t1");

    let out = ok(&env, "check-run envprobe --verbose --as actor-t1-c1");

    assert!(out.contains("pass (exit 0)"), "{out}");
    assert!(
        out.contains(&work.to_string_lossy().into_owned()),
        "check must run in the task work area: {out}"
    );
    let raw = only_log(&scratch, "actor-t1-c1");
    let shim_text = shim.to_string_lossy().into_owned();
    assert!(
        !raw.contains(&shim_text),
        "check child PATH still contains the guard shim dir {shim_text}:\n{raw}"
    );
    assert!(
        !raw.contains("role.refused"),
        "check child git still hit the role guard:\n{raw}"
    );
    assert!(
        raw.contains("git_config_count=unset"),
        "undeclared GIT_CONFIG_* must stay out of the check env:\n{raw}"
    );
}
