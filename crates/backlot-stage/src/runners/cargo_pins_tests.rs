//! Positive and negative recognition of the studio-pinned cargo shape.

use std::collections::BTreeMap;

use backlot_model::event::CheckDecl;

use super::cargo_pins::{
    from_checks, is_pinned_command, is_plain_pinned_command, overlay_launch_env,
};

fn check(name: &str, run: &str) -> CheckDecl {
    CheckDecl::new(name, run, 600)
}

fn checks() -> Vec<CheckDecl> {
    let prefix = "RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=\"$HOME/.cache/backlot-target\" \"$HOME/.cargo/bin/cargo\"";
    vec![
        check("fmt", &format!("{prefix} fmt --all -- --check")),
        check("unit", &format!("{prefix} test -p backlot-model")),
        check(
            "lint",
            &format!("{prefix} clippy -p backlot-model -- -D warnings"),
        ),
    ]
}

#[test]
fn derives_one_consistent_shape() {
    let pins = from_checks(&checks()).unwrap();
    assert_eq!(pins.toolchain, "1.100.0");
    assert_eq!(pins.target_dir, "$HOME/.cache/backlot-target");
    assert_eq!(pins.cargo, "$HOME/.cargo/bin/cargo");
    let env = pins.launch_env("/home/user").unwrap();
    assert_eq!(env["RUSTUP_TOOLCHAIN"], "1.100.0");
    assert_eq!(env["CARGO_TARGET_DIR"], "/home/user/.cache/backlot-target");
}

#[test]
fn launch_overlay_replaces_only_the_pinned_context() {
    let mut env = BTreeMap::from([
        ("UNRELATED".into(), "kept".into()),
        ("RUSTUP_TOOLCHAIN".into(), "wrong".into()),
    ]);
    assert!(overlay_launch_env(&mut env, &checks(), "/home/user"));
    assert_eq!(env["UNRELATED"], "kept");
    assert_eq!(env["RUSTUP_TOOLCHAIN"], "1.100.0");
    assert_eq!(env["CARGO_TARGET_DIR"], "/home/user/.cache/backlot-target");
    let mut empty = BTreeMap::new();
    assert!(!overlay_launch_env(&mut empty, &[], "/home/user"));
    assert!(empty.is_empty());
}

#[test]
fn matches_exact_and_quote_normalized_pinned_forms() {
    let quoted = "RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=\"$HOME/.cache/backlot-target\" \"$HOME/.cargo/bin/cargo\" fmt --all";
    let unquoted = "RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=$HOME/.cache/backlot-target $HOME/.cargo/bin/cargo test -p backlot-model";
    let expanded = "RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=/home/user/.cache/backlot-target /home/user/.cargo/bin/cargo clippy -p backlot-model";
    for line in [quoted, unquoted, expanded] {
        assert!(is_pinned_command(line, &checks(), "/home/user"), "{line}");
    }
}

#[test]
fn plain_cargo_needs_the_actual_pinned_launch_environment() {
    let path = "/role/bin:/home/user/.cargo/bin:/usr/bin";
    assert!(is_plain_pinned_command(
        "cargo fmt --all",
        &checks(),
        "/home/user",
        Some("1.100.0"),
        Some("/home/user/.cache/backlot-target"),
        Some(path),
    ));
    for (toolchain, target, path) in [
        (
            Some("1.99.0"),
            Some("/home/user/.cache/backlot-target"),
            Some(path),
        ),
        (Some("1.100.0"), Some("/tmp/other"), Some(path)),
        (
            Some("1.100.0"),
            Some("/home/user/.cache/backlot-target"),
            Some("/usr/bin"),
        ),
    ] {
        assert!(!is_plain_pinned_command(
            "cargo fmt --all",
            &checks(),
            "/home/user",
            toolchain,
            target,
            path,
        ));
    }
    for line in [
        "cargo clean",
        "env cargo fmt",
        "cargo fmt && echo done",
        "cargo test --manifest-path /tmp/other/Cargo.toml",
        "cargo clippy --target-dir /tmp/other",
    ] {
        assert!(!is_plain_pinned_command(
            line,
            &checks(),
            "/home/user",
            Some("1.100.0"),
            Some("/home/user/.cache/backlot-target"),
            Some(path),
        ));
    }
}

#[test]
fn rejects_wrappers_other_env_other_verbs_and_chains() {
    for line in [
        "X=1 RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=$HOME/.cache/backlot-target $HOME/.cargo/bin/cargo fmt",
        "env RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=$HOME/.cache/backlot-target $HOME/.cargo/bin/cargo fmt",
        "RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=$HOME/.cache/backlot-target $HOME/.cargo/bin/cargo clean",
        "RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=$HOME/.cache/backlot-target $HOME/.cargo/bin/cargo publish",
        "RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=$HOME/.cache/backlot-target $HOME/.cargo/bin/cargo fmt && echo done",
        "RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=$HOME/.cache/backlot-target sh -c cargo fmt",
        "RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=$HOME/.cache/backlot-target $HOME/.cargo/bin/cargo test --manifest-path /tmp/other/Cargo.toml",
        "RUSTUP_TOOLCHAIN=1.100.0 CARGO_TARGET_DIR=$HOME/.cache/backlot-target $HOME/.cargo/bin/cargo clippy --target-dir /tmp/other",
    ] {
        assert!(!is_pinned_command(line, &checks(), "/home/user"), "{line}");
    }
}
