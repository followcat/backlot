//! B1b server-mode Reader E2E tests: full `App` dispatch through
//! `run_action` -> `MemDocs` / `spawn_doc_core_with` -> `on_action_reply` ->
//! read-only `CardView` Reader across paginated reads, refusals, `etag`
//! drift, and `TestBackend` rendering.

use std::sync::{Arc, Mutex};

use backlot_model::req_read::{ReadPage, page as read_page};
use backlot_model::req_wire::{ReadView, ReqAction, ResAck};
use hc_proto::watch::Document;
use hc_vt::Key;
use serde_json::json;

use super::server_doc_fake::{MemDocs, summary_json};
use super::server_studio_ops::{key, ok_ack, queued, seed, server_app};
use super::*;
use crate::hollywood::{CardView, LayerMode, ReaderKind, ReaderMeta, ReaderOrigin};
use crate::studio::StudioKey;
use crate::studio_cmds;

fn reader_app(store: Arc<Mutex<MemDocs>>) -> App {
    let mut app = server_app(store);
    let mut doc = summary_json();
    doc["hollywood"] = json!({
        "state": "live",
        "runner": "agent-a",
        "model": "model-h",
        "cards": [],
        "exchange": [
            {
                "seq": 12,
                "who": "hollywood",
                "to": "user",
                "text": "Studio acme-shop delivered T1",
                "file": "reports/12-hollywood.md",
                "ts_ms": 1_700_000_000_000u64
            }
        ]
    });
    doc["studios"][0]["exchange"] = json!([
        {
            "seq": 4,
            "who": "producer",
            "kind": "report",
            "text": "Task t1 report ready",
            "file": "reports/4-t1.md",
            "ts_ms": 1_700_000_005_000u64
        }
    ]);
    app.view.documents_mut().insert(
        super::studio::doc_key(),
        Document {
            value: doc,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    app.hollywood.mode = LayerMode::Expanded;
    app
}

fn push_pages(store: &Arc<Mutex<MemDocs>>, full: &str) {
    let mut acks = Vec::new();
    let mut offset = 0u64;
    loop {
        let p = read_page(full, offset).unwrap();
        let next = offset + p.text.len() as u64;
        let done = next >= p.total;
        acks.push(ok_ack(serde_json::to_value(p).unwrap()));
        if done {
            break;
        }
        offset = next;
    }
    assert!(
        acks.len() >= 2,
        "expected multi-page payload, got {} pages",
        acks.len()
    );
    seed(store, "read", acks);
}

fn push_single(store: &Arc<Mutex<MemDocs>>, full: &str) {
    let p = read_page(full, 0).unwrap();
    assert_eq!(p.text.len() as u64, p.total, "expected single page");
    seed(
        store,
        "read",
        vec![ok_ack(serde_json::to_value(p).unwrap())],
    );
}

async fn run_view(app: &mut App, action: crate::action::Action) {
    app.run_action(action);
    let reply = app.action_rx.recv().await.unwrap();
    app.on_action_reply(reply);
}

fn capture_frame(label: &str, app: &mut App, w: u16, h: u16) -> String {
    let backend = draw_to(app, w, h);
    let lines = screen_lines(&backend);
    assert_eq!(lines.len(), h as usize);
    let rendered = lines.join("\n");
    println!("=== {label} ({w}x{h}) ===\n{rendered}\n=== END {label} ===");
    rendered
}

#[tokio::test]
async fn server_reader_hollywood_show_stitches_pages_and_is_read_only() {
    let store = Arc::new(Mutex::new(MemDocs::default()));
    let mut app = reader_app(store.clone());
    let full: String = (0..900)
        .map(|i| format!("- exchange line {i:03}: studio acme-shop green on host-a\n"))
        .collect();
    push_pages(&store, &full);

    run_view(&mut app, studio_cmds::hollywood_exchange(12, false)).await;

    let reqs = queued(&store);
    assert_eq!(reqs.len(), 2, "2 pages fetched sequentially");
    assert_eq!(
        reqs[0].0,
        ReqAction::Read {
            view: ReadView::HollywoodShow { seq: 12 },
            offset: 0,
        }
    );
    let ReqAction::Read {
        offset: second_off, ..
    } = &reqs[1].0
    else {
        panic!("expected second Read page");
    };
    assert!(*second_off > 0);

    let view = app.hollywood.view.as_ref().expect("CardView opened");
    assert_eq!(view.card, None);
    assert_eq!(view.title, "hollywood #12");
    assert_eq!(view.meta.kind, ReaderKind::Report);
    assert_eq!(view.raw_body, full);
    assert_eq!(view.lines.len(), 900);

    let sent_before = queued(&store).len();
    key(&mut app, Key::Char('a'));
    key(&mut app, Key::Char('x'));
    assert_eq!(
        queued(&store).len(),
        sent_before,
        "a/x must be inert on read-only view"
    );
    assert!(app.hollywood.view.is_some());

    key(&mut app, Key::Char('j'));
    assert_eq!(app.hollywood.view.as_ref().unwrap().scroll, 1);

    key(&mut app, Key::Escape);
    assert!(app.hollywood.view.is_none());
}

#[tokio::test]
async fn server_reader_report_design_plan_and_records_open_card_view() {
    let store = Arc::new(Mutex::new(MemDocs::default()));
    let mut app = reader_app(store.clone());
    let acme = StudioKey::local("acme-shop");

    let report_body: String = (0..900)
        .map(|i| format!("- report item {i:03}: verified alice staging build on host-a\n"))
        .collect();
    push_pages(&store, &report_body);
    run_view(
        &mut app,
        studio_cmds::report_show(&acme, 4, "reports/4-t1.md"),
    )
    .await;
    let view = app.hollywood.view.as_ref().expect("report CardView");
    assert_eq!(view.card, None);
    assert_eq!(view.title, "acme-shop #4");
    assert_eq!(view.meta.kind, ReaderKind::Report);
    assert_eq!(view.raw_body, report_body);
    key(&mut app, Key::Escape);
    assert!(app.hollywood.view.is_none());

    let design_body = "# Final v6\n\n## Scope\n- Paginated server reads\n- Containment checks\n";
    push_single(&store, design_body);
    run_view(
        &mut app,
        studio_cmds::design_show(&acme, "design/v6-final.md"),
    )
    .await;
    let view = app.hollywood.view.as_ref().expect("design CardView");
    assert_eq!(view.card, None);
    assert_eq!(view.title, "Design");
    assert_eq!(view.meta.kind, ReaderKind::Design);
    assert_eq!(view.raw_body, design_body);
    key(&mut app, Key::Escape);

    let plan_body = "# Plan milestone 1\n\n- Implement reader checks\n";
    push_single(&store, plan_body);
    run_view(&mut app, studio_cmds::design_show(&acme, "plan/1-plan.md")).await;
    let view = app.hollywood.view.as_ref().expect("plan CardView");
    assert_eq!(view.card, None);
    assert_eq!(view.meta.kind, ReaderKind::Req);
    assert_eq!(view.raw_body, plan_body);
    key(&mut app, Key::Escape);

    let records_body = "t1  done  actor-alice  reports/t1.md\n";
    push_single(&store, records_body);
    run_view(&mut app, studio_cmds::records(&acme)).await;
    let view = app.hollywood.view.as_ref().expect("records CardView");
    assert_eq!(view.card, None);
    assert_eq!(view.title, "records acme-shop");
    assert_eq!(view.meta.kind, ReaderKind::Records);
    assert_eq!(view.raw_body, records_body);

    let reqs = queued(&store);
    assert!(matches!(
        reqs.last(),
        Some((
            ReqAction::Read {
                view: ReadView::Records { studio, json: false, kind: None },
                offset: 0,
            },
            None,
        )) if studio == "acme-shop"
    ));

    let sent_before = reqs.len();
    key(&mut app, Key::Char('a'));
    key(&mut app, Key::Char('x'));
    assert_eq!(queued(&store).len(), sent_before);
    key(&mut app, Key::Escape);
    assert!(app.hollywood.view.is_none());
}

#[tokio::test]
async fn server_reader_refusal_and_etag_drift_clear_loading_without_stuck_view() {
    let store = Arc::new(Mutex::new(MemDocs::default()));
    let mut app = reader_app(store.clone());
    let acme = StudioKey::local("acme-shop");

    seed(
        &store,
        "read",
        vec![ResAck::err("pending", 1, "studio 'acme-shop' blocked")],
    );
    run_view(
        &mut app,
        studio_cmds::report_show(&acme, 4, "reports/4-t1.md"),
    )
    .await;
    assert!(app.hollywood.view.is_none());
    let toast = app.action_toast.as_ref().expect("error toast recorded");
    assert!(toast.fail);
    assert!(
        toast.body.contains("studio 'acme-shop' blocked"),
        "{}",
        toast.body
    );

    // Loading state on an already-open CardView clears instead of staying stuck.
    app.hollywood.view = Some(CardView {
        title: "hollywood #12".into(),
        lines: vec!["previous body".into()],
        meta: ReaderMeta {
            kind: ReaderKind::Report,
            loading_label: Some("acme-shop #4".into()),
            loading_origin: Some(ReaderOrigin::StudioExchange(acme.clone(), 4)),
            ..ReaderMeta::default()
        },
        ..CardView::default()
    });
    seed(
        &store,
        "read",
        vec![ResAck::err("pending", 1, "refused read")],
    );
    run_view(
        &mut app,
        studio_cmds::report_show(&acme, 4, "reports/4-t1.md"),
    )
    .await;
    let view = app
        .hollywood
        .view
        .as_ref()
        .expect("prior view remains usable");
    assert_eq!(view.meta.loading_label, None);
    assert_eq!(view.meta.loading_origin, None);
    assert!(app.action_toast.as_ref().unwrap().fail);

    // Changing etag on every second-page fetch exhausts retries cleanly.
    key(&mut app, Key::Escape);
    let mut drift_acks = Vec::new();
    for attempt in 0..5 {
        drift_acks.push(ok_ack(
            serde_json::to_value(ReadPage {
                text: "part-a\n".into(),
                offset: 0,
                total: 14,
                etag: format!("v{attempt}"),
            })
            .unwrap(),
        ));
        drift_acks.push(ok_ack(
            serde_json::to_value(ReadPage {
                text: "part-b\n".into(),
                offset: 7,
                total: 14,
                etag: format!("v{}", attempt + 10),
            })
            .unwrap(),
        ));
    }
    seed(&store, "read", drift_acks);
    run_view(&mut app, studio_cmds::hollywood_exchange(12, false)).await;
    assert!(
        app.hollywood.view.is_none(),
        "aborted read must not leave stuck CardView"
    );
    let toast = app.action_toast.as_ref().expect("etag drift toast");
    assert!(toast.fail);
    assert!(toast.body.contains("kept changing"), "{}", toast.body);
}

#[tokio::test]
async fn server_reader_renders_card_views_on_test_backend() {
    let store = Arc::new(Mutex::new(MemDocs::default()));
    let mut app = reader_app(store.clone());
    let acme = StudioKey::local("acme-shop");

    let hw_body = "Summary of studio deliveries\n\n- acme-shop: task t1 passed verification on host-a\n- actor: alice\n";
    push_single(&store, hw_body);
    run_view(&mut app, studio_cmds::hollywood_exchange(12, false)).await;
    let frame1 = capture_frame("FRAME 1: hollywood show 12", &mut app, 100, 30);
    assert!(frame1.contains("hollywood"), "{frame1}");
    assert!(frame1.contains("Summary of studio deliveries"), "{frame1}");
    key(&mut app, Key::Escape);

    let report_body = "Verification summary\n\n- file: reports/4-t1.md\n- owner: alice\n- result: green on host-a\n";
    push_single(&store, report_body);
    run_view(
        &mut app,
        studio_cmds::report_show(&acme, 4, "reports/4-t1.md"),
    )
    .await;
    let frame2 = capture_frame(
        "FRAME 2: report show --file reports/4-t1.md",
        &mut app,
        100,
        30,
    );
    assert!(frame2.contains("acme-shop"), "{frame2}");
    assert!(frame2.contains("Verification summary"), "{frame2}");
    key(&mut app, Key::Escape);

    let records_body = "t1  done  actor-alice  reports/4-t1.md\n";
    push_single(&store, records_body);
    run_view(&mut app, studio_cmds::records(&acme)).await;
    let frame3 = capture_frame("FRAME 3: records --studio acme-shop", &mut app, 100, 30);
    assert!(frame3.contains("RECORDS · acme-shop"), "{frame3}");
    assert!(frame3.contains("actor-alice"), "{frame3}");
    key(&mut app, Key::Escape);
}
