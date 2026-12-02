//! Unit tests for the manual declared-check environment.

use std::collections::BTreeMap;
use std::fs;

use crate::check_env::env_for_check_run;
use crate::test_support::TestDir;

#[test]
fn env_matches_delivery_passthrough_except_guard_shim_dirs_in_path() {
    let dir = TestDir::new("backlot-check-env-test");
    let shim_bin = dir.join("role-bin");
    let real_bin = dir.join("real-bin");
    fs::create_dir_all(&shim_bin).unwrap();
    fs::create_dir_all(&real_bin).unwrap();
    fs::write(shim_bin.join("git"), "#!/bin/sh\n# backlot-guard-shim\n").unwrap();

    let stage_env: BTreeMap<String, String> = [
        (
            "PATH",
            format!(
                "{}:{}",
                shim_bin.to_string_lossy(),
                real_bin.to_string_lossy()
            ),
        ),
        ("HOME", "/home/user".to_string()),
        ("BACKLOT_ROLE", "actor-t1-c1".to_string()),
        ("HC_SESSION", "default".to_string()),
        ("PUBLIC_FLAG", "visible".to_string()),
        ("SECRET_TOKEN", "hidden".to_string()),
        ("GIT_CONFIG_COUNT", "1".to_string()),
        ("GIT_CONFIG_KEY_0", "core.hooksPath".to_string()),
        ("GIT_CONFIG_VALUE_0", "/role/git-hooks".to_string()),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();

    let env = env_for_check_run(&stage_env, &["PUBLIC_FLAG".to_string()]);

    assert_eq!(
        env,
        vec![
            ("PATH".to_string(), real_bin.to_string_lossy().into_owned()),
            ("HOME".to_string(), "/home/user".to_string()),
            ("PUBLIC_FLAG".to_string(), "visible".to_string()),
        ],
        "only the delivery passthrough survives, with shim dirs stripped from PATH"
    );
}

#[test]
fn env_without_path_stays_without_path() {
    let stage_env: BTreeMap<String, String> = [("HOME", "/home/user")]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();

    let env = env_for_check_run(&stage_env, &[]);

    assert_eq!(env, vec![("HOME".to_string(), "/home/user".to_string())]);
}
