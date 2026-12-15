//! pi adapter tests: exact argv and env order, `<provider>/<id>` validation,
//! `--thinking` effort mapping, `@`/`-` prompt space-prefixing, hub `HOME`
//! requirement, and `readonly` vs `worktree` `apply_permits` handling.

use std::collections::BTreeMap;

use backlot_model::ActorIdentity;
use backlot_model::event::{PermitKind, PermitRecord, PermitScope};

use super::pi::*;
use super::{LaunchCtx, Prep, apply_permits, plan, session_in_argv};
use crate::store::{self, Pending};
use crate::test_support::TestDir;
use backlot_model::event::{EventBy, EventKind, NewEvent};

fn pi_actor(profile: &str) -> ActorIdentity {
    ActorIdentity {
        runner: "pi".into(),
        runner_version: None,
        model: MODELS[0].into(),
        effort: Some("high".into()),
        permission_profile: profile.into(),
    }
}

fn hub_ctx<'a>(
    env: &'a BTreeMap<String, String>,
    prompt: Option<&'a str>,
    resume: Option<&'a str>,
) -> LaunchCtx<'a> {
    LaunchCtx {
        terminal: "bl-s-t1",
        cwd: "/home/user/acme-shop",
        prompt,
        resume,
        studio_dir: "/home/user/state/studios/acme-shop",
        stage_env: env,
        role: "actor-t1-c1",
        checks: &[],
        answer_trust: true,
        machine: false,
        compact_tokens: None,
    }
}

#[test]
fn thinking_maps_efforts_and_refuses_unknown() {
    assert_eq!(thinking(None).unwrap(), None);
    assert_eq!(thinking(Some("none")).unwrap(), Some("off"));
    for level in ["low", "medium", "high", "xhigh", "max"] {
        assert_eq!(thinking(Some(level)).unwrap(), Some(level));
    }
    let err = thinking(Some("ultra")).unwrap_err();
    assert_eq!(err.reason, EFFORT_NOT_SUPPORTED);
}

#[test]
fn valid_model_accepts_provider_slash_id_and_refuses_malformed() {
    for good in [
        "opendesign/deepseek-v4.1-flash-eco",
        "opendesign/deepseek-v4.1-flash",
        "openrouter/anthropic/claude-opus-4-6",
        "ollama/qwen3:32b",
        "provider_a.1/model-2_b:latest",
    ] {
        assert!(valid_model(good).is_ok(), "expected valid model: {good}");
    }
    for bad in [
        "",
        "deepseek-v4.1-flash",
        "/model",
        "opendesign/",
        "-bad/model",
        "./model",
        "../model",
        "opendesign/-model",
        "opendesign/model/",
        "opendesign/a//b",
        "opendesign/.",
        "opendesign/..",
        "opendesign/a/./b",
        "opendesign/a/../b",
        "opendesign:1/model",
        "opendesign/bad model",
    ] {
        let err = valid_model(bad).unwrap_err();
        assert_eq!(
            err.reason, MODEL_NOT_SUPPORTED,
            "expected refusal for {bad:?}"
        );
    }
}

#[test]
fn plan_builds_exact_argv_and_env_for_fresh_and_resume() {
    let env = BTreeMap::from([("HOME".into(), "/home/user".into())]);
    let mut id = pi_actor("worktree");
    id.effort = Some("none".into());
    let fresh = plan(&id, &hub_ctx(&env, Some("begin"), None)).unwrap();
    let sid = fresh
        .session_id()
        .expect("fresh pre-assigned uuid")
        .to_string();
    assert_eq!(
        fresh.argv,
        [
            "pi",
            "--model",
            "opendesign/deepseek-v4.1-flash-eco",
            "--thinking",
            "off",
            "--agent-dir",
            "/home/user/state/studios/acme-shop/roles/actor-t1-c1/pi-agent",
            "--session-dir",
            "/home/user/state/studios/acme-shop/roles/actor-t1-c1/pi-sessions",
            "--session-id",
            &sid,
            "--no-extensions",
            "-e",
            "/home/user/state/studios/acme-shop/roles/actor-t1-c1/pi-guard.js",
            "--no-mcp",
            "begin",
        ]
    );
    assert_eq!(
        session_in_argv("pi", &fresh.argv).as_deref(),
        Some(sid.as_str())
    );
    assert_eq!(
        fresh.env.get("PI_PROGRAM_STATUS").map(String::as_str),
        Some("1")
    );
    assert_eq!(
        fresh.env.get("PI_SKIP_VERSION_CHECK").map(String::as_str),
        Some("1")
    );

    id.effort = None;
    let resumed = plan(&id, &hub_ctx(&env, Some("@prompt.txt"), Some("ses-42"))).unwrap();
    assert_eq!(resumed.session_id().as_deref(), Some("ses-42"));
    assert_eq!(
        resumed.argv,
        [
            "pi",
            "--model",
            "opendesign/deepseek-v4.1-flash-eco",
            "--agent-dir",
            "/home/user/state/studios/acme-shop/roles/actor-t1-c1/pi-agent",
            "--session-dir",
            "/home/user/state/studios/acme-shop/roles/actor-t1-c1/pi-sessions",
            "--session",
            "ses-42",
            "--no-extensions",
            "-e",
            "/home/user/state/studios/acme-shop/roles/actor-t1-c1/pi-guard.js",
            "--no-mcp",
            " @prompt.txt",
        ]
    );
    assert_eq!(
        session_in_argv("pi", &resumed.argv).as_deref(),
        Some("ses-42")
    );

    let dash = plan(&id, &hub_ctx(&env, Some("-p"), None)).unwrap();
    assert_eq!(dash.argv.last().map(String::as_str), Some(" -p"));

    let empty_prompt = plan(&id, &hub_ctx(&env, Some(""), None)).unwrap();
    assert_eq!(
        empty_prompt.argv.last().map(String::as_str),
        Some("--no-mcp")
    );
}

#[test]
fn plan_requires_hub_home_without_process_fallback() {
    let empty_env = BTreeMap::new();
    let err = plan(&pi_actor("standard"), &hub_ctx(&empty_env, None, None)).unwrap_err();
    assert_eq!(err.reason, PI_PREP_FAILED);

    let blank_env = BTreeMap::from([("HOME".into(), String::new())]);
    let err = plan(&pi_actor("standard"), &hub_ctx(&blank_env, None, None)).unwrap_err();
    assert_eq!(err.reason, PI_PREP_FAILED);

    let mut machine_ctx = hub_ctx(&empty_env, Some("begin"), None);
    machine_ctx.machine = true;
    let Some(Prep::Pi(prep)) = plan(&pi_actor("standard"), &machine_ctx).unwrap().prep else {
        panic!("pi prep");
    };
    assert_eq!(prep.shared_home, None);
}

#[test]
fn apply_permits_patches_worktree_pi_hook_and_skips_readonly() {
    let env = BTreeMap::from([("HOME".into(), "/home/user".into())]);
    let permits = vec![PermitRecord {
        id: "p1".into(),
        scope: PermitScope::Role,
        role: Some("actor-t1-c1".into()),
        kind: PermitKind::Path,
        rule: "/home/user/extra-checkout".into(),
        outward: false,
        from: 1,
        runner: "pi".into(),
        seq: 1,
        ts_ms: 1,
        max_uses: None,
        retry_after_fix: false,
        evidence_run: false,
        uses_consumed: 0,
    }];

    let mut wt = plan(&pi_actor("worktree"), &hub_ctx(&env, None, None)).unwrap();
    apply_permits(&mut wt, "pi", &permits);
    let Some(Prep::Pi(wt_prep)) = wt.prep else {
        panic!("pi worktree prep");
    };
    assert!(
        wt_prep
            .hook_content
            .contains("'/home/user/extra-checkout'|'/home/user/extra-checkout'/*"),
        "{}",
        wt_prep.hook_content
    );

    let mut ro = plan(&pi_actor("readonly"), &hub_ctx(&env, None, None)).unwrap();
    let before = match &ro.prep {
        Some(Prep::Pi(p)) => p.hook_content.clone(),
        _ => panic!("pi readonly"),
    };
    apply_permits(&mut ro, "pi", &permits);
    let Some(Prep::Pi(ro_prep)) = ro.prep else {
        panic!("pi readonly prep");
    };
    assert_eq!(ro_prep.hook_content, before);
    assert!(!ro_prep.hook_content.contains("/home/user/extra-checkout"));
}

#[test]
fn plan_embeds_the_studios_read_roots_in_the_guard() {
    let dir = TestDir::new("bl-pi-plan-read-roots");
    let studio = dir.join("studio");
    let host = dir.join("host-repo");
    let readonly = dir.join("readonly-root");
    for d in [&studio, &host, &readonly] {
        std::fs::create_dir_all(d).unwrap();
    }
    let mut kind = backlot_model::testkit::studio_kind();
    if let EventKind::StudioCreated {
        repo,
        readonly_roots,
        ..
    } = &mut kind
    {
        *repo = host.to_string_lossy().into_owned();
        *readonly_roots = vec![readonly.to_string_lossy().into_owned()];
    }
    store::append(&studio, move |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(EventBy::role("director"), kind),
            files: Vec::new(),
        })
    })
    .unwrap();

    let env = BTreeMap::from([(
        "HOME".into(),
        dir.join("home").to_string_lossy().into_owned(),
    )]);
    let studio_s = studio.to_string_lossy().into_owned();
    let cwd_s = studio.join("work/t1").to_string_lossy().into_owned();
    let ctx = LaunchCtx {
        terminal: "bl-s-t1",
        cwd: &cwd_s,
        prompt: None,
        resume: None,
        studio_dir: &studio_s,
        stage_env: &env,
        role: "actor-t1-c1",
        checks: &[],
        answer_trust: true,
        machine: false,
        compact_tokens: None,
    };
    let launch = plan(&pi_actor("worktree"), &ctx).unwrap();
    let Some(Prep::Pi(prep)) = launch.prep else {
        panic!("pi prep");
    };
    let host_s = host.to_string_lossy().into_owned();
    let readonly_s = std::fs::canonicalize(&readonly)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let integration_s = studio
        .join("work/integration")
        .to_string_lossy()
        .into_owned();
    for needle in [host_s.as_str(), readonly_s.as_str(), integration_s.as_str()] {
        assert!(
            prep.guard_content.contains(needle),
            "guard is missing read root {needle}"
        );
    }
}

#[test]
fn settings_json_computes_reserve_tokens_from_models_json_window() {
    let models = br#"{
      "providers": {
        "opendesign": {
          "models": [
            {"id": "deepseek-v4.1-flash-eco", "contextWindow": 1050000}
          ]
        },
        "ark": {
          "models": [
            {"id": "ark-code-latest", "contextWindow": 256000},
            {"id": "small-128k", "contextWindow": 128000}
          ]
        }
      }
    }"#;
    let win_ds = lookup_context_window(models, "opendesign/deepseek-v4.1-flash-eco");
    assert_eq!(win_ds, Some(1_050_000));
    let ds_json: serde_json::Value = serde_json::from_str(&settings_json(win_ds, 160_000)).unwrap();
    assert_eq!(ds_json["compaction"]["enabled"], true);
    assert_eq!(ds_json["compaction"]["reserveTokens"], 890_000);
    assert_eq!(ds_json["compaction"]["keepRecentTokens"], 32_000);

    let win_ark = lookup_context_window(models, "ark/ark-code-latest");
    let ark_json: serde_json::Value =
        serde_json::from_str(&settings_json(win_ark, 160_000)).unwrap();
    assert_eq!(ark_json["compaction"]["reserveTokens"], 96_000);
    assert_eq!(ark_json["compaction"]["keepRecentTokens"], 32_000);

    // Unknown or smaller-than-target window keeps pi's safe 16_384 / 20_000 defaults.
    let small_json: serde_json::Value =
        serde_json::from_str(&settings_json(Some(128_000), 160_000)).unwrap();
    assert_eq!(small_json["compaction"]["reserveTokens"], 16_384);
    assert_eq!(small_json["compaction"]["keepRecentTokens"], 20_000);

    let unknown_json: serde_json::Value =
        serde_json::from_str(&settings_json(None, 160_000)).unwrap();
    assert_eq!(unknown_json["compaction"]["reserveTokens"], 16_384);
    assert_eq!(unknown_json["compaction"]["keepRecentTokens"], 20_000);
}

#[test]
fn prepare_writes_compaction_settings_from_shared_models_json() {
    let dir = TestDir::new("bl-pi-compaction-prep");
    let home = dir.join("home");
    let shared = home.join(".pi/agent");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(
        shared.join("models.json"),
        r#"{"providers":{"opendesign":{"models":[{"id":"deepseek-v4.1-flash-eco","contextWindow":1050000}]}}}"#,
    )
    .unwrap();
    let studio = dir.join("studio");
    let env = BTreeMap::from([("HOME".into(), home.to_string_lossy().into_owned())]);
    let studio_s = studio.to_string_lossy().into_owned();
    let cwd_s = dir.join("work").to_string_lossy().into_owned();
    let ctx = LaunchCtx {
        terminal: "bl-s-t1",
        cwd: &cwd_s,
        prompt: None,
        resume: None,
        studio_dir: &studio_s,
        stage_env: &env,
        role: "actor-t1-c1",
        checks: &[],
        answer_trust: true,
        machine: false,
        compact_tokens: Some(140_000),
    };
    let launch = plan(&pi_actor("worktree"), &ctx).unwrap();
    let Some(Prep::Pi(prep)) = launch.prep else {
        panic!("pi prep");
    };
    prepare(&prep).unwrap();
    let written: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(prep.agent_dir.join("settings.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(written["compaction"]["enabled"], true);
    assert_eq!(written["compaction"]["reserveTokens"], 910_000);
    assert_eq!(written["compaction"]["keepRecentTokens"], 28_000);
}
