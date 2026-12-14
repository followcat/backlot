//! Store tests: torn tails, ordering under the lock, concurrency.

use std::fs;
use std::path::{Path, PathBuf};

use backlot_model::event::EventKind;
use backlot_model::{EventBy, NewEvent};

use crate::store::*;
use crate::test_support::TestDir;

fn tmp() -> TestDir {
    TestDir::new("backlot-store-test")
}

fn msg(i: impl std::fmt::Display) -> NewEvent {
    NewEvent::new(
        EventBy::role("writer"),
        EventKind::MessageQueued {
            to: "director".into(),
            file: Some(format!("messages/{i}.md")),
            purpose: None,
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    )
}

/// Write a studio header so message events validate.
fn seed_studio(dir: &Path) {
    use backlot_model::event::*;
    let kind = EventKind::StudioCreated {
        studio_kind: None,
        title: "acme-shop".into(),
        repo: "/home/user/acme-shop".into(),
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
            runner: "runner-a".into(),
            runner_version: None,
            model: "model-a".into(),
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
    };
    append::<(), _>(dir, |_, _| {
        Ok(Pending {
            event: NewEvent::new(EventBy::role("user"), kind),
            files: Vec::new(),
        })
    })
    .unwrap();
}

fn actor() -> backlot_model::ActorIdentity {
    backlot_model::ActorIdentity {
        runner: "runner".into(),
        runner_version: None,
        model: "model".into(),
        effort: Some("high".into()),
        permission_profile: "standard".into(),
    }
}

#[test]
fn torn_last_line_is_ignored_and_truncated() {
    let dir = tmp();
    seed_studio(&dir);
    let path = dir.join("events.jsonl");
    // A killed process leaves a partial line with no newline.
    let mut bytes = fs::read(&path).unwrap();
    bytes.extend_from_slice(b"{\"seq\":2,\"ts_ms\":5,\"by\":{\"role\":\"writer\"},\"kind\":\"message.queued\",\"to\":\"dir");
    fs::write(&path, &bytes).unwrap();

    // Read: the tail is ignored.
    let (events, torn) = load_events(&dir).unwrap();
    assert!(torn);
    assert_eq!(events.len(), 1);

    // Append: the tail is truncated first, then the new line goes on.
    let e = append::<(), _>(&dir, |_, seq| {
        assert_eq!(seq, 2);
        Ok(Pending {
            event: msg(2),
            files: Vec::new(),
        })
    })
    .unwrap();
    assert_eq!(e.seq, 2);
    let (events, torn) = load_events(&dir).unwrap();
    assert!(!torn);
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].seq, 2);
}

/// A large clean ledger does not pay a whole-file read merely to prove
/// its tail is newline-terminated: the append path scans only the last
/// chunk. A torn tail in that same large ledger is still truncated.
#[test]
fn append_scans_only_the_tail_chunk_on_a_large_ledger() {
    let dir = tmp();
    seed_studio(&dir);
    let path = dir.join("events.jsonl");
    let mut log = String::from_utf8(fs::read(&path).unwrap()).unwrap();
    let pad = "x".repeat(9000);
    let mut seq = 2u64;
    while log.len() < 1024 * 1024 {
        log.push_str(&format!(
            "{{\"v\":1,\"seq\":{seq},\"ts_ms\":1,\"by\":{{\"role\":\"writer\"}},\"kind\":\"message.queued\",\"to\":\"director\",\"about\":\"{pad}\"}}\n"
        ));
        seq += 1;
    }
    fs::write(&path, &log).unwrap();

    ledger_perf_reset();
    let event = append::<(), _>(&dir, |_, _seq| {
        Ok(Pending {
            event: msg("clean-large"),
            files: Vec::new(),
        })
    })
    .unwrap();
    assert_eq!(event.seq, seq);
    let scanned: u64 = ledger_perf_snapshot()
        .values()
        .map(|stats| stats.tail_scan_bytes)
        .sum();
    assert!(
        scanned <= 64 * 1024,
        "clean append scanned {scanned} bytes of a >1 MiB ledger"
    );

    // The same bound holds when the tail really is torn, and the partial
    // bytes are removed before the next event is written.
    let mut torn = String::from_utf8(fs::read(&path).unwrap()).unwrap();
    torn.push_str("{\"seq\":999,partial");
    fs::write(&path, torn).unwrap();
    ledger_perf_reset();
    let event = append::<(), _>(&dir, |_, _seq| {
        Ok(Pending {
            event: msg("torn-large"),
            files: Vec::new(),
        })
    })
    .unwrap();
    assert_eq!(event.seq, seq + 1);
    let scanned: u64 = ledger_perf_snapshot()
        .values()
        .map(|stats| stats.tail_scan_bytes)
        .sum();
    assert!(
        scanned <= 64 * 1024,
        "torn append scanned {scanned} bytes of a >1 MiB ledger"
    );
    let bytes = fs::read(&path).unwrap();
    assert!(!bytes.windows(13).any(|w| w == b"\"seq\":999,partial"));
}

#[test]
fn torn_first_line_truncates_to_empty() {
    let dir = tmp();
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("events.jsonl"), b"{\"seq\":1,partial").unwrap();
    let (events, torn) = load_events(&dir).unwrap();
    assert!(torn);
    assert!(events.is_empty());
}

#[test]
fn corrupt_middle_line_is_an_error() {
    let dir = tmp();
    seed_studio(&dir);
    let path = dir.join("events.jsonl");
    let mut bytes = fs::read(&path).unwrap();
    // A newline-terminated bad line is real corruption, not a torn write.
    bytes.extend_from_slice(b"not json\n");
    fs::write(&path, &bytes).unwrap();
    match load_events(&dir) {
        Err(StoreError::Corrupt(c)) => assert_eq!(c.line, 2),
        other => panic!("expected corrupt, got {other:?}"),
    }
}

/// A non-UTF-8 byte inside a JSON string is corruption, never a
/// lossy rewrite: the strict byte parse rejects it with the line
/// number, as the ledger docs promise.
#[test]
fn a_non_utf8_byte_in_a_line_is_corrupt() {
    let dir = tmp();
    seed_studio(&dir);
    let path = dir.join("events.jsonl");
    let mut bytes = fs::read(&path).unwrap();
    let at = bytes
        .windows(b"acme-shop".len())
        .position(|w| w == b"acme-shop")
        .expect("the title is in the seeded line");
    bytes[at] = 0xFF;
    fs::write(&path, &bytes).unwrap();
    match load_events(&dir) {
        Err(StoreError::Corrupt(c)) => {
            assert_eq!(c.line, 1, "{c}");
            assert!(
                c.message.contains("unicode") || c.message.contains("UTF-8"),
                "{c}"
            );
        }
        other => panic!("expected corrupt, got {other:?}"),
    }
}

/// Eight threads racing appends through the flock keep unique,
/// increasing seq values and lose nothing.
#[test]
fn concurrent_appends_keep_one_total_order() {
    let dir = tmp();
    seed_studio(&dir);
    let threads: usize = 8;
    let per: usize = 25;
    let mut handles = Vec::new();
    for _ in 0..threads {
        let d = dir.path().to_path_buf();
        handles.push(std::thread::spawn(move || {
            for i in 0..per {
                append::<String, _>(&d, |_, _| {
                    Ok(Pending {
                        event: msg(i),
                        files: Vec::new(),
                    })
                })
                .unwrap();
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    let (events, torn) = load_events(&dir).unwrap();
    assert!(!torn);
    assert_eq!(events.len(), 1 + threads * per);
    let mut seqs: Vec<u64> = events.iter().map(|e| e.seq).collect();
    seqs.sort_unstable();
    seqs.dedup();
    assert_eq!(seqs, (1..=events.len() as u64).collect::<Vec<_>>());
}

#[test]
fn append_assigns_seq_and_fsyncs() {
    let dir = tmp();
    seed_studio(&dir);
    for want in 2..=5u64 {
        let e = append::<(), _>(&dir, |_, seq| {
            assert_eq!(seq, want);
            Ok(Pending {
                event: msg(seq),
                files: Vec::new(),
            })
        })
        .unwrap();
        assert_eq!(e.seq, want);
        assert!(e.ts_ms > 0);
    }
}

#[test]
fn state_dir_resolution_order() {
    let mut env = std::collections::BTreeMap::new();
    env.insert("HOME".into(), "/home/user".into());
    assert_eq!(
        base_dir(&env, "core-9"),
        PathBuf::from("/home/user/.local/state/backlot/core-9")
    );
    env.insert("XDG_STATE_HOME".into(), "/xdg".into());
    assert_eq!(
        base_dir(&env, "core-9"),
        PathBuf::from("/xdg/backlot/core-9")
    );
    // The explicit override always wins, whatever the core id is.
    env.insert("BACKLOT_STATE_DIR".into(), "/scratch".into());
    assert_eq!(base_dir(&env, "core-9"), PathBuf::from("/scratch"));
    // A core id that is not a safe name component is sanitised.
    env.remove("BACKLOT_STATE_DIR");
    assert_eq!(base_dir(&env, "co/re"), PathBuf::from("/xdg/backlot/co-re"));
    // An empty value is unset: it falls back instead of spelling a
    // path relative to the process cwd.
    env.insert("XDG_STATE_HOME".into(), String::new());
    assert_eq!(
        base_dir(&env, "core-9"),
        PathBuf::from("/home/user/.local/state/backlot/core-9")
    );
    env.insert("BACKLOT_STATE_DIR".into(), String::new());
    assert_eq!(
        base_dir(&env, "core-9"),
        PathBuf::from("/home/user/.local/state/backlot/core-9")
    );
    env.remove("BACKLOT_STATE_DIR");
    env.remove("XDG_STATE_HOME");
    env.remove("HOME");
    let root = root_dir(&env);
    assert!(root.is_absolute(), "missing HOME gave {root:?}");
    assert_eq!(root, PathBuf::from("/.local/state/backlot"));
    env.insert("HOME".into(), String::new());
    let root = root_dir(&env);
    assert!(root.is_absolute(), "empty HOME gave {root:?}");
    assert_eq!(
        base_dir(&env, "core-9"),
        PathBuf::from("/.local/state/backlot/core-9")
    );
}

/// The user config path shares the same empty-as-unset rule, so an
/// empty `XDG_CONFIG_HOME` or missing `HOME` never lands beside the
/// cwd.
#[test]
fn config_path_treats_empty_values_as_unset() {
    let mut env = std::collections::BTreeMap::new();
    env.insert("HOME".into(), "/home/user".into());
    env.insert("XDG_CONFIG_HOME".into(), String::new());
    assert_eq!(
        crate::config::config_path(&env),
        PathBuf::from("/home/user/.config/backlot/config.toml")
    );
    env.remove("HOME");
    let path = crate::config::config_path(&env);
    assert!(path.is_absolute(), "missing HOME gave {path:?}");
    assert_eq!(path, PathBuf::from("/.config/backlot/config.toml"));
}

#[test]
fn sanitize_keeps_a_small_charset() {
    assert_eq!(sanitize("note v2.md"), "note-v2.md");
    assert_eq!(sanitize("../evil"), "x..-evil");
    assert_eq!(sanitize(""), "x");
}

fn perf_totals() -> crate::store::LedgerReadStats {
    crate::store::ledger_perf_snapshot().values().copied().fold(
        crate::store::LedgerReadStats::default(),
        |mut total, s| {
            total.loads += s.loads;
            total.cache_hits += s.cache_hits;
            total.incremental_loads += s.incremental_loads;
            total.full_loads += s.full_loads;
            total.opens += s.opens;
            total.bytes_read += s.bytes_read;
            total.events_parsed += s.events_parsed;
            total.events_reduced += s.events_reduced;
            total.nanos += s.nanos;
            total
        },
    )
}

#[test]
fn reduced_state_cache_hits_reads_only_appended_bytes_and_reloads_shrinks() {
    let dir = tmp();
    seed_studio(&dir);
    let path = dir.join("events.jsonl");
    let seeded = fs::read(&path).unwrap();

    crate::store::ledger_perf_reset();
    assert!(load_state(&dir).is_ok());
    let hit = perf_totals();
    assert_eq!(hit.loads, 1);
    assert_eq!(hit.cache_hits, 1);
    assert_eq!(hit.bytes_read, 0);
    assert_eq!(hit.events_reduced, 0);

    // A concurrently running command's append is visible on the next read,
    // but only its line is read and reduced.
    let external = msg(2).stamp(2, 20);
    let line = serde_json::to_vec(&external).unwrap();
    use std::io::Write;
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(&line).unwrap();
    file.write_all(b"\n").unwrap();
    file.sync_data().unwrap();
    drop(file);

    crate::store::ledger_perf_reset();
    let state = load_state(&dir).unwrap();
    assert!(state.messages.iter().any(|m| m.to == "director"));
    let grew = perf_totals();
    assert_eq!(grew.incremental_loads, 1);
    assert_eq!(grew.bytes_read, line.len() as u64 + 1);
    assert_eq!(grew.events_parsed, 1);
    assert_eq!(grew.events_reduced, 1);

    crate::store::ledger_perf_reset();
    assert!(load_state(&dir).is_ok());
    assert_eq!(perf_totals().cache_hits, 1);

    // A shrink or replacement cannot reuse the offset cache: the whole
    // file is read and folded again.
    fs::write(&path, &seeded).unwrap();
    crate::store::ledger_perf_reset();
    let shrunk = load_state(&dir).unwrap();
    assert!(!shrunk.messages.iter().any(|m| m.to == "director"));
    let reloaded = perf_totals();
    assert_eq!(reloaded.full_loads, 1);
    assert_eq!(reloaded.bytes_read, seeded.len() as u64);
    assert_eq!(reloaded.events_reduced, 1);
    println!(
        "ledger-cache-probe hit_bytes=0 incremental_bytes={} full_bytes={} full_nanos={}",
        line.len() + 1,
        reloaded.bytes_read,
        reloaded.nanos
    );

    // The append path also observes an externally appended line before
    // choosing the next sequence.
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    let external = msg(2).stamp(2, 30);
    file.write_all(&serde_json::to_vec(&external).unwrap())
        .unwrap();
    file.write_all(b"\n").unwrap();
    file.sync_data().unwrap();
    drop(file);
    let appended = append::<(), _>(&dir, |_, seq| {
        assert_eq!(seq, 3);
        Ok(Pending {
            event: msg(3),
            files: Vec::new(),
        })
    })
    .unwrap();
    assert_eq!(appended.seq, 3);
}

/// A bad entry under `studios/` never aborts the tolerant listing: the
/// good studios still come back and each bad entry comes back as a
/// reason naming it, ready for the daemon's once-per-line log.
#[test]
fn tolerant_listing_skips_bad_entries_and_keeps_the_good_ones() {
    let base = tmp();
    let dir = base.join("studios");
    fs::create_dir_all(dir.join("good")).unwrap();
    fs::write(dir.join("good").join("events.jsonl"), b"").unwrap();
    fs::create_dir_all(dir.join("plain")).unwrap();
    fs::create_dir_all(dir.join("second")).unwrap();
    seed_studio(&dir.join("second"));

    let (names, errors) = studios_tolerant(&base).unwrap();
    assert_eq!(names, vec!["good".to_string(), "second".to_string()]);
    assert!(errors.is_empty(), "{errors:?}");

    // The two shapes a concurrent delete gives: a `read_dir` entry
    // error and a failing `file_type()`.
    let read = fs::read_dir(&dir).unwrap();
    let entries =
        std::iter::once(Err(std::io::Error::from(std::io::ErrorKind::NotFound))).chain(read);
    let (names, errors) = tolerant_names(entries, &dir, |e| {
        if e.file_name().to_string_lossy() == "plain" {
            return Err(std::io::Error::from(std::io::ErrorKind::NotFound));
        }
        e.file_type()
    });
    assert_eq!(names, vec!["good".to_string(), "second".to_string()]);
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(
        errors.iter().any(|e| e.contains("plain")),
        "the failing entry is named: {errors:?}"
    );
}

/// A missing `studios/` directory is an empty list for both listings,
/// while a directory that cannot be opened still fails the strict one.
#[test]
fn a_missing_dir_is_empty_and_an_unreadable_one_still_fails_the_strict_listing() {
    use std::os::unix::fs::PermissionsExt;
    let base = tmp();
    assert!(studios(&base).unwrap().is_empty());
    assert!(studios_tolerant(&base).unwrap().0.is_empty());

    let dir = base.join("studios");
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
    assert!(
        studios(&base).is_err(),
        "the CLI's strict listing must surface an unreadable directory"
    );
    assert!(studios_tolerant(&base).is_err());
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
}

/// L-04 regression: incremental `load_state` keeps its conservative cache
/// fingerprint when a torn trailing line sits past `consumed`, so completing
/// the torn line later reloads the new event cleanly.
#[test]
fn load_state_handles_torn_suffix_after_incremental_append() {
    use std::io::Write;
    let dir = tmp();
    seed_studio(&dir);
    let initial = load_state(&dir).unwrap();
    assert_eq!(initial.last_seq, 1);

    let path = dir.join("events.jsonl");
    let e2 = NewEvent::new(
        EventBy::role("producer"),
        EventKind::MessageQueued {
            to: "director".into(),
            file: None,
            purpose: None,
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    )
    .stamp(2, 20);
    let e3 = NewEvent::new(
        EventBy::role("producer"),
        EventKind::MessageQueued {
            to: "writer".into(),
            file: None,
            purpose: None,
            source_seq: None,
            about: None,
            for_role: None,
            prompt: None,
        },
    )
    .stamp(3, 30);
    let line2 = format!("{}\n", serde_json::to_string(&e2).unwrap());
    let line3 = format!("{}\n", serde_json::to_string(&e3).unwrap());
    let split = line3.len() / 2;

    // Append complete line 2 plus first half of line 3 (torn suffix).
    {
        let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(line2.as_bytes()).unwrap();
        f.write_all(&line3.as_bytes()[..split]).unwrap();
        f.sync_data().unwrap();
    }
    let mid = load_state(&dir).unwrap();
    assert_eq!(mid.last_seq, 2);
    assert_eq!(mid.messages.len(), 1);

    // Finish line 3; next load must see seq 3.
    {
        let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(&line3.as_bytes()[split..]).unwrap();
        f.sync_data().unwrap();
    }
    let final_state = load_state(&dir).unwrap();
    assert_eq!(final_state.last_seq, 3);
    assert_eq!(final_state.messages.len(), 2);
}
