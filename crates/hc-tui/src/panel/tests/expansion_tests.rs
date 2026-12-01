//! The selected entry's expansion and the studio-mode talk-line look:
//! full snippets with bodies, role progress trails, the focused-only
//! height change and the plain-chrome bypass.

use backlot_model::summary::Summary;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use unicode_width::UnicodeWidthStr;

use super::{machines, summary_json};
use crate::chrome::palette::Palette;
use crate::panel::{Panel, PanelMode, PanelRender, Row, Target, render, rows_with_width};

fn doc() -> Summary {
    let mut v = summary_json();
    v["studios"][0]["exchange"] = serde_json::json!([
        {
            "seq": 10,
            "who": "user",
            "to": "producer",
            "kind": "tell",
            "ask": true,
            "ts_ms": 1_000,
            "text": "check checkout flow",
            "file": "messages/10-tell.txt",
            "body": "Started with the cart, then the checkout page.\nThe payment stub is next."
        },
        {
            "seq": 11,
            "who": "director",
            "to": "user",
            "kind": "tell",
            "ts_ms": 2_000,
            "text": "recorded AD-6 and the plan",
            "body": "Cache key was stale; the new key is derived.\nMore detail follows."
        },
        {
            "seq": 12,
            "who": "producer",
            "to": "user",
            "kind": "report",
            "ts_ms": 3_000,
            "text": "Checkout verified",
            "file": "reports/12-checkout.md",
            "body": "Ran the full suite on staging and the checkout flow passes.\nThe payment stub is covered too."
        }
    ]);
    // Newest first, the order the summary document carries.
    v["studios"][0]["roles"][0]["recent_progress"] = serde_json::json!([
        { "text": "tests pass", "kind": "milestone", "ts_ms": 3_000 },
        { "text": "will fix it first", "kind": "decision", "ts_ms": 2_000 },
        { "text": "found the cache key", "kind": "finding", "ts_ms": 1_000 }
    ]);
    serde_json::from_value(v).unwrap()
}

fn panel() -> Panel {
    Panel {
        mode: PanelMode::Expanded,
        focused: true,
        ..Panel::new()
    }
}

fn draw(area: Rect, doc: &Summary, p: &Panel, now_ms: u64) -> (Buffer, PanelRender) {
    let mut buf = Buffer::empty(area);
    let list = machines(Some(doc));
    let cur = crate::studio::StudioKey::local("acme-shop");
    let hits = render(
        &mut buf,
        area,
        &list,
        |_| true,
        |_| true,
        p,
        p.mode,
        Some(&cur),
        Some(&cur),
        0,
        None,
        &Default::default(),
        None,
        false,
        false,
        true,
        &Default::default(),
        &Palette::backlot(),
        now_ms,
    );
    (buf, hits)
}

fn lines(buf: &Buffer, area: Rect) -> Vec<String> {
    (area.y..area.y + area.height)
        .map(|y| {
            let mut out = String::new();
            let mut x = area.x;
            while x < area.x + area.width {
                let sym = buf[(x, y)].symbol();
                out.push_str(sym);
                x += sym.width().max(1) as u16;
            }
            out
        })
        .collect()
}

#[test]
fn a_selected_talk_line_wraps_its_body_and_hints_the_file() {
    let doc = doc();
    let mut p = panel();
    p.selected = Some(Target::Talk("acme-shop".into(), 12));
    let area = Rect::new(0, 0, 60, 40);
    let (buf, _) = draw(area, &doc, &p, 5_000);
    let screen = lines(&buf, area);
    let row = screen
        .iter()
        .position(|l| l.contains("Checkout verified"))
        .expect("talk row drawn");
    // The one-line row carries the right-aligned age and the report chip.
    assert!(screen[row].contains("report"), "{}", screen[row]);
    assert!(screen[row].contains("2s"), "{}", screen[row]);
    // Below it the full snippet and body wrap under the glyph, ending
    // with the dim open hint.
    let expansion: String = screen[row + 1..row + 6].join("\n");
    assert!(
        expansion.contains("Ran the full suite on staging"),
        "{expansion}"
    );
    assert!(expansion.contains("⏎ open"), "{expansion}");
    // The selected entry lifts onto the raised row with the bar.
    let elev = Palette::backlot().elevation();
    assert_eq!(buf[(2, row as u16)].symbol(), "▌");
    assert_eq!(buf[(3, row as u16)].bg, elev.raised_row);
}

#[test]
fn a_selected_role_row_shows_its_trail_with_kind_glyphs() {
    let doc = doc();
    let mut p = panel();
    p.selected = Some(Target::Person("acme-shop".into(), "producer".into()));
    let area = Rect::new(0, 0, 60, 40);
    let (buf, _) = draw(area, &doc, &p, 5_000);
    let screen = lines(&buf, area);
    let row = screen
        .iter()
        .position(|l| l.contains("Ⓟ"))
        .expect("producer row drawn");
    let trail = screen[row + 1..row + 4].join("\n");
    assert!(trail.contains("◆ found the cache key"), "{trail}");
    assert!(trail.contains("■ will fix it first"), "{trail}");
    assert!(trail.contains("▣ tests pass"), "{trail}");
    // Newest first, each with its age.
    assert!(trail.find("tests pass") < trail.find("found the cache key"));
    assert!(trail.contains("2s") && trail.contains("4s"), "{trail}");
}

#[test]
fn an_unfocused_lot_keeps_its_heights() {
    let doc = doc();
    let mut focused = panel();
    focused.selected = Some(Target::Talk("acme-shop".into(), 12));
    let mut resting = panel();
    resting.selected = Some(Target::Talk("acme-shop".into(), 12));
    resting.focused = false;
    let list = machines(Some(&doc));
    let counts = |p: &Panel| {
        rows_with_width(
            &list,
            |_| true,
            |_| true,
            p,
            PanelMode::Expanded,
            None,
            60,
            56,
        )
        .len()
    };
    let with_selection = counts(&resting);
    let mut none = panel();
    none.focused = false;
    assert_eq!(counts(&none), with_selection, "no selection, no new rows");
    assert!(
        counts(&focused) > with_selection,
        "only the focused Lot grows"
    );
    let rows = rows_with_width(
        &list,
        |_| true,
        |_| true,
        &resting,
        PanelMode::Expanded,
        None,
        60,
        56,
    );
    assert!(
        !rows
            .iter()
            .any(|r| matches!(r, Row::TalkExpansion { .. } | Row::TrailNote { .. })),
        "unfocused draws no expansion"
    );
}

#[test]
fn the_studio_talk_line_look_shows_sender_chips_and_the_body_clause() {
    let doc = doc();
    let mut p = panel();
    p.selected = None;
    let area = Rect::new(0, 0, 66, 40);
    let (buf, _) = draw(area, &doc, &p, 5_000);
    let screen = lines(&buf, area);

    let user = screen
        .iter()
        .find(|l| l.contains("check checkout flow"))
        .expect("user line");
    assert!(user.contains("›"), "{user}");
    assert!(user.contains('?'), "the ask chip: {user}");

    let director = screen
        .iter()
        .find(|l| l.contains("recorded AD-6"))
        .expect("director line");
    assert!(director.contains('Ⓓ'), "{director}");
    // A bookkeeping title gains the body's first clause, dim.
    assert!(director.contains(" — Cache key was stale"), "{director}");

    let producer = screen
        .iter()
        .find(|l| l.contains("Checkout verified"))
        .expect("producer line");
    assert!(producer.contains('✦'), "{producer}");
    assert!(producer.contains("report"), "{producer}");
    // The age is right-aligned inside the frame.
    assert!(producer.rfind("2s").unwrap() > 40, "{producer}");
}

#[test]
fn plain_chrome_keeps_the_old_talk_line_and_no_expansion() {
    let doc = doc();
    let mut p = panel();
    p.plain_chrome = true;
    p.selected = Some(Target::Talk("acme-shop".into(), 11));
    let area = Rect::new(0, 0, 60, 40);
    let (buf, _) = draw(area, &doc, &p, 5_000);
    let screen = lines(&buf, area);
    let row = screen
        .iter()
        .find(|l| l.contains("recorded AD-6"))
        .expect("talk row");
    assert!(row.contains("✦ recorded AD-6 and the plan"), "{row}");
    assert!(!row.contains("Cache key"), "no body clause: {row}");
    assert!(!row.contains('Ⓓ'), "the old glyph is ✦: {row}");
    assert!(!screen.iter().any(|l| l.contains("⏎ open")), "{screen:?}");

    let list = machines(Some(&doc));
    let rows = rows_with_width(
        &list,
        |_| true,
        |_| true,
        &p,
        PanelMode::Expanded,
        None,
        60,
        56,
    );
    assert!(
        !rows
            .iter()
            .any(|r| matches!(r, Row::TalkExpansion { .. } | Row::TrailNote { .. })),
        "plain chrome draws no expansion"
    );
}

#[test]
fn the_selected_talk_row_is_bold_on_the_raised_row() {
    let doc = doc();
    let mut p = panel();
    p.selected = Some(Target::Talk("acme-shop".into(), 12));
    let area = Rect::new(0, 0, 60, 40);
    let (buf, _) = draw(area, &doc, &p, 5_000);
    let row = lines(&buf, area)
        .iter()
        .position(|l| l.contains("Checkout verified"))
        .unwrap() as u16;
    assert!(
        buf[(10, row)].modifier.contains(Modifier::BOLD),
        "selected talk text is bold"
    );
}

fn layout_rows<'a>(
    list: &'a [crate::panel::data::MachineSummary],
    p: &Panel,
    height: u16,
) -> Vec<Row<'a>> {
    rows_with_width(
        list,
        |_| true,
        |_| true,
        p,
        PanelMode::Expanded,
        None,
        height,
        56,
    )
}

/// Selecting the oldest drawn talk line never drops it from the
/// budget, and the expansion is cut to whatever room is left.
#[test]
fn a_selected_oldest_talk_line_stays_drawn_and_its_expansion_is_cut() {
    let doc = doc();
    let list = machines(Some(&doc));
    let mut p = panel();
    let oldest = Target::Talk("acme-shop".into(), 10);
    let found = (8u16..=40).find(|height| {
        p.selected = Some(oldest.clone());
        let rows = layout_rows(&list, &p, *height);
        let talks: Vec<u64> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Talk { line, .. } => Some(line.seq),
                _ => None,
            })
            .collect();
        let expansions: Vec<&Row> = rows
            .iter()
            .filter(|row| matches!(row, Row::TalkExpansion { .. }))
            .collect();
        talks == vec![10, 11, 12]
            && !expansions.is_empty()
            && matches!(
                expansions.last(),
                Some(Row::TalkExpansion { dim: true, .. })
            )
    });
    let height = found.expect("no dock height draws all three talks with a cut expansion");
    p.selected = Some(oldest);
    let rows = layout_rows(&list, &p, height);
    assert!(
        rows.iter()
            .any(|row| matches!(row, Row::Talk { line, .. } if line.seq == 10)),
        "the selected oldest talk line stays drawn"
    );
    let expansions: Vec<&Row> = rows
        .iter()
        .filter(|row| matches!(row, Row::TalkExpansion { .. }))
        .collect();
    assert!(
        matches!(
            expansions.last(),
            Some(Row::TalkExpansion { dim: true, .. })
        ),
        "the expansion ends on a dim cut marker: {expansions:?}"
    );
    assert!(expansions.len() < super::super::talk_expand::TALK_CAP);
}

/// The `… +N older` marker shows exactly when older lines exist beyond
/// the drawn window.
#[test]
fn the_older_hint_shows_only_when_older_lines_are_hidden() {
    let doc = doc();
    let list = machines(Some(&doc));
    let mut p = panel();
    let older_target = Target::Talk("acme-shop".into(), 11);
    let found = (8u16..=40).find(|height| {
        p.selected = Some(older_target.clone());
        let rows = layout_rows(&list, &p, *height);
        let talks: Vec<u64> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Talk { line, .. } => Some(line.seq),
                _ => None,
            })
            .collect();
        let older = rows
            .iter()
            .any(|row| matches!(row, Row::TalkExpansion { text, .. } if text.contains("+1 older")));
        talks == vec![11, 12] && older
    });
    let height = found.expect("no dock height draws the newest two talks");
    p.selected = Some(older_target);
    let rows = layout_rows(&list, &p, height);
    assert!(
        rows.iter()
            .any(|row| matches!(row, Row::TalkExpansion { text, .. } if text.contains("+1 older"))),
        "the oldest drawn line names the hidden older one"
    );

    p.selected = Some(Target::Talk("acme-shop".into(), 12));
    let rows = layout_rows(&list, &p, height);
    assert!(
        !rows.iter().any(|row| {
            matches!(row, Row::TalkExpansion { text, .. } if text.contains("older"))
        }),
        "the newest line hides nothing"
    );
}
