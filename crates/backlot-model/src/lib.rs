//! `backlot-model`: the studio ledger's event model. Pure data and
//! reductions over it — no I/O, no async, no clocks. The store stamps
//! `seq`/`ts_ms`; everything here is deterministic.
//!
//! - [`event`]: event types as in `docs/studio/ledger.md`.
//! - [`state`]: the reduced [`StudioState`], `apply` and `replay`.
//! - [`validate`]: append-time rules; refused events get a `Refusal`.
//! - [`correct`]: which fields a `correction` event changes in the view.
//! - [`records`]: per-actor records across studios (D4, D8).
//! - [`casting`]: candidates joined against those records for one
//!   task's kind — factual history only, never a score (L3, D8).
//! - [`steps`]: the next steps each role owes, derived from state (S9a).
//! - [`hollywood`]: the overseer's own ledger — cards, headlines,
//!   messages — its own kinds so no studio list or rule sees it.

pub mod acceptance_lint;
pub mod attention;
pub mod budget;
pub mod caps;
pub mod cast;
mod cast_diff;
mod cast_file;
pub mod casting;
pub mod coach;
pub mod compaction;
pub mod correct;
pub mod decisions;
pub mod design;
mod design_reduce;
pub mod design_steps;
mod design_validate;
pub mod event;
mod event_unknown;
pub mod follow_up;
pub mod guard_snapshot;
pub mod hollywood;
mod hollywood_snapshot;
mod hollywood_state;
mod hollywood_summary;
pub mod hollywood_switch;
mod hollywood_validate;
pub mod house_rules;
pub mod lease_wire;
pub mod limits;
pub mod members;
pub mod metrics;
pub mod park;
pub mod permit;
pub mod progress;
pub mod protected_paths;
pub mod push_policy;
pub mod recast;
pub mod records;
pub mod redact;
mod redact_spans;
pub mod reduce;
pub mod refusal;
pub mod repo_notes;
pub mod req_catalog;
pub mod req_read;
pub mod req_results;
pub mod req_wire;
pub mod role_wire;
pub mod roles;
pub mod skill_summary;
pub mod state;
pub mod steps;
pub mod studio_exchange;
pub mod summary;
mod summary_build;
pub mod supervise;
pub mod task_reduce;
pub mod tier;
pub mod usage;
pub mod validate;
pub mod wanted;

pub use event::{ActorIdentity, Event, EventBy, EventKind, NewEvent, Usage, UsageTotals};
pub use follow_up::{FollowUpCategory, FollowUpSpec};
pub use records::{ActorRecord, StudioLog, records};
pub use state::{StudioState, TaskStatus, apply, replay};
pub use validate::{Refusal, validate};

/// Pure event/state builders shared by this crate's tests and other
/// crates' unit tests. Not part of the ledger surface.
#[doc(hidden)]
pub mod testkit;

/// The ledger schema version and forward-migration pipeline.
pub mod migrate;

#[cfg(test)]
mod account_summary_tests;
#[cfg(test)]
mod budget_tests;
#[cfg(test)]
mod cap_tests;
#[cfg(test)]
mod cards_hardening_tests;
#[cfg(test)]
mod cast_tests;
#[cfg(test)]
mod casting_tests;
#[cfg(test)]
mod checks_tests;
#[cfg(test)]
mod coach_tests;
#[cfg(test)]
mod decision_tests;
#[cfg(test)]
mod design_gate_steps_tests;
#[cfg(test)]
mod design_gate_validate_tests;
#[cfg(test)]
mod design_summary_tests;
#[cfg(test)]
mod design_tests;
#[cfg(test)]
mod design_validate_tests;
#[cfg(test)]
mod digest_tests;
#[cfg(test)]
mod expect_checks_tests;
#[cfg(test)]
mod follow_up_gate_tests;
#[cfg(test)]
mod follow_up_testkit;
#[cfg(test)]
mod follow_up_tests;
#[cfg(test)]
mod guard_snapshot_tests;
#[cfg(test)]
mod halt_validate_tests;
#[cfg(test)]
mod hollywood_card_tests;
#[cfg(test)]
mod hollywood_setup_tests;
#[cfg(test)]
mod hollywood_summary_tests;
#[cfg(test)]
mod hollywood_switch_tests;
#[cfg(test)]
mod hollywood_tests;
#[cfg(test)]
mod hollywood_validate_tests;
#[cfg(test)]
mod house_rules_tests;
#[cfg(test)]
mod launch_telemetry_tests;
#[cfg(test)]
mod limits_tests;
#[cfg(test)]
mod loop_tests;
#[cfg(test)]
mod member_add_tests;
#[cfg(test)]
mod metrics_design_tests;
#[cfg(test)]
mod metrics_scorecard_tests;
#[cfg(test)]
mod metrics_supervision_tests;
#[cfg(test)]
mod metrics_test_fx;
#[cfg(test)]
mod metrics_tests;
#[cfg(test)]
mod metrics_tokens_tests;
#[cfg(test)]
mod metrics_wakes_tests;
#[cfg(test)]
mod migrate_tests;
#[cfg(test)]
mod park_tests;
#[cfg(test)]
mod permit_tests;
#[cfg(test)]
mod priority_tests;
#[cfg(test)]
mod progress_tests;
#[cfg(test)]
mod prompt_advice_tests;
#[cfg(test)]
mod readonly_audit_tests;
#[cfg(test)]
mod recast_tests;
#[cfg(test)]
mod records_extra_tests;
#[cfg(test)]
mod records_tests;
#[cfg(test)]
mod reopen_tests;
#[cfg(test)]
mod req_read_tests;
#[cfg(test)]
mod req_wire_tests;
#[cfg(test)]
mod restart_tests;
#[cfg(test)]
mod roles_tests;
#[cfg(test)]
mod state_last_event_tests;
#[cfg(test)]
mod state_tests;
#[cfg(test)]
mod steps_tests;
#[cfg(test)]
mod studio_exchange_tests;
#[cfg(test)]
mod studio_hold_tests;
#[cfg(test)]
mod studio_kind_tests;
#[cfg(test)]
mod summary_standby_tests;
#[cfg(test)]
mod summary_tests;
#[cfg(test)]
mod supervisor_tests;
#[cfg(test)]
mod tier_tests;
#[cfg(test)]
mod unknown_tests;
#[cfg(test)]
mod usage_tests;
#[cfg(test)]
mod validate_delete_tests;
#[cfg(test)]
mod validate_extra_tests;
#[cfg(test)]
mod validate_tests;
#[cfg(test)]
mod worker_tests;
