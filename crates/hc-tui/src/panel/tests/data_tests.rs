//! Reading `backlot` out of the view: soft failures only, the
//! per-machine aggregate and the stage's live check.
use super::summary_json;
use crate::panel::data::{
    local_summary, next_step, report_pending, stage_running, stage_running_at, studio_label,
    summaries, valid_lease_at,
};
use hc_proto::watch::{DocKey, Document, View};

fn view_with_document(value: serde_json::Value) -> View {
    let mut view = View::default();
    view.documents_mut().insert(
        DocKey {
            machine: None,
            name: "backlot".into(),
        },
        Document {
            value,
            ..Document::default()
        }
        .into(),
    );
    view
}

#[test]
fn a_missing_document_is_no_studios() {
    assert!(summaries(&View::default()).is_empty());
}

#[test]
fn an_empty_machines_answer_reads_as_no_added_machines() {
    // 0.1.21 and later always send `terminal.list`'s `machines`; an
    // empty list means "no machines", not "no information". The
    // studio's list is the local document either way, and an absent
    // list (an older core) reads the same.
    let mut answered = view_with_document(summary_json());
    answered.machines = Some(Vec::new());
    let machines = summaries(&answered);
    assert_eq!(machines.len(), 1);
    assert_eq!(machines[0].machine, None);
    let unanswered = view_with_document(summary_json());
    assert_eq!(summaries(&unanswered).len(), 1);
    // The panel's rows say "no studios" only when no document parsed —
    // never an error row for the empty answer.
    let rows = crate::panel::rows::rows(
        &machines,
        |_| true,
        |_| true,
        &crate::panel::Panel::new(),
        crate::panel::PanelMode::Collapsed,
        None,
        24,
    );
    assert!(
        rows.iter().all(|row| matches!(
            row,
            crate::panel::rows::Row::Title
                | crate::panel::rows::Row::Strip { .. }
                | crate::panel::rows::Row::StripRole { .. }
        )),
        "{rows:?}"
    );
}

#[test]
fn a_malformed_document_is_no_studios() {
    let view = view_with_document(serde_json::json!({"not": "a summary"}));
    assert!(summaries(&view).is_empty());
}

#[test]
fn a_wrong_schema_is_no_studios() {
    let mut value = summary_json();
    value["schema"] = "backlot/2".into();
    let view = view_with_document(value);
    assert!(summaries(&view).is_empty());
}

#[test]
fn a_machine_scoped_document_is_not_this_cores() {
    let mut view = View::default();
    view.documents_mut().insert(
        DocKey {
            machine: Some("host-a".into()),
            name: "backlot".into(),
        },
        Document {
            value: summary_json(),
            ..Document::default()
        }
        .into(),
    );
    // The document never counts as this core's — it lands as the
    // machine's own row even without a `machine.list` entry.
    assert!(local_summary(&view).is_none());
    let machines = summaries(&view);
    assert_eq!(machines.len(), 1);
    assert_eq!(machines[0].machine.as_deref(), Some("host-a"));
}

#[test]
fn an_unknown_work_state_reads_as_waiting() {
    let mut value = summary_json();
    value["studios"][0]["roles"][0]["work"] = "teleporting".into();
    let view = view_with_document(value);
    let summary = local_summary(&view).expect("the rest still parses");
    let producer = summary.studios[0]
        .roles
        .iter()
        .find(|r| r.role == "producer")
        .unwrap();
    assert_eq!(producer.work, Some(backlot_model::summary::Work::Waiting));
}

#[test]
fn a_remote_document_qualifies_its_role_terminals() {
    let mut view = View::default();
    view.documents_mut().insert(
        DocKey {
            machine: Some("host-b".into()),
            name: "backlot".into(),
        },
        Document {
            value: summary_json(),
            ..Document::default()
        }
        .into(),
    );
    let machines = summaries(&view);
    let producer = &machines[0].summary.studios[0].roles[0];
    assert_eq!(producer.terminal.as_deref(), Some("host-b/t1"));
}

#[test]
fn stage_running_needs_a_live_named_terminal() {
    let mut view = View::default();
    assert!(!stage_running(&view, None));
    let mut stage = crate::sidebar::fixture::term("t9");
    stage.name = Some("backlot-stage".into());
    stage.state = "live".into();
    view.inventory_mut().replace(1, vec![stage.clone()]);
    assert!(stage_running(&view, None));
    // A finished stage terminal does not count.
    stage.state = "finished".into();
    view.inventory_mut().replace(1, vec![stage]);
    assert!(!stage_running(&view, None));
}

#[test]
fn stage_running_is_per_machine() {
    let mut view = View::default();
    let mut remote = crate::sidebar::fixture::term("host-b/t9");
    remote.name = Some("backlot-stage".into());
    remote.state = "live".into();
    view.inventory_mut().replace(1, vec![remote]);
    assert!(stage_running(&view, Some("host-b")));
    assert!(!stage_running(&view, None));
    assert!(!stage_running(&view, Some("host-a")));
}

#[test]
fn report_pending_is_a_ready_studio_still_owing_its_wrap_report() {
    // R3-3: `ready_to_finish` plus `next == "node report …"` — the
    // director's wrap-up has not landed yet. Every other shape is
    // calm: the offer alone is no warning.
    let mut value = summary_json();
    value["studios"][0]["ready_to_finish"] = true.into();
    value["studios"][0]["next"] = "node report — director".into();
    let mut summary: backlot_model::summary::Summary = serde_json::from_value(value).unwrap();
    assert!(report_pending(&summary.studios[0]));
    summary.studios[0].next = Some("review delivery 2 — director".into());
    assert!(!report_pending(&summary.studios[0]));
    summary.studios[0].next = Some("node report — director".into());
    summary.studios[0].ready_to_finish = false;
    assert!(!report_pending(&summary.studios[0]));
}

#[test]
fn a_remote_studio_names_its_machine_even_on_a_single_machine_lot() {
    // R3-N1: `· host-b` is the only cue its terminals run off-core —
    // it never waits for a second machine to earn the label. The
    // local name still reads only while the aggregate spans.
    let remote = studio_label("beta-tools", Some("host-b"), Some("Local"), false);
    assert_eq!(remote.full, "beta-tools · host-b");
    // The fit ladder keeps the machine while it shrinks — `@`
    // first, then the id truncates inside `id@mach…`.
    assert_eq!(remote.fit(16), "beta-tools@host…");
    assert_eq!(remote.fit(15), "beta-too…@host…");
    let local = studio_label("acme-shop", None, Some("Local"), false);
    assert_eq!(local.full, "acme-shop");
    let spanned = studio_label("acme-shop", None, Some("Local"), true);
    assert_eq!(spanned.full, "acme-shop · Local");
}

/// The studio's own next step: no requirement, tasks in review, all
/// accepted, nothing otherwise, and never on a finished studio.
#[test]
fn the_next_step_reads_the_studios_state() {
    let value = summary_json();
    let mut studio: backlot_model::summary::StudioSummary =
        serde_json::from_value(value["studios"][0].clone()).unwrap();
    assert_eq!(next_step(&studio), None);
    studio.requirement_version = 0;
    assert_eq!(next_step(&studio), Some("tell the producer what to build"));
    studio.requirement_version = 1;
    studio.open_reviews = 1;
    assert_eq!(next_step(&studio), Some("director reviewing"));
    studio.open_reviews = 0;
    studio.tasks_total = 2;
    studio.tasks_done = 2;
    assert_eq!(next_step(&studio), Some("finish (f)"));
    studio.state = "finished".into();
    assert_eq!(next_step(&studio), None);
}

/// A held director step plus the producer's open ask renders the ask
/// on the producer and no stale `needs you` on the director — even if
/// the document was written in the beat before the stage cleared the
/// now-held `owed` attention.
#[test]
fn a_held_owed_attention_never_outranks_the_producers_open_ask() {
    let mut value = summary_json();
    value["studios"][0]["next"] = "unblock t1 — director, waiting on your answer to ask #7".into();
    value["studios"][0]["waiting"] = 1.into();
    value["studios"][0]["roles"][0]["asks"] = "may I use the existing shop?".into();
    value["studios"][0]["roles"][1]["attention"] = "owed".into();
    value["studios"][0]["roles"][1]["attention_class"] = "needs_you".into();
    value["studios"][0]["roles"][1]["attention_seq"] = 9.into();
    value["studios"][0]["roles"][1]["attention_detail"] =
        "unblock t1 still owed: backlot task resume --task t1 --reason <r>".into();
    let view = view_with_document(value);
    let summary = local_summary(&view).expect("summary parses");
    let studio = &summary.studios[0];
    let producer = studio.roles.iter().find(|r| r.role == "producer").unwrap();
    let director = studio.roles.iter().find(|r| r.role == "director").unwrap();
    assert_eq!(
        crate::studio::glyphs::Person::of(producer),
        crate::studio::glyphs::Person::Asks
    );
    assert_ne!(
        crate::studio::glyphs::Person::of(director),
        crate::studio::glyphs::Person::NeedsYou
    );
}

/// Only the held step's own raise is normalized away: an `owed` raise
/// for another step the same role owes still reads `needs you`.
#[test]
fn an_owed_raise_for_another_step_still_needs_you() {
    let mut value = summary_json();
    value["studios"][0]["next"] = "unblock t1 — director, waiting on your answer to ask #7".into();
    value["studios"][0]["waiting"] = 1.into();
    value["studios"][0]["roles"][1]["attention"] = "owed".into();
    value["studios"][0]["roles"][1]["attention_class"] = "needs_you".into();
    value["studios"][0]["roles"][1]["attention_seq"] = 9.into();
    value["studios"][0]["roles"][1]["attention_detail"] =
        "review t2 still owed: backlot review --task t2 --delivery 1".into();
    let view = view_with_document(value);
    let summary = local_summary(&view).expect("summary parses");
    let studio = &summary.studios[0];
    let director = studio.roles.iter().find(|r| r.role == "director").unwrap();
    assert_eq!(
        crate::studio::glyphs::Person::of(director),
        crate::studio::glyphs::Person::NeedsYou
    );
    assert_eq!(studio.waiting, 1);
}

#[test]
fn stage_running_recognizes_fresh_backlot_lease_without_terminal() {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let mut view = View::default();
    view.documents_mut().insert(
        DocKey {
            machine: None,
            name: "backlot-lease".into(),
        },
        Document {
            value: serde_json::json!({
                "v": 1,
                "session": "backlot",
                "pid": 4242,
                "renewed_ms": now_ms,
                "ttl_ms": 20_000
            }),
            version: 1,
            ..Document::default()
        }
        .into(),
    );
    assert!(stage_running(&view, None));
}

fn lease_view(machine: Option<&str>, value: serde_json::Value, error: Option<&str>) -> View {
    let mut view = View::default();
    view.documents_mut().insert(
        DocKey {
            machine: machine.map(str::to_owned),
            name: backlot_model::lease_wire::LEASE_DOC_NAME.into(),
        },
        Document {
            value,
            error: error.map(str::to_owned),
            ..Document::default()
        }
        .into(),
    );
    view
}

fn sample_lease_value(renewed_ms: u64, ttl_ms: u64) -> serde_json::Value {
    serde_json::json!({
        "v": backlot_model::lease_wire::LEASE_SCHEMA,
        "session": "studio-a",
        "pid": 4242,
        "renewed_ms": renewed_ms,
        "ttl_ms": ttl_ms,
    })
}

#[test]
fn stage_running_at_fails_closed_on_invalid_and_expired_leases() {
    use backlot_model::lease_wire::{LEASE_FUTURE_SKEW_MS, LEASE_MAX_TTL_MS};
    use serde_json::json;

    let now = 500_000u64;
    assert!(!stage_running_at(&View::default(), None, now));
    let cases = [
        ("null value", json!(null), None, false),
        (
            "doc read error",
            sample_lease_value(now, 20_000),
            Some("doc read failed"),
            false,
        ),
        ("missing fields", json!({"v": 1}), None, false),
        (
            "bad schema",
            json!({"v": 2, "session": "s", "pid": 1, "renewed_ms": now, "ttl_ms": 20_000}),
            None,
            false,
        ),
        (
            "blank session",
            json!({"v": 1, "session": "  ", "pid": 1, "renewed_ms": now, "ttl_ms": 20_000}),
            None,
            false,
        ),
        ("zero ttl", sample_lease_value(now, 0), None, false),
        (
            "max ttl",
            sample_lease_value(now, LEASE_MAX_TTL_MS),
            None,
            true,
        ),
        (
            "over max ttl",
            sample_lease_value(now, LEASE_MAX_TTL_MS + 1),
            None,
            false,
        ),
        (
            "skew ok",
            sample_lease_value(now + LEASE_FUTURE_SKEW_MS, 20_000),
            None,
            true,
        ),
        (
            "skew exceeded",
            sample_lease_value(now + LEASE_FUTURE_SKEW_MS + 1, 20_000),
            None,
            false,
        ),
    ];
    for (label, value, err, expected) in cases {
        assert_eq!(
            stage_running_at(&lease_view(None, value, err), None, now),
            expected,
            "{label}"
        );
    }

    let timed = lease_view(Some("host-b"), sample_lease_value(100_000, 20_000), None);
    assert!(valid_lease_at(&timed, Some("host-b"), 120_000).is_some());
    assert!(stage_running_at(&timed, Some("host-b"), 120_000));
    assert!(!stage_running_at(&timed, Some("host-b"), 120_001));
    assert!(!stage_running_at(&timed, None, 100_000));

    // `server_stopped` requires both `backlot-cat` and non-live producer.
    let mut cat_stopped = lease_view(None, sample_lease_value(now, 0), None);
    assert!(!crate::panel::data::server_stopped(&cat_stopped, None));
    cat_stopped.documents_mut().insert(
        DocKey {
            machine: None,
            name: backlot_model::req_wire::CAT_DOC_NAME.into(),
        },
        Document {
            value: serde_json::json!({"v": 1, "session": "studio-a", "studios": []}),
            ..Document::default()
        }
        .into(),
    );
    assert!(crate::panel::data::server_stopped(&cat_stopped, None));
}
