//! A machine role's launch env reads the machine config's `[env_file]`
//! dotenv files on the machine — `default`, then the runner's own — beneath
//! that config's `[runner_env]` strings, and skips a file it cannot read.

use crate::machine_guards_tests::{BASE, act_start, script_repo_area, seed_machine, stage_on, tmp};
use crate::server_fake_core::{ExecScript, FakeHcCore, FileReadScript};
use crate::store::studio_dir;

fn script_file(core: &FakeHcCore, path: &str, text: &str, missing: bool) {
    core.script_file_read(FileReadScript {
        on: Some("host-b".into()),
        path: path.into(),
        text: text.into(),
        lines: None,
        missing,
    });
}

#[tokio::test]
async fn machine_launch_reads_the_machines_env_files_beneath_runner_env() {
    let root = tmp("menvfile");
    let dir = studio_dir(&root, "acme");
    seed_machine(&dir, "https://example.test/r.git", BASE);
    // The hub's own dotenv must never reach a machine role.
    std::fs::write(root.join("hub.env"), "HUB_LEAK=bad\n").unwrap();
    std::fs::write(
        root.join("config.toml"),
        format!(
            "[env_file]\ndefault = \"{}\"\n",
            root.join("hub.env").display()
        ),
    )
    .unwrap();

    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    script_repo_area(&core, BASE);
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: None,
        line: Some(crate::guard_snapshot_sync::machine_path_probe_sh().into()),
        stdout: "/machine/usr/bin\n/m/home/.config/backlot/config.toml\n/m/home\n".into(),
        stderr: String::new(),
        code: 0,
        timed_out: false,
        truncated: false,
        once: false,
    });
    script_file(
        &core,
        "/m/home/.config/backlot/config.toml",
        "[env_file]\ndefault = \"~/.config/secrets/proxy.env\"\nfake = \"/m/fake.env\"\nother = \"/m/other.env\"\n\
         [runner_env.fake]\nPROXY_B = \"runner-env\"\n",
        false,
    );
    script_file(
        &core,
        "/m/home/.config/secrets/proxy.env",
        "# proxy\nexport PROXY_A=from-default\nPROXY_B=from-default\nPROXY_C=from-default\n",
        false,
    );
    script_file(&core, "/m/fake.env", "PROXY_C=\"from-runner\"\n", false);
    script_file(&core, "/m/other.env", "OTHER_RUNNER=bad\n", false);

    let stage = stage_on(&core, &root).await;
    act_start(&stage, &dir, "actor-t1-c1").await;

    let runs = core.ran();
    assert_eq!(runs.len(), 1);
    let env = &runs[0].env;
    assert_eq!(env.get("PROXY_A").map(String::as_str), Some("from-default"));
    assert_eq!(env.get("PROXY_B").map(String::as_str), Some("runner-env"));
    assert_eq!(env.get("PROXY_C").map(String::as_str), Some("from-runner"));
    assert!(!env.contains_key("OTHER_RUNNER"));
    assert!(!env.contains_key("HUB_LEAK"));
    assert_eq!(env.get("HOME").map(String::as_str), Some("/m/home"));
}

#[tokio::test]
async fn a_missing_machine_env_file_is_skipped() {
    let root = tmp("menvmissing");
    let dir = studio_dir(&root, "acme");
    seed_machine(&dir, "https://example.test/r.git", BASE);

    let core = FakeHcCore::spawn(root.join("hc.sock"), "core-a");
    script_repo_area(&core, BASE);
    core.script_exec(ExecScript {
        on: Some("host-b".into()),
        argv_prefix: None,
        line: Some(crate::guard_snapshot_sync::machine_path_probe_sh().into()),
        stdout: "/machine/usr/bin\n/m/home/.config/backlot/config.toml\n/m/home\n".into(),
        stderr: String::new(),
        code: 0,
        timed_out: false,
        truncated: false,
        once: false,
    });
    script_file(
        &core,
        "/m/home/.config/backlot/config.toml",
        "[env_file]\ndefault = \"/m/gone.env\"\n[runner_env.fake]\nKEPT = \"yes\"\n",
        false,
    );
    script_file(&core, "/m/gone.env", "", true);

    let stage = stage_on(&core, &root).await;
    act_start(&stage, &dir, "actor-t1-c1").await;

    let runs = core.ran();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].env.get("KEPT").map(String::as_str), Some("yes"));
}
