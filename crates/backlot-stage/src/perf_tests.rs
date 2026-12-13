//! Synthetic scale measurements for the ledger cache. The measurement
//! test is ignored in the normal suite because it flips the cache off
//! for its origin/main-shaped baseline and writes several megabytes of
//! synthetic fixtures.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

use backlot_model::event::{
    ActorIdentity, Candidate, DesignGate, EventKind, ProgressKind, RoleConfigs, StudioMode,
};
use backlot_model::hollywood::{HollywoodKind, NewHollywoodEvent};
use backlot_model::req_wire::RunnerCatalogEntry;
use backlot_model::{Event, EventBy, NewEvent};
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use hc_proto::frame::{Frame, Kind};
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, DuplexStream};

use crate::catalog_doc;
use crate::cli::Env;
use crate::daemon::{Inventory, Stage, step_daemon};
use crate::doc_req::Consumer;
use crate::doc_req_fake_core::FakeCore;
use crate::reconcile::LiveTerminal;
use crate::sample::Watched;
use crate::signals;
use crate::store::{self, Pending};
use crate::test_support::TestDir;

fn actor() -> ActorIdentity {
    ActorIdentity {
        runner: "runner".into(),
        runner_version: None,
        model: "model".into(),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    }
}

fn studio_created_kind(dir: &Path, name: &str) -> EventKind {
    EventKind::StudioCreated {
        studio_kind: None,
        title: name.into(),
        repo: dir.join("repo").to_string_lossy().into_owned(),
        members: Vec::new(),
        no_git: false,
        mode: StudioMode::Standard,
        roles: Box::new(RoleConfigs {
            producer: actor(),
            director: actor(),
            writer: actor(),
            supervisor: None,
        }),
        candidates: vec![Candidate {
            name: "actor-a".into(),
            runner: "runner".into(),
            runner_version: None,
            model: "model".into(),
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

fn write_studio_created(dir: &Path, name: &str) {
    fs::create_dir_all(dir.join("repo")).unwrap();
    let kind = studio_created_kind(dir, name);
    store::append::<(), _>(dir, |_, _| {
        Ok(Pending {
            event: NewEvent::new(EventBy::role("user"), kind),
            files: Vec::new(),
        })
    })
    .unwrap();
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

fn write_studio_created_line(dir: &Path, name: &str, ts_ms: u64) {
    fs::create_dir_all(dir.join("repo")).unwrap();
    let event =
        NewEvent::new(EventBy::role("user"), studio_created_kind(dir, name)).stamp(1, ts_ms);
    write_events(dir, &[event]);
}

fn append_line(path: &Path, line: Vec<u8>) {
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(&line).unwrap();
    file.write_all(b"\n").unwrap();
}

fn start_producer(dir: &Path, terminal: &str, session: &str) {
    store::append(dir, |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: NewEvent::new(
                EventBy::role("stage"),
                EventKind::RoleStarted {
                    role: "producer".into(),
                    terminal: Some(terminal.into()),
                    session_id: Some(session.into()),
                    actor: Some(actor()),
                    reason: None,
                    prompt_hash: None,
                    prompt_bytes: None,
                    compact_tokens: None,
                },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
}

fn fill_role_signal(dir: &Path, session: &str) {
    let path = signals::signals_path(dir, "producer");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut lines = String::new();
    while lines.len() < signals::TAIL_BYTES as usize + 1024 {
        lines.push_str(&format!(
            "{{\"ts_ms\":1700000000000,\"session_id\":\"{session}\",\"event\":\"PreToolUse\",\"detail\":\"{}\"}}\n",
            "s".repeat(700)
        ));
    }
    fs::write(path, lines).unwrap();
}

fn fill_studio(dir: &Path, target: usize) {
    let path = dir.join("events.jsonl");
    let mut seq = 2u64;
    while fs::metadata(&path).unwrap().len() as usize + 160 < target {
        let remaining = target - fs::metadata(&path).unwrap().len() as usize;
        let pad = remaining.clamp(220, 560);
        let text = format!("synthetic step {seq} {}", "x".repeat(pad));
        let event = NewEvent::new(
            EventBy::role(["producer", "director", "writer"][seq as usize % 3]),
            EventKind::RoleProgress {
                role: ["producer", "director", "writer"][seq as usize % 3].into(),
                task: None,
                text,
                progress_kind: ProgressKind::Note,
            },
        )
        .stamp(seq, 1_700_000_000_000 + seq);
        append_line(&path, serde_json::to_vec(&event).unwrap());
        seq += 1;
    }
    let finish = NewEvent::new(
        EventBy::role("user"),
        EventKind::StudioFinished {
            reason: "synthetic complete".into(),
        },
    )
    .stamp(seq, 1_700_000_000_000 + seq);
    append_line(&path, serde_json::to_vec(&finish).unwrap());
}

fn fill_hollywood(dir: &Path, target: usize) {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join("events.jsonl");
    fs::write(&path, b"").unwrap();
    let mut seq = 1u64;
    while (fs::metadata(&path).unwrap().len() as usize) + 120 < target {
        let remaining = target - fs::metadata(&path).unwrap().len() as usize;
        let pad = remaining.clamp(240, 620);
        let event = NewHollywoodEvent::new(
            EventBy::role("hollywood"),
            HollywoodKind::Reported {
                headline: format!("synthetic headline {seq} {}", "h".repeat(pad)),
                body: None,
                ask: false,
            },
        )
        .stamp(seq, 1_700_000_000_000 + seq);
        append_line(&path, serde_json::to_vec(&event).unwrap());
        seq += 1;
    }
}

fn fill_signals(base: &Path, studios: &[String], total: usize) {
    let roles = ["producer", "director", "writer"];
    let files = studios.len() * roles.len();
    let each = total / files.max(1);
    for studio in studios {
        for role in roles {
            let dir = store::studio_dir(base, studio).join("roles").join(role);
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join("signals.jsonl");
            let mut file = fs::File::create(&path).unwrap();
            let mut written = 0usize;
            let mut n = 0u64;
            while written < each {
                let line = format!(
                    "{{\"ts_ms\":1700000000000,\"tool\":\"synthetic\",\"seq\":{n},\"detail\":\"{}\"}}\n",
                    "s".repeat(700)
                );
                written += file.write(line.as_bytes()).unwrap();
                n += 1;
            }
        }
    }
}

fn hello_reply() -> Vec<u8> {
    serde_json::to_string(&json!({
        "jsonrpc": "2.0", "id": 0,
        "result": {
            "generation": 1, "version": "fake-core 0.0", "framed": true,
            "core": {"id": "core-fake-1", "name": "fake-core"},
            "methods": ["terminal.run","terminal.kill","terminal.rm","terminal.read","terminal.list","terminal.send","terminal.keys","events.subscribe"],
            "features": [],
        }
    }))
    .unwrap()
    .into_bytes()
}

async fn serve(stream: DuplexStream) {
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = Reader::new(read);
    let hello = reader.read_line().await.unwrap().unwrap();
    let request: Value = serde_json::from_slice(&hello).unwrap();
    assert_eq!(request["method"], "hello");
    write.write_all(&hello_reply()).await.unwrap();
    write.write_all(b"\n").await.unwrap();
    while let Ok(Some(frame)) = reader.read_frame().await {
        if frame.channel != 0 || frame.kind != Kind::Data {
            continue;
        }
        let request: Value = serde_json::from_slice(&frame.payload).unwrap();
        let reply = if request["method"] == "terminal.read" {
            serde_json::to_vec(&json!({
                "jsonrpc": "2.0", "id": request["id"],
                "result": {"text": "", "complete": true, "how": "screen"},
            }))
            .unwrap()
        } else {
            serde_json::to_vec(&json!({
                "jsonrpc": "2.0", "id": request["id"],
                "error": {"code": -32000, "message": "refused"},
            }))
            .unwrap()
        };
        write
            .write_all(&Frame::data(0, reply).encode())
            .await
            .unwrap();
    }
}

async fn perf_stage() -> Stage {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move { serve(core_side).await });
    let (read, write) = tokio::io::split(client_side);
    Stage::for_test(
        Client::open(Box::pin(read), Box::pin(write), None)
            .await
            .unwrap(),
    )
}

fn synthetic_tree() -> (TestDir, Vec<String>, usize, usize) {
    let base = TestDir::new("backlot-perf-scale");
    let sizes = [
        800_000usize,
        400_000,
        350_000,
        300_000,
        250_000,
        200_000,
        150_000,
        100_000,
        100_000,
    ];
    let mut names = Vec::new();
    for (index, size) in sizes.into_iter().enumerate() {
        let name = format!("acme-shop-{}", index + 1);
        let dir = store::studio_dir(&base, &name);
        write_studio_created(&dir, &name);
        fill_studio(&dir, size);
        names.push(name);
    }
    fill_hollywood(&store::hollywood_dir(&base), 430_000);
    fill_signals(&base, &names, 14_800_000);
    let studio_bytes: usize = names
        .iter()
        .map(|name| {
            fs::metadata(store::studio_dir(&base, name).join("events.jsonl"))
                .unwrap()
                .len() as usize
        })
        .sum();
    let largest = names
        .iter()
        .map(|name| {
            fs::metadata(store::studio_dir(&base, name).join("events.jsonl"))
                .unwrap()
                .len() as usize
        })
        .max()
        .unwrap();
    (base, names, studio_bytes, largest)
}

fn perf_totals() -> store::LedgerReadStats {
    store::ledger_perf_snapshot().values().copied().fold(
        store::LedgerReadStats::default(),
        |mut total, stats| {
            total.loads += stats.loads;
            total.cache_hits += stats.cache_hits;
            total.incremental_loads += stats.incremental_loads;
            total.full_loads += stats.full_loads;
            total.opens += stats.opens;
            total.bytes_read += stats.bytes_read;
            total.events_parsed += stats.events_parsed;
            total.events_reduced += stats.events_reduced;
            total.tail_scan_bytes += stats.tail_scan_bytes;
            total.nanos += stats.nanos;
            total
        },
    )
}

async fn measure_steady_tick(base: &Path, cache: bool) -> (store::LedgerReadStats, u128) {
    store::ledger_cache_set_enabled(cache);
    let mut stage = perf_stage().await;
    stage.base = base.to_path_buf();
    stage.state_dir = base.to_string_lossy().into_owned();
    let live = Inventory::default();
    // The first pass is startup/warm-up. The measured second pass is the
    // steady tick the server pays once a second.
    stage.tick(&live).await.unwrap();
    store::ledger_perf_reset();
    let started = Instant::now();
    stage.tick(&live).await.unwrap();
    let elapsed = started.elapsed().as_nanos();
    (perf_totals(), elapsed)
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "writes multi-megabyte fixtures and toggles the process cache"]
async fn synthetic_nine_studio_tick_measurement() {
    let (base, names, studio_bytes, largest) = synthetic_tree();
    assert_eq!(names.len(), 9);
    assert!(studio_bytes >= 2_600_000, "{studio_bytes}");
    assert!(largest >= 780_000, "{largest}");

    let (before, before_ns) = measure_steady_tick(&base, false).await;
    let (after, after_ns) = measure_steady_tick(&base, true).await;
    store::ledger_cache_set_enabled(true);
    let snapshot = store::ledger_perf_snapshot();
    println!(
        "server-scale studio_bytes={studio_bytes} largest={largest} \
         before_bytes={} before_events={} before_loads={} before_tick_ms={:.3} before_reduce_ms={:.3} \
         after_bytes={} after_events={} after_loads={} after_cache_hits={} after_tick_ms={:.3} after_reduce_ms={:.3}",
        before.bytes_read,
        before.events_reduced,
        before.loads,
        before_ns as f64 / 1e6,
        before.nanos as f64 / 1e6,
        after.bytes_read,
        after.events_reduced,
        after.loads,
        after.cache_hits,
        after_ns as f64 / 1e6,
        after.nanos as f64 / 1e6,
    );
    for (site, stats) in snapshot {
        println!(
            "server-scale-site {site} loads={} bytes={} events={} nanos={}",
            stats.loads, stats.bytes_read, stats.events_reduced, stats.nanos
        );
    }
    assert!(after.bytes_read < before.bytes_read / 10);
}

fn catalog_fixture() -> (TestDir, usize, u64) {
    let base = TestDir::new("backlot-perf-catalog");
    let live_sizes = [
        700_000usize,
        500_000,
        400_000,
        350_000,
        300_000,
        300_000,
        250_000,
        250_000,
        200_000,
        200_000,
        150_000,
    ];
    let archived_sizes = [
        200_000usize,
        190_000,
        180_000,
        170_000,
        160_000,
        150_000,
        140_000,
        130_000,
    ];
    let mut fixture_bytes = 0usize;
    let mut fixture_events = 0u64;
    let mut note = |dir: &Path| {
        let bytes = fs::read(dir.join("events.jsonl")).unwrap();
        fixture_bytes += bytes.len();
        fixture_events += bytes.iter().filter(|byte| **byte == b'\n').count() as u64;
    };

    for (index, size) in live_sizes.into_iter().enumerate() {
        let name = format!("acme-live-{:02}", index + 1);
        let dir = store::studio_dir(&base, &name);
        write_studio_created_line(&dir, &name, 1_700_000_000_000);
        fill_studio(&dir, size);
        note(&dir);
    }
    for (index, size) in archived_sizes.into_iter().enumerate() {
        let studio = format!("acme-arch-{:02}", index + 1);
        let dir = store::archive_dir(&base).join(format!("{studio}-20260102T000000Z"));
        write_studio_created_line(&dir, &studio, 1_700_000_000_000);
        fill_studio(&dir, size);
        note(&dir);
    }
    (base, fixture_bytes, fixture_events)
}

fn catalog_env(base: &TestDir) -> Env {
    let home = base.join("home");
    fs::create_dir_all(home.join("xdg-config")).unwrap();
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

fn catalog_runner() -> RunnerCatalogEntry {
    RunnerCatalogEntry {
        runner: "fake".into(),
        status: "found".into(),
        version: Some("1.0".into()),
        path: Some("/bin/fake".into()),
        needs_path: false,
        models: vec!["model-f".into()],
        efforts: vec!["medium".into()],
    }
}

#[cfg(unix)]
fn process_cpu_nanos() -> u128 {
    unsafe {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
        if libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) != 0 {
            return 0;
        }
        let usage = usage.assume_init();
        let seconds = usage.ru_utime.tv_sec + usage.ru_stime.tv_sec;
        let micros = usage.ru_utime.tv_usec + usage.ru_stime.tv_usec;
        seconds as u128 * 1_000_000_000 + micros as u128 * 1_000
    }
}

#[cfg(not(unix))]
fn process_cpu_nanos() -> u128 {
    0
}

async fn measure_catalog_steps(
    base: &Path,
    env: &Env,
    runners: Vec<RunnerCatalogEntry>,
) -> Vec<(
    store::LedgerReadStats,
    u128,
    u128,
    store::LedgerPerfSnapshot,
)> {
    let core = FakeCore::spawn(base.join("hc.sock")).await;
    let mut stage = Stage::for_test(core.client().await);
    stage.base = base.to_path_buf();
    stage.state_dir = base.to_string_lossy().into_owned();
    stage.env_vars = env.vars.clone();
    let mut throttle = crate::doc::Throttle::default();
    let mut catalog = catalog_doc::Publisher::with_runners("core-fake-1".into(), runners);
    let mut consumer = Consumer::load(&stage.base, 1_700_000_000_000);
    let mut live_written = None;
    let mut req_wake = true;
    let mut last_req_poll_ms = 0u64;
    let mut measurements = Vec::new();

    for _ in 0..2 {
        store::ledger_perf_reset();
        let wall_started = Instant::now();
        let cpu_started = process_cpu_nanos();
        step_daemon(
            &mut stage,
            &Inventory::default(),
            &mut throttle,
            &mut catalog,
            &mut consumer,
            &mut live_written,
            &mut req_wake,
            &mut last_req_poll_ms,
        )
        .await
        .unwrap();
        let wall_ns = wall_started.elapsed().as_nanos();
        let cpu_ns = process_cpu_nanos().saturating_sub(cpu_started);
        measurements.push((
            perf_totals(),
            wall_ns,
            cpu_ns,
            store::ledger_perf_snapshot(),
        ));
    }
    measurements
}

fn print_catalog_measurement(
    label: &str,
    stats: store::LedgerReadStats,
    wall_ns: u128,
    cpu_ns: u128,
    sites: &store::LedgerPerfSnapshot,
) {
    println!(
        "catalog-scale-{label} loads={} cache_hits={} incremental_loads={} full_loads={} opens={} bytes_read={} events_parsed={} events_reduced={} wall_ms={:.3} cpu_ms={:.3} reduce_ms={:.3}",
        stats.loads,
        stats.cache_hits,
        stats.incremental_loads,
        stats.full_loads,
        stats.opens,
        stats.bytes_read,
        stats.events_parsed,
        stats.events_reduced,
        wall_ns as f64 / 1e6,
        cpu_ns as f64 / 1e6,
        stats.nanos as f64 / 1e6,
    );
    for (site, stats) in sites {
        println!(
            "catalog-scale-{label}-site {site} loads={} cache_hits={} incremental_loads={} full_loads={} opens={} bytes={} parsed={} reduced={} nanos={}",
            stats.loads,
            stats.cache_hits,
            stats.incremental_loads,
            stats.full_loads,
            stats.opens,
            stats.bytes_read,
            stats.events_parsed,
            stats.events_reduced,
            stats.nanos,
        );
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "writes multi-megabyte catalog fixtures"]
async fn synthetic_eleven_plus_eight_catalog_measurement() {
    let (base, fixture_bytes, fixture_events) = catalog_fixture();
    assert!(fixture_bytes >= 4_800_000, "{fixture_bytes}");
    let env = catalog_env(&base);
    let measurements = measure_catalog_steps(&base, &env, vec![catalog_runner()]).await;

    println!(
        "catalog-scale-fixture live=11 archived=8 bytes={fixture_bytes} events={fixture_events} steps=2 cpu_method=getrusage-RUSAGE_SELF-user-plus-sys"
    );
    for (index, (stats, wall_ns, cpu_ns, sites)) in measurements.iter().enumerate() {
        print_catalog_measurement(
            &format!("step{}", index + 1),
            *stats,
            *wall_ns,
            *cpu_ns,
            sites,
        );
    }
}

async fn measure_live_samples(base: &Path, cache: bool) -> (signals::TailReadStats, u128) {
    signals::tail_cache_set_enabled(cache);
    let stage = perf_stage().await;
    let mut names = Vec::new();
    let mut terms = Vec::new();
    for index in 0..20 {
        let name = format!("acme-live-{}", index + 1);
        names.push(name.clone());
        terms.push(LiveTerminal {
            name: format!("bl-{name}-producer"),
            address: format!("live-t{index}"),
            argv: Vec::new(),
            cwd: "/home/user/acme-shop".into(),
            labels: BTreeMap::from([("backlot.studio".into(), name)]),
            ..Default::default()
        });
    }
    // Warm the once-per-second sample gate, then measure the following
    // scan over the same unchanged live terminal inventory.
    for (index, name) in names.iter().enumerate() {
        let dir = store::studio_dir(base, name);
        let state = store::load_state(&dir).unwrap();
        let watched = Watched {
            dir: &dir,
            state: &state,
            role: "producer",
            runner: "runner",
            term: &terms[index],
        };
        stage
            .sample_work(name, &watched, 1_700_000_000_000)
            .await
            .unwrap();
    }
    signals::tail_perf_reset();
    let started = Instant::now();
    for (index, name) in names.iter().enumerate() {
        let dir = store::studio_dir(base, name);
        let state = store::load_state(&dir).unwrap();
        let watched = Watched {
            dir: &dir,
            state: &state,
            role: "producer",
            runner: "runner",
            term: &terms[index],
        };
        stage
            .sample_work(name, &watched, 1_700_000_001_000)
            .await
            .unwrap();
    }
    (signals::tail_perf_snapshot(), started.elapsed().as_nanos())
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "writes synthetic live-role fixtures and toggles the process cache"]
async fn live_twenty_role_signals_tail_measurement() {
    let base = TestDir::new("backlot-perf-live-signals");
    for index in 0..20 {
        let name = format!("acme-live-{}", index + 1);
        let dir = store::studio_dir(&base, &name);
        write_studio_created(&dir, &name);
        start_producer(&dir, &format!("live-t{index}"), &format!("s-{index}"));
        fill_role_signal(&dir, &format!("s-{index}"));
    }

    let (before, before_ns) = measure_live_samples(&base, false).await;
    let (after, after_ns) = measure_live_samples(&base, true).await;
    signals::tail_cache_set_enabled(true);
    println!(
        "live-signals roles=20 before_reads={} before_hits={} before_bytes={} before_ms={:.3} after_reads={} after_hits={} after_bytes={} after_ms={:.3}",
        before.reads,
        before.hits,
        before.bytes_read,
        before_ns as f64 / 1e6,
        after.reads,
        after.hits,
        after.bytes_read,
        after_ns as f64 / 1e6,
    );
    assert_eq!(after.hits, 20);
    assert_eq!(after.bytes_read, 0);
    assert!(before.bytes_read >= 20 * signals::TAIL_BYTES);
}
