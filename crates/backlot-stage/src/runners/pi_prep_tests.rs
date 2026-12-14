//! Tests for `pi::prepare` and `pi::prepare_with`: isolated tree
//! creation, `0700`/`0600` file and directory modes, symlink rules for
//! `models.json` and optional `auth.json`, signal truncation, and
//! machine-role `MachineDriver::home_dir` resolution.

use std::cell::RefMut;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use backlot_model::ActorIdentity;
use hc_proto::client::{CallError, Client};
use hc_proto::terminal::{ReadResult, RunParams, RunResult, Terminal};
use serde_json::Value;

use super::pi::*;
use super::{LaunchCtx, Prep, plan, prep_failed_reason, prep_signals_file};
use crate::driver::{Fut, MachineDriver, SendHandle};
use crate::gitcmd::GitRun;
use crate::test_support::TestDir;

fn pi_actor(profile: &str) -> ActorIdentity {
    ActorIdentity {
        runner: "pi".into(),
        runner_version: None,
        model: MODELS[0].into(),
        effort: Some("high".into()),
        permission_profile: profile.into(),
    }
}

fn pi_ctx<'a>(
    cwd: &'a str,
    studio_dir: &'a str,
    env: &'a BTreeMap<String, String>,
    machine: bool,
) -> LaunchCtx<'a> {
    LaunchCtx {
        terminal: "bl-s-t1",
        cwd,
        prompt: Some("begin"),
        resume: None,
        studio_dir,
        stage_env: env,
        role: "actor-t1-c1",
        checks: &[],
        answer_trust: true,
        machine,
        compact_tokens: None,
    }
}

#[test]
fn prepare_writes_isolated_tree_links_shared_files_and_sets_modes() {
    let dir = TestDir::new("bl-pi-prep");
    let home = dir.join("home");
    let shared = home.join(".pi/agent");
    fs::create_dir_all(&shared).unwrap();
    fs::write(shared.join("models.json"), r#"{"providers":{}}"#).unwrap();

    let studio = dir.join("state/studios/acme-shop");
    let cwd = dir.join("acme-shop");
    fs::create_dir_all(&cwd).unwrap();
    let env = BTreeMap::from([("HOME".into(), home.to_string_lossy().into_owned())]);
    let ctx = pi_ctx(cwd.to_str().unwrap(), studio.to_str().unwrap(), &env, false);
    let prep_enum = plan(&pi_actor("worktree"), &ctx)
        .unwrap()
        .prep
        .expect("pi prep");
    assert_eq!(prep_signals_file(&prep_enum), None);
    assert_eq!(prep_failed_reason(&prep_enum), PI_PREP_FAILED);
    let Prep::Pi(prep) = prep_enum else {
        panic!("pi prep");
    };

    prepare(&prep).unwrap();
    assert_eq!(
        fs::read_link(prep.agent_dir.join("models.json")).unwrap(),
        shared.join("models.json")
    );
    assert!(!prep.agent_dir.join("auth.json").exists());
    assert_eq!(
        fs::read_to_string(prep.agent_dir.join("settings.json")).unwrap(),
        "{\"quietStartup\":true,\"defaultProjectTrust\":\"never\",\"compaction\":{\"enabled\":true,\"reserveTokens\":16384,\"keepRecentTokens\":20000}}\n"
    );
    assert_eq!(fs::read_to_string(&prep.signals).unwrap(), "");
    assert!(
        fs::read_to_string(&prep.hook)
            .unwrap()
            .starts_with("#!/bin/sh")
    );
    assert!(
        fs::read_to_string(&prep.guard)
            .unwrap()
            .contains(&prep.hook.to_string_lossy().to_string())
    );
    assert!(!cwd.join(".git/info/exclude").exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&prep.agent_dir), 0o700);
        assert_eq!(mode(&prep.sessions_dir), 0o700);
        assert_eq!(mode(&prep.agent_dir.join("settings.json")), 0o600);
        assert_eq!(mode(&prep.signals), 0o600);
        assert_eq!(mode(&prep.hook), 0o700);
        assert_eq!(mode(&prep.guard), 0o600);
    }

    // Re-running with optional auth.json present links auth.json and resets signals.
    fs::write(shared.join("auth.json"), r#"{"token":"x"}"#).unwrap();
    fs::write(&prep.signals, "stale\n").unwrap();
    prepare(&prep).unwrap();
    assert_eq!(
        fs::read_link(prep.agent_dir.join("auth.json")).unwrap(),
        shared.join("auth.json")
    );
    assert_eq!(fs::read_to_string(&prep.signals).unwrap(), "");

    // Missing required models.json fails prepare cleanly.
    fs::remove_file(shared.join("models.json")).unwrap();
    let err = prepare(&prep).unwrap_err();
    assert!(err.contains("models.json"), "{err}");
}

#[derive(Default)]
struct RecordingDriver {
    home: PathBuf,
    auth_present: bool,
    calls: Mutex<Vec<String>>,
}

impl RecordingDriver {
    fn push(&self, s: String) {
        self.calls.lock().unwrap().push(s);
    }
}

impl MachineDriver for RecordingDriver {
    fn run<'a>(&self, _: &'a Client, _: RunParams) -> Fut<'a, Result<RunResult, CallError>> {
        unimplemented!()
    }
    fn get<'a>(&self, _: &'a Client, _: &str) -> Fut<'a, Result<Terminal, CallError>> {
        unimplemented!()
    }
    fn kill<'a>(&self, _: &'a Client, _: &str) -> Fut<'a, Result<Terminal, CallError>> {
        unimplemented!()
    }
    fn rm<'a>(&self, _: &'a Client, _: &str) -> Fut<'a, Result<Value, CallError>> {
        unimplemented!()
    }
    fn read<'a>(&self, _: &'a Client, _: &str) -> Fut<'a, Result<ReadResult, CallError>> {
        unimplemented!()
    }
    fn send<'a>(&self, _: &'a Client, _: &str, _: &str) -> Fut<'a, Result<Value, CallError>> {
        unimplemented!()
    }
    fn send_handle(&self, _: &Client) -> SendHandle {
        unimplemented!()
    }
    fn keys<'a>(&self, _: &'a Client, _: &str, _: &[&str]) -> Fut<'a, Result<Value, CallError>> {
        unimplemented!()
    }
    fn label<'a>(
        &self,
        _: &'a Client,
        _: &str,
        _: &BTreeMap<String, String>,
    ) -> Fut<'a, Result<Value, CallError>> {
        unimplemented!()
    }
    fn keep<'a>(&self, _: &'a Client, _: &str, _: bool) -> Fut<'a, Result<Value, CallError>> {
        unimplemented!()
    }
    fn supports(&self, _: &Client, _: &str) -> bool {
        false
    }
    fn git(&self) -> RefMut<'_, Box<GitRun<'static>>> {
        unimplemented!()
    }
    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        self.push(format!("mkdir:{}", path.display()));
        Ok(())
    }
    fn write_file(&self, _: &Path, _: &[u8]) -> io::Result<()> {
        Ok(())
    }
    fn write_file_mode(&self, path: &Path, _body: &[u8], mode: u32) -> io::Result<()> {
        self.push(format!("write:{mode:o}:{}", path.display()));
        Ok(())
    }
    fn write_executable(&self, _: &Path, _: &str) -> io::Result<()> {
        Ok(())
    }
    fn read_file(&self, _: &Path) -> io::Result<String> {
        Err(io::Error::new(io::ErrorKind::NotFound, "unused"))
    }
    fn link_file(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.push(format!("link:{}->{}", to.display(), from.display()));
        Ok(())
    }
    fn home_dir(&self) -> io::Result<PathBuf> {
        self.push("home_dir".into());
        Ok(self.home.clone())
    }
    fn link_file_if_exists(&self, from: &Path, to: &Path) -> io::Result<bool> {
        self.push(format!("link_if:{}->{}", to.display(), from.display()));
        Ok(self.auth_present)
    }
    fn set_dir_mode(&self, path: &Path, mode: u32) -> io::Result<()> {
        self.push(format!("chmod:{mode:o}:{}", path.display()));
        Ok(())
    }
}

#[test]
fn prepare_with_resolves_machine_home_via_driver_and_sets_modes() {
    let empty_env = BTreeMap::new();
    let ctx = pi_ctx(
        "/home/user/acme-shop",
        "/home/user/state/studios/acme-shop",
        &empty_env,
        true,
    );
    let launch = plan(&pi_actor("worktree"), &ctx).unwrap();
    let Some(Prep::Pi(prep)) = launch.prep else {
        panic!("pi prep");
    };
    let driver = RecordingDriver {
        home: PathBuf::from("/remote/alice"),
        auth_present: true,
        ..Default::default()
    };
    prepare_with(&driver, &prep).unwrap();
    let calls = driver.calls.lock().unwrap();
    for expected in [
        "home_dir".to_string(),
        format!("chmod:700:{}", prep.agent_dir.display()),
        format!("chmod:700:{}", prep.sessions_dir.display()),
        format!(
            "link:{}->/remote/alice/.pi/agent/models.json",
            prep.agent_dir.join("models.json").display()
        ),
        format!(
            "link_if:{}->/remote/alice/.pi/agent/auth.json",
            prep.agent_dir.join("auth.json").display()
        ),
        format!(
            "write:600:{}",
            prep.agent_dir.join("settings.json").display()
        ),
        format!("write:600:{}", prep.signals.display()),
        format!("write:700:{}", prep.hook.display()),
        format!("write:600:{}", prep.guard.display()),
    ] {
        assert!(calls.contains(&expected), "missing {expected} in {calls:?}");
    }
}
