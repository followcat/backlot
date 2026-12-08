//! Regression tests for the 1-row STUDIOS chip strip scroll, stale-scroll
//! recovery, narrow carets, and target reveal. Neutral fixtures only.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::draw_tests::{draw, layer, stage_up};
use super::*;
use crate::chrome::palette::Palette;
use crate::hollywood::{Hollywood, LayerMode, LayerOpts, Target, render, reveal_target_scroll};
use crate::studio::StudioKey;

fn five_studios_summary(busy_badges: bool) -> Summary {
    let mut value = serde_json::to_value(six_studios_ready_recast_summary()).unwrap();
    let studios = value["studios"].as_array_mut().unwrap();
    studios.truncate(5);
    if !busy_badges {
        for s in studios.iter_mut() {
            s["tasks_done"] = serde_json::json!(0);
            s["tasks_total"] = serde_json::json!(0);
            s["ready_to_finish"] = serde_json::json!(false);
            s["state"] = serde_json::json!("finished");
        }
    }
    value["hollywood"]["cards"] = serde_json::json!([
        { "id": "c1", "studio": "acme-shop", "action": "pause a", "why": "w1" }
    ]);
    serde_json::from_value(value).unwrap()
}

fn strip_text(buf: &Buffer, hits: &crate::hollywood::HollywoodRender) -> String {
    let y = hits.body.y;
    (hits.area.x..hits.area.right())
        .map(|x| buf[(x, y)].symbol())
        .collect()
}

#[test]
fn five_studios_that_fit_with_stale_scroll_draw_from_chip_zero_without_left_caret() {
    let summary = five_studios_summary(false);
    let palette = Palette::backlot();
    let area = Rect::new(0, 0, 140, 24);
    let mut hw = layer(LayerMode::Expanded);
    hw.selected = Some(Target::Input);
    hw.frame_scroll = 1;

    let (buf, hits) = draw(area, Some(&summary), true, &hw, false, &palette);
    assert!(hits.strip, "expected 1-row STUDIOS chip strip");
    let row = strip_text(&buf, &hits);

    assert!(
        !hits.more_left && !row.contains('‹'),
        "stale scroll=1 must not hide left chips or show ‹ when all 5 fit:\n{row}"
    );
    assert!(
        !hits.more_right && !row.contains('›'),
        "all 5 studios fit without ›:\n{row}"
    );
    for expected in [
        "[✦ hollywood]",
        "[acme-shop",
        "[beta-api",
        "[gamma-web",
        "[delta-ops",
        "[eps-ui",
        "[+ new]",
    ] {
        assert!(row.contains(expected), "missing {expected} in:\n{row}");
    }
    let strip_targets: Vec<&Target> = hits
        .rows
        .iter()
        .filter(|(r, t)| {
            r.y == hits.body.y && matches!(t, Target::HollywoodFrame | Target::Studio(_))
        })
        .map(|(_, t)| t)
        .collect();
    assert_eq!(
        strip_targets.first().copied(),
        Some(&Target::HollywoodFrame),
        "chip 0 (✦ hollywood) must be drawn first: {strip_targets:?}"
    );
    assert_eq!(hits.drawn_studios, 6, "✦ hollywood + 5 studios drawn");
}

#[test]
fn stale_scroll_recovers_when_chips_get_narrower_on_studio_finish() {
    let wide_summary = five_studios_summary(true);
    let narrow_summary = five_studios_summary(false);
    let palette = Palette::backlot();
    let area = Rect::new(0, 0, 115, 24);
    let mut hw = layer(LayerMode::Expanded);
    hw.selected = Some(Target::Input);
    hw.frame_scroll = 2;

    // With progress counters present, width 115 overflows and scroll=2 hides left chips.
    let (wide_buf, wide_hits) = draw(area, Some(&wide_summary), true, &hw, false, &palette);
    let wide_row = strip_text(&wide_buf, &wide_hits);
    assert!(wide_hits.strip);

    // Once studios finish (chips narrow), all five fit from index 0 with no ‹.
    let (narrow_buf, narrow_hits) = draw(area, Some(&narrow_summary), true, &hw, false, &palette);
    let narrow_row = strip_text(&narrow_buf, &narrow_hits);
    assert!(
        !narrow_hits.more_left && !narrow_row.contains('‹'),
        "narrowed chips must pull scroll back to 0 (was {wide_row}):\n{narrow_row}"
    );
    assert!(
        narrow_row.contains("[✦ hollywood]") && narrow_row.contains("[eps-ui"),
        "all chips drawn once narrowed:\n{narrow_row}"
    );
}

#[test]
fn narrow_strip_shows_carets_and_keeps_selected_chip_fully_visible() {
    let mut value = serde_json::to_value(five_studios_summary(true)).unwrap();
    value["hollywood"]["cards"] = serde_json::json!([
        { "id": "c1", "studio": "acme-shop", "action": "pause a", "why": "w1" },
        { "id": "c2", "studio": "beta-api", "action": "pause b", "why": "w2" },
        { "id": "c3", "studio": "gamma-web", "action": "pause c", "why": "w3" },
        { "id": "c4", "studio": "delta-ops", "action": "pause d", "why": "w4" },
    ]);
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let palette = Palette::backlot();
    let status: &crate::hollywood::sheet::Status = &stage_up;
    let area = Rect::new(0, 0, 76, 24);
    let opts = LayerOpts {
        agent: true,
        mobile: false,
        suppress_highlights: false,
        no_shadow: true,
        plain: false,
    };

    let targets = [
        (Target::HollywoodFrame, "[✦ hollywood]"),
        (Target::Studio(StudioKey::local("acme-shop")), "acme-shop"),
        (Target::Studio(StudioKey::local("beta-api")), "beta-api"),
        (Target::Studio(StudioKey::local("gamma-web")), "gamma-web"),
        (Target::Studio(StudioKey::local("delta-ops")), "delta-ops"),
        (Target::Studio(StudioKey::local("eps-ui")), "eps-ui"),
    ];

    let mut hw = Hollywood::new();
    hw.mode = LayerMode::Expanded;
    hw.frame_scroll = 0;

    // Step forward from chip 0 to the last studio chip, then backward to chip 0.
    let walk: Vec<usize> = (0..targets.len())
        .chain((0..targets.len() - 1).rev())
        .collect();
    let mut saw_both_carets = false;
    for idx in walk {
        let (ref target, needle) = targets[idx];
        hw.selected = Some(target.clone());
        hw.frame_scroll = reveal_target_scroll(
            area, &list, &status, &hw, target, None, None, opts, &palette,
        );
        let mut buf = Buffer::empty(area);
        let hits = render(&mut buf, area, &list, None, &status, &hw, opts, &palette);
        assert!(hits.strip, "4 waits at h=24 keep STUDIOS in 1-row strip");
        let row = strip_text(&buf, &hits);
        if hits.more_left && hits.more_right {
            saw_both_carets = true;
            assert!(row.contains('‹') && row.contains('›'), "{row}");
            assert_eq!(buf[(hits.scroll_left.x, hits.scroll_left.y)].symbol(), "‹");
            assert_eq!(
                buf[(hits.scroll_right.x, hits.scroll_right.y)].symbol(),
                "›"
            );
        }
        assert!(
            row.contains(needle),
            "step idx={idx} ({needle}) must be visible:\n{row}"
        );
        let rect = hits
            .rows
            .iter()
            .find(|(_, t)| t == target)
            .map(|(r, _)| *r)
            .expect("selected chip hit rect recorded");
        let chip_str: String = (rect.x..rect.right())
            .map(|x| buf[(x, rect.y)].symbol())
            .collect();
        assert!(
            chip_str.starts_with('[') && chip_str.ends_with(']') && chip_str.contains(needle),
            "selected chip must be completely drawn: {chip_str:?} in {row}"
        );
    }
    assert!(saw_both_carets, "middle scroll must show both ‹ and ›");
    assert_eq!(
        hw.frame_scroll, 0,
        "stepping back to chip 0 restores scroll=0"
    );
}

#[test]
fn narrow_stale_scroll_pulls_left_without_hiding_rightmost_drawn_chip() {
    let mut value = serde_json::to_value(five_studios_summary(true)).unwrap();
    value["hollywood"]["cards"] = serde_json::json!([
        { "id": "c1", "studio": "acme-shop", "action": "pause a", "why": "w1" },
        { "id": "c2", "studio": "acme-shop", "action": "pause b", "why": "w2" },
        { "id": "c3", "studio": "acme-shop", "action": "pause c", "why": "w3" },
        { "id": "c4", "studio": "acme-shop", "action": "pause d", "why": "w4" },
    ]);
    let summary: Summary = serde_json::from_value(value).unwrap();
    let palette = Palette::backlot();
    let area = Rect::new(0, 0, 96, 24);
    let mut hw = layer(LayerMode::Expanded);
    hw.selected = Some(Target::Studio(StudioKey::local("eps-ui")));
    // Stale scroll=4 draws only [delta-ops, eps-ui], wasting room on the right even though
    // beta-api and gamma-web also fit beside them.
    hw.frame_scroll = 4;

    let (buf, hits) = draw(area, Some(&summary), true, &hw, false, &palette);
    assert!(hits.strip);
    let row = strip_text(&buf, &hits);
    assert!(hits.more_left && row.contains('‹'), "{row}");
    assert!(!hits.more_right && !row.contains('›'), "{row}");
    assert!(
        row.contains("beta-api")
            && row.contains("gamma-web")
            && row.contains("delta-ops")
            && row.contains("eps-ui"),
        "normalized start pulls beta-api and gamma-web back into view while keeping eps-ui:\n{row}"
    );
    assert_eq!(hits.strip_scroll, 2);
}

#[test]
fn reveal_target_scroll_reveals_compose_target_when_input_is_selected() {
    let summary = five_studios_summary(true);
    let list = machines(Some(&summary));
    let palette = Palette::backlot();
    let status: &crate::hollywood::sheet::Status = &stage_up;
    let area = Rect::new(0, 0, 76, 24);
    let opts = LayerOpts {
        agent: true,
        mobile: false,
        suppress_highlights: false,
        no_shadow: true,
        plain: false,
    };

    let mut hw = layer(LayerMode::Expanded);
    hw.selected = Some(Target::Input);
    hw.editing = true;
    hw.frame_scroll = 0;

    let hidden_right = Target::Studio(StudioKey::local("eps-ui"));
    hw.compose_target = crate::hollywood::ComposeTarget::Studio(StudioKey::local("eps-ui"));
    hw.frame_scroll = reveal_target_scroll(
        area,
        &list,
        &status,
        &hw,
        &hidden_right,
        None,
        None,
        opts,
        &palette,
    );
    let mut buf = Buffer::empty(area);
    let hits = render(&mut buf, area, &list, None, &status, &hw, opts, &palette);
    let row = strip_text(&buf, &hits);
    assert!(
        row.contains("eps-ui"),
        "hidden right compose target revealed:\n{row}"
    );

    // Now cycle back to a studio hidden off the left edge.
    let hidden_left = Target::Studio(StudioKey::local("acme-shop"));
    hw.compose_target = crate::hollywood::ComposeTarget::Studio(StudioKey::local("acme-shop"));
    hw.frame_scroll = reveal_target_scroll(
        area,
        &list,
        &status,
        &hw,
        &hidden_left,
        None,
        None,
        opts,
        &palette,
    );
    let mut buf = Buffer::empty(area);
    let hits = render(&mut buf, area, &list, None, &status, &hw, opts, &palette);
    let row = strip_text(&buf, &hits);
    assert!(
        row.contains("acme-shop"),
        "hidden left compose target revealed:\n{row}"
    );
}
