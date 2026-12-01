//! Call Sheet unit tests for held READY studios: needs-you filtering,
//! persistence of prompts/cards, muted frame/chip rendering, and `finish-studio`
//! card rendering.

use ratatui::layout::Rect;
use ratatui::style::Color;

use super::draw_tests::{draw, layer, lines};
use super::*;
use crate::chrome::palette::Palette;
use crate::hollywood::band_rows;
use crate::hollywood::sheet::Wait;
use crate::hollywood::{LayerMode, Target, render};

fn find_fg(buf: &ratatui::buffer::Buffer, area: Rect, needle: &str) -> Option<Color> {
    for y in area.y..area.y + area.height {
        let row: String = (area.x..area.x + area.width)
            .map(|x| buf[(x, y)].symbol())
            .collect();
        if let Some(byte_idx) = row.find(needle) {
            let col = row[..byte_idx].chars().count() as u16;
            return Some(buf[(area.x + col, y)].fg);
        }
    }
    None
}

#[test]
fn held_ready_studio_is_omitted_from_needs_you_while_prompts_and_cards_stay() {
    let mut val = summary_json();
    val["studios"] = serde_json::json!([
        {
            "id": "acme-shop",
            "title": "Acme shop",
            "state": "live",
            "requirement_version": 1,
            "mode": "standard",
            "open_reviews": 0,
            "waiting": 0,
            "ready_to_finish": true,
            "held": false,
            "tasks_done": 2,
            "tasks_total": 2,
            "roles": []
        }
    ]);
    val["hollywood"]["cards"] = serde_json::json!([]);
    let sum: Summary = serde_json::from_value(val.clone()).unwrap();
    let list = machines(Some(&sum));
    let (waits, _) = band_rows(&list, &draw_tests::stage_up, true);
    assert!(
        waits
            .iter()
            .any(|w| matches!(w, Wait::Ready(r) if r.studio.id == "acme-shop")),
        "unheld ready studio lists Wait::Ready"
    );

    // Hold it: Wait::Ready is omitted from waiting_items and band rows leave only Calm.
    val["studios"][0]["held"] = serde_json::json!(true);
    let held_sum: Summary = serde_json::from_value(val.clone()).unwrap();
    let held_list = machines(Some(&held_sum));
    let (held_waits, held_rows) = band_rows(&held_list, &draw_tests::stage_up, true);
    assert!(
        held_waits.is_empty(),
        "held studio leaves waiting_items empty"
    );
    assert!(
        held_rows
            .iter()
            .all(|r| !matches!(r, crate::hollywood::rows::Row::Wait(_))),
        "held studio emits no Wait row in the Call Sheet band"
    );

    // Prompts and cards of that held studio still show!
    val["studios"][0]["roles"] = serde_json::json!([
        {
            "role": "producer",
            "name": "producer",
            "state": "live",
            "work": "blocked",
            "attention": "permission prompt",
            "attention_user": true,
            "attention_seq": 7,
            "attention_detail": "run cargo test"
        }
    ]);
    val["hollywood"]["cards"] = serde_json::json!([
        { "id": "c4", "studio": "acme-shop", "action": "finish studio acme-shop", "why": "shipped" }
    ]);
    let mixed_sum: Summary = serde_json::from_value(val.clone()).unwrap();
    let mixed_list = machines(Some(&mixed_sum));
    let (mixed_waits, _) = band_rows(&mixed_list, &draw_tests::stage_up, true);
    assert!(
        mixed_waits.iter().any(|w| matches!(w, Wait::Prompt(_))),
        "prompt on held studio still shows"
    );
    assert!(
        mixed_waits.iter().any(|w| matches!(w, Wait::Card(_))),
        "card on held studio still shows"
    );
    assert!(
        !mixed_waits.iter().any(|w| matches!(w, Wait::Ready(_))),
        "Wait::Ready stays omitted while held"
    );

    // Rendering the card prints `finish studio acme-shop`.
    let palette = Palette::from_name("backlot").unwrap();
    let area = Rect::new(0, 0, 120, 28);
    let (buf, _) = draw(
        area,
        Some(&mixed_sum),
        true,
        &layer(LayerMode::Expanded),
        false,
        &palette,
    );
    let rendered = lines(&buf, area).join("\n");
    assert!(rendered.contains("finish studio acme-shop"), "{rendered}");

    // When a new task clears `held` and closes (`held = false`), READY returns.
    val["studios"][0]["held"] = serde_json::json!(false);
    val["studios"][0]["roles"] = serde_json::json!([]);
    val["hollywood"]["cards"] = serde_json::json!([]);
    let unheld_sum: Summary = serde_json::from_value(val).unwrap();
    let unheld_list = machines(Some(&unheld_sum));
    let (back_waits, _) = band_rows(&unheld_list, &draw_tests::stage_up, true);
    assert!(
        back_waits
            .iter()
            .any(|w| matches!(w, Wait::Ready(r) if r.studio.id == "acme-shop")),
        "READY returns once held clears"
    );
}

#[test]
fn held_studio_frame_and_chip_show_muted_held_without_ready_teal() {
    let mut sum = summary();
    sum.studios[0].ready_to_finish = true;
    sum.studios[0].held = true;
    sum.hollywood.as_mut().unwrap().cards.clear();
    let palette = Palette::from_name("backlot").unwrap();

    // Tall sheet draws the full frame with `✓ held` in muted colour (not teal).
    let tall = Rect::new(0, 0, 120, 28);
    let (buf, hits) = draw(
        tall,
        Some(&sum),
        true,
        &layer(LayerMode::Expanded),
        false,
        &palette,
    );
    let text = lines(&buf, Rect::new(0, 0, 120, hits.area.height)).join("\n");
    assert!(text.contains("✓ held"), "frame shows held: {text}");
    assert!(!text.contains("✓ ready"), "frame drops ready: {text}");
    assert_eq!(find_fg(&buf, tall, "✓ held"), Some(palette.overlay0));
    assert_ne!(find_fg(&buf, tall, "held"), Some(palette.teal));

    // Short height switches Studios zone to the 1-row chip strip with `[acme-shop ✓ held]`.
    let short = Rect::new(0, 0, 100, 9);
    let (chip_buf, chip_hits) = draw(
        short,
        Some(&sum),
        true,
        &layer(LayerMode::Expanded),
        false,
        &palette,
    );
    assert!(chip_hits.strip, "short area should render chip strip");
    let chip_text = lines(&chip_buf, short).join("\n");
    assert!(
        chip_text.contains("[acme-shop ✓ held]"),
        "chip shows muted held tag:\n{chip_text}"
    );
    assert_eq!(find_fg(&chip_buf, short, "✓ held"), Some(palette.overlay0));
    assert_ne!(find_fg(&chip_buf, short, "held"), Some(palette.teal));

    // Confirm `render` directly with Selection on held studio frame is clean.
    let mut buf2 = ratatui::buffer::Buffer::empty(tall);
    let mut sel = layer(LayerMode::Expanded);
    sel.selected = Some(Target::Studio(crate::studio::StudioKey::local("acme-shop")));
    let _ = render(
        &mut buf2,
        tall,
        &machines(Some(&sum)),
        None,
        &draw_tests::stage_up,
        &sel,
        crate::hollywood::LayerOpts::default(),
        &palette,
    );
}
