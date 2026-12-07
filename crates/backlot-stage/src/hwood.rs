//! The overseer commands: `hollywood propose`, `hollywood report`,
//! `tell hollywood`, `card list|apply|cancel`, and the cross-studio
//! reads `status --all` and `records --all`/`--studio`. Durable
//! output lands in Hollywood's own ledger at
//! `<base>/hollywood/events.jsonl` or in the studios' ledgers —
//! nothing here reaches a terminal (that is the stage's job, H3).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use backlot_model::EventBy;
use backlot_model::event::{ApprovalDecision, PermitKind, PermitScope};
use backlot_model::hollywood::{CardAction, HOLLYWOOD, HollywoodKind, NewHollywoodEvent};
use backlot_model::state::StudioState;

use crate::args::{CardCmd, Cmd, Common, HollywoodCmd};
use crate::cli::{Caller, Env, Fail};
use crate::commands;
use crate::hrender;
use crate::hwood_answers::{card_apply, card_cancel, check_answers, hstore_fail, mark_answers};
use crate::link;
use crate::store::{self, HPending, PendingFile, StoreError, sanitize};

/// The caller role for an overseer command: `--as`, then
/// `BACKLOT_ROLE`, else the plain user.
pub(crate) fn role(common: &Common, env: &Env) -> String {
    common
        .role
        .clone()
        .or_else(|| env.get("BACKLOT_ROLE").map(String::from))
        .unwrap_or_else(|| "user".to_string())
}

pub(crate) fn by_for(common: &Common, env: &Env) -> EventBy {
    EventBy {
        role: role(common, env),
        session: env
            .get("HC_TERMINAL_ID")
            .or_else(|| env.get("BACKLOT_TERMINAL"))
            .map(String::from),
        via: env
            .get("BACKLOT_HANDOFF_ID")
            .filter(|id| !id.is_empty())
            .map(|id| format!("handoff:{id}")),
    }
}

/// The state base — same resolution as the studio commands'.
pub(crate) fn base_of(common: &Common, env: &Env) -> Result<PathBuf, Fail> {
    link::state_dir_sync(
        env,
        common.session.as_deref().map(OsStr::new),
        common.remote.as_deref(),
    )
}

pub(crate) fn store_fail<E, V: ToString>(e: StoreError<E, V>) -> Fail {
    match e {
        StoreError::Io(e) => Fail::refused(e.to_string()),
        StoreError::Corrupt(c) => Fail::refused(c.to_string()),
        StoreError::Refused(v) => Fail::refused(v.to_string()),
        StoreError::Build(_) => Fail::refused("unexpected error"),
    }
}

/// The studio's reduced state, `None` when it has no ledger — a
/// `studio-new` card's base, or a stale reason at apply time. The
/// name — which a card action carries in from the ledger — is
/// validated before any path is built, so a hostile identifier can
/// never walk out of `studios/` (D17a).
pub(crate) fn studio_state(base: &Path, name: &str) -> Result<Option<StudioState>, Fail> {
    crate::cli::check_studio_name(name)
        .map_err(|_| Fail::refused(format!("bad studio name '{name}'")))?;
    let dir = store::studio_dir(base, name);
    if !dir.join("events.jsonl").is_file() {
        return Ok(None);
    }
    store::load_state(&dir).map(Some).map_err(store_fail)
}

/// The studio must exist — `propose` on anything but `studio-new`
/// talks about a real one.
pub(crate) fn require_studio(base: &Path, name: &str) -> Result<StudioState, Fail> {
    studio_state(base, name)?.ok_or_else(|| Fail::refused(format!("no studio '{name}'")))
}

/// `hollywood propose` — Hollywood only, checked before the
/// filesystem is touched.
///
/// A card that names files gets them resolved against the proposer's
/// working directory, checked by the same dry run apply will run, and
/// copied into the card's own `cards/c<n>/` at the same append — so
/// what the person reviews is what executes (field notes §1.1–1.2).
/// A newer card on the same single fact supersedes the older open one
/// in the same append (§1.3).
fn propose(
    common: &Common,
    env: &Env,
    action: &CardAction,
    why: &str,
    answers: &[u64],
    house_rule_op_explicit: bool,
) -> Result<String, Fail> {
    let r = role(common, env);
    // Hollywood proposes cards for every studio; a studio's producer may
    // propose the cardable actions that touch only its own studio, so the
    // person applies them in the Call Sheet instead of typing a command.
    let producer_own_card = r == "producer"
        && env
            .get("BACKLOT_STUDIO")
            .filter(|s| !s.is_empty())
            .is_some_and(|own| own == action.studio())
        && matches!(
            action,
            CardAction::Close { .. }
                | CardAction::Reopen { .. }
                | CardAction::Priority { .. }
                | CardAction::Pause { .. }
                | CardAction::Resume { .. }
                | CardAction::Abandon { .. }
                | CardAction::Recast { .. }
                | CardAction::Restart { .. }
                | CardAction::Cast { .. }
                | CardAction::ReopenStudio { .. }
                | CardAction::FinishStudio { .. }
        );
    if r != "hollywood" && !producer_own_card {
        return Err(Fail::refused(format!(
            "role '{r}' cannot do this; the hollywood role can, and a producer can propose cards for its own studio"
        )));
    }
    let base = base_of(common, env)?;
    let action = if matches!(action, CardAction::HouseRule { .. }) {
        crate::house_rule::resolve_propose(&base, action.clone(), house_rule_op_explicit)?
    } else {
        // A recast's identity is completed and checked before the card
        // exists; every other action passes through unchanged.
        crate::hwood_base::resolve_action(&base, action, env)?
    };
    // Files are resolved now, and a missing one is refused now.
    let files = crate::hcard_snapshot::resolve(&action)?;
    // The dry run against the resolved files: a card that would fail to
    // apply is refused before it exists.
    let checked = crate::hcard_snapshot::with_absolute(&action, files.as_ref());
    let card_base = crate::hwood_base::card_base(&base, &checked, env)?;
    let hdir = store::hollywood_dir(&base);
    let by = by_for(common, env);
    let why = why.to_string();
    let events = store::append_hollywood_many(&hdir, |state, seq| {
        check_answers(state, answers)?;
        // The older cards this proposal replaces close right after it,
        // so nothing can apply both. The proposal MUST be the first
        // event: its seq is the card's id (the copies are named under
        // it), and a torn tail that drops the trailing supersedes leaves
        // both cards open as before — never an old card superseded by a
        // card that does not exist.
        let superseded = state.open_cards_superseded_by(&action);
        let card_seq = seq;
        let (stored, copies) =
            crate::hcard_snapshot::to_card_local(&action, files.as_ref(), card_seq)?;
        let mut pending: Vec<HPending> = Vec::with_capacity(superseded.len() + 1);
        pending.push(HPending {
            event: NewHollywoodEvent::new(
                by.clone(),
                HollywoodKind::CardProposed {
                    action: stored,
                    why,
                    base: card_base,
                },
            ),
            files: copies,
        });
        pending.extend(superseded.into_iter().map(|old| HPending {
            event: NewHollywoodEvent::new(
                by.clone(),
                HollywoodKind::CardSuperseded {
                    card: old,
                    by_card: card_seq,
                    reason: "a newer card replaces it".into(),
                },
            ),
            files: Vec::new(),
        }));
        Ok::<_, Fail>(pending)
    })
    .map_err(hstore_fail)?;
    // The proposal is the first event; its seq is the card's id.
    let event = events
        .into_iter()
        .next()
        .expect("a proposal appends at least one event");
    mark_answers(&hdir, &by, event.seq, answers)?;
    Ok(format!(
        "{} — the user applies or cancels it",
        hrender::hconfirm(&event)
    ))
}

/// `hollywood report "<headline>" [--ask] [--body <file>] [--answers <seqs>]` —
/// the layer's headline lands in the ledger; the TUI reads it there (H4).
fn hreport(
    common: &Common,
    env: &Env,
    headline: &str,
    body: Option<PathBuf>,
    answers: &[u64],
    ask: bool,
) -> Result<String, Fail> {
    let r = role(common, env);
    if r != "hollywood" {
        return Err(Fail::refused(format!(
            "role '{r}' cannot do this; the hollywood role can"
        )));
    }
    if let Some(f) = &body {
        commands::must_exist(f, "--body")?;
    }
    let base = base_of(common, env)?;
    let hdir = store::hollywood_dir(&base);
    let by = by_for(common, env);
    let headline = headline.to_string();
    let event = store::append_hollywood(&hdir, |state, seq| {
        check_answers(state, answers)?;
        let (body_path, files) = match &body {
            Some(src) => {
                let pf = copy_to("reports", seq, src, None);
                (Some(pf.dest.clone()), vec![pf])
            }
            None => (None, Vec::new()),
        };
        Ok::<HPending, Fail>(HPending {
            event: NewHollywoodEvent::new(
                by.clone(),
                HollywoodKind::Reported {
                    headline,
                    body: body_path,
                    ask,
                },
            ),
            files,
        })
    })
    .map_err(hstore_fail)?;
    mark_answers(&hdir, &by, event.seq, answers)?;
    Ok(format!(
        "{} — the layer shows it when the TUI lands (H4)",
        hrender::hconfirm(&event)
    ))
}

/// A `seq`-prefixed copy name under a Hollywood content dir — the
/// same shape the studio ledger's `messages/` and `reports/` use.
fn copy_to(subdir: &str, seq: u64, src: &Path, label: Option<&str>) -> PendingFile {
    let base = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let leaf = match label {
        Some(l) => format!("{seq}-{l}-{}", sanitize(&base)),
        None => format!("{seq}-{}", sanitize(&base)),
    };
    PendingFile {
        src: src.to_path_buf(),
        dest: format!("{subdir}/{leaf}"),
        append: None,
    }
}

/// `tell hollywood "<text>"` — recorded; delivery is H3.
fn tell_hollywood(
    common: &Common,
    env: &Env,
    text: &str,
    about: Option<&str>,
) -> Result<String, Fail> {
    let base = base_of(common, env)?;
    let by = by_for(common, env);
    let res = crate::verbs_hwood::tell_hollywood(&base, by, text, about, &[])?;
    Ok(crate::verbs_hwood::format_tell_hollywood(&res))
}

/// `restart --person hollywood [--fresh] [--reason <r>]`: the user
/// stops `bl-hollywood` and the stage launches it again — resuming the
/// recorded session unless `--fresh`. Recorded in Hollywood's own
/// ledger (`role.restart`); the stage's `hplan` carries it out. The
/// `[hollywood]` section must exist — there is nothing to restart
/// without one.
pub(crate) fn restart(
    common: &Common,
    env: &Env,
    fresh: bool,
    reason: &str,
) -> Result<String, Fail> {
    let base = base_of(common, env)?;
    let by = by_for(common, env);
    let res = crate::verbs_hwood::restart_hollywood(&base, env, by, fresh, reason)?;
    Ok(crate::verbs::format_restart(&res))
}

/// `approve --person hollywood --decision allow|deny`: the user's
/// answer to a permission prompt on Hollywood's own screen, recorded
/// in its ledger. The stage sends the runner's one-time key (H3); no
/// card ever answers a prompt (D18).
pub(crate) fn approve(
    common: &Common,
    env: &Env,
    decision: ApprovalDecision,
    scope: crate::args::ApprovalScope,
) -> Result<String, Fail> {
    approve_with_ancestry(
        common,
        env,
        decision,
        scope,
        &crate::proc_guard::ProcessAncestry::real(),
    )
}

pub(crate) fn approve_with_ancestry(
    common: &Common,
    env: &Env,
    decision: ApprovalDecision,
    scope: crate::args::ApprovalScope,
    ancestry: &crate::proc_guard::ProcessAncestry,
) -> Result<String, Fail> {
    ancestry.check_cli_gate(
        crate::proc_guard::CliVerb::Approve { person: HOLLYWOOD },
        common,
        env,
    )?;
    let r = role(common, env);
    if r != "user" {
        return Err(Fail::refused(format!(
            "role '{r}' cannot do this; the user can"
        )));
    }
    if scope == crate::args::ApprovalScope::Studio {
        return Err(Fail::refused("Hollywood has no studio; use --scope role"));
    }
    let base = base_of(common, env)?;
    let hdir = store::hollywood_dir(&base);
    let by = by_for(common, env);
    if scope == crate::args::ApprovalScope::Once || decision != ApprovalDecision::Allow {
        let event = store::append_hollywood(&hdir, |_, _| {
            Ok::<HPending, Fail>(HPending {
                event: NewHollywoodEvent::new(by, HollywoodKind::RoleApproval { decision }),
                files: Vec::new(),
            })
        })
        .map_err(store_fail)?;
        return Ok(format!(
            "{} — the stage answers the prompt",
            hrender::hconfirm(&event)
        ));
    }

    // Role scope: derive exact narrow rules from the still-pending hook
    // request, then append grants and the approval in one locked batch.
    let events = store::append_hollywood_many(&hdir, |state, next_seq| {
        let Some(session) = state.role.session_id.as_deref() else {
            return Err(Fail::refused("Hollywood has no live session"));
        };
        let runner = state
            .role
            .actor
            .as_ref()
            .map(|a| a.runner.clone())
            .unwrap_or_else(|| "cmd".into());
        let tail = crate::signals::tail(&crate::signals::signals_path(&hdir, HOLLYWOOD));
        let request =
            crate::signals::pending_request(&tail, session, &std::collections::BTreeSet::new())
                .ok_or_else(|| Fail::refused("no permission prompt is pending on Hollywood"))?;
        let target = request
            .tool_input
            .as_ref()
            .and_then(crate::permit_cmd::target_from_tool_input)
            .ok_or_else(|| {
                Fail::refused(
                    "the pending prompt names no command or edit path, so it is once-only",
                )
            })?;
        let rules: Vec<(PermitKind, String, bool)> = match target {
            crate::permit_cmd::Target::Edit(path) => {
                let root = hdir.clone();
                let rule = crate::permit_cmd::edit_rule(&path, &root, std::slice::from_ref(&root))?;
                vec![(PermitKind::Edit, rule, false)]
            }
            crate::permit_cmd::Target::Shell(command) => {
                if !matches!(
                    crate::guard_shell::classify_command_line(
                        &command,
                        &backlot_model::push_policy::PushPolicy::default(),
                        &hdir,
                        env,
                    ),
                    crate::guard_rules::GuardVerdict::Allow
                ) {
                    return Err(Fail::refused(
                        "backlot's guard would stop this command, so it cannot be remembered",
                    ));
                }
                crate::permit_rules::coverage(&command)
                    .map_err(Fail::refused)?
                    .into_iter()
                    .filter(|r| !crate::permit_cmd::fixed_covers(&r.rule))
                    .map(|r| (PermitKind::Shell, r.rule, r.outward))
                    .collect()
            }
        };
        let approval_seq = next_seq + rules.len() as u64;
        let mut out = Vec::new();
        for (i, (kind, rule, outward)) in rules.iter().enumerate() {
            out.push(HPending {
                event: NewHollywoodEvent::new(
                    by.clone(),
                    HollywoodKind::PermitGranted {
                        id: format!("p{}", next_seq + i as u64),
                        scope: PermitScope::Role,
                        role: Some(HOLLYWOOD.into()),
                        permit_kind: *kind,
                        rule: rule.clone(),
                        outward: *outward,
                        from: approval_seq,
                        runner: runner.clone(),
                    },
                ),
                files: Vec::new(),
            });
        }
        out.push(HPending {
            event: NewHollywoodEvent::new(by.clone(), HollywoodKind::RoleApproval { decision }),
            files: Vec::new(),
        });
        Ok(out)
    })
    .map_err(store_fail)?;
    let granted = events
        .iter()
        .filter(|e| matches!(e.kind, HollywoodKind::PermitGranted { .. }))
        .count();
    if granted == 0 {
        Ok("approved; fixed permissions already cover it\n".into())
    } else {
        Ok(format!(
            "approved; remembered {granted} permit{}\n",
            if granted == 1 { "" } else { "s" }
        ))
    }
}

/// The message file a Hollywood caller just sent a studio — its own
/// ledger keeps a copy (R26). `tell producer` only — Hollywood's one
/// write into a studio; captured before `commands::build` consumes
/// the cmd.
pub(crate) fn mirror_for(caller: &Caller, cmd: &Cmd) -> Option<PathBuf> {
    match cmd {
        Cmd::Tell {
            role,
            source: crate::args::TextSource::File(file),
            ..
        } if caller.role == "hollywood" && role == "producer" => Some(file.clone()),
        _ => None,
    }
}

/// Hollywood's own copy of a `tell producer` it recorded in a
/// studio's ledger (R26): `message.sent` with the studio's name and
/// the same file under its `messages/` — the studio's
/// `message.queued` remains the delivery record.
pub fn mirror_tell(base: &Path, by: &EventBy, studio: &str, file: &Path) -> Result<String, Fail> {
    let hdir = store::hollywood_dir(base);
    let studio = studio.to_string();
    let by = by.clone();
    let event = store::append_hollywood(&hdir, |_, seq| {
        let pf = copy_to("messages", seq, file, None);
        Ok::<HPending, Fail>(HPending {
            event: NewHollywoodEvent::new(
                by,
                HollywoodKind::MessageSent {
                    to: "producer".into(),
                    studio: Some(studio),
                    text: None,
                    file: Some(pf.dest.clone()),
                    source_seq: None,
                    about: None,
                    purpose: None,
                    signal: None,
                },
            ),
            files: vec![pf],
        })
    })
    .map_err(store_fail)?;
    Ok(hrender::hconfirm(&event))
}

/// `hollywood`/`card`/`tell hollywood` — the overseer-ledger commands.
pub(crate) fn run_with_ancestry(
    common: Common,
    cmd: Cmd,
    env: &Env,
    ancestry: &crate::proc_guard::ProcessAncestry,
) -> Result<String, Fail> {
    match cmd {
        Cmd::TellHollywood {
            ref source,
            ref about,
        } => {
            let text = match source {
                crate::args::TextSource::Text(t) => t.clone(),
                crate::args::TextSource::File(path) => std::fs::read_to_string(path)
                    .map_err(|e| Fail::refused(format!("{}: {e}", path.display())))?,
                crate::args::TextSource::Stdin => std::io::read_to_string(std::io::stdin())
                    .map_err(|e| Fail::refused(format!("--stdin: {e}")))?,
            };
            tell_hollywood(&common, env, &text, about.as_deref())
        }
        Cmd::Hollywood(HollywoodCmd::Propose {
            ref action,
            ref why,
            ref answers,
            house_rule_op_explicit,
        }) => propose(&common, env, action, why, answers, house_rule_op_explicit),
        Cmd::Hollywood(HollywoodCmd::Report {
            ref headline,
            ref body,
            ref answers,
            ask,
        }) => hreport(&common, env, headline, body.clone(), answers, ask),
        Cmd::Hollywood(HollywoodCmd::Show { seq }) => crate::hwood_show::show(&common, env, seq),
        Cmd::Hollywood(HollywoodCmd::Withdraw { id, ref reason }) => {
            let base = base_of(&common, env)?;
            let by = by_for(&common, env);
            let res = crate::verbs_hwood::card_withdraw(&base, by, id, reason)?;
            Ok(crate::verbs_hwood::format_card_withdraw(&res))
        }
        Cmd::Hollywood(HollywoodCmd::Setup {
            ref cfg,
            force_offline,
        }) => crate::hsetup::hsetup(&common, env, cfg, force_offline, ancestry),
        Cmd::Hollywood(HollywoodCmd::Switch {
            ref runner,
            ref model,
            ref effort,
            timeout_s,
            force,
            no_wait,
            json,
        }) => crate::hswitch_verbs::switch_local(
            &common,
            env,
            runner,
            model,
            effort.as_deref(),
            timeout_s,
            force,
            no_wait,
            json,
            ancestry,
        ),
        Cmd::Hollywood(HollywoodCmd::SwitchCancel { json }) => {
            crate::hswitch_verbs::cancel_local(&common, env, json, ancestry)
        }
        Cmd::Hollywood(HollywoodCmd::SwitchStatus { json }) => {
            crate::hswitch_verbs::status_local(&common, env, json, ancestry)
        }
        Cmd::Hollywood(HollywoodCmd::Coach {
            to,
            about,
            signal,
            source,
        }) => {
            let base = base_of(&common, env)?;
            crate::hcoach_cmd::run(&base, &common, env, to, about, signal, source)
        }
        Cmd::Card(CardCmd::List) => crate::hwood_read::card_list(&common, env),
        Cmd::Card(CardCmd::Show { id }) => crate::hwood_read::card_show(&common, env, id),
        Cmd::Card(CardCmd::Apply { id }) => card_apply(&common, env, id, ancestry),
        Cmd::Card(CardCmd::Cancel { id, ref reason }) => {
            card_cancel(&common, env, id, reason, ancestry)
        }
        _ => unreachable!("hwood::run handles only overseer commands"),
    }
}
