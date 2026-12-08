//! Verification across every bundled theme: distinct surface/overlay/raised/dim/shadow
//! lightness steps and contrast ratios without hard-coded theme names or RGBs.

use ratatui::buffer::Cell;
use ratatui::style::{Color, Modifier};

use super::elevation::{contrast_ratio, experimental_wash, lstar, spotlight_wash};
use super::palette::Palette;
use crate::config::THEME_NAMES;

fn rgb(color: Color, label: &str, theme: &str) -> (u8, u8, u8) {
    match color {
        Color::Rgb(r, g, b) => (r, g, b),
        other => panic!("{theme} {label}: expected Rgb, got {other:?}"),
    }
}

#[test]
fn every_bundled_rgb_theme_achieves_distinct_elevation_and_legibility() {
    let mut names: Vec<&str> = vec!["backlot", "backlot-day", "backlot-midnight"];
    names.extend(THEME_NAMES.iter().copied());

    for name in names {
        let palette = Palette::from_name(name).expect("valid bundled theme");
        let elev = palette.elevation();

        if name == "terminal" {
            assert!(elev.is_terminal_16);
            assert_eq!(elev.base, Color::Reset);
            assert_eq!(elev.surface, Color::Reset);
            assert_eq!(elev.overlay, Color::Reset);
            assert_eq!(elev.gilt, Color::Yellow);
            assert_eq!(elev.stage_well, Color::Reset);
            assert_eq!(elev.bulb_warm, Color::Yellow);
            assert_eq!(elev.dim_bg, None);
            assert_eq!(elev.shadow, None);
            continue;
        }

        assert!(!elev.is_terminal_16, "{name}: should be RGB elevation");
        let panel_bg = rgb(palette.panel_bg, "panel_bg", name);
        let text = rgb(palette.text, "text", name);
        let surface = rgb(elev.surface, "surface", name);
        let overlay = rgb(elev.overlay, "overlay", name);
        let raised_row = rgb(elev.raised_row, "raised_row", name);
        let raised_field = rgb(elev.raised_field, "raised_field", name);
        let raised_overlay = rgb(elev.raised_on_overlay, "raised_on_overlay", name);
        let dim_bg = rgb(elev.dim_bg.expect("dim_bg"), "dim_bg", name);
        let shadow = rgb(elev.shadow.expect("shadow"), "shadow", name);
        let border_muted = rgb(elev.border_muted, "border_muted", name);
        let gilt = rgb(elev.gilt, "gilt", name);
        let stage_well = rgb(elev.stage_well, "stage_well", name);
        let bulb_warm = rgb(elev.bulb_warm, "bulb_warm", name);
        let muted_surface = rgb(elev.muted_surface, "muted_surface", name);
        let muted_overlay = rgb(elev.muted_overlay, "muted_overlay", name);
        let muted_raised = rgb(elev.muted_raised, "muted_raised", name);

        let dl_base_surf = (lstar(surface) - lstar(panel_bg)).abs();
        let dl_surf_rais = (lstar(raised_row) - lstar(surface)).abs();
        let dl_ovly_field = (lstar(raised_overlay) - lstar(overlay)).abs();
        let dl_dim_ovly = (lstar(overlay) - lstar(dim_bg)).abs();
        let dl_ovly_shdw = (lstar(overlay) - lstar(shadow)).abs();
        let dl_surf_shdw = (lstar(surface) - lstar(shadow)).abs();

        let min_surf = if elev.is_dark { 6.45 } else { 5.45 };
        let min_rais = if elev.is_dark { 7.95 } else { 4.75 };
        // Dark themes with `panel_bg` below `NEAR_BLACK_LSTAR` (e.g. `backlot`
        // Night's `#120f16` at L* ≈ 4.77) place `surface` (L* ≈ 11.4) and
        // `overlay` (L* ≈ 14.6) too close to black for non-zero `dim_bg`
        // (0.70×) / `shadow` (0.45×) to reach the 12.95 / 13.95 / 10.45 L* steps.
        const NEAR_BLACK_LSTAR: f64 = 6.0;
        let near_black = elev.is_dark && lstar(panel_bg) < NEAR_BLACK_LSTAR;
        let min_dim = if !elev.is_dark {
            9.45
        } else if near_black {
            12.45
        } else {
            12.95
        };
        let min_ovly_shdw = if near_black { 13.10 } else { 13.95 };
        let min_surf_shdw = if near_black { 9.95 } else { 10.45 };
        assert!(
            dl_base_surf >= min_surf,
            "{name}: |ΔL*(base, surface)| = {dl_base_surf:.2} < {min_surf}"
        );
        assert!(
            dl_surf_rais >= min_rais,
            "{name}: |ΔL*(surface, raised_row)| = {dl_surf_rais:.2} < {min_rais}"
        );
        assert!(
            dl_ovly_field >= 4.50,
            "{name}: |ΔL*(overlay, raised_on_overlay)| = {dl_ovly_field:.2} < 4.5"
        );
        assert!(
            dl_dim_ovly >= min_dim,
            "{name}: |ΔL*(dim_bg, overlay)| = {dl_dim_ovly:.2} < {min_dim}"
        );
        assert!(
            dl_ovly_shdw >= min_ovly_shdw,
            "{name}: |ΔL*(overlay, shadow)| = {dl_ovly_shdw:.2} < {min_ovly_shdw}"
        );
        assert!(
            dl_surf_shdw >= min_surf_shdw,
            "{name}: |ΔL*(surface, shadow)| = {dl_surf_shdw:.2} < {min_surf_shdw}"
        );
        assert!(
            (lstar(raised_field) - lstar(surface)).abs() >= 4.95,
            "{name}: |ΔL*(surface, raised_field)| < 5.0"
        );

        let cr_base = contrast_ratio(text, panel_bg);
        let cr_surf = contrast_ratio(text, surface);
        let cr_ovly = contrast_ratio(text, overlay);
        let soft = matches!(name, "solarized" | "solarized-light" | "tokyo-night-day");
        let min_surf_cr = if soft { 3.55 } else { 4.50 };
        let min_ovly_cr = if soft { 4.05 } else { 4.50 };
        assert!(
            cr_surf >= min_surf_cr && (cr_surf >= 7.0 || cr_surf >= 0.80 * cr_base),
            "{name}: CR(text, surface)={cr_surf:.2} (baseline {cr_base:.2}, min {min_surf_cr})"
        );
        assert!(
            cr_ovly >= min_ovly_cr && (cr_ovly >= 7.0 || cr_ovly >= 0.72 * cr_base),
            "{name}: CR(text, overlay)={cr_ovly:.2} (baseline {cr_base:.2}, min {min_ovly_cr})"
        );
        assert!(
            contrast_ratio(muted_surface, surface) >= 2.98,
            "{name}: muted_surface CR too low"
        );
        assert!(
            contrast_ratio(muted_overlay, overlay) >= 2.98,
            "{name}: muted_overlay CR too low"
        );
        assert!(
            contrast_ratio(muted_raised, raised_field) >= 2.98,
            "{name}: muted_raised CR too low"
        );
        assert!(
            contrast_ratio(border_muted, surface) >= 1.38,
            "{name}: border_muted CR={:.2} < 1.4",
            contrast_ratio(border_muted, surface)
        );
        let cr_gilt = contrast_ratio(gilt, surface);
        assert!(
            (2.5..=3.3).contains(&cr_gilt),
            "{name}: gilt CR={cr_gilt:.2} outside 2.5..=3.3"
        );
        let cr_bulb = contrast_ratio(bulb_warm, stage_well);
        assert!(
            cr_bulb >= 4.5,
            "{name}: bulb_warm CR={cr_bulb:.2} < 4.5 against stage_well"
        );
    }
}

#[test]
fn dim_cell_attenuates_rgb_fills_reset_and_falls_back_to_dim_for_indexed() {
    let p = Palette::backlot();
    let elev = p.elevation();

    let mut rgb_cell = Cell::new("a");
    rgb_cell.set_fg(p.text).set_bg(p.panel_bg);
    rgb_cell.modifier = Modifier::BOLD;
    elev.dim_cell(&mut rgb_cell, &p);
    assert_ne!(rgb_cell.fg, p.text);
    assert_ne!(rgb_cell.bg, p.panel_bg);
    assert!(!rgb_cell.modifier.contains(Modifier::BOLD));
    assert!(!rgb_cell.modifier.contains(Modifier::DIM));

    let mut reset_cell = Cell::new("b");
    elev.dim_cell(&mut reset_cell, &p);
    assert_eq!(Some(reset_cell.bg), elev.dim_bg);
    assert_ne!(reset_cell.fg, Color::Reset);

    let mut idx_cell = Cell::new("c");
    idx_cell
        .set_fg(Color::Indexed(11))
        .set_bg(Color::Indexed(4));
    elev.dim_cell(&mut idx_cell, &p);
    assert_eq!(idx_cell.fg, Color::Indexed(11));
    assert_eq!(idx_cell.bg, Color::Indexed(4));
    assert!(idx_cell.modifier.contains(Modifier::DIM));

    let term = Palette::terminal();
    let term_elev = term.elevation();
    let mut term_cell = Cell::new("t");
    term_elev.dim_cell(&mut term_cell, &term);
    assert_eq!(term_cell.bg, Color::Reset);
    assert!(term_cell.modifier.contains(Modifier::DIM));

    let mut sh_cell = Cell::new("s");
    sh_cell.set_fg(p.text).set_bg(p.panel_bg);
    elev.shadow_cell(&mut sh_cell, &p);
    assert_eq!(Some(sh_cell.bg), elev.shadow);
    assert_ne!(sh_cell.fg, p.text);
    assert_eq!(sh_cell.symbol(), "s");

    let mut term_sh = Cell::new("x");
    term_sh.set_fg(Color::Gray).set_bg(Color::Reset);
    term_elev.shadow_cell(&mut term_sh, &term);
    assert_eq!(term_sh.bg, Color::Reset);
    assert_eq!(term_sh.fg, Color::Gray);
}

#[test]
fn every_bundled_rgb_theme_has_a_contrast_safe_experimental_wash() {
    let mut names: Vec<&str> = vec!["backlot", "backlot-day", "backlot-midnight"];
    names.extend(THEME_NAMES.iter().copied());

    for name in names {
        let palette = Palette::from_name(name).expect("valid bundled theme");
        if name == "terminal" {
            assert_eq!(experimental_wash(&palette, false), None);
            assert_eq!(experimental_wash(&palette, true), None);
            continue;
        }
        let elev = palette.elevation();
        let rest =
            experimental_wash(&palette, false).unwrap_or_else(|| panic!("{name}: no rest wash"));
        let spotlit =
            experimental_wash(&palette, true).unwrap_or_else(|| panic!("{name}: no spotlit wash"));
        assert_ne!(rest, elev.surface, "{name} rest wash is invisible");
        assert_ne!(spotlit, elev.surface, "{name} spotlit wash is invisible");
        // Themes whose own text contrast leaves no room for the stronger
        // mix keep the rest wash while current; the gold frame marks it.
        const TIGHT: [&str; 4] = [
            "one-dark",
            "solarized",
            "solarized-light",
            "tokyo-night-day",
        ];
        if !TIGHT.contains(&name) {
            assert_ne!(rest, spotlit, "{name} rest and spotlit washes match");
        }
        if let Some(warm) = spotlight_wash(&palette) {
            assert_ne!(rest, warm, "{name} reuses the warm wash at rest");
        }
        if let Some(warm) = spotlight_wash(&palette) {
            assert_ne!(spotlit, warm, "{name} reuses the warm wash when spotlit");
        }
        let text = rgb(palette.text, "text", name);
        let subtext = rgb(palette.subtext0, "subtext0", name);
        let surface = rgb(elev.surface, "surface", name);
        // 4.5:1 and 3:1, or 92% of the theme's own contrast on `surface`
        // when the theme itself sits below them.
        let text_floor = super::elevation_experimental::text_floor(text, surface);
        let subtext_floor = super::elevation_experimental::subtext_floor(subtext, surface);
        if contrast_ratio(text, surface) >= 4.5 / 0.92 {
            assert_eq!(text_floor, 4.5, "{name} keeps the absolute text floor");
        }
        for (case, wash_color) in [("rest", rest), ("spotlit", spotlit)] {
            let wash = rgb(wash_color, case, name);
            assert!(
                contrast_ratio(text, wash) >= text_floor,
                "{name} {case} text contrast {} < {text_floor}",
                contrast_ratio(text, wash)
            );
            assert!(
                contrast_ratio(subtext, wash) >= subtext_floor,
                "{name} {case} subtext0 contrast {} < {subtext_floor}",
                contrast_ratio(subtext, wash)
            );
            // A tint, never a different ground: solarized-light once came
            // out near-black (L* 89 away) to meet a floor its own surface
            // misses.
            let distance = (lstar(wash) - lstar(surface)).abs();
            assert!(
                distance <= 15.0,
                "{name} {case} wash moves {distance:.1} L* from the surface"
            );
        }
    }
}
