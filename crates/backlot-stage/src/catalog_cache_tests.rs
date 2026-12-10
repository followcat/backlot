//! Focused catalog/archive cache behavior tests for the S3-a ledger reuse slice.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use backlot_model::event::{
    ActorIdentity, Candidate, DesignGate, EventKind, ProgressKind, RoleConfigs, StudioMode,
};
use backlot_model::req_wire::CAT_DOC_NAME;
use backlot_model::{Event, EventBy, NewEvent};

use crate::catalog_doc::{Publisher, build_catalog};
use crate::cli::Env;
use crate::daemon::Stage;
use crate::doc_req_fake_core::FakeCore;
use crate::store::{self, LedgerPerfSnapshot, LedgerReadStats};
use crate::studio_list::archived_for_base;
use crate::test_support::TestDir;

fn actor(tag: &str) -> ActorIdentity {
    ActorIdentity {
        runner: format!("runner-{tag}"),
        runner_version: None,
        model: format!("model-{tag}"),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    }
}

fn studio_created(dir: &Path, name: &str, tag: &str) -> EventKind {
    EventKind::StudioCreated {
        studio_kind: None,
        title: name.into(),
        repo: dir.join("repo").to_string_lossy().into_owned(),
        members: Vec::new(),
        no_git: false,
        mode: StudioMode::Standard,
        roles: Box::new(RoleConfigs {
            producer: actor(tag),
            director: actor(tag),
            writer: actor(tag),
            supervisor: None,
        }),
        candidates: vec![Candidate {
            name: "actor-a".into(),
            runner: "runner-c".into(),
            runner_version: None,
            model: "model-c".into(),
            effort: Some("high".into()),
            permission_profile: "standard".into(),
            tier: None,
            long_job: false,
        }],
        rework_cap: 2,
        stall_limit_s: 600,
        nudge_after_s: 180,
        escalate_after_s: 600,
        check_env: Vec::new(),
        checks: Vec::new(),
        task_budget_s: None,
        check_timeout_s: None,
        verify_auto_allow: false,
        readonly_roots: Vec::new(),
        limits: Default::default(),
        max_actors: backlot_model::event::default_max_actors(),
        push: Default::default(),
        design_gate: DesignGate::Off,
        machine: None,
        compaction: Default::default(),
        park_after_s: backlot_model::park::default_park_after_s(),
    }
}

fn stamped(seq: u64, ts_ms: u64, role: &str, kind: EventKind) -> Event {
    NewEvent::new(EventBy::role(role), kind).stamp(seq, ts_ms)
}

fn progress(seq: u64, ts_ms: u64) -> Event {
    stamped(
        seq,
        ts_ms,
        "producer",
        EventKind::RoleProgress {
            role: "producer".into(),
            task: None,
            text: "note".into(),
            progress_kind: ProgressKind::Note,
        },
    )
}

fn write_events(dir: &Path, events: &[Event]) {
    fs::create_dir_all(dir).unwrap();
    let mut bytes = Vec::new();
    for event in events {
        serde_json::to_writer(&mut bytes, event).unwrap();
        bytes.push(b'\n');
    }
    fs::write(dir.join("events.jsonl"), bytes).unwrap();
}

fn append_event(dir: &Path, event: &Event) -> u64 {
    let mut line = serde_json::to_vec(event).unwrap();
    line.push(b'\n');
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(dir.join("events.jsonl"))
        .unwrap();
    file.write_all(&line).unwrap();
    file.sync_data().unwrap();
    line.len() as u64
}

fn seed_live(base: &Path, name: &str, tag: &str, ts_ms: u64) -> PathBuf {
    let dir = store::studio_dir(base, name);
    fs::create_dir_all(dir.join("repo")).unwrap();
    let created = stamped(1, ts_ms, "user", studio_created(&dir, name, tag));
    write_events(&dir, &[created]);
    dir
}

fn seed_archived(
    base: &Path,
    archive_name: &str,
    title: &str,
    ts_ms: u64,
    requirement: Option<&str>,
) -> PathBuf {
    let dir = store::archive_dir(base).join(archive_name);
    fs::create_dir_all(dir.join("repo")).unwrap();
    let mut events = vec![stamped(
        1,
        ts_ms,
        "user",
        studio_created(&dir, title, "arch"),
    )];
    if let Some(summary) = requirement {
        events.push(stamped(
            2,
            ts_ms,
            "producer",
            EventKind::ReqVersion {
                version: 1,
                file: "req/v1.md".into(),
                summary: summary.into(),
            },
        ));
    }
    write_events(&dir, &events);
    dir
}

fn env_for(root: &TestDir) -> Env {
    let home = root.join("home");
    fs::create_dir_all(home.join("xdg-config/backlot")).unwrap();
    Env {
        vars: BTreeMap::from([
            ("HOME".into(), home.to_string_lossy().into_owned()),
            (
                "XDG_CONFIG_HOME".into(),
                home.join("xdg-config").to_string_lossy().into_owned(),
            ),
        ]),
    }
}

fn catalog(base: &Path, env: &Env) -> backlot_model::req_wire::CatalogDoc {
    build_catalog("core-test", base, env, &[], 10_000)
}

fn winner_model(base: &Path, env: &Env) -> String {
    catalog(base, env).default_cast.unwrap().producer.model
}

fn totals(snapshot: &LedgerPerfSnapshot) -> LedgerReadStats {
    snapshot
        .values()
        .copied()
        .fold(LedgerReadStats::default(), |mut total, stats| {
            total.loads += stats.loads;
            total.cache_hits += stats.cache_hits;
            total.incremental_loads += stats.incremental_loads;
            total.full_loads += stats.full_loads;
            total.opens += stats.opens;
            total.bytes_read += stats.bytes_read;
            total.events_parsed += stats.events_parsed;
            total.events_reduced += stats.events_reduced;
            total
        })
}

fn assert_catalog_sites(snapshot: &LedgerPerfSnapshot) {
    assert!(!snapshot.is_empty());
    for site in snapshot.keys() {
        assert!(
            site.contains("catalog_doc.rs") || site.contains("studio_list.rs"),
            "unexpected ledger site {site}"
        );
    }
}

#[test]
fn default_cast_newest_final_timestamp_wins() {
    let root = TestDir::new("backlot-cat-order");
    let base = root.join("state");
    let env = env_for(&root);
    seed_live(&base, "acme-shop-a", "older", 1_000);
    seed_live(&base, "acme-shop-b", "newer", 2_000);
    assert_eq!(winner_model(&base, &env), "model-newer");
}

#[test]
fn default_cast_equal_timestamps_choose_the_greater_name() {
    let root = TestDir::new("backlot-cat-tie");
    let base = root.join("state");
    let env = env_for(&root);
    seed_live(&base, "acme-shop-a", "first", 2_000);
    seed_live(&base, "acme-shop-b", "second", 2_000);
    assert_eq!(winner_model(&base, &env), "model-second");
}

#[test]
fn configured_default_cast_wins_and_missing_or_unreadable_cast_falls_through() {
    let root = TestDir::new("backlot-cat-config");
    let base = root.join("state");
    let env = env_for(&root);
    seed_live(&base, "acme-shop", "studio", 2_000);
    let cast = root.join("cast.toml");
    fs::write(
        &cast,
        "[producer]\nrunner=\"runner-config\"\nmodel=\"model-config\"\neffort=\"high\"\npermission_profile=\"standard\"\n[director]\nrunner=\"runner-config\"\nmodel=\"model-config\"\neffort=\"high\"\npermission_profile=\"standard\"\n[writer]\nrunner=\"runner-config\"\nmodel=\"model-config\"\neffort=\"high\"\npermission_profile=\"standard\"\n",
    )
    .unwrap();
    let config = root.join("home/xdg-config/backlot/config.toml");
    fs::write(
        &config,
        format!(
            "[hollywood]\nrunner=\"fake\"\nmodel=\"model-h\"\neffort=\"high\"\ndefault_cast=\"{}\"\n",
            cast.display()
        ),
    )
    .unwrap();
    assert_eq!(winner_model(&base, &env), "model-config");

    fs::write(&cast, "not toml").unwrap();
    assert_eq!(winner_model(&base, &env), "model-studio");
    fs::remove_file(&cast).unwrap();
    assert_eq!(winner_model(&base, &env), "model-studio");
}

#[test]
fn archived_rows_keep_order_fields_and_corrupt_fallback() {
    let root = TestDir::new("backlot-cat-archive");
    let base = root.join("state");
    seed_archived(
        &base,
        "acme-shop-20260101T000000Z",
        "acme-shop",
        2_000,
        Some("shop requirement"),
    );
    seed_archived(
        &base,
        "beta-tools-20260102T000000Z",
        "beta-tools",
        3_000,
        None,
    );
    let corrupt = store::archive_dir(&base).join("corrupt-20260103T000000Z");
    fs::create_dir_all(&corrupt).unwrap();
    fs::write(corrupt.join("events.jsonl"), b"not json\n").unwrap();

    let rows = archived_for_base(&base);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].studio, "beta-tools");
    assert_eq!(rows[0].stamp, "20260102T000000Z");
    assert_eq!(rows[0].requirement.as_deref(), Some("beta-tools"));
    assert_eq!(rows[0].last_ms, Some(3_000));
    assert_eq!(rows[1].studio, "acme-shop");
    assert_eq!(rows[1].requirement.as_deref(), Some("shop requirement"));
    assert!(rows[1].repo.is_some());
    assert_eq!(rows[2].studio, "corrupt");
    assert_eq!(rows[2].repo, None);
    assert_eq!(rows[2].requirement, None);
    assert_eq!(rows[2].last_ms, Some(0));
}

#[test]
fn second_catalog_pass_over_unchanged_ledgers_reads_and_opens_zero_bytes() {
    let root = TestDir::new("backlot-cat-zero");
    let base = root.join("state");
    let env = env_for(&root);
    seed_live(&base, "acme-shop", "live", 2_000);
    seed_archived(&base, "acme-old-20260101T000000Z", "acme-old", 1_000, None);

    catalog(&base, &env);
    store::ledger_perf_reset();
    catalog(&base, &env);
    let snapshot = store::ledger_perf_snapshot();
    assert_catalog_sites(&snapshot);
    let stats = totals(&snapshot);
    assert_eq!(stats.loads, 2);
    assert_eq!(stats.cache_hits, 2);
    assert_eq!(stats.opens, 0);
    assert_eq!(stats.bytes_read, 0);
    assert_eq!(stats.events_parsed, 0);
    assert_eq!(stats.events_reduced, 0);
}

#[test]
fn appended_event_reads_incrementally_and_final_timestamp_rules_the_winner() {
    let root = TestDir::new("backlot-cat-incremental");
    let base = root.join("state");
    let env = env_for(&root);
    seed_live(&base, "acme-shop-a", "alpha", 2_000);
    let beta = seed_live(&base, "acme-shop-b", "beta", 1_000);
    assert_eq!(winner_model(&base, &env), "model-alpha");

    let smaller = progress(2, 1_500);
    let smaller_bytes = append_event(&beta, &smaller);
    store::ledger_perf_reset();
    assert_eq!(winner_model(&base, &env), "model-alpha");
    let snapshot = store::ledger_perf_snapshot();
    assert_catalog_sites(&snapshot);
    let stats = totals(&snapshot);
    assert_eq!(stats.incremental_loads, 1);
    assert_eq!(stats.bytes_read, smaller_bytes);
    assert_eq!(stats.events_parsed, 1);
    assert_eq!(stats.events_reduced, 1);

    let newer = progress(3, 2_500);
    let newer_bytes = append_event(&beta, &newer);
    store::ledger_perf_reset();
    assert_eq!(winner_model(&base, &env), "model-beta");
    let stats = totals(&store::ledger_perf_snapshot());
    assert_eq!(stats.incremental_loads, 1);
    assert_eq!(stats.bytes_read, newer_bytes);
    assert_eq!(stats.events_parsed, 1);
    assert_eq!(stats.events_reduced, 1);
}

#[test]
fn archive_add_and_remove_change_membership_without_rereading_unchanged_ledgers() {
    let root = TestDir::new("backlot-cat-membership");
    let base = root.join("state");
    let env = env_for(&root);
    seed_live(&base, "acme-live", "live", 2_000);
    let old = seed_archived(&base, "acme-old-20260101T000000Z", "acme-old", 1_000, None);
    assert_eq!(catalog(&base, &env).archived.len(), 1);

    let added = seed_archived(&base, "acme-new-20260102T000000Z", "acme-new", 1_500, None);
    let added_bytes = fs::metadata(added.join("events.jsonl")).unwrap().len();
    store::ledger_perf_reset();
    let doc = catalog(&base, &env);
    assert_eq!(doc.archived.len(), 2);
    assert!(doc.archived.iter().any(|row| row.studio == "acme-new"));
    let stats = totals(&store::ledger_perf_snapshot());
    assert_eq!(stats.bytes_read, added_bytes);
    assert_eq!(stats.incremental_loads, 0);

    fs::remove_dir_all(&old).unwrap();
    store::ledger_perf_reset();
    let doc = catalog(&base, &env);
    assert_eq!(doc.archived.len(), 1);
    assert_eq!(doc.archived[0].studio, "acme-new");
    let snapshot = store::ledger_perf_snapshot();
    assert_catalog_sites(&snapshot);
    let stats = totals(&snapshot);
    assert_eq!(stats.opens, 0);
    assert_eq!(stats.bytes_read, 0);
    assert_eq!(stats.events_parsed, 0);
}

#[tokio::test]
async fn publisher_compares_content_and_cas_publishes_only_when_the_catalog_changes() {
    let root = TestDir::new("backlot-cat-publish");
    let base = root.join("state");
    let env = env_for(&root);
    seed_live(&base, "acme-live", "live", 2_000);

    let core = FakeCore::spawn(root.join("hc.sock")).await;
    let client = core.client().await;
    let mut stage = Stage::for_test(client.clone());
    stage.base = base.clone();
    stage.state_dir = base.to_string_lossy().into_owned();
    stage.env_vars = env.vars.clone();
    let mut publisher = Publisher::with_runners("core-test".into(), Vec::new());

    assert!(
        publisher
            .publish_if_changed(&client, &stage, 10_000)
            .await
            .unwrap()
    );
    assert_eq!(core.doc_writes(CAT_DOC_NAME), 1);
    assert!(
        !publisher
            .publish_if_changed(&client, &stage, 11_000)
            .await
            .unwrap()
    );
    assert_eq!(core.doc_writes(CAT_DOC_NAME), 1);

    seed_live(&base, "acme-newer", "newer", 3_000);
    assert!(
        publisher
            .publish_if_changed(&client, &stage, 12_000)
            .await
            .unwrap()
    );
    assert_eq!(core.doc_writes(CAT_DOC_NAME), 2);
    let (_, value) = core.doc(CAT_DOC_NAME).unwrap();
    let published: backlot_model::req_wire::CatalogDoc = serde_json::from_value(value).unwrap();
    assert_eq!(
        published.default_cast.unwrap().producer.model,
        "model-newer"
    );
}
