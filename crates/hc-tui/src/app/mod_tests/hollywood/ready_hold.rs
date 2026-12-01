//! Call Sheet READY-hold tests: `q` holds immediately on the studio's
//! machine with a notice, held studios drop out of urgent counts while
//! keeping `f` finish armed on their frame, and hints/`?` help list `q`.

use super::*;
use crate::hollywood::Confirm;

fn ready_app(held: bool) -> App {
    let mut value = summary_json();
    value["studios"][0]["ready_to_finish"] = serde_json::json!(true);
    value["studios"][0]["held"] = serde_json::json!(held);
    value["studios"][0]["tasks_done"] = serde_json::json!(2);
    value["studios"][0]["tasks_total"] = serde_json::json!(2);
    value["hollywood"]["cards"] = serde_json::json!([]);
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
    app.set_hollywood(Ok(Some(cfg(None))), std::path::Path::new("config.toml"));
    app.area = (140, 30);
    app
}

#[tokio::test]
async fn ready_row_q_holds_without_confirm_and_shows_notice() {
    let mut app = ready_app(false);
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    alt_y(&mut app);

    let key_acme = StudioKey::local("acme-shop");
    app.hollywood_select(Target::Ready(key_acme.clone()));
    key(&mut app, hc_vt::Key::Char('q'));

    assert_eq!(app.hollywood.confirm, None, "q holds without confirming");
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[vec![
            "studio",
            "hold",
            "--studio",
            "acme-shop",
            "--as",
            "user",
        ]]
    );
    let notice = app.notice.as_ref().expect("hold notice shown");
    assert!(
        notice.body.contains("READY comes back") && notice.body.contains("new work"),
        "{}",
        notice.body
    );

    // Remote machine studio runs `studio hold` on that studio's own machine.
    let mut remote_app = super::super::studio_machines::two_machine_studio_app();
    remote_app.set_hollywood(Ok(Some(cfg(None))), std::path::Path::new("config.toml"));
    let host_b_doc = serde_json::json!({
        "schema": "backlot/1",
        "updated_ms": 1,
        "studios": [{
            "id": "beta-tools",
            "title": "Beta tools",
            "state": "live",
            "requirement_version": 1,
            "mode": "standard",
            "open_reviews": 0,
            "waiting": 0,
            "ready_to_finish": true,
            "tasks_done": 1,
            "tasks_total": 1,
            "roles": []
        }]
    });
    remote_app.view.documents_mut().insert(
        DocKey {
            machine: Some("host-b".into()),
            name: "backlot".into(),
        },
        Document {
            value: host_b_doc,
            ..Document::default()
        }
        .into(),
    );
    remote_app.reconcile_published_view();
    let (rec_remote, run_remote) = recorder();
    remote_app.set_hollywood_runner(run_remote);
    remote_app.area = (140, 30);
    alt_y(&mut remote_app);
    let remote_key = StudioKey {
        machine: Some("host-b".into()),
        id: "beta-tools".into(),
    };
    remote_app.hollywood_select(Target::Ready(remote_key));
    key(&mut remote_app, hc_vt::Key::Char('q'));
    assert_eq!(
        rec_remote.lock().unwrap().as_slice(),
        &[vec![
            "studio",
            "hold",
            "--studio",
            "beta-tools",
            "--as",
            "user",
        ]]
    );
    assert!(
        remote_app
            .actions
            .pending
            .iter()
            .any(|p| p.action.machine.as_deref() == Some("host-b")),
        "hold runs on studio's own machine"
    );
}

#[tokio::test]
async fn held_studio_leaves_urgent_count_zero_keeps_frame_f_and_lists_in_help() {
    let ready = ready_app(false);
    assert_eq!(ready.studio.lot.counts.ready, 1);
    assert_eq!(ready.studio.lot.counts.any_waiting(), 1);

    let mut held = ready_app(true);
    assert_eq!(held.studio.lot.counts.ready, 0);
    assert_eq!(held.studio.lot.counts.any_waiting(), 0);

    // Frame `f` still arms finish on the held studio.
    alt_y(&mut held);
    let key_acme = StudioKey::local("acme-shop");
    held.hollywood_select(Target::Studio(key_acme.clone()));
    draw_to(&mut held, 140, 30);
    key(&mut held, hc_vt::Key::Char('f'));
    assert_eq!(held.hollywood.confirm, Some(Confirm::Finish(key_acme)));

    // `?` help under Call Sheet lists `q` hold.
    let help = held.help_groups();
    let call_sheet = help
        .iter()
        .find(|g| g.title == "call sheet (open)")
        .expect("call sheet help group");
    assert!(
        call_sheet
            .rows
            .iter()
            .any(|r| r.hint.contains('q') && r.label.contains("hold")),
        "call sheet help rows: {:?}",
        call_sheet.rows
    );
}
