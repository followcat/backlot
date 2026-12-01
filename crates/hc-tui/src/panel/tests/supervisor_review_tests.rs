//! Fail-first TUI tests for Supervisor Phase 2 (audit actor badge Ⓢ).

use backlot_model::summary::{RoleSummary, StudioSummary, Summary, TaskSummary};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

#[test]
fn audit_actor_carries_supervisor_badge_in_panel_and_call_sheet() {
    let summary: Summary = serde_json::from_value(serde_json::json!({
        "schema": "backlot/1",
        "updated_ms": 1000,
        "studios": [{
            "id": "acme-shop",
            "title": "Acme shop",
            "state": "live",
            "requirement_version": 1,
            "mode": "standard",
            "open_reviews": 0,
            "waiting": 1,
            "roles": [
                { "role": "producer", "name": "producer", "terminal": "t1", "state": "live", "work": "waiting" },
                { "role": "director", "name": "director", "terminal": "t2", "state": "live", "work": "waiting" },
                {
                    "role": "actor-t2-c1",
                    "name": "supervisor",
                    "terminal": "bl-acme-shop-t2",
                    "runner": "fake",
                    "model": "model-s",
                    "effort": "high",
                    "state": "live",
                    "work": "blocked",
                    "task": "t2",
                    "attention": "permission prompt",
                    "attention_seq": 7,
                    "attention_user": true,
                    "attention_detail": "run git log"
                }
            ]
        }]
    }))
    .unwrap();

    let role: &RoleSummary = &summary.studios[0].roles[2];
    let label = crate::studio::glyphs::role_label(role);
    assert!(
        label.contains('Ⓢ'),
        "audit actor row must carry Ⓢ badge, got `{label}`"
    );
    assert!(
        !label.contains('Ⓐ'),
        "audit actor row must not carry Ⓐ badge, got `{label}`"
    );

    // Panel block renders the audit actor with Ⓢ.
    let machines = super::machines(Some(&summary));
    let panel = crate::panel::Panel {
        mode: crate::panel::PanelMode::Expanded,
        ..crate::panel::Panel::new()
    };
    let area = Rect::new(0, 0, 56, 20);
    let mut buf = Buffer::empty(area);
    let palette = crate::chrome::palette::Palette::from_name("backlot").unwrap();
    let keys = crate::panel::config::StudioKeys::default();
    let _ = crate::panel::render(
        &mut buf,
        area,
        &machines,
        |_| true,
        |_| true,
        &panel,
        panel.mode,
        None,
        None,
        2,
        None,
        &keys,
        None,
        false,
        false,
        true,
        &Default::default(),
        &palette,
        1,
    );
    let rendered = buf.content().iter().map(|c| c.symbol()).collect::<String>();
    assert!(
        rendered.contains('Ⓢ'),
        "panel dock missing Ⓢ for audit actor:\n{rendered}"
    );

    // Call Sheet waiting row for the audit actor carries Ⓢ too.
    let status_fn = |_: Option<&str>| (crate::hollywood::Conn::Online, true);
    let layer = crate::hollywood::Hollywood {
        mode: crate::hollywood::LayerMode::Expanded,
        ..crate::hollywood::Hollywood::new()
    };
    let cs_area = Rect::new(0, 0, 100, 20);
    let mut cs_buf = Buffer::empty(cs_area);
    let _ = crate::hollywood::render(
        &mut cs_buf,
        cs_area,
        &machines,
        None,
        &status_fn,
        &layer,
        crate::hollywood::LayerOpts {
            agent: true,
            ..crate::hollywood::LayerOpts::default()
        },
        &palette,
    );
    let cs_rendered = cs_buf
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect::<String>();
    assert!(
        cs_rendered.contains('Ⓢ'),
        "Call Sheet waiting row for audit actor missing Ⓢ:\n{cs_rendered}"
    );
    let _unused: Option<(&StudioSummary, &TaskSummary)> = None;
}

#[test]
fn pending_supervision_task_and_dispute_card_render_in_panel_and_call_sheet() {
    let summary: Summary = serde_json::from_value(serde_json::json!({
        "schema": "backlot/1",
        "updated_ms": 1000,
        "studios": [{
            "id": "acme-shop",
            "title": "Acme shop",
            "state": "live",
            "requirement_version": 1,
            "mode": "standard",
            "open_reviews": 0,
            "waiting": 0,
            "roles": [
                { "role": "producer", "name": "producer", "terminal": "t1", "state": "live", "work": "waiting" },
                { "role": "director", "name": "director", "terminal": "t2", "state": "live", "work": "waiting" },
                {
                    "role": "actor-t2-c1",
                    "name": "supervisor",
                    "terminal": "bl-acme-shop-t2",
                    "state": "live",
                    "work": "working",
                    "task": "t2"
                }
            ],
            "tasks": [
                {
                    "id": "t1",
                    "title": "Build core",
                    "status": "pending_supervision",
                    "priority": "normal",
                    "requirement_version": 1,
                    "rework_rounds": 0,
                    "rework_cap": 2
                }
            ]
        }]
    }))
    .unwrap();

    let machines = super::machines(Some(&summary));
    let panel = crate::panel::Panel {
        mode: crate::panel::PanelMode::Expanded,
        ..crate::panel::Panel::new()
    };
    let area = Rect::new(0, 0, 64, 24);
    let mut buf = Buffer::empty(area);
    let palette = crate::chrome::palette::Palette::from_name("backlot").unwrap();
    let keys = crate::panel::config::StudioKeys::default();
    let _ = crate::panel::render(
        &mut buf,
        area,
        &machines,
        |_| true,
        |_| true,
        &panel,
        panel.mode,
        None,
        None,
        2,
        None,
        &keys,
        None,
        false,
        false,
        true,
        &Default::default(),
        &palette,
        1,
    );
    let rendered = buf.content().iter().map(|c| c.symbol()).collect::<String>();
    assert!(
        rendered.contains("pending supervision"),
        "panel must render `pending supervision` row:\n{rendered}"
    );
    assert!(
        rendered.contains('Ⓢ'),
        "panel must render Ⓢ badge for audit actor:\n{rendered}"
    );

    // Call Sheet shows Dispute card waiting on the person.
    let dispute_summary: Summary = serde_json::from_value(serde_json::json!({
        "schema": "backlot/1",
        "updated_ms": 2000,
        "hollywood": {
            "state": "live",
            "cards": [
                {
                    "id": "c5",
                    "studio": "acme-shop",
                    "action": "dispute t1 d1 (a..b) (apply=overrule, cancel=uphold)",
                    "why": "tests already pass"
                }
            ]
        },
        "studios": summary.studios
    }))
    .unwrap();
    let cs_machines = super::machines(Some(&dispute_summary));
    let status_fn = |_: Option<&str>| (crate::hollywood::Conn::Online, true);
    let layer = crate::hollywood::Hollywood {
        mode: crate::hollywood::LayerMode::Expanded,
        ..crate::hollywood::Hollywood::new()
    };
    let cs_area = Rect::new(0, 0, 110, 24);
    let mut cs_buf = Buffer::empty(cs_area);
    let _ = crate::hollywood::render(
        &mut cs_buf,
        cs_area,
        &cs_machines,
        None,
        &status_fn,
        &layer,
        crate::hollywood::LayerOpts {
            agent: true,
            ..crate::hollywood::LayerOpts::default()
        },
        &palette,
    );
    let cs_rendered = cs_buf
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect::<String>();
    assert!(
        cs_rendered.contains("dispute t1 d1"),
        "Call Sheet missing Dispute card row:\n{cs_rendered}"
    );
}
