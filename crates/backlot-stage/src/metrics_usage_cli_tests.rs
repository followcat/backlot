//! Integration tests for per-role usage in `backlot metrics` (AD-3).

use std::fs;

use backlot_model::event::{ActorIdentity, Event, EventBy, EventKind, LEDGER_VERSION};
use backlot_model::testkit::studio_kind;

use crate::cli_testkit::{ok, scratch};

fn evt(seq: u64, ts_ms: u64, role: &str, kind: EventKind) -> Event {
    Event {
        v: LEDGER_VERSION,
        seq,
        ts_ms,
        by: EventBy::role(role),
        kind,
    }
}

fn identity(runner: &str, model: &str) -> ActorIdentity {
    ActorIdentity {
        runner: runner.into(),
        runner_version: None,
        model: model.into(),
        effort: None,
        permission_profile: "standard".into(),
    }
}

fn role_started(seq: u64, role: &str, runner: &str, model: &str, session: &str) -> Event {
    evt(
        seq,
        seq * 1000,
        "stage",
        EventKind::RoleStarted {
            role: role.into(),
            terminal: None,
            actor: Some(identity(runner, model)),
            session_id: Some(session.into()),
            reason: None,
            prompt_hash: None,
            prompt_bytes: None,
            compact_tokens: None,
        },
    )
}

fn write_events(dir: &std::path::Path, events: &[Event]) {
    fs::create_dir_all(dir).unwrap();
    let mut out = String::new();
    for e in events {
        out.push_str(&serde_json::to_string(e).unwrap());
        out.push('\n');
    }
    fs::write(dir.join("events.jsonl"), out).unwrap();
}

#[test]
fn metrics_reads_usage_files_and_prices_cost_with_null_for_missing_runner() {
    let (scratch, mut env) = scratch();
    let studio = crate::store::studio_dir(&scratch.dir, "acme-shop");
    write_events(
        &studio,
        &[
            evt(1, 1_000, "user", studio_kind()),
            role_started(2, "director", "cmd", "cmd-model", "s-cmd"),
            role_started(3, "producer", "agy", "agy-model", "s-agy"),
        ],
    );

    let director = studio.join("roles/director");
    fs::create_dir_all(&director).unwrap();
    fs::write(
        director.join("usage.jsonl"),
        concat!(
            "{\"ts_ms\":4000,\"session\":\"s-cmd\",\"model\":\"cmd-model\",",
            "\"input_tokens\":100,\"output_tokens\":20,\"cache_read_tokens\":7,\"cache_write_tokens\":3}\n"
        ),
    )
    .unwrap();
    fs::write(
        director.join("signals.jsonl"),
        "{\"ts_ms\":3500,\"event\":\"Stop\",\"session_id\":\"s-cmd\"}\n",
    )
    .unwrap();
    // Producer has no signals or usage file at all. Its in-window
    // RoleStarted ledger event still makes usage expected; before activity
    // was broadened beyond UserPromptSubmit this role disappeared instead
    // of being reported missing.
    let config_home = scratch.files.join("config");
    fs::create_dir_all(config_home.join("backlot")).unwrap();
    fs::write(
        config_home.join("backlot/config.toml"),
        "[prices.\"cmd/cmd-model\"]\ninput = 1\noutput = 2\ncache = 0.5\n",
    )
    .unwrap();
    env.vars.insert(
        "XDG_CONFIG_HOME".into(),
        config_home.to_string_lossy().into_owned(),
    );

    let json: serde_json::Value =
        serde_json::from_str(&ok(&env, "metrics --studio acme-shop --json")).unwrap();
    let tokens = &json["studios"][0]["tokens"];
    assert_eq!(tokens["roles"]["director"]["input_tokens"], 100);
    assert_eq!(tokens["roles"]["director"]["output_tokens"], 20);
    assert_eq!(tokens["roles"]["director"]["cache_read_tokens"], 7);
    assert_eq!(tokens["roles"]["director"]["cache_write_tokens"], 3);
    assert_eq!(tokens["roles"]["director"]["total_tokens"], 130);
    assert_eq!(tokens["roles"]["director"]["cost_micros_usd"], 145);
    assert!(tokens["roles"]["producer"]["input_tokens"].is_null());
    assert_eq!(tokens["roles"]["producer"]["roles_missing"], 1);
    assert!(tokens["producer"]["input_tokens"].is_null());
    assert!(tokens["total"]["cost_micros_usd"].is_null());

    let text = ok(&env, "metrics --studio acme-shop");
    assert!(text.contains("tokens (input/output/cache"));
    assert!(text.contains("null"));
    assert!(!text.contains("cmd-model"));
    assert!(!text.contains("s-cmd"));
}
