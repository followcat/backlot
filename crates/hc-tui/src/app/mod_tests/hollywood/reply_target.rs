//! Compose reply-target lifetime tests: `r` answers one ask only —
//! leaving Compose, closing the sheet, answering elsewhere, or empty
//! Backspace returns the line to Hollywood (`acme-shop`, `actor-alice`).
use super::*;
use crate::studio::StudioKey;

fn type_str(app: &mut App, s: &str) {
    for ch in s.chars() {
        key(app, hc_vt::Key::Char(ch));
    }
}

fn asking_app() -> App {
    let mut value = summary_json();
    value["studios"][0]["roles"][1]["work"] = serde_json::json!("waiting");
    value["studios"][0]["roles"][1]["asks"] = serde_json::json!("which shop?");
    value["studios"][0]["exchange"] = serde_json::json!([
        {
            "seq": 11,
            "who": "actor-alice",
            "to": "user",
            "kind": "tell",
            "ask": true,
            "text": "which shop?"
        }
    ]);
    let mut app = app_with_doc();
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    app.hollywood.mode = LayerMode::Collapsed;
    app.set_hollywood(Ok(Some(cfg(None))), std::path::Path::new("config.toml"));
    app
}

fn arm_reply(app: &mut App) {
    app.area = (120, 24);
    alt_y(app);
    app.hollywood_select(Target::Role(
        StudioKey::local("acme-shop"),
        "actor-alice".into(),
    ));
    key(app, hc_vt::Key::Char('r'));
    assert_eq!(
        app.hollywood.reply_to,
        Some((StudioKey::local("acme-shop"), "actor-alice".into()))
    );
    assert!(app.hollywood.editing);
}

fn send_line(app: &mut App, line: &str) {
    type_str(app, line);
    key(app, hc_vt::Key::Enter);
}

fn hollywood_tell(line: &str) -> Vec<String> {
    ["tell", "hollywood", line, "--as", "user"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

#[tokio::test]
async fn tabbing_out_of_compose_drops_the_reply_target() {
    let mut app = asking_app();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    arm_reply(&mut app);

    key(&mut app, hc_vt::Key::Tab);
    assert!(app.hollywood.reply_to.is_none());
    for _ in 0..3 {
        if !app.hollywood.editing {
            key(&mut app, hc_vt::Key::Tab);
        }
    }
    assert!(app.hollywood.editing);
    send_line(&mut app, "status please");
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[hollywood_tell("status please")]
    );
}

#[tokio::test]
async fn alt_y_close_and_reopen_drops_the_reply_target() {
    let mut app = asking_app();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    arm_reply(&mut app);

    alt_y(&mut app);
    assert!(app.hollywood.reply_to.is_none());
    alt_y(&mut app);
    assert!(app.hollywood.editing);
    send_line(&mut app, "status please");
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[hollywood_tell("status please")]
    );
}

#[tokio::test]
async fn a_click_outside_compose_drops_the_reply_target() {
    let mut app = asking_app();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    arm_reply(&mut app);
    draw_to(&mut app, 120, 24);
    let outside = app.hollywood_hits.area.bottom() + 1;

    app.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 60, outside));
    assert!(app.hollywood.reply_to.is_none());
    alt_y(&mut app);
    send_line(&mut app, "status please");
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[hollywood_tell("status please")]
    );
}

#[tokio::test]
async fn a_click_elsewhere_in_the_sheet_drops_the_reply_target() {
    let mut app = asking_app();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    arm_reply(&mut app);
    draw_to(&mut app, 120, 24);
    let hints_y = app.hollywood_hits.area.bottom().saturating_sub(2);

    app.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 60, hints_y));
    assert!(app.hollywood.reply_to.is_none());
    send_line(&mut app, "status please");
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[hollywood_tell("status please")]
    );
}

#[tokio::test]
async fn an_ask_answered_elsewhere_drops_the_reply_target() {
    let mut app = asking_app();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    arm_reply(&mut app);

    let mut value = summary_json();
    value["studios"][0]["roles"][1]["work"] = serde_json::json!("working");
    value["studios"][0]["exchange"] = serde_json::json!([
        {
            "seq": 11,
            "who": "actor-alice",
            "to": "user",
            "kind": "tell",
            "ask": true,
            "text": "which shop?"
        },
        {
            "seq": 12,
            "who": "user",
            "to": "actor-alice",
            "kind": "tell",
            "text": "answered in the dock"
        }
    ]);
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    assert!(app.hollywood.reply_to.is_none());
    send_line(&mut app, "status please");
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[hollywood_tell("status please")]
    );
}

#[tokio::test]
async fn backspace_on_an_empty_reply_drops_the_reply_target() {
    let mut app = asking_app();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    arm_reply(&mut app);

    key(&mut app, hc_vt::Key::Backspace);
    assert!(app.hollywood.reply_to.is_none());
    send_line(&mut app, "status please");
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[hollywood_tell("status please")]
    );
}

#[tokio::test]
async fn a_sent_reply_gets_a_call_sheet_history_row() {
    let mut app = asking_app();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    arm_reply(&mut app);
    send_line(&mut app, "yes, use acme-shop");
    assert!(recorded.lock().unwrap()[0].starts_with(&["tell".into(), "actor-alice".into()]));

    let text = screen_lines(&draw_to(&mut app, 120, 24)).join("\n");
    assert!(
        text.contains("you")
            && text.contains("→ acme-shop · actor-alice")
            && text.contains("yes, use acme-shop"),
        "reply history row: {text}"
    );
}

/// M-20: pressing `r` on a `NEEDS YOU` `Target::Role` row must be a no-op
/// (never entering Compose or misrouting to `backlot tell hollywood`), and
/// pressing `Enter` on a `NEEDS YOU` row with an old answered ask must open the
/// role's terminal instead of the historical ask.
#[tokio::test]
async fn needs_you_role_ignores_r_and_enter_focuses_terminal_over_historical_ask() {
    let mut value = summary_json();
    // Producer has a non-prompt NEEDS YOU attention plus a stale historical ask in `exchange`,
    // while `asks` is absent (already answered earlier).
    value["studios"][0]["roles"][0]["attention"] = serde_json::json!("launch refused");
    value["studios"][0]["roles"][0]["attention_class"] = serde_json::json!("needs_you");
    value["studios"][0]["roles"][0]["attention_seq"] = serde_json::json!(19);
    value["studios"][0]["roles"][0]["attention_user"] = serde_json::json!(false);
    value["studios"][0]["exchange"] = serde_json::json!([
        {
            "seq": 5,
            "who": "producer",
            "to": "user",
            "kind": "tell",
            "ask": true,
            "text": "old answered question"
        }
    ]);
    let mut app = app_with_doc();
    app.focused = Some("t4".into());
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value,
            version: 2,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    app.hollywood.mode = LayerMode::Collapsed;
    app.set_hollywood(Ok(Some(cfg(None))), std::path::Path::new("config.toml"));
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    app.area = (120, 24);
    alt_y(&mut app);
    app.hollywood_select(Target::Role(
        StudioKey::local("acme-shop"),
        "producer".into(),
    ));

    // `r` must NOT match or enter Compose on a NEEDS YOU row.
    assert!(
        !app.hollywood_row_key(crossterm::event::KeyCode::Char('r')),
        "r must be rejected when role has no active ask"
    );
    assert!(app.hollywood.reply_to.is_none());
    assert!(!app.hollywood.editing);
    assert!(recorded.lock().unwrap().is_empty());

    // `Enter` (`hollywood_activate`) must focus producer's terminal (`t1`),
    // NOT open the stale historical ask (`seq: 5`).
    key(&mut app, hc_vt::Key::Enter);
    assert!(
        app.hollywood.view.is_none(),
        "must not open historical ask on a NEEDS YOU row"
    );
    assert_eq!(app.focused.as_deref(), Some("t1"));
}

/// M-20: `hollywood_activate` on an `ASKS` row resolves via `panel::data::studio`,
/// working for both remote studios (`StudioKey.machine = Some("host-b")`) and
/// `--machine` worker studios (`StudioKey.machine = None`, `StudioSummary.machine = Some("worker-a")`).
#[tokio::test]
async fn hollywood_activate_opens_ask_for_remote_and_machine_worker_studios() {
    // 1. Remote studio on `host-b` (`StudioKey.machine = Some("host-b")`, `StudioSummary.machine = None`).
    let mut app = app_with_doc();
    app.view.machines = Some(vec![hc_proto::machine::MachineView {
        name: "host-b".into(),
        target: "host-b".into(),
        id: "id-host-b".into(),
        host: "host-b".into(),
        hostname: None,
        version: "0".into(),
        state: "connected".into(),
        session: None,
        since_ms: None,
        temporary: false,
        via: false,
        why: None,
    }]);
    let remote_doc = serde_json::json!({
        "schema": "backlot/1",
        "updated_ms": 2,
        "studios": [{
            "id": "remote-shop",
            "title": "Remote shop",
            "state": "live",
            "requirement_version": 1,
            "mode": "standard",
            "open_reviews": 0,
            "waiting": 0,
            "roles": [{
                "role": "producer",
                "name": "producer",
                "terminal": "t1",
                "state": "live",
                "work": "waiting",
                "asks": "remote question?"
            }],
            "exchange": [{
                "seq": 31,
                "who": "producer",
                "to": "user",
                "kind": "tell",
                "ask": true,
                "text": "remote question?"
            }]
        }]
    });
    app.view.documents_mut().insert(
        DocKey {
            machine: Some("host-b".into()),
            name: "backlot".into(),
        },
        Document {
            value: remote_doc,
            version: 1,
            ..Document::default()
        }
        .into(),
    );
    // 2. Local `--machine worker-a` studio (`StudioKey.machine = None`, `StudioSummary.machine = Some("worker-a")`).
    let mut local_worker_doc = summary_json();
    local_worker_doc["studios"][0]["machine"] = serde_json::json!("worker-a");
    local_worker_doc["studios"][0]["roles"][0]["work"] = serde_json::json!("waiting");
    local_worker_doc["studios"][0]["roles"][0]["asks"] = serde_json::json!("worker question?");
    local_worker_doc["studios"][0]["exchange"] = serde_json::json!([{
        "seq": 41,
        "who": "producer",
        "to": "user",
        "kind": "tell",
        "ask": true,
        "text": "worker question?"
    }]);
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value: local_worker_doc,
            version: 2,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    app.hollywood.mode = LayerMode::Expanded;
    app.area = (120, 24);

    // Activate remote studio's ASKS row.
    app.hollywood_select(Target::Role(
        StudioKey {
            machine: Some("host-b".into()),
            id: "remote-shop".into(),
        },
        "producer".into(),
    ));
    app.hollywood_activate();
    let remote_view = app
        .hollywood
        .view
        .as_ref()
        .expect("remote studio ask entry opened");
    assert!(
        remote_view.raw_body.contains("remote question?"),
        "{}",
        remote_view.raw_body
    );

    // Activate local `--machine worker-a` studio's ASKS row.
    app.hollywood.view = None;
    app.hollywood_select(Target::Role(
        StudioKey::local("acme-shop"),
        "producer".into(),
    ));
    app.hollywood_activate();
    let worker_view = app
        .hollywood
        .view
        .as_ref()
        .expect("--machine worker studio ask entry opened");
    assert!(
        worker_view.raw_body.contains("worker question?"),
        "{}",
        worker_view.raw_body
    );
}
