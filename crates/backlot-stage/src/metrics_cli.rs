//! Read-only CLI execution for `backlot metrics` and `backlot digest`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader, ErrorKind};
use std::path::{Component, Path, PathBuf};

use backlot_model::decisions::collect_decisions;
use backlot_model::event::{Event, EventKind};
use backlot_model::hollywood::HollywoodEvent;
use backlot_model::metrics::{
    CallTurnCounts, DigestInput, MetricsInput, RoleSignalCounts, RoleSignalSample,
    SignalSampleKind, StudioDigestInput, StudioEventsInput, classify_signal_activity,
    compute_digest, compute_metrics_with_signals, parse_signal_sample,
};

use crate::args::{Common, DigestFormat};
use crate::cli::{Env, Fail};
use crate::metrics_render::{render_digest_md, render_metrics_table};
use crate::store::{self, StoreError};

const DEFAULT_DIGEST_SINCE_MS: u64 = 24 * 3_600_000;

/// Parse `<dur>` (`ms`, `s`, `m`, `h`, `d`, `w` — compound ok, e.g. `1d12h`) into ms.
pub(crate) fn parse_duration_ms(raw: &str) -> Result<u64, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("duration cannot be empty".into());
    }
    if s == "0" {
        return Ok(0);
    }
    let mut rest = s;
    let mut total_ms = 0u64;
    while !rest.is_empty() {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            return Err(format!(
                "invalid duration '{raw}' (expected e.g. 24h, 7d, 30m)"
            ));
        }
        let n: u64 = digits
            .parse()
            .map_err(|_| format!("duration overflow in '{raw}'"))?;
        rest = rest.get(digits.len()..).unwrap_or("");
        let unit: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphabetic())
            .collect();
        if unit.is_empty() {
            return Err(format!("missing unit in duration '{raw}' (ms|s|m|h|d|w)"));
        }
        rest = rest.get(unit.len()..).unwrap_or("");
        let mult: u64 = match unit.as_str() {
            "ms" => 1,
            "s" => 1_000,
            "m" => 60_000,
            "h" => 3_600_000,
            "d" => 86_400_000,
            "w" => 7 * 86_400_000,
            _ => return Err(format!("unknown duration unit '{unit}' in '{raw}'")),
        };
        let add = n
            .checked_mul(mult)
            .ok_or_else(|| format!("duration overflow in '{raw}'"))?;
        total_ms = total_ms
            .checked_add(add)
            .ok_or_else(|| format!("duration overflow in '{raw}'"))?;
    }
    Ok(total_ms)
}

fn store_err(ctx: &str, e: StoreError<()>) -> Fail {
    let detail = match e {
        StoreError::Io(err) => err.to_string(),
        StoreError::Corrupt(c) => c.to_string(),
        _ => "unexpected ledger store error".into(),
    };
    Fail::refused(format!("{ctx}: {detail}"))
}

fn resolve_target_studios(
    common: &Common,
    env: &Env,
    base: &Path,
    all: bool,
) -> Result<(Vec<String>, PathBuf, bool), Fail> {
    match (all, &common.studio) {
        (false, Some(name)) => {
            let checked = crate::cli::check_studio_name(name)?;
            let resolved = crate::cli::resolve_base(env, common, base, &checked)?;
            Ok((vec![checked], resolved, false))
        }
        _ => {
            let mut names = store::studios(base).map_err(|e| Fail::refused(e.to_string()))?;
            names.sort();
            Ok((names, base.to_path_buf(), true))
        }
    }
}

fn load_studio_events(base: &Path, name: &str) -> Result<Vec<Event>, Fail> {
    let dir = store::studio_dir(base, name);
    let (events, _) =
        store::load_events(&dir).map_err(|e| store_err(&format!("studio '{name}'"), e))?;
    Ok(events)
}

fn load_hollywood_events(base: &Path) -> Result<Vec<HollywoodEvent>, Fail> {
    let hdir = store::hollywood_dir(base);
    match store::load_hevents(&hdir) {
        Ok((events, _)) => Ok(events),
        Err(StoreError::Io(err)) if err.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(other) => Err(store_err("hollywood", other)),
    }
}

fn load_acceptance_texts(sdir: &Path, events: &[Event]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(canon_root) = fs::canonicalize(sdir) else {
        return out;
    };
    for e in events {
        let EventKind::TaskCreated { acceptance, .. } = &e.kind else {
            continue;
        };
        if acceptance.is_empty() || out.contains_key(acceptance) {
            continue;
        }
        let rel = Path::new(acceptance);
        if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
            continue;
        }
        let candidate = sdir.join(rel);
        let Ok(canon_file) = fs::canonicalize(&candidate) else {
            continue;
        };
        if !canon_file.starts_with(&canon_root) {
            continue;
        }
        if let Ok(text) = fs::read_to_string(&canon_file) {
            out.insert(acceptance.clone(), text);
        }
    }
    out
}

/// The seq of every `decision` message that supersedes an AD. The relation
/// lives only in each message body, so it is parsed from the ledger directory.
fn load_superseded_seqs(sdir: &Path, events: &[Event]) -> Vec<u64> {
    let state = backlot_model::state::replay(events);
    let (_, superseded_by) =
        collect_decisions(&state, |rel| fs::read_to_string(sdir.join(rel)).ok());
    superseded_by.values().map(|(_, seq)| *seq).collect()
}

fn is_remote_studio(events: &[Event]) -> bool {
    events
        .iter()
        .find_map(|e| match &e.kind {
            EventKind::StudioCreated { machine, .. } => Some(machine.is_some()),
            _ => None,
        })
        .unwrap_or(false)
}

/// Results accumulated while streaming `signals.jsonl` line by line.
struct StreamedSignals {
    counts: CallTurnCounts,
    activity: usize,
    samples: Vec<RoleSignalSample>,
}

struct StudioSignalsData {
    counts: Vec<RoleSignalCounts>,
    samples: BTreeMap<String, Vec<RoleSignalSample>>,
}

/// Stream a signals file once, counting in-window tool calls/turns and optionally
/// retaining full-history typed samples for wake/economy attribution.
fn stream_signals_file(
    path: &Path,
    since_ms: Option<u64>,
    collect_samples: bool,
) -> Result<Option<StreamedSignals>, Fail> {
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Fail::refused(format!("read {}: {e}", path.display()))),
    };
    let mut reader = BufReader::new(file);
    let mut raw = Vec::new();
    let mut counts = CallTurnCounts::default();
    let mut activity = 0usize;
    let mut samples = Vec::new();
    loop {
        raw.clear();
        let n = reader
            .read_until(b'\n', &mut raw)
            .map_err(|e| Fail::refused(format!("read {}: {e}", path.display())))?;
        if n == 0 {
            break;
        }
        let line = String::from_utf8_lossy(&raw);
        if classify_signal_activity(&line, since_ms) {
            activity += 1;
        }
        if let Some(sample) = parse_signal_sample(&line, None) {
            if since_ms.is_none_or(|cutoff| sample.ts_ms >= cutoff) {
                match sample.kind {
                    SignalSampleKind::ToolCall { .. } => counts.tool_calls += 1,
                    SignalSampleKind::Turn => counts.turns += 1,
                    SignalSampleKind::LlmCall => {}
                }
            }
            if collect_samples {
                samples.push(sample);
            }
        }
    }
    Ok(Some(StreamedSignals {
        counts,
        activity,
        samples,
    }))
}

fn load_studio_signals(
    base: &Path,
    name: &str,
    events: &[Event],
    since_ms: Option<u64>,
) -> Result<Option<StudioSignalsData>, Fail> {
    if is_remote_studio(events) {
        return Ok(None);
    }
    let roles_dir = store::studio_dir(base, name).join("roles");
    let entries = match fs::read_dir(&roles_dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Ok(Some(StudioSignalsData {
                counts: Vec::new(),
                samples: BTreeMap::new(),
            }));
        }
        Err(e) => return Err(Fail::refused(format!("read {}: {e}", roles_dir.display()))),
    };
    let mut roles = Vec::new();
    let mut samples = BTreeMap::new();
    for entry in entries {
        let entry =
            entry.map_err(|e| Fail::refused(format!("read {}: {e}", roles_dir.display())))?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let role = entry.file_name().to_string_lossy().into_owned();
        let mut merged: Option<StreamedSignals> = None;
        for fname in ["signals.jsonl", "pi-signals.jsonl", "omp-signals.jsonl"] {
            if let Some(mut next) = stream_signals_file(&path.join(fname), since_ms, true)? {
                match &mut merged {
                    Some(acc) => {
                        acc.counts.tool_calls += next.counts.tool_calls;
                        acc.counts.turns += next.counts.turns;
                        acc.activity += next.activity;
                        acc.samples.append(&mut next.samples);
                    }
                    None => merged = Some(next),
                }
            }
        }
        if let Some(acc) = &mut merged {
            acc.samples.sort_by_key(|s| s.ts_ms);
        }
        if let Some(streamed) = merged {
            roles.push(RoleSignalCounts {
                role: role.clone(),
                tool_calls: streamed.counts.tool_calls,
                turns: streamed.counts.turns,
                activity: streamed.activity,
            });
            samples.insert(role, streamed.samples);
        }
    }
    roles.sort_by(|a, b| a.role.cmp(&b.role));
    Ok(Some(StudioSignalsData {
        counts: roles,
        samples,
    }))
}

fn role_fallback_models(events: &[Event]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for ev in events {
        match &ev.kind {
            EventKind::RoleStarted {
                role,
                actor: Some(actor),
                ..
            }
            | EventKind::RoleResumed {
                role,
                actor: Some(actor),
                ..
            } if !actor.model.is_empty() => {
                out.insert(role.clone(), actor.model.clone());
            }
            _ => {}
        }
    }
    out
}

fn load_usage_lines(
    dir: &Path,
    events: &[Event],
    since_ms: Option<u64>,
) -> Option<Vec<backlot_model::metrics::RoleUsageLine>> {
    let roles = dir.join("roles");
    let entries = match fs::read_dir(&roles) {
        Ok(rd) => rd,
        Err(e) if e.kind() == ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    let fallback_models = role_fallback_models(events);
    let mut out = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let role = entry.file_name().to_string_lossy().into_owned();
        let mut records = crate::usage_readers::stream_usage_file(
            &crate::usage_readers::usage_path(dir, &role),
            since_ms,
        )?;
        let mut seen: BTreeSet<(u64, String)> = records
            .iter()
            .map(|r| (r.ts_ms, r.session.clone()))
            .collect();
        let fallback_model = fallback_models.get(&role).map_or("", String::as_str);
        for rec in crate::usage_pi::read_role_pi_records(dir, &role, since_ms, fallback_model)
            .into_iter()
            .chain(crate::usage_pi::read_role_omp_records(
                dir,
                &role,
                since_ms,
                fallback_model,
            ))
        {
            if seen.insert((rec.ts_ms, rec.session.clone())) {
                records.push(rec);
            }
        }
        out.extend(
            records
                .into_iter()
                .map(|r| backlot_model::metrics::RoleUsageLine {
                    role: role.clone(),
                    ts_ms: r.ts_ms,
                    session: r.session,
                    model: r.model,
                    input_tokens: r.input_tokens,
                    output_tokens: r.output_tokens,
                    cache_read_tokens: r.cache_read_tokens,
                    cache_write_tokens: r.cache_write_tokens,
                    llm_calls: r.llm_calls,
                }),
        );
    }
    Some(out)
}

/// Stream per-role usage counts for hub studios. Machine studios keep role
/// files on the worker, so their usage is unavailable (`None`) rather than zero.
fn load_studio_usage(
    base: &Path,
    name: &str,
    events: &[backlot_model::event::Event],
    since_ms: Option<u64>,
) -> Result<Option<Vec<backlot_model::metrics::RoleUsageLine>>, Fail> {
    if is_remote_studio(events) {
        return Ok(None);
    }
    let dir = store::studio_dir(base, name);
    load_usage_lines(&dir, events, since_ms)
        .map(Some)
        .ok_or_else(|| Fail::refused(format!("read {}", dir.join("roles").display())))
}

/// Execute `backlot metrics [--studio <id> | --all] [--since <dur>] [--json]`.
pub(crate) fn metrics(
    common: &Common,
    env: &Env,
    base: &Path,
    json: bool,
    all: bool,
    since: Option<&str>,
) -> Result<String, Fail> {
    let (names, resolved, scope_all) = resolve_target_studios(common, env, base, all)?;
    let now_ms = crate::live::now_ms();
    let since_ms = match since {
        Some(raw) => {
            let dur = parse_duration_ms(raw)
                .map_err(|m| Fail::usage(format!("{m}\n{}", crate::args::U_METRICS)))?;
            Some(now_ms.saturating_sub(dur))
        }
        None => None,
    };

    let mut studios = Vec::with_capacity(names.len());
    let mut superseded_seqs = BTreeMap::new();
    let mut signal_samples = BTreeMap::new();
    for name in &names {
        let events = load_studio_events(&resolved, name)?;
        let signals = match load_studio_signals(&resolved, name, &events, since_ms)? {
            Some(data) => {
                signal_samples.insert(name.clone(), data.samples);
                Some(data.counts)
            }
            None => None,
        };
        let sdir = store::studio_dir(&resolved, name);
        superseded_seqs.insert(name.clone(), load_superseded_seqs(&sdir, &events));
        let usage = load_studio_usage(&resolved, name, &events, None)?;
        studios.push(StudioEventsInput {
            studio: name.clone(),
            events,
            signals,
            usage,
        });
    }
    let hollywood_events = load_hollywood_events(&resolved)?;
    let hollywood_signals = if scope_all {
        let hw_signals_path = crate::signals::signals_path(
            &store::hollywood_dir(&resolved),
            backlot_model::hollywood::HOLLYWOOD,
        );
        Some(
            stream_signals_file(&hw_signals_path, since_ms, false)?
                .map(|s| s.counts)
                .unwrap_or_default(),
        )
    } else {
        None
    };

    let report = compute_metrics_with_signals(
        &MetricsInput {
            studios,
            hollywood_events,
            hollywood_include_unscoped: scope_all,
            hollywood_signals,
            prices: crate::config_prices::prices(env)?,
            since_ms,
            now_ms,
        },
        &superseded_seqs,
        &signal_samples,
    );

    if json {
        serde_json::to_string_pretty(&report).map_err(|e| Fail::refused(e.to_string()))
    } else {
        Ok(render_metrics_table(&report, since))
    }
}

/// Execute `backlot digest [--studio <id> | --all] [--since <dur>] [--format md|json]`.
pub(crate) fn digest(
    common: &Common,
    env: &Env,
    base: &Path,
    all: bool,
    since: Option<&str>,
    format: DigestFormat,
) -> Result<String, Fail> {
    let (names, resolved, _) = resolve_target_studios(common, env, base, all)?;
    let now_ms = crate::live::now_ms();
    let dur_ms = match since {
        Some(raw) => parse_duration_ms(raw)
            .map_err(|m| Fail::usage(format!("{m}\n{}", crate::args::U_DIGEST)))?,
        None => DEFAULT_DIGEST_SINCE_MS,
    };
    let since_ms = now_ms.saturating_sub(dur_ms);

    let mut studios = Vec::with_capacity(names.len());
    for name in &names {
        let events = load_studio_events(&resolved, name)?;
        let sdir = store::studio_dir(&resolved, name);
        let acceptance_texts = load_acceptance_texts(&sdir, &events);
        studios.push(StudioDigestInput {
            studio: name.clone(),
            events,
            acceptance_texts,
        });
    }
    let hollywood_events = load_hollywood_events(&resolved)?;

    let report = compute_digest(&DigestInput {
        studios,
        hollywood_events,
        since_ms,
        now_ms,
    });

    match format {
        DigestFormat::Json => {
            serde_json::to_string_pretty(&report).map_err(|e| Fail::refused(e.to_string()))
        }
        DigestFormat::Md => Ok(render_digest_md(&report, since.unwrap_or("24h"))),
    }
}
