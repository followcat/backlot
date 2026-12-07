//! The current studio's spotlight in the Lot at 38 columns: a heavy lit
//! `┏━┓` frame over a warm wash against quiet `border_muted` blocks,
//! precedence (selected `╔═╗`, entered `┏━┓` without the wash),
//! `(machine, id)` key matching, collapsed invariant, long CJK titles,
//! the 16-colour `terminal` fallback, the `--plain` / `source = "herdr"`
//! bypass, and hit-map invariance.

use backlot_model::summary::Summary;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};

use crate::chrome::elevation::spotlight_wash;
use unicode_width::UnicodeWidthStr;

use super::{machines, remote, summary_json};
use crate::chrome::palette::Palette;
use crate::panel::data::MachineSummary;
use crate::panel::{Panel, PanelMode, PanelRender, Target, render};
use crate::studio::StudioKey;

fn panel(mode: PanelMode) -> Panel {
    Panel {
        mode,
        ..Panel::new()
    }
}

fn draw_with(
    area: Rect,
    list: &[MachineSummary],
    p: &Panel,
    cur: Option<&StudioKey>,
    mark: Option<&StudioKey>,
    pal: &Palette,
) -> (Buffer, PanelRender) {
    let mut buf = Buffer::empty(area);
    let hits = render(
        &mut buf,
        area,
        list,
        |_| true,
        |_| true,
        p,
        p.mode,
        cur,
        mark,
        0,
        Some("Local"),
        &Default::default(),
        None,
        false,
        false,
        true,
        &Default::default(),
        pal,
        1,
    );
    (buf, hits)
}

fn line_at(buf: &Buffer, area: Rect, y: u16) -> String {
    let mut out = String::new();
    let mut x = area.x;
    while x < area.x + area.width {
        let sym = buf[(x, y)].symbol();
        out.push_str(sym);
        x = x.saturating_add(sym.width().max(1) as u16);
    }
    out
}

fn screen_lines(buf: &Buffer, area: Rect) -> Vec<String> {
    (area.y..area.y + area.height)
        .map(|y| line_at(buf, area, y))
        .collect()
}

fn two_studio_doc() -> Summary {
    let mut val = summary_json();
    val["studios"].as_array_mut().unwrap().push(serde_json::json!({
        "id": "beta-api",
        "title": "Beta api",
        "state": "live",
        "requirement_version": 1,
        "mode": "standard",
        "open_reviews": 0,
        "waiting": 0,
        "roles": [{ "role": "producer", "name": "producer", "terminal": "t9", "state": "live", "work": "working" }]
    }));
    serde_json::from_value(val).unwrap()
}

fn block_bounds(buf: &Buffer, area: Rect, id_needle: &str) -> (u16, u16) {
    let top = (area.y..area.bottom())
        .find(|&y| {
            let line = line_at(buf, area, y);
            (line.contains('╭') || line.contains('╔') || line.contains('┏'))
                && line.contains(id_needle)
        })
        .unwrap_or_else(|| panic!("missing block top for {id_needle}"));
    let bot = (top + 1..area.bottom())
        .find(|&y| matches!(buf[(area.x + 1, y)].symbol(), "╰" | "╚" | "┗"))
        .unwrap_or_else(|| panic!("missing block bottom for {id_needle}"));
    (top, bot)
}

/// Every border cell of the block between `top` and `bot` (corners,
/// rules and sides) in `fg` with `bg` underneath.
fn assert_frame(buf: &Buffer, top: u16, bot: u16, fg: Color, bg: Color, label: &str) {
    for y in top..=bot {
        for x in [1, 37] {
            assert_eq!(buf[(x, y)].fg, fg, "{label} side fg ({x},{y})");
            assert_eq!(buf[(x, y)].bg, bg, "{label} side bg ({x},{y})");
        }
    }
    for x in 1..=37 {
        let cell = &buf[(x, bot)];
        assert_eq!(cell.fg, fg, "{label} bottom fg x={x}");
        assert_eq!(cell.bg, bg, "{label} bottom bg x={x}");
        assert_ne!(cell.symbol(), "▪", "{label} no bulbs x={x}");
    }
}

#[test]
fn lot_38_cols_current_spotlight_vs_resting_selected_and_entered_precedence() {
    let pal = Palette::backlot();
    let elev = pal.elevation();
    let wash = spotlight_wash(&pal).expect("an RGB theme has a wash");
    assert_ne!(wash, elev.surface);
    let doc = two_studio_doc();
    let list = machines(Some(&doc));
    let area = Rect::new(0, 0, 38, 28);
    let acme = StudioKey::local("acme-shop");

    // 1. Resting, current = acme-shop: a heavy bold `accent` frame over the
    //    warm wash; `beta-api` stays a quiet `border_muted` `╭─╮` on `surface`.
    let resting = panel(PanelMode::Expanded);
    let (rbuf, rhits) = draw_with(area, &list, &resting, Some(&acme), Some(&acme), &pal);
    let rlines = screen_lines(&rbuf, area);
    let (acme_top, acme_bot) = block_bounds(&rbuf, area, "acme-shop");
    let (beta_top, beta_bot) = block_bounds(&rbuf, area, "beta-api");

    assert_eq!(rbuf[(1, acme_top)].symbol(), "┏");
    assert_eq!(rbuf[(37, acme_top)].symbol(), "┓");
    assert_eq!(rbuf[(1, acme_bot)].symbol(), "┗");
    assert_eq!(rbuf[(37, acme_bot)].symbol(), "┛");
    assert!(rbuf[(1, acme_top)].modifier.contains(Modifier::BOLD));
    for y in (acme_top + 1)..acme_bot {
        let sides = (rbuf[(1, y)].symbol(), rbuf[(37, y)].symbol());
        assert!(matches!(sides, ("┃", "┃") | ("┣", "┫")), "y={y}: {sides:?}");
        // The wash fills the row, not just its edges (the `› tell` input
        // keeps its own field).
        if rlines[y as usize].contains("tell ") {
            continue;
        }
        let washed = (1..=37).filter(|&x| rbuf[(x, y)].bg == wash).count();
        assert!(
            washed >= 20,
            "y={y} washed {washed}: {:?}",
            rlines[y as usize]
        );
    }
    assert_frame(&rbuf, acme_top + 1, acme_bot, pal.accent, wash, "acme");
    assert!(rlines[acme_top as usize].contains(" ▸ acme-shop "));
    assert!(!rlines[acme_top as usize].contains('▪'));

    assert_eq!(rbuf[(1, beta_top)].symbol(), "╭");
    assert_eq!(rbuf[(1, beta_bot)].symbol(), "╰");
    assert_frame(
        &rbuf,
        beta_top,
        beta_bot,
        elev.border_muted,
        elev.surface,
        "beta",
    );
    assert!(!rlines[beta_top as usize].contains('▪'));

    // 2. Current and selected at `LotLevel::Studios`: double `╔═╗` in `accent`, no wash.
    let mut selected = panel(PanelMode::Expanded);
    selected.focused = true;
    selected.selected = Some(Target::Studio(acme.clone()));
    let (sbuf, shits) = draw_with(area, &list, &selected, Some(&acme), Some(&acme), &pal);
    let (stop, sbot) = block_bounds(&sbuf, area, "acme-shop");
    assert_eq!(sbuf[(1, stop)].symbol(), "╔");
    assert_eq!(sbuf[(1, sbot)].symbol(), "╚");
    assert_frame(
        &sbuf,
        stop + 1,
        sbot,
        pal.accent,
        elev.surface,
        "selected acme",
    );
    assert_eq!(rhits.title, shits.title);
    assert_eq!(rhits.rows.len(), shits.rows.len());

    // 3. Current and entered (`LotLevel::InsideStudio`): heavy `┏━┓` in `accent`,
    //    without the wash — the cursor's rows keep their own highlight.
    let mut entered = panel(PanelMode::Expanded);
    entered.focused = true;
    entered.entered_studio = Some(acme.clone());
    entered.selected = Some(Target::Person(acme.clone(), "producer".into()));
    let (ebuf, _) = draw_with(area, &list, &entered, Some(&acme), Some(&acme), &pal);
    let (etop, ebot) = block_bounds(&ebuf, area, "acme-shop");
    assert_eq!(ebuf[(1, etop)].symbol(), "┏");
    assert_eq!(ebuf[(1, etop)].fg, pal.accent);
    assert_eq!(ebuf[(1, ebot)].symbol(), "┗");
    assert_eq!(ebuf[(1, ebot)].bg, elev.surface);

    // 4. Another studio selected while `acme-shop` is current: `beta-api` takes
    //    `╔═╗`, and `acme-shop` keeps its spotlight.
    let mut other_sel = panel(PanelMode::Expanded);
    other_sel.focused = true;
    other_sel.selected = Some(Target::Studio(StudioKey::local("beta-api")));
    let (obuf, _) = draw_with(area, &list, &other_sel, Some(&acme), Some(&acme), &pal);
    let (oa_top, oa_bot) = block_bounds(&obuf, area, "acme-shop");
    let (ob_top, _) = block_bounds(&obuf, area, "beta-api");
    assert_eq!(obuf[(1, oa_top)].symbol(), "┏");
    assert_frame(&obuf, oa_top + 1, oa_bot, pal.accent, wash, "spotlit acme");
    assert_eq!(obuf[(1, ob_top)].symbol(), "╔");
    assert_eq!(obuf[(1, ob_top)].fg, pal.accent);

    if std::env::var_os("LOT_SPOTLIGHT_DUMP").is_some() {
        eprintln!("=== LOT 38-COL SPOTLIGHT ===\n{}", rlines.join("\n"));
    }
}

#[test]
fn lot_38_cols_cjk_long_title_keeps_its_sign_and_tail_in_the_spotlight() {
    let pal = Palette::backlot();
    let elev = pal.elevation();
    let mut val = summary_json();
    val["studios"][0]["id"] = serde_json::json!("中文长名称测试工作室标题示例");
    val["studios"][0]["title"] = serde_json::json!("中文长名称测试工作室标题示例");
    let doc: Summary = serde_json::from_value(val).unwrap();
    let list = machines(Some(&doc));
    let key = StudioKey::local("中文长名称测试工作室标题示例");
    let area = Rect::new(0, 0, 38, 22);
    let p = panel(PanelMode::Expanded);

    let (buf, _) = draw_with(area, &list, &p, Some(&key), Some(&key), &pal);
    let top_line = line_at(&buf, area, 1);
    assert_eq!(top_line.width(), 38, "{top_line:?}");
    assert!(top_line.starts_with("│┏━ ▸ 中文"), "{top_line:?}");
    assert!(top_line.ends_with("● r1·0/0━┓"), "{top_line:?}");
    assert_eq!(buf[(1, 1)].fg, pal.accent);
    assert_eq!(buf[(37, 1)].fg, pal.accent);
    let sign: Vec<u16> = (0..38)
        .filter(|&x| buf[(x, 1)].bg == elev.bulb_warm)
        .collect();
    assert!(!sign.is_empty(), "the lit sign: {top_line:?}");
}

#[test]
fn lot_matches_machine_plus_id_and_collapsed_current_keeps_one_line() {
    let pal = Palette::backlot();
    let elev = pal.elevation();
    let wash = spotlight_wash(&pal).unwrap();
    let doc = serde_json::from_value::<Summary>(summary_json()).unwrap();
    let list = vec![
        machines(Some(&doc)).into_iter().next().unwrap(),
        remote(&doc),
    ];
    let remote_key = StudioKey {
        machine: Some("host-b".into()),
        id: "acme-shop".into(),
    };
    let area = Rect::new(0, 0, 38, 26);
    let p = panel(PanelMode::Expanded);
    let (buf, _) = draw_with(area, &list, &p, Some(&remote_key), Some(&remote_key), &pal);
    let (local_top, local_bot) = block_bounds(&buf, area, "acme-shop · Local");
    let (remote_top, remote_bot) = block_bounds(&buf, area, "acme-shop · host-b");
    assert_frame(
        &buf,
        local_top,
        local_bot,
        elev.border_muted,
        elev.surface,
        "local",
    );
    assert_eq!(buf[(1, remote_top)].symbol(), "┏");
    assert_frame(&buf, remote_top + 1, remote_bot, pal.accent, wash, "remote");

    // Collapsed one-line studio stays a single row with no frame or wash added.
    let mut collapsed = panel(PanelMode::Expanded);
    collapsed.collapsed_blocks.insert(remote_key.clone());
    let (cbuf, chits) = draw_with(
        area,
        &list,
        &collapsed,
        Some(&remote_key),
        Some(&remote_key),
        &pal,
    );
    let stacked_y = chits
        .rows
        .iter()
        .find(|(_, t)| *t == Target::Block(remote_key.clone()))
        .expect("stacked row")
        .0
        .y;
    assert_eq!(cbuf[(1, stacked_y)].symbol(), "╶");
    assert_ne!(cbuf[(1, stacked_y)].bg, wash);
}

#[test]
fn lot_16_colour_plain_and_hit_map_invariants() {
    let doc = two_studio_doc();
    let list = machines(Some(&doc));
    let area = Rect::new(0, 0, 38, 28);
    let acme = StudioKey::local("acme-shop");

    // 16-colour `terminal` theme: no wash to mix, so the spotlight is a heavy
    // bold `bulb_warm` (`Yellow`) frame; other blocks are plain `border_muted`.
    let term_pal = Palette::terminal();
    let term_elev = term_pal.elevation();
    assert_eq!(spotlight_wash(&term_pal), None);
    let p = panel(PanelMode::Expanded);
    let (tbuf, thits) = draw_with(area, &list, &p, Some(&acme), Some(&acme), &term_pal);
    let (acme_top, acme_bot) = block_bounds(&tbuf, area, "acme-shop");
    let (beta_top, _) = block_bounds(&tbuf, area, "beta-api");
    for (x, y) in [(1, acme_top), (37, acme_top), (1, acme_bot), (20, acme_bot)] {
        assert_eq!(tbuf[(x, y)].fg, Color::Yellow, "({x},{y})");
        assert!(tbuf[(x, y)].modifier.contains(Modifier::BOLD), "({x},{y})");
        assert!(!tbuf[(x, y)].modifier.contains(Modifier::DIM), "({x},{y})");
    }
    assert_eq!(tbuf[(1, acme_top)].symbol(), "┏");
    assert_eq!(tbuf[(1, beta_top)].fg, term_elev.border_muted);
    // The current studio's sign reverses a `bulb_warm` foreground on 16 colours.
    let sign_x = (2..38)
        .find(|&x| tbuf[(x, acme_top)].symbol() == "▸")
        .expect("the ▸ mark");
    assert_eq!(tbuf[(sign_x, acme_top)].fg, term_elev.bulb_warm);
    assert!(
        tbuf[(sign_x, acme_top)]
            .modifier
            .contains(Modifier::REVERSED)
    );

    // Plain / `source = "herdr"` bypass (`plain_chrome = true`): `border_muted`, no spotlight.
    let pal = Palette::backlot();
    let elev = pal.elevation();
    let mut plain = panel(PanelMode::Expanded);
    plain.plain_chrome = true;
    let (pbuf, phits) = draw_with(area, &list, &plain, Some(&acme), Some(&acme), &pal);
    let (ptop, pbot) = block_bounds(&pbuf, area, "acme-shop");
    assert_eq!(pbuf[(1, ptop)].symbol(), "╭");
    assert_frame(&pbuf, ptop, pbot, elev.border_muted, elev.surface, "plain");

    // Hit map invariance: the spotlight vs no mark keeps identical title, body, and row rects.
    let (_, no_mark_hits) = draw_with(area, &list, &p, Some(&acme), None, &pal);
    assert_eq!(thits.title, no_mark_hits.title);
    assert_eq!(thits.body, no_mark_hits.body);
    assert_eq!(thits.rows, no_mark_hits.rows);
    assert_eq!(phits.title, no_mark_hits.title);
    assert_eq!(phits.body, no_mark_hits.body);
    assert_eq!(phits.rows, no_mark_hits.rows);
}
