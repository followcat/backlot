//! Studio immutable read-only artifact store (`backlot artifact freeze|list|path|verify`).
//!
//! Frozen artifacts live under `<studio>/artifacts/<seq>-<sha12>-<leaf>` with
//! mode `0444`, are recorded as `artifact.frozen` events with SHA-256 and byte
//! size, are readable by every role in the studio, are never removed by
//! `studio prune`, and cannot be overwritten or deleted by agent commands.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use backlot_model::NewEvent;
use backlot_model::event::{ArtifactKind, EventKind};
use backlot_model::state::{ArtifactRecord, StudioState};
use sha2::{Digest, Sha256};

use crate::args::{ArtifactCmd, Common, It, common_flag, eq, usage};
use crate::args_usage::U_ARTIFACT;
use crate::cli::{Caller, Env, Fail};
use crate::store::{self, Pending, PendingFile, sanitize};

/// Compute lowercase hex SHA-256 and byte length of a regular file.
pub(crate) fn sha256_file(path: &Path) -> Result<(String, u64), Fail> {
    let meta = fs::metadata(path).map_err(|e| {
        Fail::usage(format!(
            "cannot read artifact source '{}': {e}",
            path.display()
        ))
    })?;
    if !meta.is_file() {
        return Err(Fail::usage(format!(
            "artifact source '{}' must be a regular file",
            path.display()
        )));
    }
    let mut f = File::open(path).map_err(|e| {
        Fail::usage(format!(
            "cannot open artifact source '{}': {e}",
            path.display()
        ))
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| Fail::refused(format!("failed reading '{}': {e}", path.display())))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        size += n as u64;
    }
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    Ok((hex, size))
}

#[cfg(unix)]
fn set_readonly_mode(path: &Path) -> Result<(), Fail> {
    use std::os::unix::fs::PermissionsExt;
    let perm = fs::Permissions::from_mode(0o444);
    fs::set_permissions(path, perm)
        .map_err(|e| Fail::refused(format!("failed to chmod 0444 '{}': {e}", path.display())))
}

#[cfg(not(unix))]
fn set_readonly_mode(path: &Path) -> Result<(), Fail> {
    let mut perm = fs::metadata(path)
        .map_err(|e| Fail::refused(format!("stat '{}': {e}", path.display())))?
        .permissions();
    perm.set_readonly(true);
    fs::set_permissions(path, perm)
        .map_err(|e| Fail::refused(format!("chmod '{}': {e}", path.display())))
}

/// Freeze one file into `<studio>/artifacts/` (`0444`) and record `artifact.frozen`.
pub(crate) fn freeze_file_into_studio(
    dir: &Path,
    caller: &Caller,
    file: &Path,
    kind: ArtifactKind,
    name: Option<String>,
    source_task: Option<String>,
    note: Option<String>,
) -> Result<ArtifactRecord, Fail> {
    let (sha256, size_bytes) = sha256_file(file)?;
    let leaf_raw = name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| file.file_name().and_then(|n| n.to_str()))
        .unwrap_or("artifact");
    let leaf = sanitize(leaf_raw);
    let sha12 = &sha256[..12];
    let sha8 = &sha256[..8];
    let by = caller.by();
    let effective_task = source_task.or_else(|| caller.task.clone());

    let ev = store::append(dir, |_, seq| {
        let id = format!("art-{seq:04}-{sha8}");
        let dest = format!("artifacts/{seq:04}-{sha12}-{leaf}");
        Ok(Pending {
            event: NewEvent {
                by: by.clone(),
                kind: EventKind::ArtifactFrozen {
                    id,
                    sha256: sha256.clone(),
                    file: dest.clone(),
                    kind,
                    name: name.clone(),
                    source_task: effective_task.clone(),
                    size_bytes,
                    note: note.clone(),
                },
            },
            files: vec![PendingFile {
                src: file.to_path_buf(),
                dest,
                append: None,
            }],
        })
    })
    .map_err(Fail::from)?;

    let EventKind::ArtifactFrozen {
        id,
        sha256,
        file: rel_file,
        kind,
        name,
        source_task,
        size_bytes,
        note,
    } = ev.kind
    else {
        return Err(Fail::refused("unexpected event kind from artifact freeze"));
    };

    let dest_path = dir.join(&rel_file);
    let (copied_sha, copied_size) = sha256_file(&dest_path)?;
    if copied_sha != sha256 || copied_size != size_bytes {
        return Err(Fail::refused(format!(
            "artifact '{id}' changed while freezing (expected {sha256}/{size_bytes}B, copied {copied_sha}/{copied_size}B)"
        )));
    }
    set_readonly_mode(&dest_path)?;

    Ok(ArtifactRecord {
        id,
        sha256,
        file: rel_file,
        kind,
        name,
        source_task,
        size_bytes,
        note,
        by: ev.by.role,
        seq: ev.seq,
        ts_ms: ev.ts_ms,
    })
}

/// Resolve an artifact by exact id or unambiguous label (`name`).
pub(crate) fn resolve_artifact<'a>(
    state: &'a StudioState,
    id_or_name: &str,
) -> Result<&'a ArtifactRecord, Fail> {
    if let Some(rec) = state.artifacts.get(id_or_name) {
        return Ok(rec);
    }
    let matches: Vec<&ArtifactRecord> = state
        .artifacts
        .values()
        .filter(|a| a.name.as_deref() == Some(id_or_name))
        .collect();
    match matches.as_slice() {
        [only] => Ok(only),
        [] => Err(Fail::refused(format!("no frozen artifact '{id_or_name}'"))),
        _ => Err(Fail::refused(format!(
            "artifact name '{id_or_name}' is ambiguous; use its full artifact id"
        ))),
    }
}

/// Verify that every required artifact id/name exists in the ledger and its
/// on-disk file under `<studio>/artifacts/` matches the recorded SHA-256 and size.
#[allow(dead_code)]
pub(crate) fn verify_artifact_ids(
    dir: &Path,
    state: &StudioState,
    ids: &[String],
) -> Result<(), Fail> {
    for raw in ids {
        let rec = resolve_artifact(state, raw)?;
        let abs = dir.join(&rec.file);
        if !abs.is_file() {
            return Err(Fail::refused(format!(
                "required artifact '{}' is missing on disk at {}",
                rec.id,
                abs.display()
            )));
        }
        let (actual_sha, actual_size) = sha256_file(&abs)?;
        if actual_sha != rec.sha256 || actual_size != rec.size_bytes {
            return Err(Fail::refused(format!(
                "required artifact '{}' failed SHA-256 verification (expected {} / {}B, got {} / {}B)",
                rec.id, rec.sha256, rec.size_bytes, actual_sha, actual_size
            )));
        }
    }
    Ok(())
}

fn list_artifacts(dir: &Path, json: bool) -> Result<String, Fail> {
    let state = crate::cli::load(dir)?;
    let mut records: Vec<&ArtifactRecord> = state.artifacts.values().collect();
    records.sort_by_key(|r| r.seq);
    if json {
        return serde_json::to_string_pretty(&records)
            .map_err(|e| Fail::refused(format!("json encode: {e}")));
    }
    if records.is_empty() {
        return Ok("no frozen artifacts\n".to_string());
    }
    let mut out = String::new();
    for r in records {
        let label = r.name.as_deref().unwrap_or("-");
        let task = r.source_task.as_deref().unwrap_or("-");
        out.push_str(&format!(
            "{}  {:<8}  {}  {:>8}B  task={}  name={}  {}\n",
            r.id,
            r.kind,
            &r.sha256[..12],
            r.size_bytes,
            task,
            label,
            r.file
        ));
    }
    Ok(out)
}

fn artifact_path(dir: &Path, id_or_name: &str) -> Result<String, Fail> {
    let state = crate::cli::load(dir)?;
    let rec = resolve_artifact(&state, id_or_name)?;
    let abs = dir.join(&rec.file);
    if !abs.is_file() {
        return Err(Fail::refused(format!(
            "frozen artifact '{}' is missing on disk at {}",
            rec.id,
            abs.display()
        )));
    }
    Ok(format!("{}\n", abs.display()))
}

fn verify_artifacts(dir: &Path, id: Option<&str>, json: bool) -> Result<String, Fail> {
    let state = crate::cli::load(dir)?;
    let mut targets: Vec<&ArtifactRecord> = match id {
        Some(wanted) => vec![resolve_artifact(&state, wanted)?],
        None => state.artifacts.values().collect(),
    };
    targets.sort_by_key(|r| r.seq);

    let mut results = Vec::with_capacity(targets.len());
    let mut failures = Vec::new();
    for rec in &targets {
        let abs = dir.join(&rec.file);
        let status = match sha256_file(&abs) {
            Ok((sha, size)) if sha == rec.sha256 && size == rec.size_bytes => Ok(()),
            Ok((sha, size)) => Err(format!(
                "hash/size mismatch (expected {} / {}B, got {} / {}B)",
                rec.sha256, rec.size_bytes, sha, size
            )),
            Err(_) => Err(format!("missing file at {}", abs.display())),
        };
        if let Err(ref msg) = status {
            failures.push(format!("{}: {msg}", rec.id));
        }
        results.push(serde_json::json!({
            "id": rec.id,
            "kind": rec.kind,
            "file": rec.file,
            "sha256": rec.sha256,
            "size_bytes": rec.size_bytes,
            "ok": status.is_ok(),
            "error": status.err(),
        }));
    }
    if !failures.is_empty() {
        return Err(Fail::refused(format!(
            "artifact verification failed:\n  - {}",
            failures.join("\n  - ")
        )));
    }
    if json {
        return serde_json::to_string_pretty(&serde_json::json!({
            "verified": results.len(),
            "ok": true,
            "artifacts": results,
        }))
        .map_err(|e| Fail::refused(format!("json encode: {e}")));
    }
    Ok(format!(
        "verified {} frozen artifact(s): all OK\n",
        results.len()
    ))
}

/// CLI entrypoint for `backlot artifact ...`.
pub(crate) fn run(
    common: &Common,
    env: &Env,
    base: &Path,
    cmd: &ArtifactCmd,
) -> Result<String, Fail> {
    let studio = crate::cli::studio_name(common, env)?;
    let dir = store::studio_dir(base, &studio);
    match cmd {
        ArtifactCmd::List { json } => list_artifacts(&dir, *json),
        ArtifactCmd::Path { id } => artifact_path(&dir, id),
        ArtifactCmd::Verify { id, json } => verify_artifacts(&dir, id.as_deref(), *json),
        ArtifactCmd::Freeze {
            file,
            kind,
            name,
            note,
            json,
        } => {
            let caller = crate::cli::caller(common, env, false)?;
            let rec = freeze_file_into_studio(
                &dir,
                &caller,
                file,
                *kind,
                name.clone(),
                caller.task.clone(),
                note.clone(),
            )?;
            let abs = dir.join(&rec.file);
            if *json {
                let mut v = serde_json::to_value(&rec)
                    .map_err(|e| Fail::refused(format!("json encode: {e}")))?;
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("path".into(), serde_json::json!(abs.display().to_string()));
                }
                return serde_json::to_string_pretty(&v)
                    .map_err(|e| Fail::refused(format!("json encode: {e}")));
            }
            Ok(format!(
                "frozen {} ({}, {}B, sha256={})\n{}\n",
                rec.id,
                rec.kind,
                rec.size_bytes,
                rec.sha256,
                abs.display()
            ))
        }
    }
}

/// Parse `backlot artifact freeze|list|path|verify ...`.
pub(crate) fn parse_args(
    common: &mut Common,
    it: &mut It,
) -> Result<(Common, crate::args::Cmd), Fail> {
    let Some(sub) = it.next() else {
        return Err(usage("missing artifact subcommand", U_ARTIFACT));
    };
    match sub.as_str() {
        "-h" | "--help" => Ok((std::mem::take(common), crate::args::Cmd::Help(U_ARTIFACT))),
        "freeze" => {
            let mut file = None;
            let mut kind = None;
            let mut name = None;
            let mut note = None;
            let mut json = false;
            while let Some(arg) = it.next() {
                if arg == "-h" || arg == "--help" {
                    return Ok((std::mem::take(common), crate::args::Cmd::Help(U_ARTIFACT)));
                }
                if common_flag(it, common, &arg, U_ARTIFACT)? {
                    continue;
                }
                match arg.as_str() {
                    "--file" => file = Some(PathBuf::from(it.value("--file", U_ARTIFACT)?)),
                    _ if eq(&arg, "--file").is_some() => {
                        file = eq(&arg, "--file").map(PathBuf::from)
                    }
                    "--kind" => {
                        kind = Some(parse_artifact_kind(&it.value("--kind", U_ARTIFACT)?)?);
                    }
                    _ if eq(&arg, "--kind").is_some() => {
                        kind = Some(parse_artifact_kind(eq(&arg, "--kind").unwrap())?);
                    }
                    "--name" => name = Some(it.value("--name", U_ARTIFACT)?),
                    _ if eq(&arg, "--name").is_some() => {
                        name = eq(&arg, "--name").map(String::from)
                    }
                    "--note" => note = Some(it.value("--note", U_ARTIFACT)?),
                    _ if eq(&arg, "--note").is_some() => {
                        note = eq(&arg, "--note").map(String::from)
                    }
                    "--json" => json = true,
                    _ => return Err(usage(format!("unexpected argument '{arg}'"), U_ARTIFACT)),
                }
            }
            Ok((
                std::mem::take(common),
                crate::args::Cmd::Artifact(ArtifactCmd::Freeze {
                    file: file.ok_or_else(|| usage("missing --file", U_ARTIFACT))?,
                    kind: kind.ok_or_else(|| usage("missing --kind input|evidence", U_ARTIFACT))?,
                    name,
                    note,
                    json,
                }),
            ))
        }
        "list" => {
            let mut json = false;
            while let Some(arg) = it.next() {
                if arg == "-h" || arg == "--help" {
                    return Ok((std::mem::take(common), crate::args::Cmd::Help(U_ARTIFACT)));
                }
                if common_flag(it, common, &arg, U_ARTIFACT)? {
                    continue;
                }
                if arg == "--json" {
                    json = true;
                } else {
                    return Err(usage(format!("unexpected argument '{arg}'"), U_ARTIFACT));
                }
            }
            Ok((
                std::mem::take(common),
                crate::args::Cmd::Artifact(ArtifactCmd::List { json }),
            ))
        }
        "path" => {
            let mut id = None;
            while let Some(arg) = it.next() {
                if arg == "-h" || arg == "--help" {
                    return Ok((std::mem::take(common), crate::args::Cmd::Help(U_ARTIFACT)));
                }
                if common_flag(it, common, &arg, U_ARTIFACT)? {
                    continue;
                }
                if !arg.starts_with('-') && id.is_none() {
                    id = Some(arg);
                } else {
                    return Err(usage(format!("unexpected argument '{arg}'"), U_ARTIFACT));
                }
            }
            Ok((
                std::mem::take(common),
                crate::args::Cmd::Artifact(ArtifactCmd::Path {
                    id: id.ok_or_else(|| usage("missing <id>", U_ARTIFACT))?,
                }),
            ))
        }
        "verify" => {
            let mut id = None;
            let mut json = false;
            while let Some(arg) = it.next() {
                if arg == "-h" || arg == "--help" {
                    return Ok((std::mem::take(common), crate::args::Cmd::Help(U_ARTIFACT)));
                }
                if common_flag(it, common, &arg, U_ARTIFACT)? {
                    continue;
                }
                if arg == "--json" {
                    json = true;
                } else if !arg.starts_with('-') && id.is_none() {
                    id = Some(arg);
                } else {
                    return Err(usage(format!("unexpected argument '{arg}'"), U_ARTIFACT));
                }
            }
            Ok((
                std::mem::take(common),
                crate::args::Cmd::Artifact(ArtifactCmd::Verify { id, json }),
            ))
        }
        other => Err(usage(
            format!("unknown artifact subcommand '{other}'"),
            U_ARTIFACT,
        )),
    }
}

fn parse_artifact_kind(raw: &str) -> Result<ArtifactKind, Fail> {
    match raw {
        "input" => Ok(ArtifactKind::Input),
        "evidence" => Ok(ArtifactKind::Evidence),
        _ => Err(usage(
            format!("bad artifact kind '{raw}', want input|evidence"),
            U_ARTIFACT,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Env;
    use crate::test_support::TestDir;
    use backlot_model::testkit::{ev, studio_kind};

    fn setup_studio() -> (TestDir, PathBuf, PathBuf, Env) {
        let dir = TestDir::new("bl-artifact");
        let base = dir.path().to_path_buf();
        let sdir = store::studio_dir(&base, "acme");
        fs::create_dir_all(&sdir).unwrap();
        let repo = dir.join("repo");
        fs::create_dir_all(&repo).unwrap();
        let init = ev(1, "user", studio_kind());
        fs::write(
            sdir.join("events.jsonl"),
            format!("{}\n", serde_json::to_string(&init).unwrap()),
        )
        .unwrap();
        let mut env = Env::default();
        env.vars.insert("BACKLOT_STUDIO".into(), "acme".into());
        env.vars.insert("BACKLOT_ROLE".into(), "director".into());
        env.vars.insert(
            "BACKLOT_STATE_DIR".into(),
            base.to_string_lossy().into_owned(),
        );
        (dir, base, sdir, env)
    }

    #[test]
    fn freeze_list_path_verify_and_detect_tampering() {
        let (dir, base, sdir, env) = setup_studio();
        let src = dir.join("m22-model.json");
        fs::write(&src, br#"{"model_id":"m22","weights":[1,2,3]}"#).unwrap();

        let common = Common::default();
        let freeze_out = run(
            &common,
            &env,
            &base,
            &ArtifactCmd::Freeze {
                file: src.clone(),
                kind: ArtifactKind::Input,
                name: Some("m22-model".into()),
                note: Some("frozen before v8 smoke".into()),
                json: true,
            },
        )
        .expect("freeze succeeds");
        let parsed: serde_json::Value = serde_json::from_str(&freeze_out).unwrap();
        let id = parsed["id"].as_str().unwrap().to_string();
        let abs_path = PathBuf::from(parsed["path"].as_str().unwrap());
        assert!(abs_path.starts_with(sdir.join("artifacts")));
        assert!(abs_path.is_file());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&abs_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o444, "frozen artifact must be mode 0444");
        }

        // `path` resolves by both full id and unique name.
        let p_by_id = run(&common, &env, &base, &ArtifactCmd::Path { id: id.clone() }).unwrap();
        let p_by_name = run(
            &common,
            &env,
            &base,
            &ArtifactCmd::Path {
                id: "m22-model".into(),
            },
        )
        .unwrap();
        assert_eq!(p_by_id.trim(), abs_path.to_string_lossy());
        assert_eq!(p_by_name.trim(), abs_path.to_string_lossy());

        // `list` includes the artifact.
        let listed = run(&common, &env, &base, &ArtifactCmd::List { json: false }).unwrap();
        assert!(listed.contains(&id), "{listed}");
        assert!(listed.contains("m22-model"), "{listed}");

        // `verify` succeeds cleanly.
        let verified = run(
            &common,
            &env,
            &base,
            &ArtifactCmd::Verify {
                id: None,
                json: false,
            },
        )
        .unwrap();
        assert!(
            verified.contains("verified 1 frozen artifact"),
            "{verified}"
        );

        // Tampering with the frozen file makes `verify` fail closed.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&abs_path, fs::Permissions::from_mode(0o644)).unwrap();
        }
        fs::write(&abs_path, b"corrupted").unwrap();
        let err = run(
            &common,
            &env,
            &base,
            &ArtifactCmd::Verify {
                id: Some(id.clone()),
                json: false,
            },
        )
        .unwrap_err();
        assert!(
            err.message().contains("hash/size mismatch"),
            "expected hash mismatch: {}",
            err.message()
        );
    }

    #[test]
    fn task_new_and_acceptance_plan_reject_ephemeral_paths() {
        let (dir, _base, sdir, env) = setup_studio();
        // Add req.version so task creation is valid.
        let req = dir.join("req.md");
        fs::write(&req, "# Req\n").unwrap();
        let caller = crate::cli::caller(&Common::default(), &env, false).unwrap();
        store::append(&sdir, |_, _| {
            Ok::<_, Fail>(Pending {
                event: NewEvent {
                    by: backlot_model::EventBy {
                        role: "user".into(),
                        session: None,
                        via: None,
                    },
                    kind: EventKind::ReqVersion {
                        version: 1,
                        file: "req/0002-req.md".into(),
                        summary: "v1".into(),
                    },
                },
                files: vec![PendingFile {
                    src: req.clone(),
                    dest: "req/0002-req.md".into(),
                    append: None,
                }],
            })
        })
        .unwrap();

        let bad_acc = dir.join("bad-acc.md");
        fs::write(
            &bad_acc,
            "Verify against work/t28/tmp/m55-verifier-hardstop.out and /tmp/seed.json\n",
        )
        .unwrap();
        let err = crate::commands::append_task_new(
            &sdir,
            &caller,
            "smoke".into(),
            "verify".into(),
            bad_acc,
            Vec::new(),
            false,
        )
        .unwrap_err();
        assert!(
            err.message().contains("backlot artifact freeze"),
            "expected lint refusal: {}",
            err.message()
        );

        let good_acc = dir.join("good-acc.md");
        fs::write(
            &good_acc,
            "Verify against frozen artifact art-0002-deadbeef (do not read work/t28/tmp/old.out)\n",
        )
        .unwrap();
        let ok = crate::commands::append_task_new(
            &sdir,
            &caller,
            "smoke".into(),
            "verify".into(),
            good_acc,
            Vec::new(),
            false,
        );
        assert!(ok.is_ok(), "clean acceptance should pass: {ok:?}");
    }

    #[test]
    fn readonly_classifier_allows_artifact_reads_and_refuses_freeze() {
        let (_dir, _base, sdir, _env) = setup_studio();
        let roots = vec![sdir.clone()];
        for ok in [
            "backlot artifact list",
            "backlot artifact list --json",
            "backlot artifact path art-0001-deadbeef",
            "backlot artifact verify",
            "backlot artifact verify art-0001-deadbeef --json",
            "backlot artifact --help",
        ] {
            assert!(
                crate::readonly_cmd::check_command(ok, &sdir, &roots, None).is_ok(),
                "must allow read-only artifact cmd: {ok}"
            );
        }
        for bad in [
            "backlot artifact freeze --file a.json --kind input",
            "backlot artifact path",
            "backlot artifact list --studio other",
        ] {
            assert!(
                crate::readonly_cmd::check_command(bad, &sdir, &roots, None).is_err(),
                "must refuse non-readonly artifact cmd: {bad}"
            );
        }
    }
}
