//! `backlot hollywood coach`: queue a scoped coaching note from Hollywood to
//! `producer`, `director`, or `writer` and mirror it into Hollywood's own ledger.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use backlot_model::coach::is_valid_coach_signal;
use backlot_model::hollywood::{HOLLYWOOD, HollywoodKind, NewHollywoodEvent};
use backlot_model::validate::validate;
use backlot_model::{EventBy, EventKind, NewEvent};

use crate::args::{Common, TextSource};
use crate::cli::{self, Env, Fail};
use crate::{commands, hwood, render, store};

/// Per-(studio, recipient) cooldown enforced under the append lock.
pub(crate) const COACH_COOLDOWN_MS: u64 = 10 * 60 * 1000;

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);

struct TempCoachFile(PathBuf);

impl Drop for TempCoachFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Queue a coaching message from Hollywood to a studio seat and mirror it.
pub(crate) fn run(
    base: &Path,
    common: &Common,
    env: &Env,
    to: String,
    about: u64,
    signal: String,
    source: TextSource,
) -> Result<String, Fail> {
    run_at(base, common, env, to, about, signal, source, None)
}

/// Clock-injectable entry point so cooldown tests run without sleeping.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_at(
    base: &Path,
    common: &Common,
    env: &Env,
    to: String,
    about: u64,
    signal: String,
    source: TextSource,
    now_override: Option<u64>,
) -> Result<String, Fail> {
    let caller_role = hwood::role(common, env);
    if caller_role != HOLLYWOOD {
        return Err(Fail::refused(
            "only hollywood may run 'backlot hollywood coach'",
        ));
    }
    if !is_valid_coach_signal(&signal) {
        return Err(Fail::usage(format!(
            "invalid --signal '{signal}'; expected one of: {}",
            backlot_model::coach::COACH_SIGNALS.join(", ")
        )));
    }
    let studio = cli::studio_name(common, env)?;
    let resolved = cli::resolve_base(env, common, base, &studio)?;
    let sdir = store::studio_dir(&resolved, &studio);
    let (src_path, _temp) = materialize_local_file(source)?;
    let body = fs::read_to_string(&src_path).map_err(|e| {
        Fail::refused(format!(
            "cannot read coach message '{}': {e}",
            src_path.display()
        ))
    })?;
    if body.trim().is_empty() {
        return Err(Fail::usage("coach message must not be empty"));
    }
    let by = EventBy {
        role: caller_role.clone(),
        session: env.get("HC_TERMINAL_ID").map(String::from),
        via: cli::via_for(common, env, &caller_role)?,
    };
    let studio_ev = store::append_at(&sdir, now_override, |state, seq, now_ms| {
        let pf = commands::copy_to("messages", seq, &src_path, None);
        let new = NewEvent::new(
            by.clone(),
            EventKind::MessageQueued {
                to: to.clone(),
                file: Some(pf.dest.clone()),
                purpose: Some("coach".into()),
                source_seq: Some(about),
                about: None,
                for_role: None,
                prompt: None,
            },
        );
        validate(state, &new).map_err(|r| Fail::refused(r.to_string()))?;
        if let Some(prev_ts) = state
            .messages
            .iter()
            .filter(|m| m.purpose.as_deref() == Some("coach") && m.to == to)
            .map(|m| m.ts_ms)
            .max()
            && now_ms.saturating_sub(prev_ts) < COACH_COOLDOWN_MS
        {
            let wait_s = (COACH_COOLDOWN_MS - now_ms.saturating_sub(prev_ts)).div_ceil(1000);
            return Err(Fail::refused(format!(
                "coach cooldown active for '{to}' (wait {wait_s}s; 10m cooldown per seat)"
            )));
        }
        Ok(store::Pending {
            event: new,
            files: vec![pf],
        })
    })?;

    let hdir = store::hollywood_dir(base);
    let mirror = store::append_hollywood(&hdir, |_, seq| {
        let pf = commands::copy_to("messages", seq, &src_path, None);
        Ok::<store::HPending, Fail>(store::HPending {
            event: NewHollywoodEvent::new(
                by,
                HollywoodKind::MessageSent {
                    to,
                    studio: Some(studio),
                    text: None,
                    file: Some(pf.dest.clone()),
                    source_seq: Some(about),
                    about: None,
                    purpose: Some("coach".into()),
                    signal: Some(signal),
                },
            ),
            files: vec![pf],
        })
    })
    .map_err(hwood::store_fail)?;

    Ok(format!(
        "{}\n{}",
        render::confirm(&studio_ev),
        crate::hrender::hconfirm(&mirror)
    ))
}

fn materialize_local_file(source: TextSource) -> Result<(PathBuf, Option<TempCoachFile>), Fail> {
    match source {
        TextSource::File(path) => {
            commands::must_exist(&path, "--file")?;
            Ok((path, None))
        }
        TextSource::Text(text) => {
            if text.trim().is_empty() {
                return Err(Fail::usage("--text must not be empty"));
            }
            let pid = std::process::id();
            let dir = std::env::temp_dir();
            for _ in 0..64 {
                let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
                let path = dir.join(format!("backlot-coach-{pid}-{id}.md"));
                match fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                {
                    Ok(mut file) => {
                        file.write_all(text.as_bytes()).map_err(|e| {
                            Fail::refused(format!(
                                "cannot stage coach message '{}': {e}",
                                path.display()
                            ))
                        })?;
                        return Ok((path.clone(), Some(TempCoachFile(path))));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => {
                        return Err(Fail::refused(format!(
                            "cannot stage coach message '{}': {e}",
                            path.display()
                        )));
                    }
                }
            }
            Err(Fail::refused(
                "cannot allocate temp file for coach message".to_string(),
            ))
        }
        TextSource::Stdin => Err(Fail::usage("missing --text, --file or --stdin")),
    }
}
