//! Regression coverage for pinned-cargo pre-tool decisions.
//!
//! These tests use neutral scratch studios. They pin down who the new
//! enforcement applies to: hub actor roles in a studio with one consistent
//! declared cargo pin, never fixed roles or unpinned studios.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::json;

use crate::cli::Env;
use crate::cli_testkit::Scratch;

struct CargoHookCase {
    _scratch: Scratch,
    env: Env,
    work: PathBuf,
    sig: PathBuf,
    prefix: String,
}

fn pinned_prefix() -> &'static str {
    "RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=\"$HOME/.cache/backlot-target\" \"$HOME/.cargo/bin/cargo\""
}

fn cargo_case(role: &str, area: &str, pinned: bool, overlay: bool) -> CargoHookCase {
    let (scratch, mut env) = crate::cli_testkit::scratch();
    let home = scratch.dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    env.vars
        .insert("HOME".into(), home.to_string_lossy().into_owned());

    let prefix = pinned_prefix();
    let cast = if pinned {
        format!(
            "{}\n[[checks]]\nname = \"fmt\"\nrun = '{prefix} fmt --all -- --check'\n\n[[checks]]\nname = \"unit\"\nrun = '{prefix} test -p backlot-model'\n\n[[checks]]\nname = \"lint\"\nrun = '{prefix} clippy -p backlot-model -- -D warnings'\n",
            crate::cli_testkit::CAST_TOML
        )
    } else {
        format!(
            "{}\n[[checks]]\nname = \"unit\"\nrun = 'cargo test --workspace'\n",
            crate::cli_testkit::CAST_TOML
        )
    };
    let cast = crate::cli_testkit::fixture(&scratch, "cast-cargo-hook.toml", &cast);
    crate::cli_testkit::ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );

    let sdir = crate::store::studio_dir(&scratch.dir, "acme-shop");
    let work = sdir.join("work").join(area);
    std::fs::create_dir_all(&work).unwrap();
    env.vars.insert("BACKLOT_ROLE".into(), role.into());
    if overlay {
        env.vars.insert("RUSTUP_TOOLCHAIN".into(), "1.100.0".into());
        env.vars.insert(
            "CARGO_TARGET_DIR".into(),
            format!("{}/.cache/backlot-target", home.to_string_lossy()),
        );
        env.vars.insert(
            "PATH".into(),
            format!(
                "{}:{}:{}",
                sdir.join("roles").join(role).join("bin").display(),
                home.join(".cargo/bin").display(),
                "/usr/bin"
            ),
        );
    }

    CargoHookCase {
        _scratch: scratch,
        env,
        work,
        sig: sdir.join("roles").join(role).join("signals.jsonl"),
        prefix: prefix.into(),
    }
}

fn run_cmd_hook(case: &CargoHookCase, command: &str, cwd: &Path) -> String {
    let payload = json!({
        "hook_event_name": "PreToolUse",
        "cwd": cwd,
        "tool_input": {"command": command},
    });
    let argv = vec![
        "--runner".into(),
        "cmd".into(),
        "--file".into(),
        case.sig.to_string_lossy().into_owned(),
    ];
    let body = payload.to_string();
    let mut input = body.as_bytes();
    let mut out = Vec::new();
    assert_eq!(
        crate::hook::run_io_env(
            &argv,
            &case.env,
            cwd,
            std::time::Duration::from_millis(1500),
            &mut input,
            &mut out,
        ),
        ExitCode::SUCCESS
    );
    String::from_utf8(out).unwrap()
}

#[test]
fn unpinned_studio_does_not_turn_plain_cargo_into_a_hook_denial() {
    let case = cargo_case("actor-t1-c1", "t1", false, false);
    for command in [
        "cargo test --workspace",
        "cargo test --manifest-path /tmp/other/Cargo.toml",
    ] {
        let out = run_cmd_hook(&case, command, &case.work);
        assert!(out.is_empty(), "{command}: {out}");
    }
}

#[test]
fn fixed_roles_keep_their_previous_plain_and_targeted_cargo_decisions() {
    let case = cargo_case("director", "integration", true, false);
    for command in [
        "cargo test -p backlot-model".to_string(),
        format!("{} test -p backlot-stage hook", case.prefix),
    ] {
        let out = run_cmd_hook(&case, &command, &case.work);
        assert!(out.is_empty(), "{command}: {out}");
    }
}

#[test]
fn actor_plain_cargo_without_the_launch_overlay_is_still_denied() {
    let case = cargo_case("actor-t1-c1", "t1", true, false);
    let out = run_cmd_hook(&case, "cargo test -p backlot-model", &case.work);
    assert!(out.contains("\"permissionDecision\":\"deny\""), "{out}");
    assert!(
        out.contains("plain cargo without the pinned launch environment"),
        "{out}"
    );
}
