//! Delivering the outbox (S5): every undelivered `message.queued`
//! and every `report.sent` aimed at a role goes out with
//! `terminal.send`, oldest first, one at a time per role — the send
//! runs off the stage loop (it can hold for up to three minutes)
//! and its result lands on a later tick. `message.delivered` is
//! recorded only when the call answers sent; a refusal leaves the
//! message queued for a later tick with no second attention. A
//! crash between send and record can send twice — harmless, and
//! noted in the docs.
//!
//! S9d: a queued notice is checked against its source before the
//! send — when the source no longer stands `message.dropped` is
//! recorded and the message leaves the outbox without being sent.
//! Two or more pending items for one role merge into
//! `messages/digest-<top seq>.md` behind a single send.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use backlot_model::event::EventKind;
use backlot_model::state::StudioState;
use backlot_model::summary::Work;
use hc_proto::client::CallError;
use tokio::task::JoinHandle;

use crate::act::record;
use crate::cli::Fail;
use crate::daemon::Stage;
use crate::digest::{self, OutItem};
use crate::notices;
use crate::reconcile::{self, LiveTerminal};
use crate::sendfail;
use crate::stale;

/// The role must be up this long before anything is sent.
pub const MIN_UP_MS: u64 = 5_000;
/// The least gap between two sends to one role.
pub const SEND_GAP_MS: u64 = 5_000;
/// Two identical screen samples must span this to count as stable.
pub const SCREEN_STABLE_MS: u64 = 2_000;
/// A `Waiting` role's stage wake waits this long for company so one
/// digest goes out instead of back-to-back taps (S7-4a).
pub const STAGE_COALESCE_MS: u64 = 8_000;
/// `terminal.send` may hold for the person's draft pause — give the
/// wire a little longer than the core's own three minutes.
pub(crate) const SEND_DEADLINE: Duration = Duration::from_secs(200);

/// One queued thing a role is owed: the items it carries (one, or
/// the digest's set in digest order), the `[backlot]` line to send,
/// and the digest file to write first when the items merged.
#[derive(Debug, Clone, PartialEq)]
pub struct Outbound {
    /// The role key the terminal name comes from.
    pub role: String,
    /// Every queued item this send covers, in digest order.
    pub items: Vec<OutItem>,
    pub text: String,
    /// `messages/digest-<top>.md` to write before the send goes out.
    pub digest: Option<String>,
}

/// The `[backlot]` line one queued item sends — a file names the
/// file, a file-less message says what is wanted. `dir` is the base the
/// path is spelled with (the hub studio dir for a hub role, the machine
/// studio mirror for a machine role — the file itself is mirrored there
/// first, B4 slice 4).
pub(crate) fn line(
    from: &str,
    to: &str,
    file: Option<&str>,
    purpose: Option<&str>,
    dir: &Path,
) -> String {
    match file {
        Some(f) => format!("[backlot] {from} → {to}: read {}", dir.join(f).display()),
        None => match purpose {
            Some("plan") => format!(
                "[backlot] {from} → {to}: a plan and an acceptance list are wanted — agree them and publish"
            ),
            _ => format!("[backlot] {from} → {to}: your attention is wanted"),
        },
    }
}

/// The line one item sends on its own — a message by its file or
/// purpose, a report by its file. A `prompt` notice is the one stage
/// message whose words are its own: the file's body is sent verbatim,
/// so the role reads the changed-prompt line itself rather than a
/// pointer to it. `read_dir` is where the file's body is read (the hub);
/// `name_dir` is what a pointer names (the hub, or the machine mirror).
fn item_line(it: &OutItem, read_dir: &Path, name_dir: &Path) -> String {
    match it {
        OutItem::Message(m) if m.purpose.as_deref() == Some("prompt") => m
            .file
            .as_deref()
            .and_then(|f| std::fs::read_to_string(read_dir.join(f)).ok())
            .map(|body| body.trim_end().to_string())
            .unwrap_or_else(|| {
                line(
                    &m.from,
                    &m.to,
                    m.file.as_deref(),
                    m.purpose.as_deref(),
                    name_dir,
                )
            }),
        OutItem::Message(m) if m.purpose.as_deref() == Some("house_rules") => m
            .file
            .as_deref()
            .and_then(|f| std::fs::read_to_string(read_dir.join(f)).ok())
            .map(|body| {
                body.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_else(|| {
                line(
                    &m.from,
                    &m.to,
                    m.file.as_deref(),
                    m.purpose.as_deref(),
                    name_dir,
                )
            }),
        OutItem::Message(m) => line(
            &m.from,
            &m.to,
            m.file.as_deref(),
            m.purpose.as_deref(),
            name_dir,
        ),
        OutItem::Report(r) => line(&r.from, &r.to, Some(&r.file), None, name_dir),
    }
}

/// Copy one outbound's studio files to a machine studio's mirror (B4
/// slice 4): each message's or report's file names a path under the hub
/// studio dir; the same relative path is rewritten under the mirror root
/// through the file bridge, so the line (which names the mirror) points at
/// a readable file. The digest file is copied too. Only the files this
/// send names are copied — never the whole studio dir, `events.jsonl`,
/// state or credentials. The hub stays the source of truth.
fn mirror_outbound(
    machine: &str,
    exec: &crate::remote_git::ExecBridge,
    files: &crate::remote_git::FileBridge,
    hub_dir: &Path,
    mirror_root: &Path,
    items: &[crate::digest::OutItem],
    digest: Option<&str>,
) {
    let remote = crate::driver::HcRemoteDriver::with_bridges(
        machine,
        crate::driver::shared_git(),
        exec.clone(),
        files.clone(),
    );
    let mirror = crate::studio_mirror::StudioMirror::new(&remote, Path::new(&base_of(mirror_root)));
    for it in items {
        let rel = match it {
            crate::digest::OutItem::Message(m) => m.file.as_deref(),
            crate::digest::OutItem::Report(r) => Some(r.file.as_str()),
        };
        if let Some(rel) = rel
            && let Err(e) = mirror.copy_if_present(&hub_dir.join(rel), rel)
            && crate::remote_git::is_unavailable_io(&e)
        {
            return;
        }
    }
    if let Some(rel) = digest {
        let _ = mirror.copy_if_present(&hub_dir.join(rel), rel);
    }
}

/// The machine base a mirror root (`<base>/studio`) sits under — the
/// `StudioMirror` re-appends `studio/`, so strip it once here.
fn base_of(mirror_root: &Path) -> std::path::PathBuf {
    mirror_root
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| mirror_root.to_path_buf())
}

/// Mirror every hub file a machine role's notice body names (`attention/…`,
/// `checks/…`, a report/requirement), returning the `(hub, mirror)` pairs
/// that were copied so the body's spellings can be rewritten. Runs on a
/// blocking thread — the file calls block on the bridge.
async fn mirror_named_files(
    machine: &str,
    exec: &crate::remote_git::ExecBridge,
    files: &crate::remote_git::FileBridge,
    hub_dir: &Path,
    mirror_root: &Path,
    body: &str,
) -> Result<Vec<(String, String)>, Fail> {
    let hub_name = hub_dir.to_string_lossy().into_owned();
    let mirror_name = mirror_root.to_string_lossy().into_owned();
    let rels: Vec<String> = named_rel_paths(body, &hub_name);
    if rels.is_empty() {
        return Ok(Vec::new());
    }
    let hub = hub_dir.to_path_buf();
    let mirror_root = mirror_root.to_path_buf();
    let machine = machine.to_string();
    let exec = exec.clone();
    let files = files.clone();
    let pairs = tokio::task::spawn_blocking(move || {
        let remote = crate::driver::HcRemoteDriver::with_bridges(
            machine,
            crate::driver::shared_git(),
            exec,
            files,
        );
        let mirror = crate::studio_mirror::StudioMirror::new(&remote, &base_of(&mirror_root));
        let mut pairs = Vec::new();
        for rel in rels {
            match mirror.copy_if_present(&hub.join(&rel), &rel) {
                Ok(Some(_)) => {
                    pairs.push((format!("{hub_name}/{rel}"), format!("{mirror_name}/{rel}")))
                }
                Ok(None) => {}
                Err(e) => crate::stagelog::stage_log!("notice mirror {rel}: {e}"),
            }
        }
        pairs
    })
    .await
    .map_err(|e| Fail::refused(format!("mirror task: {e}")))?;
    Ok(pairs)
}

/// Whether an item is sent as the stage's own words, verbatim, with no
/// wrapper file: `prompt` and `house_rules` change a role's instructions
/// and must not be paraphrased or joined.
fn verbatim(it: &OutItem) -> bool {
    matches!(it, OutItem::Message(m)
        if matches!(m.purpose.as_deref(), Some("prompt" | "house_rules")))
}

/// The studio-relative paths a notice body names as `<hub>/<rel>`, keeping
/// only mirrorable ones (a notice may name a log under `checks/`, a screen
/// under `attention/`, a report under `reports/`).
fn named_rel_paths(body: &str, hub_name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let prefix = format!("{}/", hub_name.trim_end_matches('/'));
    for token in body.split(|c: char| c.is_whitespace() || matches!(c, '`' | '(' | ')' | '"')) {
        if let Some(rel) = token.strip_prefix(&prefix)
            && crate::studio_mirror::mirrorable(rel)
            && !out.iter().any(|r| r == rel)
        {
            out.push(rel.to_string());
        }
    }
    out
}

/// Test hook: mirror a notice body's named files and answer the pairs copied.
#[cfg(test)]
pub(crate) async fn mirror_named_files_for_test(
    machine: &str,
    stage: &Stage,
    hub_dir: &Path,
    mirror_root: &Path,
    body: &str,
) -> Result<Vec<(String, String)>, Fail> {
    mirror_named_files(
        machine,
        &stage.exec_bridge,
        &stage.files_bridge,
        hub_dir,
        mirror_root,
        body,
    )
    .await
}

/// Test hook for [`rewrite_notice_paths`].
#[cfg(test)]
pub(crate) fn rewrite_notice_paths_for_test(body: &str, pairs: &[(String, String)]) -> String {
    rewrite_notice_paths(body, pairs)
}

/// Rewrite a notice body's hub spellings to the mirror for the `(hub, mirror)`
/// pairs mirrored first. A hub path the mirror did not get (an absent file)
/// keeps its spelling — it is named as missing, exactly as before.
fn rewrite_notice_paths(body: &str, pairs: &[(String, String)]) -> String {
    let mut out = body.to_string();
    for (hub, mirror) in pairs {
        out = out.replace(hub.as_str(), mirror.as_str());
    }
    out
}

/// Every role's pending items, one `Outbound` each. Messages and
/// reports share the queue; a `to: user` message or report is never
/// sent to a terminal. One pending item keeps its own line; two or
/// more merge into `messages/digest-<top seq>.md` behind a single
/// `stage → <role>` line naming the file and the count — the items
/// inside sit in the digest's priority order (`digest::rank`), ties
/// by seq. A producer digest keeps every needs-you item in that order,
/// then lists small routine notices by source-event arrival order.
#[cfg_attr(not(test), allow(dead_code))]
pub fn outbox(state: &StudioState, dir: &Path) -> Vec<Outbound> {
    outbox_named(state, dir, dir)
}

/// [`outbox`] with a separate `name_dir` for the paths the lines point
/// at — the machine studio mirror for a machine role (B4 slice 4), so
/// its lines name mirror paths while the bodies are read from the hub
/// `dir`. Files are mirrored by the caller before the send goes out.
pub fn outbox_named(state: &StudioState, dir: &Path, name_dir: &Path) -> Vec<Outbound> {
    let mut by_role: BTreeMap<String, Vec<OutItem>> = BTreeMap::new();
    for m in &state.messages {
        if !m.delivered && !m.dropped && m.to != "user" && m.purpose.as_deref() != Some("repo_note")
        {
            by_role
                .entry(m.to.clone())
                .or_default()
                .push(OutItem::Message(m.clone()));
        }
    }
    for r in &state.reports {
        if !r.delivered && r.to != "user" {
            by_role
                .entry(r.to.clone())
                .or_default()
                .push(OutItem::Report(r.clone()));
        }
    }
    by_role
        .into_iter()
        .map(|(role, mut items)| {
            if role == "producer" {
                // Needs-you items keep the digest's priority order. Small
                // routine notices follow them in source-event arrival order,
                // so a batch says what happened in the order it happened.
                items.sort_by_key(|it| match it {
                    OutItem::Message(m) if crate::producer_inbox::small_message(m) => {
                        (1, m.source_seq.unwrap_or(m.seq), m.seq)
                    }
                    _ => (0, u64::from(digest::rank(it)), it.seq()),
                });
            } else {
                items.sort_by_key(|it| (digest::rank(it), it.seq()));
            }
            let (text, digest) = match items.as_slice() {
                [one] => (item_line(one, dir, name_dir), None),
                many => {
                    let file = digest::file_name(many);
                    (
                        format!(
                            "[backlot] stage → {role}: read {} ({} items)",
                            name_dir.join(&file).display(),
                            many.len()
                        ),
                        Some(file),
                    )
                }
            };
            Outbound {
                role,
                items,
                text,
                digest,
            }
        })
        .collect()
}

/// A role's screen-stability track: the latest sample and when the
/// visible text last changed. Two identical samples spanning
/// [`SCREEN_STABLE_MS`] are "the same on two samples 2 s apart".
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub text: String,
    /// When the current text first appeared (ms).
    pub same_since_ms: u64,
    /// When the latest sample was taken (ms).
    pub at_ms: u64,
}

impl Screen {
    /// Fold one work sample in.
    pub fn note(prev: Option<&Screen>, text: String, at_ms: u64) -> Screen {
        let same_since_ms = match prev {
            Some(p) if p.text == text => p.same_since_ms,
            _ => at_ms,
        };
        Screen {
            text,
            same_since_ms,
            at_ms,
        }
    }

    /// The visible text held still across the stability window.
    pub fn stable(&self) -> bool {
        self.at_ms.saturating_sub(self.same_since_ms) >= SCREEN_STABLE_MS
    }
}

/// The per-role send gate — each condition independent.
#[derive(Debug, Clone, PartialEq)]
pub struct Gate {
    /// The ledger says the role is live.
    pub live: bool,
    /// Its latest work sample — sends only when `waiting`.
    pub work: Option<Work>,
    /// Its screen-stability track.
    pub screen: Option<Screen>,
    /// When the role's current lifecycle began (ms).
    pub role_since_ms: u64,
    /// A send to it is in flight right now.
    pub in_flight: bool,
    /// When the last send to it finished, ok or refused (ms).
    pub sent_ms: Option<u64>,
}

/// Every gate a send must pass: live target, latest sample
/// `waiting`, screen stable for the window, up long enough, and no
/// send in flight or too recently finished.
pub fn gate_open(g: &Gate, now_ms: u64) -> bool {
    g.live
        && g.work == Some(Work::Waiting)
        && g.screen.as_ref().is_some_and(Screen::stable)
        && now_ms.saturating_sub(g.role_since_ms) >= MIN_UP_MS
        && !g.in_flight
        && g.sent_ms
            .is_none_or(|t| now_ms.saturating_sub(t) >= SEND_GAP_MS)
}

/// The urgent mail a wake never holds back: a person's own message, the
/// stage's `prompt`/`consult-answer` words, and every wake of a halted
/// studio.
pub fn coalesce_bypass(state: &StudioState, items: &[OutItem]) -> bool {
    if state.halted.is_some() {
        return true;
    }
    items.iter().any(|it| match it {
        OutItem::Message(m) => {
            m.from == "user" || matches!(m.purpose.as_deref(), Some("prompt" | "consult-answer"))
        }
        OutItem::Report(_) => false,
    })
}

/// How much of the coalesce window is left for a batch, `None` when it
/// may go now. The clock starts at the oldest item's `message.queued`,
/// so a later notice joins the batch instead of restarting it.
pub fn coalesce_wait_ms(state: &StudioState, items: &[OutItem], now_ms: u64) -> Option<u64> {
    if items.is_empty() || coalesce_bypass(state, items) {
        return None;
    }
    let oldest = items.iter().map(OutItem::ts_ms).min()?;
    let elapsed = now_ms.saturating_sub(oldest);
    (elapsed < STAGE_COALESCE_MS).then(|| STAGE_COALESCE_MS - elapsed)
}

/// What a finished `terminal.send` answer means: an explicit
/// `sent: false` is a refusal that leaves the message queued, the
/// answer's `reason` (when given) for the stage's log. Anything
/// else a successful call returns — this core's `SendResult`
/// carries `status`/`turn`/`started` and no `sent` — means the
/// text went in.
pub fn send_outcome(answer: &serde_json::Value) -> Result<(), Option<String>> {
    match answer.get("sent").and_then(|s| s.as_bool()) {
        Some(false) => Err(answer
            .get("reason")
            .and_then(|r| r.as_str())
            .map(String::from)),
        _ => Ok(()),
    }
}

/// The ledger's side of one finished send: what it owes, and the log
/// phrase the stage prints. A send that succeeded records
/// `message.delivered` for every item it covered (a repeat after a
/// crash is tolerated). No refusal records anything — an explicit
/// `sent: false`, the core's `cancelled` kind (nothing was typed) and
/// a client-side timeout (the core may still type it) all leave the
/// message queued, so none may ever read as delivered. A dead wire is
/// the one failure that still ends the tick. A failed
/// `message.delivered` append is no exception: the settlement line
/// names the failure and the seqs that stay queued.
pub fn settle(
    dir: &Path,
    seqs: &[u64],
    answer: Result<serde_json::Value, CallError>,
) -> Result<String, CallError> {
    let answer = match answer {
        Ok(answer) => answer,
        Err(e) if sendfail::retryable(&e) => {
            let refusal = sendfail::refusal(&e);
            // A cancelled send typed nothing; a timed-out one is still
            // ambiguous, and the log must not claim otherwise.
            let outcome = if refusal.not_typed() {
                "not typed"
            } else {
                "may still be typed"
            };
            return Ok(format!("{outcome} ({}), still queued", refusal.text()));
        }
        Err(e) => return Err(e),
    };
    match send_outcome(&answer) {
        Ok(()) => {
            let mut unrecorded = Vec::new();
            let mut first_err: Option<Fail> = None;
            for seq in seqs {
                if let Err(e) = record(dir, EventKind::MessageDelivered { target: *seq }) {
                    unrecorded.push(*seq);
                    first_err.get_or_insert(e);
                }
            }
            match first_err {
                None => Ok(format!("delivered {seqs:?}")),
                Some(e) => Ok(format!(
                    "sent but delivery record failed ({}), still queued: {unrecorded:?}",
                    e.message()
                )),
            }
        }
        Err(None) => Ok("not sent (refused), still queued".to_owned()),
        Err(Some(reason)) => Ok(format!("not sent ({reason}), still queued")),
    }
}

/// Producer and director message seqs a small notice cannot join: already on
/// the wire, or stale under the same drop decision the send sweep will use.
pub(crate) fn producer_unjoinable(
    studio: &str,
    state: &StudioState,
    live: &[LiveTerminal],
    mut unjoinable: BTreeSet<u64>,
) -> BTreeSet<u64> {
    for m in &state.messages {
        if matches!(m.to.as_str(), "producer" | "director")
            && !m.delivered
            && !m.dropped
            && crate::stale::drop_reason(studio, state, live, m).is_some()
        {
            unjoinable.insert(m.seq);
        }
    }
    unjoinable
}

/// An in-flight `terminal.send`: the seqs it carries (one item, or
/// the digest's whole set) and the handle the tick collects on a
/// later pass.
pub struct InFlight {
    pub seqs: Vec<u64>,
    pub handle: JoinHandle<Result<serde_json::Value, CallError>>,
}

/// This studio's finished in-flight sends, drained for collection —
/// another studio's stays put for its own tick, whose records land
/// in its own ledger.
pub fn take_finished(
    sending: &mut BTreeMap<(String, String), InFlight>,
    studio: &str,
) -> Vec<((String, String), InFlight)> {
    let keys: Vec<(String, String)> = sending
        .iter()
        .filter(|(k, f)| k.0 == studio && f.handle.is_finished())
        .map(|(k, _)| k.clone())
        .collect();
    keys.into_iter()
        .filter_map(|k| sending.remove(&k).map(|f| (k, f)))
        .collect()
}

impl Stage {
    /// After the watch: land owed notices, collect finished sends,
    /// then offer each role's oldest queued item to `terminal.send`
    /// when its gate is open.
    pub(crate) async fn collect_finished_deliveries(
        &self,
        studio: &str,
        dir: &Path,
        state: &StudioState,
        now_ms: u64,
    ) -> Result<bool, Fail> {
        let machine = state.studio.as_ref().and_then(|s| s.machine.as_deref());
        let done = take_finished(&mut self.sending.borrow_mut(), studio);
        let collected = !done.is_empty();
        for (pair, f) in done {
            self.sent_ms.borrow_mut().insert(pair.clone(), now_ms);
            match f.handle.await {
                Ok(answer) => {
                    self.observe_machine_call(machine, &answer, now_ms);
                    let may_have_sent = match &answer {
                        Ok(v) => send_outcome(v).is_ok(),
                        Err(e) if sendfail::retryable(e) => !sendfail::refusal(e).not_typed(),
                        Err(_) => false,
                    };
                    if may_have_sent {
                        self.taint_ask(&pair.0, state, &pair.1);
                    }
                    match settle(dir, &f.seqs, answer) {
                        Ok(line) => crate::stagelog::stage_log!("{line} to {}", pair.1),
                        Err(e) => return Err(Fail::call(e)),
                    }
                }
                Err(e) => {
                    crate::stagelog::stage_log!("send to {} lost: {e}", pair.1);
                }
            }
        }
        Ok(collected)
    }

    /// Mirror any hub paths named in a stage-generated body to the machine's
    /// studio mirror, rewriting hub paths to mirror paths. Returns `Ok(None)`
    /// after marking the machine down if the bridge failed.
    async fn mirror_body(
        &self,
        dir: &Path,
        now_ms: u64,
        machine: Option<&str>,
        mirror_root: Option<&Path>,
        mut body: String,
    ) -> Result<Option<String>, Fail> {
        if let (Some(machine_name), Some(mirror)) = (machine, mirror_root) {
            let unavail = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let exec = self.tracked_exec_bridge(unavail.clone());
            let files = self.tracked_file_bridge(unavail.clone());
            let named = mirror_named_files(machine_name, &exec, &files, dir, mirror, &body).await?;
            if unavail.load(std::sync::atomic::Ordering::Relaxed) {
                self.mark_machine_down(Some(machine_name), now_ms);
                return Ok(None);
            }
            body = rewrite_notice_paths(&body, &named);
        }
        Ok(Some(body))
    }

    pub(crate) async fn deliver(
        &self,
        studio: &str,
        dir: &Path,
        state: &StudioState,
        live: &[LiveTerminal],
        now_ms: u64,
    ) -> Result<(), Fail> {
        let collected = self
            .collect_finished_deliveries(studio, dir, state, now_ms)
            .await?;
        let machine_name = state.studio.as_ref().and_then(|s| s.machine.as_deref());
        if self.is_machine_down(machine_name) {
            self.clear_coalesce_deadlines(studio);
            return Ok(());
        }
        // Rebind `state` itself whenever finished deliveries settled so
        // every pass below (`route_prompts`, `close_stale`, `trouble`,
        // `producer_inbox`, `house_rule`, `stale::drop_reason`, `nudge`,
        // and `outbox_named`) sees the post-settlement ledger and never
        // drops or re-sends an already-delivered message.
        let after_send_settle;
        let state = if collected {
            after_send_settle = crate::daemon::load_studio(dir)?;
            &after_send_settle
        } else {
            state
        };
        // An actor's prompt waiting on a director who cannot answer is
        // the person's once the grace passes (field notes 1126 §5):
        // clear the director-owned attention and re-raise it
        // `needs_user`. A reload then gives every check below the
        // ledger that carries the re-raise, never the state handed in.
        let reloaded;
        let state = if self.route_prompts(studio, dir, state, now_ms).await? {
            reloaded = crate::daemon::load_studio(dir)?;
            &reloaded
        } else {
            state
        };
        let after_close;
        let state = if crate::trouble::close_stale(dir, state)? {
            after_close = crate::daemon::load_studio(dir)?;
            &after_close
        } else {
            state
        };
        // Notices owed by this state, as ordinary queued messages —
        // the body file lands first so a crash mid-append leaves a
        // rewritable file, and `source_seq` dedups across restarts.
        let mut grew = false;

        // A machine role's notice names files it cannot read on the hub
        // (`attention/<seq>.txt`, `checks/<n>.log`, a report): those are
        // mirrored to the studio mirror and the body's hub paths rewritten to
        // the mirror first (B4 slice 5). A hub role's body is unchanged.
        let machine = state.studio.as_ref().and_then(|s| s.machine.clone());
        let base = state.studio.as_ref().and_then(|s| s.worker_dir.clone());
        let mirror_root = match (&machine, &base) {
            (Some(_), Some(base)) => Some(std::path::PathBuf::from(base).join("studio")),
            _ => None,
        };

        let mut consulted = false;
        for mut c in crate::trouble::owed(state, dir) {
            let Some(body) = self
                .mirror_body(
                    dir,
                    now_ms,
                    machine.as_deref(),
                    mirror_root.as_deref(),
                    c.body,
                )
                .await?
            else {
                self.clear_coalesce_deadlines(studio);
                return Ok(());
            };
            c.body = body;
            let source_seq = c.source_seq;
            let target = c.for_role.clone();
            if crate::trouble::queue_consult(dir, c)? {
                eprintln!("stage: consult {source_seq} (for {target}) queued for supervisor");
                grew = true;
                consulted = true;
            }
        }
        let after_trouble;
        let state = if consulted {
            after_trouble = crate::daemon::load_studio(dir)?;
            &after_trouble
        } else {
            state
        };

        let producer_in_flight: BTreeSet<u64> = self
            .sending
            .borrow()
            .iter()
            .filter(|(k, _)| k.0 == studio && matches!(k.1.as_str(), "producer" | "director"))
            .flat_map(|(_, f)| f.seqs.iter().copied())
            .collect();
        let producer_unjoinable = producer_unjoinable(studio, state, live, producer_in_flight);
        let inbox = crate::producer_inbox::select_with_unjoinable(
            state,
            dir,
            notices::owed(state, dir),
            &producer_unjoinable,
        );
        let terminal_release = inbox.terminal_release;
        for n in inbox.queue {
            let Some(body) = self
                .mirror_body(
                    dir,
                    now_ms,
                    machine.as_deref(),
                    mirror_root.as_deref(),
                    n.body,
                )
                .await?
            else {
                self.clear_coalesce_deadlines(studio);
                return Ok(());
            };
            let dest = format!("messages/{}-{}.md", n.source_seq, n.label);
            let path = dir.join(&dest);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| Fail::refused(format!("notice file: {e}")))?;
            }
            std::fs::write(&path, &body).map_err(|e| Fail::refused(format!("notice file: {e}")))?;
            eprintln!(
                "stage: notice {} ({}) queued for {}",
                n.source_seq, n.label, n.to
            );
            record(
                dir,
                EventKind::MessageQueued {
                    to: n.to,
                    file: Some(dest),
                    purpose: None,
                    source_seq: Some(n.source_seq),
                    about: None,
                    for_role: None,
                    prompt: None,
                },
            )?;
            grew = true;
        }
        // Consume the terminal epoch only after every notice selected
        // for this pass has its body file and queue event. A crash or
        // write failure can then retry the batch rather than strand it.
        if let Some(close) = terminal_release {
            crate::producer_inbox::mark_released(dir, close)
                .map_err(|e| Fail::refused(format!("producer inbox marker: {e}")))?;
        }
        let hr_base = (!self.base.as_os_str().is_empty())
            .then(|| self.base.clone())
            .or_else(|| crate::repo_note::state_dir_from_studio_dir(dir));
        if let Some(hr_base) = hr_base {
            for n in crate::house_rule::owed_studio_notices(&hr_base, studio, state, live)? {
                let path = dir.join(&n.dest);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| Fail::refused(format!("house-rules file: {e}")))?;
                }
                std::fs::write(&path, &n.body)
                    .map_err(|e| Fail::refused(format!("house-rules file: {e}")))?;
                record(
                    dir,
                    EventKind::MessageQueued {
                        to: n.role.clone(),
                        file: Some(n.dest),
                        purpose: Some("house_rules".into()),
                        source_seq: None,
                        about: None,
                        for_role: None,
                        prompt: None,
                    },
                )?;
                crate::house_rule::record_studio_role_revision(
                    &hr_base, studio, &n.role, n.revision,
                )?;
                grew = true;
            }
        }

        // A queued notice whose source no longer stands is recorded
        // dropped — the ledger keeps the skip, nobody is told. A send
        // already in flight is exempt: it cannot be un-sent.
        let in_flight: BTreeSet<u64> = self
            .sending
            .borrow()
            .iter()
            .filter(|(k, _)| k.0 == studio)
            .flat_map(|(_, f)| f.seqs.iter().copied())
            .collect();
        let dropped: Vec<(u64, &'static str)> = state
            .messages
            .iter()
            .filter(|m| !m.delivered && !m.dropped && !in_flight.contains(&m.seq))
            .filter_map(|m| stale::drop_reason(studio, state, live, m).map(|r| (m.seq, r)))
            .collect();
        for (seq, reason) in &dropped {
            record(
                dir,
                EventKind::MessageDropped {
                    target: *seq,
                    reason: (*reason).into(),
                },
            )?;
            crate::stagelog::stage_log!("message {seq} dropped: {reason}");
        }

        // Owed steps the idle owner has not run: nudge once, then
        // escalate — the messages join the same outbox below. When
        // this pass queued mail or dropped any, reload so the drops
        // count as gone and the queues as undelivered — both keep
        // their owner off the idle list.
        let fresh;
        let state = if grew || !dropped.is_empty() {
            fresh = crate::daemon::load_studio(dir)?;
            &fresh
        } else {
            state
        };
        self.nudge(studio, dir, state, live, now_ms)?;

        // A machine studio's role reads its messages and reports under
        // the studio mirror, not the hub studio dir (B4 slice 4): each
        // queued file is copied to the mirror before the send names it,
        // and the line names the mirror path. A hub role's `name_dir` is
        // the hub studio dir — unchanged.
        let machine = state.studio.as_ref().and_then(|s| s.machine.clone());
        let base = state.studio.as_ref().and_then(|s| s.worker_dir.clone());
        let name_dir = match (&machine, &base) {
            (Some(_), Some(base)) => Path::new(base).join("studio"),
            _ => dir.to_path_buf(),
        };
        // Every deadline this studio held is re-recorded below or dropped
        // — a batch that went, a gate that closed and an empty outbox all
        // release the daemon's expiry tick.
        self.coalesce_deadlines
            .borrow_mut()
            .retain(|k, _| k.0 != studio);
        for mut out in outbox_named(state, dir, &name_dir) {
            let pair = (studio.to_string(), out.role.clone());
            let Some(name) = reconcile::terminal_name(studio, &out.role) else {
                continue;
            };
            if !live.iter().any(|t| t.name == name) {
                continue;
            }
            let role = state.roles.get(&out.role);
            let rate_blocked = crate::queue_status::role_delivery_blocked(
                state,
                &out.role,
                self.rate_pace.borrow().contains_key(&pair),
            );
            if rate_blocked {
                continue;
            }
            let gate = Gate {
                live: role.is_some_and(|r| r.live),
                work: self.work.borrow().get(&pair).copied(),
                screen: self.screens.borrow().get(&pair).cloned(),
                role_since_ms: role.map(|r| r.since_ms).unwrap_or(0),
                in_flight: self.sending.borrow().contains_key(&pair),
                sent_ms: self.sent_ms.borrow().get(&pair).copied(),
            };
            if !gate_open(&gate, now_ms) {
                continue;
            }
            // S7-4a: a `Waiting` role's notice waits out the window so a
            // burst lands as one digest. The deadline is what the daemon's
            // expiry tick sleeps to; the send happens on a later tick.
            if let Some(wait_ms) = coalesce_wait_ms(state, &out.items, now_ms) {
                self.coalesce_deadlines
                    .borrow_mut()
                    .insert(pair, now_ms.saturating_add(wait_ms));
                continue;
            }
            self.coalesce_deadlines.borrow_mut().remove(&pair);
            // A single stage notice wakes through its own pre-send wrapper
            // (`messages/wake-<seq>.md`) so the archived source file is
            // never rewritten. A `prompt`/`house_rules` notice is the stage's
            // own words and stays verbatim; a one-item batch of one is not
            // worth a second file.
            if out.items.len() == 1 && !verbatim(&out.items[0]) {
                let seq = out.items[0].seq();
                let file = format!("messages/wake-{seq}.md");
                let from = match &out.items[0] {
                    OutItem::Message(m) => m.from.clone(),
                    OutItem::Report(r) => r.from.clone(),
                };
                out.text = format!(
                    "[backlot] {from} → {}: read {}",
                    out.role,
                    name_dir.join(&file).display()
                );
                out.digest = Some(file);
            }
            // The pre-send file lands before the send names it — the
            // stale sweep has already run, so its items are all live. The
            // `## Studio delta` footer orients the role without a status
            // call (S7-4a); a body that already carries one keeps it once.
            if let Some(file) = &out.digest {
                let path = dir.join(file);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| Fail::refused(format!("digest file: {e}")))?;
                }
                let body = crate::wake_digest::attach_to(
                    state,
                    Some(dir),
                    &out.role,
                    digest::body_named(&out.items, dir, &name_dir),
                );
                std::fs::write(&path, body)
                    .map_err(|e| Fail::refused(format!("digest file: {e}")))?;
            }
            // A machine role's files go to the mirror before the send.
            // The copy blocks on the file bridge, so it runs off-thread —
            // the `machine.exec` rule.
            if let (Some(machine_name), Some(_base)) = (&machine, &base) {
                let hub = dir.to_path_buf();
                let mirror_root = name_dir.clone();
                let machine_name = machine_name.clone();
                let unavail = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let exec = self.tracked_exec_bridge(unavail.clone());
                let files = self.tracked_file_bridge(unavail.clone());
                let items = out.items.clone();
                let digest = out.digest.clone();
                tokio::task::spawn_blocking(move || {
                    mirror_outbound(
                        &machine_name,
                        &exec,
                        &files,
                        &hub,
                        &mirror_root,
                        &items,
                        digest.as_deref(),
                    )
                })
                .await
                .map_err(|e| Fail::refused(format!("mirror task: {e}")))?;
                if unavail.load(std::sync::atomic::Ordering::Relaxed) {
                    self.mark_machine_down(machine.as_deref(), now_ms);
                    // Deadlines recorded earlier in this scan belong to a
                    // batch that cannot go out now; the next tick re-records
                    // them once the bridge answers again.
                    self.clear_coalesce_deadlines(studio);
                    break;
                }
            }
            let send = self.driver.send_handle(&self.client);
            let address = live
                .iter()
                .find(|t| t.name == name)
                .map(|t| t.address.clone())
                .unwrap_or_default();
            let text = out.text.clone();
            let handle = tokio::spawn(async move { send(address, text, SEND_DEADLINE).await });
            self.sending.borrow_mut().insert(
                pair,
                InFlight {
                    seqs: out.items.iter().map(OutItem::seq).collect(),
                    handle,
                },
            );
            match &out.digest {
                Some(f) if out.items.len() > 1 => eprintln!(
                    "stage: sending {f} ({} items) to {}",
                    out.items.len(),
                    out.role
                ),
                Some(f) => eprintln!("stage: sending {f} to {}", out.role),
                None => eprintln!(
                    "stage: sending message {} to {}",
                    out.items[0].seq(),
                    out.role
                ),
            }
        }
        Ok(())
    }
}
