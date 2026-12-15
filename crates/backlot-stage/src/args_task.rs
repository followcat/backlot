//! Parsers for the task-side commands: `task new`, `cast`, `deliver`,
//! `block`, `review`, `correct`, plus the `--json`-only flag pair.

use std::collections::BTreeMap;
use std::path::PathBuf;

use backlot_model::correct::parse_verdict;
use backlot_model::event::{ApprovalDecision, Priority, TaskStateChange};

use crate::args::*;
use crate::cli::Fail;

pub(crate) fn task_new(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut title = None;
    let mut task_kind = None;
    let mut acceptance = None;
    let mut deps = Vec::new();
    let mut supervised = false;
    let mut protect_paths = Vec::new();
    let mut evidence_policy = backlot_model::event::EvidencePolicy::None;
    let mut preflight_check = None;
    let mut required_artifacts = Vec::new();
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_TASK)));
        }
        if common_flag(it, common, &arg, U_TASK)? {
            continue;
        }
        match arg.as_str() {
            "--title" => title = Some(it.value("--title", U_TASK)?),
            _ if eq(&arg, "--title").is_some() => title = eq(&arg, "--title").map(String::from),
            "--kind" => task_kind = Some(it.value("--kind", U_TASK)?),
            _ if eq(&arg, "--kind").is_some() => task_kind = eq(&arg, "--kind").map(String::from),
            "--acceptance-file" => {
                acceptance = Some(PathBuf::from(it.value("--acceptance-file", U_TASK)?))
            }
            _ if eq(&arg, "--acceptance-file").is_some() => {
                acceptance = eq(&arg, "--acceptance-file").map(PathBuf::from)
            }
            "--depends-on" => deps.push(it.value("--depends-on", U_TASK)?),
            _ if eq(&arg, "--depends-on").is_some() => {
                deps.push(eq(&arg, "--depends-on").unwrap().to_string())
            }
            "--supervised" => supervised = true,
            "--protect-path" => protect_paths.push(it.value("--protect-path", U_TASK)?),
            _ if eq(&arg, "--protect-path").is_some() => {
                protect_paths.push(eq(&arg, "--protect-path").unwrap().to_string())
            }
            "--evidence-policy" => {
                let raw = it.value("--evidence-policy", U_TASK)?;
                evidence_policy = raw.parse().map_err(|_| {
                    usage(
                        format!("bad --evidence-policy '{raw}', want none|vcs|artifact"),
                        U_TASK,
                    )
                })?;
            }
            _ if eq(&arg, "--evidence-policy").is_some() => {
                let raw = eq(&arg, "--evidence-policy").unwrap();
                evidence_policy = raw.parse().map_err(|_| {
                    usage(
                        format!("bad --evidence-policy '{raw}', want none|vcs|artifact"),
                        U_TASK,
                    )
                })?;
            }
            "--preflight" => preflight_check = Some(it.value("--preflight", U_TASK)?),
            _ if eq(&arg, "--preflight").is_some() => {
                preflight_check = eq(&arg, "--preflight").map(String::from)
            }
            "--require-artifact" => {
                required_artifacts.push(it.value("--require-artifact", U_TASK)?)
            }
            _ if eq(&arg, "--require-artifact").is_some() => {
                required_artifacts.push(eq(&arg, "--require-artifact").unwrap().to_string())
            }
            "--readonly" => {
                return Err(usage(
                    "--readonly is set when casting: backlot cast … --readonly (task new --kind audit makes the audit task)",
                    U_TASK,
                ));
            }
            _ if eq(&arg, "--readonly").is_some() => {
                return Err(usage(
                    "--readonly is set when casting: backlot cast … --readonly (task new --kind audit makes the audit task)",
                    U_TASK,
                ));
            }
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_TASK)),
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::TaskNew {
            title: title.ok_or_else(|| usage("missing --title", U_TASK))?,
            task_kind: task_kind.ok_or_else(|| usage("missing --kind", U_TASK))?,
            acceptance_file: acceptance
                .ok_or_else(|| usage("missing --acceptance-file", U_TASK))?,
            depends_on: deps,
            supervised,
            protect_paths,
            evidence_policy,
            preflight_check,
            required_artifacts,
        },
    ))
}

/// `task supervise --task <id>`: flag a task for post-accept supervision.
pub(crate) fn task_supervise(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_TASK)));
        }
        if common_flag(it, common, &arg, U_TASK)? {
            continue;
        }
        return Err(usage(format!("unexpected argument '{arg}'"), U_TASK));
    }
    Ok((std::mem::take(common), Cmd::TaskSupervise))
}

/// `task pause|resume|abandon|takeover`: one `--reason` on top of the
/// common `--task`.
pub(crate) fn task_state(
    common: &mut Common,
    it: &mut It,
    change: TaskStateChange,
) -> Result<(Common, Cmd), Fail> {
    let mut reason = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_TASK)));
        }
        if common_flag(it, common, &arg, U_TASK)? {
            continue;
        }
        match arg.as_str() {
            "--reason" => reason = Some(it.value("--reason", U_TASK)?),
            _ if eq(&arg, "--reason").is_some() => reason = eq(&arg, "--reason").map(String::from),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_TASK)),
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::TaskState {
            change,
            reason: reason.ok_or_else(|| usage("missing --reason", U_TASK))?,
        },
    ))
}

/// `low|normal|high` for `--priority` and `--level`.
pub(crate) fn parse_level(v: &str, u: &'static str) -> Result<Priority, Fail> {
    v.parse::<Priority>()
        .map_err(|_| usage(format!("bad level '{v}', want low|normal|high"), u))
}

pub(crate) fn cast(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut actor = None;
    let mut reason = None;
    let mut priority = None;
    let mut readonly = false;
    let mut suggest = false;
    let mut json = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_CAST)));
        }
        if common_flag(it, common, &arg, U_CAST)? {
            continue;
        }
        match arg.as_str() {
            "--actor" => actor = Some(it.value("--actor", U_CAST)?),
            _ if eq(&arg, "--actor").is_some() => actor = eq(&arg, "--actor").map(String::from),
            "--reason" => reason = Some(it.value("--reason", U_CAST)?),
            _ if eq(&arg, "--reason").is_some() => reason = eq(&arg, "--reason").map(String::from),
            "--priority" => priority = Some(parse_level(&it.value("--priority", U_CAST)?, U_CAST)?),
            _ if eq(&arg, "--priority").is_some() => {
                priority = Some(parse_level(eq(&arg, "--priority").unwrap(), U_CAST)?)
            }
            "--readonly" => readonly = true,
            "--suggest" => suggest = true,
            "--json" => json = true,
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_CAST)),
        }
    }
    if suggest {
        // The suggestion view is task-level and read-only: no actor,
        // no reason or priority to record.
        if actor.is_some() {
            return Err(usage("--suggest and --actor do not mix", U_CAST));
        }
        if reason.is_some() || priority.is_some() || readonly {
            return Err(usage(
                "--suggest takes no --reason, --priority, or --readonly",
                U_CAST,
            ));
        }
        return Ok((std::mem::take(common), Cmd::CastSuggest { json }));
    }
    if json {
        return Err(usage("--json goes with --suggest", U_CAST));
    }
    Ok((
        std::mem::take(common),
        Cmd::Cast {
            actor: actor.ok_or_else(|| usage("missing --actor", U_CAST))?,
            reason: reason.unwrap_or_default(),
            priority,
            readonly,
        },
    ))
}

/// `records`: `--json`, `--all` and `--kind <task_kind>` on top of
/// the common flags. `--all` and `--studio` do not mix — the flag
/// means every studio, the common flag one.
pub(crate) fn records(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut json = false;
    let mut all = false;
    let mut kind = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_RECORDS)));
        }
        if common_flag(it, common, &arg, U_RECORDS)? {
            continue;
        }
        match arg.as_str() {
            "--json" => json = true,
            "--all" => all = true,
            "--kind" => kind = Some(it.value("--kind", U_RECORDS)?),
            _ if eq(&arg, "--kind").is_some() => kind = eq(&arg, "--kind").map(String::from),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_RECORDS)),
        }
    }
    if all && common.studio.is_some() {
        return Err(usage("--all and --studio do not mix", U_RECORDS));
    }
    Ok((std::mem::take(common), Cmd::Records { json, all, kind }))
}

/// `metrics [--studio <id> | --all] [--since <dur>] [--json]`.
pub(crate) fn metrics(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut json = false;
    let mut all = false;
    let mut since = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_METRICS)));
        }
        if common_flag(it, common, &arg, U_METRICS)? {
            continue;
        }
        match arg.as_str() {
            "--json" => json = true,
            "--all" => all = true,
            "--since" => since = Some(it.value("--since", U_METRICS)?),
            _ if eq(&arg, "--since").is_some() => since = eq(&arg, "--since").map(String::from),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_METRICS)),
        }
    }
    if all && common.studio.is_some() {
        return Err(usage("--all and --studio do not mix", U_METRICS));
    }
    if let Some(ref raw) = since {
        crate::metrics_cli::parse_duration_ms(raw).map_err(|msg| usage(msg, U_METRICS))?;
    }
    Ok((std::mem::take(common), Cmd::Metrics { json, all, since }))
}

/// `digest [--studio <id> | --all] [--since <dur>] [--format md|json]`.
pub(crate) fn digest(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut all = false;
    let mut since = None;
    let mut format = crate::args::DigestFormat::Md;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_DIGEST)));
        }
        if common_flag(it, common, &arg, U_DIGEST)? {
            continue;
        }
        if arg == "--since" {
            since = Some(it.value("--since", U_DIGEST)?);
            continue;
        }
        if let Some(v) = eq(&arg, "--since") {
            since = Some(v.to_string());
            continue;
        }
        let val = if arg == "--format" {
            Some(it.value("--format", U_DIGEST)?)
        } else {
            eq(&arg, "--format").map(str::to_string)
        };
        if let Some(f) = val {
            format = match f.as_str() {
                "md" => crate::args::DigestFormat::Md,
                "json" => crate::args::DigestFormat::Json,
                other => {
                    return Err(usage(
                        format!("unknown format '{other}' (expected md|json)"),
                        U_DIGEST,
                    ));
                }
            };
            continue;
        }
        match arg.as_str() {
            "--all" => all = true,
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_DIGEST)),
        }
    }
    if all && common.studio.is_some() {
        return Err(usage("--all and --studio do not mix", U_DIGEST));
    }
    if let Some(ref raw) = since {
        crate::metrics_cli::parse_duration_ms(raw).map_err(|msg| usage(msg, U_DIGEST))?;
    }
    Ok((std::mem::take(common), Cmd::Digest { all, since, format }))
}

/// `scorecard [--studio <id>] [--json]`.
pub(crate) fn scorecard(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut json = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_SCORECARD)));
        }
        if common_flag(it, common, &arg, U_SCORECARD)? {
            continue;
        }
        match arg.as_str() {
            "--json" => json = true,
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_SCORECARD)),
        }
    }
    Ok((std::mem::take(common), Cmd::Scorecard { json }))
}

/// `reopen`/`close --person <role key>`: common flags plus the key.
pub(crate) fn person(
    common: &mut Common,
    it: &mut It,
    u: &'static str,
    make: impl FnOnce(String) -> Cmd,
) -> Result<(Common, Cmd), Fail> {
    let mut person = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(u)));
        }
        if common_flag(it, common, &arg, u)? {
            continue;
        }
        match arg.as_str() {
            "--person" => person = Some(it.value("--person", u)?),
            _ if eq(&arg, "--person").is_some() => person = eq(&arg, "--person").map(String::from),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), u)),
        }
    }
    Ok((
        std::mem::take(common),
        make(person.ok_or_else(|| usage("missing --person", u))?),
    ))
}

/// `restart --person <role key> [--fresh] [--reason <r>]` (L2).
pub(crate) fn restart(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut person = None;
    let mut fresh = false;
    let mut reason = String::new();
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_RESTART)));
        }
        if common_flag(it, common, &arg, U_RESTART)? {
            continue;
        }
        match arg.as_str() {
            "--person" => person = Some(it.value("--person", U_RESTART)?),
            _ if eq(&arg, "--person").is_some() => person = eq(&arg, "--person").map(String::from),
            "--fresh" => fresh = true,
            "--reason" => reason = it.value("--reason", U_RESTART)?,
            _ if eq(&arg, "--reason").is_some() => {
                reason = eq(&arg, "--reason").map(String::from).unwrap_or_default()
            }
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_RESTART)),
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::Restart {
            person: person.ok_or_else(|| usage("missing --person", U_RESTART))?,
            fresh,
            reason,
        },
    ))
}

/// `recast --person <role> --runner <r> --model <m> [--effort <e>]
/// [--permission-profile standard|worktree] [--reason <r>]` — the
/// user's recast of a fixed role.
pub(crate) fn recast(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut person = None;
    let mut runner = None;
    let mut model = None;
    let mut effort = None;
    let mut permission_profile = None;
    let mut reason = String::new();
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_RECAST)));
        }
        if common_flag(it, common, &arg, U_RECAST)? {
            continue;
        }
        match arg.as_str() {
            "--person" => person = Some(it.value("--person", U_RECAST)?),
            _ if eq(&arg, "--person").is_some() => person = eq(&arg, "--person").map(String::from),
            "--runner" => runner = Some(it.value("--runner", U_RECAST)?),
            _ if eq(&arg, "--runner").is_some() => runner = eq(&arg, "--runner").map(String::from),
            "--model" => model = Some(it.value("--model", U_RECAST)?),
            _ if eq(&arg, "--model").is_some() => model = eq(&arg, "--model").map(String::from),
            "--effort" => effort = Some(it.value("--effort", U_RECAST)?),
            _ if eq(&arg, "--effort").is_some() => effort = eq(&arg, "--effort").map(String::from),
            "--permission-profile" => {
                permission_profile = Some(it.value("--permission-profile", U_RECAST)?)
            }
            _ if eq(&arg, "--permission-profile").is_some() => {
                permission_profile = eq(&arg, "--permission-profile").map(String::from)
            }
            "--reason" => reason = it.value("--reason", U_RECAST)?,
            _ if eq(&arg, "--reason").is_some() => {
                reason = eq(&arg, "--reason").unwrap_or_default().to_string()
            }
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_RECAST)),
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::Recast {
            person: person.ok_or_else(|| usage("missing --person", U_RECAST))?,
            runner: runner.ok_or_else(|| usage("missing --runner", U_RECAST))?,
            model: model.ok_or_else(|| usage("missing --model", U_RECAST))?,
            effort,
            permission_profile,
            reason,
        },
    ))
}

/// `priority --level`: the task is the common `--task`.
pub(crate) fn priority(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut level = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_PRIORITY)));
        }
        if common_flag(it, common, &arg, U_PRIORITY)? {
            continue;
        }
        match arg.as_str() {
            "--level" => level = Some(parse_level(&it.value("--level", U_PRIORITY)?, U_PRIORITY)?),
            _ if eq(&arg, "--level").is_some() => {
                level = Some(parse_level(eq(&arg, "--level").unwrap(), U_PRIORITY)?)
            }
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_PRIORITY)),
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::Priority {
            level: level.ok_or_else(|| usage("missing --level", U_PRIORITY))?,
        },
    ))
}

/// `--tokens-in|--tokens-out|--cache-read-tokens <u64>` and
/// `--cost-usd <decimal>` — the runner's own usage figures on
/// `deliver` (P4a). Every one is optional; absent flags record
/// no `usage` key at all.
fn usage_flag(it: &mut It, arg: &str, name: &str, slot: &mut Option<u64>) -> Result<bool, Fail> {
    let v = if arg == name {
        it.value(name, U_DELIVER)?
    } else if let Some(v) = eq(arg, name) {
        v.to_string()
    } else {
        return Ok(false);
    };
    let bad = || usage(format!("bad {name} '{v}'"), U_DELIVER);
    if name == "--cost-usd" {
        *slot = Some(parse_usd(&v).map_err(|_| bad())?);
    } else {
        *slot = Some(v.parse::<u64>().map_err(|_| bad())?);
    }
    Ok(true)
}

/// A `--cost-usd` decimal → integer micro-dollars. Up to six
/// fraction digits, no sign, no exponent — float parsing stays
/// out so `Eq` on the event is exact.
fn parse_usd(v: &str) -> Result<u64, ()> {
    let (whole, frac) = match v.split_once('.') {
        Some((w, f)) => (w, f),
        None => (v, ""),
    };
    if whole.is_empty()
        || !whole.chars().all(|c| c.is_ascii_digit())
        || frac.len() > 6
        || !frac.chars().all(|c| c.is_ascii_digit())
    {
        return Err(());
    }
    let micros = whole
        .parse::<u64>()
        .ok()
        .and_then(|w| w.checked_mul(1_000_000))
        .ok_or(())?;
    let frac_micros = if frac.is_empty() {
        0
    } else {
        frac.parse::<u64>()
            .map_err(|_| ())?
            .checked_mul(10u64.pow(6 - frac.len() as u32))
            .ok_or(())?
    };
    micros.checked_add(frac_micros).ok_or(())
}

pub(crate) fn deliver(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut commits = None;
    let mut report = None;
    let mut checks = Vec::new();
    let mut use_report = backlot_model::event::Usage::default();
    let mut evidence = Vec::new();
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_DELIVER)));
        }
        if common_flag(it, common, &arg, U_DELIVER)? {
            continue;
        }
        match arg.as_str() {
            "--commits" => commits = Some(it.value("--commits", U_DELIVER)?),
            _ if eq(&arg, "--commits").is_some() => {
                commits = eq(&arg, "--commits").map(String::from)
            }
            "--report" => report = Some(PathBuf::from(it.value("--report", U_DELIVER)?)),
            _ if eq(&arg, "--report").is_some() => report = eq(&arg, "--report").map(PathBuf::from),
            "--check" => checks.push(parse_check(&it.value("--check", U_DELIVER)?, U_DELIVER)?),
            _ if eq(&arg, "--check").is_some() => {
                checks.push(parse_check(eq(&arg, "--check").unwrap(), U_DELIVER)?)
            }
            "--evidence" => evidence.push(PathBuf::from(it.value("--evidence", U_DELIVER)?)),
            _ if eq(&arg, "--evidence").is_some() => {
                evidence.push(PathBuf::from(eq(&arg, "--evidence").unwrap()))
            }
            _ if usage_flag(it, &arg, "--tokens-in", &mut use_report.input_tokens)? => {}
            _ if usage_flag(it, &arg, "--tokens-out", &mut use_report.output_tokens)? => {}
            _ if usage_flag(
                it,
                &arg,
                "--cache-read-tokens",
                &mut use_report.cache_read_tokens,
            )? => {}
            _ if usage_flag(it, &arg, "--cost-usd", &mut use_report.cost_micros_usd)? => {}
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_DELIVER)),
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::Deliver {
            commits,
            report: report.ok_or_else(|| usage("missing --report", U_DELIVER))?,
            checks,
            usage: (!use_report.is_empty()).then_some(use_report),
            evidence,
        },
    ))
}

/// `approve`: the permission-prompt decision (D9) for `--person` —
/// recording it is refused without an open `permission prompt`
/// attention on that role, the check is the model's.
pub(crate) fn approve(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut person = None;
    let mut decision = None;
    let mut scope = crate::args::ApprovalScope::Once;
    let mut scope_explicit = false;
    let mut max_uses: Option<u32> = None;
    let mut retry_after_fix = false;
    let mut evidence_run = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_APPROVE)));
        }
        if common_flag(it, common, &arg, U_APPROVE)? {
            continue;
        }
        match arg.as_str() {
            "--person" => person = Some(it.value("--person", U_APPROVE)?),
            _ if eq(&arg, "--person").is_some() => person = eq(&arg, "--person").map(String::from),
            "--decision" => {
                let v = it.value("--decision", U_APPROVE)?;
                decision = Some(parse_decision(&v).ok_or_else(|| {
                    usage(format!("bad --decision '{v}', want allow|deny"), U_APPROVE)
                })?)
            }
            _ if eq(&arg, "--decision").is_some() => {
                let v = eq(&arg, "--decision").unwrap_or_default();
                decision = Some(parse_decision(v).ok_or_else(|| {
                    usage(format!("bad --decision '{v}', want allow|deny"), U_APPROVE)
                })?)
            }
            "--scope" => {
                let v = it.value("--scope", U_APPROVE)?;
                scope = crate::args::ApprovalScope::parse(&v).ok_or_else(|| {
                    usage(
                        format!("bad --scope '{v}', want once|role|studio"),
                        U_APPROVE,
                    )
                })?;
                scope_explicit = true;
            }
            _ if eq(&arg, "--scope").is_some() => {
                let v = eq(&arg, "--scope").unwrap_or_default();
                scope = crate::args::ApprovalScope::parse(v).ok_or_else(|| {
                    usage(
                        format!("bad --scope '{v}', want once|role|studio"),
                        U_APPROVE,
                    )
                })?;
                scope_explicit = true;
            }
            "--uses" => {
                let v = it.value("--uses", U_APPROVE)?;
                let n = v.parse::<u32>().ok().filter(|&n| n >= 1).ok_or_else(|| {
                    usage(format!("bad --uses '{v}', want integer >= 1"), U_APPROVE)
                })?;
                max_uses = Some(n);
            }
            _ if eq(&arg, "--uses").is_some() => {
                let v = eq(&arg, "--uses").unwrap_or_default();
                let n = v.parse::<u32>().ok().filter(|&n| n >= 1).ok_or_else(|| {
                    usage(format!("bad --uses '{v}', want integer >= 1"), U_APPROVE)
                })?;
                max_uses = Some(n);
            }
            "--retry-after-fix" => retry_after_fix = true,
            "--evidence" => evidence_run = true,
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_APPROVE)),
        }
    }
    let has_constraints = max_uses.is_some() || retry_after_fix || evidence_run;
    if retry_after_fix && max_uses != Some(2) {
        return Err(usage("--retry-after-fix requires --uses 2", U_APPROVE));
    }
    if has_constraints {
        if scope_explicit && scope == crate::args::ApprovalScope::Once {
            return Err(usage(
                "--uses/--retry-after-fix/--evidence cannot combine with --scope once",
                U_APPROVE,
            ));
        }
        if !scope_explicit {
            scope = crate::args::ApprovalScope::Role;
        }
        if retry_after_fix && scope != crate::args::ApprovalScope::Role {
            return Err(usage("--retry-after-fix requires --scope role", U_APPROVE));
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::Approve {
            person: person.ok_or_else(|| usage("missing --person", U_APPROVE))?,
            decision: decision.ok_or_else(|| usage("missing --decision", U_APPROVE))?,
            scope,
            max_uses,
            retry_after_fix,
            evidence_run,
        },
    ))
}

fn parse_decision(v: &str) -> Option<ApprovalDecision> {
    match v {
        "allow" => Some(ApprovalDecision::Allow),
        "deny" => Some(ApprovalDecision::Deny),
        _ => None,
    }
}

/// `backlot attention clear <seq>`: one positional, the attention's
/// ledger seq. Common flags still apply.
pub(crate) fn attention_clear(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut target = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_ATTENTION)));
        }
        if common_flag(it, common, &arg, U_ATTENTION)? {
            continue;
        }
        if target.is_none()
            && let Ok(seq) = arg.parse::<u64>()
        {
            target = Some(seq);
            continue;
        }
        return Err(usage(format!("unexpected argument '{arg}'"), U_ATTENTION));
    }
    Ok((
        std::mem::take(common),
        Cmd::AttentionClear {
            target: target.ok_or_else(|| usage("missing <seq>", U_ATTENTION))?,
        },
    ))
}

pub(crate) fn block(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut reason = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_BLOCK)));
        }
        if common_flag(it, common, &arg, U_BLOCK)? {
            continue;
        }
        match arg.as_str() {
            "--reason" => reason = Some(it.value("--reason", U_BLOCK)?),
            _ if eq(&arg, "--reason").is_some() => reason = eq(&arg, "--reason").map(String::from),
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_BLOCK)),
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::Block {
            reason: reason.ok_or_else(|| usage("missing --reason", U_BLOCK))?,
        },
    ))
}

pub(crate) fn review(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut delivery = None;
    let mut verdict = None;
    let mut conclusion = None;
    let mut findings = None;
    let mut upstream = None;
    let mut follow_ups = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_REVIEW)));
        }
        if common_flag(it, common, &arg, U_REVIEW)? {
            continue;
        }
        match arg.as_str() {
            "--delivery" => {
                let v = it.value("--delivery", U_REVIEW)?;
                delivery = Some(
                    v.parse::<u32>()
                        .map_err(|_| usage(format!("bad --delivery '{v}'"), U_REVIEW))?,
                )
            }
            _ if eq(&arg, "--delivery").is_some() => {
                let v = eq(&arg, "--delivery").unwrap();
                delivery = Some(
                    v.parse::<u32>()
                        .map_err(|_| usage(format!("bad --delivery '{v}'"), U_REVIEW))?,
                )
            }
            "--verdict" => {
                let v = it.value("--verdict", U_REVIEW)?;
                verdict = Some(
                    parse_verdict(&v)
                        .ok_or_else(|| usage(format!("bad --verdict '{v}'"), U_REVIEW))?,
                )
            }
            _ if eq(&arg, "--verdict").is_some() => {
                let v = eq(&arg, "--verdict").unwrap();
                verdict = Some(
                    parse_verdict(v)
                        .ok_or_else(|| usage(format!("bad --verdict '{v}'"), U_REVIEW))?,
                )
            }
            "--conclusion" => conclusion = Some(it.value("--conclusion", U_REVIEW)?),
            _ if eq(&arg, "--conclusion").is_some() => {
                conclusion = eq(&arg, "--conclusion").map(String::from)
            }
            "--findings" => findings = Some(PathBuf::from(it.value("--findings", U_REVIEW)?)),
            _ if eq(&arg, "--findings").is_some() => {
                findings = eq(&arg, "--findings").map(PathBuf::from)
            }
            "--upstream-changes" => {
                upstream = Some(PathBuf::from(it.value("--upstream-changes", U_REVIEW)?))
            }
            _ if eq(&arg, "--upstream-changes").is_some() => {
                upstream = eq(&arg, "--upstream-changes").map(PathBuf::from)
            }
            "--follow-ups" => follow_ups = Some(PathBuf::from(it.value("--follow-ups", U_REVIEW)?)),
            _ if eq(&arg, "--follow-ups").is_some() => {
                follow_ups = eq(&arg, "--follow-ups").map(PathBuf::from)
            }
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_REVIEW)),
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::Review {
            delivery: delivery.ok_or_else(|| usage("missing --delivery", U_REVIEW))?,
            verdict: verdict.ok_or_else(|| usage("missing --verdict", U_REVIEW))?,
            conclusion: conclusion.ok_or_else(|| usage("missing --conclusion", U_REVIEW))?,
            findings,
            upstream_changes: upstream,
            follow_ups,
        },
    ))
}

/// `--delivery <n>` flag shared by `review` and `finding`.
fn parse_delivery(it: &mut It, u: &'static str, arg: &str) -> Result<Option<u32>, Fail> {
    let v = if arg == "--delivery" {
        Some(it.value("--delivery", u)?)
    } else {
        eq(arg, "--delivery").map(String::from)
    };
    v.map(|v| {
        v.parse::<u32>()
            .map_err(|_| usage(format!("bad --delivery '{v}'"), u))
    })
    .transpose()
}

pub(crate) fn finding(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut delivery = None;
    let mut findings = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_FINDING)));
        }
        if common_flag(it, common, &arg, U_FINDING)? {
            continue;
        }
        match arg.as_str() {
            "--delivery" => delivery = parse_delivery(it, U_FINDING, &arg)?,
            _ if eq(&arg, "--delivery").is_some() => {
                delivery = parse_delivery(it, U_FINDING, &arg)?
            }
            "--findings" => findings = Some(PathBuf::from(it.value("--findings", U_FINDING)?)),
            _ if eq(&arg, "--findings").is_some() => {
                findings = eq(&arg, "--findings").map(PathBuf::from)
            }
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_FINDING)),
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::Finding {
            delivery: delivery.ok_or_else(|| usage("missing --delivery", U_FINDING))?,
            findings: findings.ok_or_else(|| usage("missing --findings", U_FINDING))?,
        },
    ))
}

pub(crate) fn correct(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut event = None;
    let mut reason = None;
    let mut set = BTreeMap::new();
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_CORRECT)));
        }
        if common_flag(it, common, &arg, U_CORRECT)? {
            continue;
        }
        match arg.as_str() {
            "--event" => {
                let v = it.value("--event", U_CORRECT)?;
                event = Some(
                    v.parse::<u64>()
                        .map_err(|_| usage(format!("bad --event '{v}'"), U_CORRECT))?,
                )
            }
            _ if eq(&arg, "--event").is_some() => {
                let v = eq(&arg, "--event").unwrap();
                event = Some(
                    v.parse::<u64>()
                        .map_err(|_| usage(format!("bad --event '{v}'"), U_CORRECT))?,
                )
            }
            "--reason" => reason = Some(it.value("--reason", U_CORRECT)?),
            _ if eq(&arg, "--reason").is_some() => reason = eq(&arg, "--reason").map(String::from),
            "--set" => {
                let (k, v) = parse_set(&it.value("--set", U_CORRECT)?, U_CORRECT)?;
                set.insert(k, v);
            }
            _ if eq(&arg, "--set").is_some() => {
                let (k, v) = parse_set(eq(&arg, "--set").unwrap(), U_CORRECT)?;
                set.insert(k, v);
            }
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_CORRECT)),
        }
    }
    if set.is_empty() {
        return Err(usage("missing --set", U_CORRECT));
    }
    Ok((
        std::mem::take(common),
        Cmd::Correct {
            event: event.ok_or_else(|| usage("missing --event", U_CORRECT))?,
            reason: reason.unwrap_or_default(),
            set,
        },
    ))
}

/// `status` / `records`: `--json` and `--all` on top of the common
/// flags, plus `--full` for `status`. `--all` and `--studio` do not
/// mix — the flag means every studio, the common flag one.
pub(crate) fn flags_only(
    common: &mut Common,
    it: &mut It,
    u: &'static str,
    make: impl FnOnce(bool, bool, bool) -> Cmd,
) -> Result<(Common, Cmd), Fail> {
    let mut json = false;
    let mut all = false;
    let mut full = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(u)));
        }
        if common_flag(it, common, &arg, u)? {
            continue;
        }
        match arg.as_str() {
            "--json" => json = true,
            "--all" => all = true,
            "--full" => full = true,
            _ => return Err(usage(format!("unexpected argument '{arg}'"), u)),
        }
    }
    if all && common.studio.is_some() {
        return Err(usage("--all and --studio do not mix", u));
    }
    Ok((std::mem::take(common), make(json, all, full)))
}

/// `permit list [--role <role>] [--json]` — read-only, but person-only:
/// grants are the person's security policy, not a role's to inspect.
pub(crate) fn permit_list(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut role = None;
    let mut json = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((
                std::mem::take(common),
                Cmd::Help(crate::args_usage::U_PERMIT),
            ));
        }
        if common_flag(it, common, &arg, crate::args_usage::U_PERMIT)? {
            continue;
        }
        match arg.as_str() {
            "--json" => json = true,
            "--role" => role = Some(it.value("--role", crate::args_usage::U_PERMIT)?),
            _ if eq(&arg, "--role").is_some() => role = eq(&arg, "--role").map(String::from),
            _ => {
                return Err(usage(
                    format!("unexpected argument '{arg}'"),
                    crate::args_usage::U_PERMIT,
                ));
            }
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::Permit(crate::args::PermitCmd::List { role, json }),
    ))
}

/// `permit grant --person <role> (--path <abs-path> | --shell <cmd> [--uses <n>] [--retry-after-fix] [--evidence]) --reason <r>`.
pub(crate) fn permit_grant(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut person = None;
    let mut path = None;
    let mut shell = None;
    let mut reason = None;
    let mut max_uses: Option<u32> = None;
    let mut retry_after_fix = false;
    let mut evidence_run = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((
                std::mem::take(common),
                Cmd::Help(crate::args_usage::U_PERMIT),
            ));
        }
        if common_flag(it, common, &arg, crate::args_usage::U_PERMIT)? {
            continue;
        }
        match arg.as_str() {
            "--person" => person = Some(it.value("--person", crate::args_usage::U_PERMIT)?),
            "--path" => path = Some(it.value("--path", crate::args_usage::U_PERMIT)?),
            "--shell" => shell = Some(it.value("--shell", crate::args_usage::U_PERMIT)?),
            "--reason" => reason = Some(it.value("--reason", crate::args_usage::U_PERMIT)?),
            "--uses" => {
                let v = it.value("--uses", crate::args_usage::U_PERMIT)?;
                let n = v.parse::<u32>().ok().filter(|&n| n >= 1).ok_or_else(|| {
                    usage(
                        format!("bad --uses '{v}', want integer >= 1"),
                        crate::args_usage::U_PERMIT,
                    )
                })?;
                max_uses = Some(n);
            }
            "--retry-after-fix" => retry_after_fix = true,
            "--evidence" => evidence_run = true,
            _ if eq(&arg, "--person").is_some() => person = eq(&arg, "--person").map(String::from),
            _ if eq(&arg, "--path").is_some() => path = eq(&arg, "--path").map(String::from),
            _ if eq(&arg, "--shell").is_some() => shell = eq(&arg, "--shell").map(String::from),
            _ if eq(&arg, "--reason").is_some() => reason = eq(&arg, "--reason").map(String::from),
            _ if eq(&arg, "--uses").is_some() => {
                let v = eq(&arg, "--uses").unwrap_or_default();
                let n = v.parse::<u32>().ok().filter(|&n| n >= 1).ok_or_else(|| {
                    usage(
                        format!("bad --uses '{v}', want integer >= 1"),
                        crate::args_usage::U_PERMIT,
                    )
                })?;
                max_uses = Some(n);
            }
            _ => {
                return Err(usage(
                    format!("unexpected argument '{arg}'"),
                    crate::args_usage::U_PERMIT,
                ));
            }
        }
    }
    if path.is_some() && shell.is_some() {
        return Err(usage(
            "pick either --path or --shell, not both",
            crate::args_usage::U_PERMIT,
        ));
    }
    if path.is_none() && shell.is_none() {
        return Err(usage(
            "missing --path or --shell",
            crate::args_usage::U_PERMIT,
        ));
    }
    if shell.is_none() && (max_uses.is_some() || retry_after_fix || evidence_run) {
        return Err(usage(
            "--uses/--retry-after-fix/--evidence apply only with --shell",
            crate::args_usage::U_PERMIT,
        ));
    }
    if retry_after_fix && max_uses != Some(2) {
        return Err(usage(
            "--retry-after-fix requires --uses 2",
            crate::args_usage::U_PERMIT,
        ));
    }
    Ok((
        std::mem::take(common),
        Cmd::Permit(crate::args::PermitCmd::Grant {
            person: person.ok_or_else(|| usage("missing --person", crate::args_usage::U_PERMIT))?,
            path,
            shell,
            reason: reason.ok_or_else(|| usage("missing --reason", crate::args_usage::U_PERMIT))?,
            max_uses,
            retry_after_fix,
            evidence_run,
        }),
    ))
}

/// `permit log --role <role> [--json]` — recent read-only auto-allows,
/// person-only for the same reason as `permit list`.
pub(crate) fn permit_log(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut role = None;
    let mut json = false;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((
                std::mem::take(common),
                Cmd::Help(crate::args_usage::U_PERMIT),
            ));
        }
        if common_flag(it, common, &arg, crate::args_usage::U_PERMIT)? {
            continue;
        }
        match arg.as_str() {
            "--json" => json = true,
            "--role" => role = Some(it.value("--role", crate::args_usage::U_PERMIT)?),
            _ if eq(&arg, "--role").is_some() => role = eq(&arg, "--role").map(String::from),
            _ => {
                return Err(usage(
                    format!("unexpected argument '{arg}'"),
                    crate::args_usage::U_PERMIT,
                ));
            }
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::Permit(crate::args::PermitCmd::Log {
            role: role.ok_or_else(|| usage("missing --role", crate::args_usage::U_PERMIT))?,
            json,
        }),
    ))
}

/// `permit revoke --id <id>` — the person withdraws one active grant.
pub(crate) fn permit_revoke(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut id = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((
                std::mem::take(common),
                Cmd::Help(crate::args_usage::U_PERMIT),
            ));
        }
        if common_flag(it, common, &arg, crate::args_usage::U_PERMIT)? {
            continue;
        }
        match arg.as_str() {
            "--id" => id = Some(it.value("--id", crate::args_usage::U_PERMIT)?),
            _ if eq(&arg, "--id").is_some() => id = eq(&arg, "--id").map(String::from),
            _ if id.is_none() => id = Some(arg),
            _ => {
                return Err(usage(
                    format!("unexpected argument '{arg}'"),
                    crate::args_usage::U_PERMIT,
                ));
            }
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::Permit(crate::args::PermitCmd::Revoke {
            id: id.ok_or_else(|| usage("missing --id", crate::args_usage::U_PERMIT))?,
        }),
    ))
}

/// `verdict [--task <id>] --verdict pass|changes-requested --report <f|-> [--findings <file.json>] [--follow-ups <file.json>]`.
pub(crate) fn verdict(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut verdict = None;
    let mut report = None;
    let mut findings = None;
    let mut follow_ups = None;
    let mut use_report = backlot_model::event::Usage::default();
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_VERDICT)));
        }
        if common_flag(it, common, &arg, U_VERDICT)? {
            continue;
        }
        match arg.as_str() {
            "--verdict" => {
                let v = it.value("--verdict", U_VERDICT)?;
                verdict = Some(
                    backlot_model::supervise::AuditVerdict::parse_cli(&v)
                        .ok_or_else(|| usage(format!("bad --verdict '{v}'"), U_VERDICT))?,
                );
            }
            _ if eq(&arg, "--verdict").is_some() => {
                let v = eq(&arg, "--verdict").unwrap();
                verdict = Some(
                    backlot_model::supervise::AuditVerdict::parse_cli(v)
                        .ok_or_else(|| usage(format!("bad --verdict '{v}'"), U_VERDICT))?,
                );
            }
            "--report" => report = Some(PathBuf::from(it.value("--report", U_VERDICT)?)),
            _ if eq(&arg, "--report").is_some() => report = eq(&arg, "--report").map(PathBuf::from),
            "--findings" => findings = Some(PathBuf::from(it.value("--findings", U_VERDICT)?)),
            _ if eq(&arg, "--findings").is_some() => {
                findings = eq(&arg, "--findings").map(PathBuf::from)
            }
            "--follow-ups" => {
                follow_ups = Some(PathBuf::from(it.value("--follow-ups", U_VERDICT)?))
            }
            _ if eq(&arg, "--follow-ups").is_some() => {
                follow_ups = eq(&arg, "--follow-ups").map(PathBuf::from)
            }
            _ if usage_flag(it, &arg, "--tokens-in", &mut use_report.input_tokens)? => {}
            _ if usage_flag(it, &arg, "--tokens-out", &mut use_report.output_tokens)? => {}
            _ if usage_flag(
                it,
                &arg,
                "--cache-read-tokens",
                &mut use_report.cache_read_tokens,
            )? => {}
            _ if usage_flag(it, &arg, "--cost-usd", &mut use_report.cost_micros_usd)? => {}
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_VERDICT)),
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::Verdict {
            verdict: verdict.ok_or_else(|| usage("missing --verdict", U_VERDICT))?,
            report: report.ok_or_else(|| usage("missing --report", U_VERDICT))?,
            findings,
            follow_ups,
            usage: (!use_report.is_empty()).then_some(use_report),
        },
    ))
}

/// `dispute --task <id> --reason <r>`: challenge a `changes-requested` supervision audit once.
pub(crate) fn dispute(common: &mut Common, it: &mut It) -> Result<(Common, Cmd), Fail> {
    let mut reason = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok((std::mem::take(common), Cmd::Help(U_DISPUTE)));
        }
        if common_flag(it, common, &arg, U_DISPUTE)? {
            continue;
        }
        match arg.as_str() {
            "--reason" => reason = Some(it.value("--reason", U_DISPUTE)?),
            _ if eq(&arg, "--reason").is_some() => {
                reason = eq(&arg, "--reason").map(String::from);
            }
            _ => return Err(usage(format!("unexpected argument '{arg}'"), U_DISPUTE)),
        }
    }
    Ok((
        std::mem::take(common),
        Cmd::Dispute {
            reason: reason.ok_or_else(|| usage("missing --reason", U_DISPUTE))?,
        },
    ))
}
