//! CLI-level hermeticity for the process-ancestry guard: tests choose
//! the caller's chain explicitly instead of inheriting the runner's.

use crate::cli::Fail;
use crate::cli_testkit::{run_no_role_ancestor, run_role_ancestor, scratch};

fn args(words: &[&str]) -> Vec<String> {
    words.iter().map(|s| (*s).to_string()).collect()
}

fn server_service(env: &crate::cli::Env, role: Option<&str>) -> Result<String, Fail> {
    let argv = args(&["server", "service", "--print"]);
    match role {
        Some(role) => run_role_ancestor(&argv, env, role),
        None => run_no_role_ancestor(&argv, env),
    }
}

#[test]
fn an_injected_person_chain_allows_a_user_only_command() {
    let (_scratch, env) = scratch();
    let out = server_service(&env, None).expect("person shell may print the service unit");
    assert!(out.contains("[Unit]"), "{out}");
}

#[test]
fn injected_role_and_hollywood_chains_still_refuse_user_only_commands() {
    let (_scratch, env) = scratch();
    for role in ["producer", "director", "actor-t1-c1", "hollywood"] {
        let err = server_service(&env, Some(role)).unwrap_err();
        assert!(
            err.message().contains("role terminal ancestor"),
            "{role}: {err:?}"
        );
    }
}

#[test]
fn the_injected_chain_is_explicit_per_invocation() {
    let (_scratch, env) = scratch();
    assert!(server_service(&env, Some("producer")).is_err());
    assert!(
        server_service(&env, None).is_ok(),
        "a following no-role invocation must not inherit the earlier refusal"
    );
}

#[cfg(target_os = "linux")]
mod real_reader {
    use std::process::{Command, Stdio};

    fn current_test_binary() -> std::path::PathBuf {
        std::env::current_exe().expect("test binary path")
    }

    fn run_layer(layer: &str, extra_env: &[(&str, &str)]) -> bool {
        let mut cmd = Command::new(current_test_binary());
        cmd.args([
            "proc_guard_cli_tests::real_reader::real_reader_layer",
            "--exact",
            "--nocapture",
        ])
        .env("PROC_GUARD_TEST_LAYER", layer)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        for (key, value) in extra_env {
            cmd.env(key, value);
        }
        cmd.status().is_ok_and(|s| s.success())
    }

    /// Layer 2 (grandchild): its own environment has no role, but its parent
    /// does. Production `cli::run` must use the real process tree and refuse.
    /// Layer 1 is the role ancestor; layer 0 is the outer test controlling it.
    #[test]
    fn real_reader_layer() {
        match std::env::var("PROC_GUARD_TEST_LAYER").as_deref() {
            Ok("role") => {
                assert!(run_layer("person", &[("BACKLOT_ROLE", "")]));
            }
            Ok("person") => {
                let (_scratch, env) = crate::cli_testkit::scratch();
                let argv = vec!["server".into(), "service".into(), "--print".into()];
                let err = crate::cli::run(&argv, &env).unwrap_err();
                assert!(
                    err.message().contains("role terminal ancestor"),
                    "production cli::run did not read the real role ancestor: {err:?}"
                );
            }
            _ => {}
        }
    }

    #[test]
    fn production_cli_run_uses_the_real_process_reader_by_default() {
        assert!(run_layer(
            "role",
            &[
                ("BACKLOT_ROLE", "producer"),
                ("BACKLOT_STUDIO", "acme-shop"),
                ("BACKLOT_TERMINAL", "bl-acme-shop-producer"),
            ],
        ));
    }
}
