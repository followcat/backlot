//! The experimental studio's teal ground. Kept outside `elevation.rs`
//! so the elevation derivation stays within the file-size budget; the
//! public token wrapper remains beside `spotlight_wash`.
use ratatui::style::Color;

use super::elevation::{contrast_ratio, mix, scale_rgb};
use super::palette::Palette;

type Rgb = (u8, u8, u8);
type WashChoice = (f64, Rgb, Rgb);

fn rgb(color: Color) -> Option<(u8, u8, u8)> {
    match color {
        Color::Rgb(r, g, b) => Some((r, g, b)),
        _ => None,
    }
}

fn legible(text: (u8, u8, u8), subtext: (u8, u8, u8), wash: (u8, u8, u8)) -> bool {
    contrast_ratio(text, wash) >= 4.5 && contrast_ratio(subtext, wash) >= 3.0
}

/// Find a legible mix toward `target`, preferring `preferred` exactly.
/// Dark themes first keep that strength and pull the mixed colour down
/// in lightness: their teals are often much brighter than the surface,
/// and a slightly deepened teal reads better than an invisible mix.
/// Every theme then pulls the mix toward zero, and finally strengthens
/// it, before the caller tries another target.
fn mixed_wash(
    surface: (u8, u8, u8),
    target: (u8, u8, u8),
    preferred: f64,
    text: (u8, u8, u8),
    subtext: (u8, u8, u8),
    dark: bool,
) -> Option<(f64, (u8, u8, u8))> {
    if dark {
        let mixed = mix(surface, target, preferred);
        for step in 0..=100 {
            let wash = scale_rgb(mixed, 1.0 - f64::from(step) / 200.0);
            if wash != surface && legible(text, subtext, wash) {
                return Some((preferred, wash));
            }
        }
    }
    for step in 0..1000 {
        let t = preferred * (1.0 - f64::from(step) / 1000.0);
        let wash = mix(surface, target, t);
        if wash == surface {
            break;
        }
        if legible(text, subtext, wash) {
            return Some((t, wash));
        }
    }
    for step in 1..=200 {
        let t = preferred + (1.0 - preferred) * f64::from(step) / 200.0;
        let wash = mix(surface, target, t);
        if legible(text, subtext, wash) {
            return Some((t, wash));
        }
    }
    None
}

/// The last resort for a palette whose own text tokens already miss
/// the contrast floors on `surface`: keep teal's hue and lower its
/// lightness until the floors are met.
fn scaled_teal_wash(
    surface: (u8, u8, u8),
    teal: (u8, u8, u8),
    text: (u8, u8, u8),
    subtext: (u8, u8, u8),
) -> Option<(f64, (u8, u8, u8))> {
    for step in 0..=200 {
        let wash = scale_rgb(teal, 1.0 - f64::from(step) / 200.0);
        if wash != surface && legible(text, subtext, wash) {
            return Some((1.0, wash));
        }
    }
    None
}

/// The wash before the rest/spotlit distinction is enforced. Light
/// themes prefer teal itself, so their ground darkens in the same way
/// the other elevation tokens invert; when that cannot meet the floors
/// they try a high-key teal target instead.
fn base_wash(palette: &Palette, spotlit: bool) -> Option<WashChoice> {
    let elev = palette.elevation();
    if elev.is_terminal_16 {
        return None;
    }
    let surface = rgb(elev.surface)?;
    let teal = rgb(palette.teal)?;
    let text = rgb(palette.text)?;
    let subtext = rgb(palette.subtext0)?;
    let preferred = if spotlit { 0.14 } else { 0.08 };
    let direct = mixed_wash(surface, teal, preferred, text, subtext, elev.is_dark);
    if direct.is_some() || elev.is_dark {
        return direct
            .or_else(|| scaled_teal_wash(surface, teal, text, subtext))
            .map(|(t, wash)| (t, teal, wash));
    }
    let high_key = mix(teal, (255, 255, 255), 0.90);
    mixed_wash(surface, high_key, preferred, text, subtext, false)
        .map(|(t, wash)| (t, high_key, wash))
        .or_else(|| scaled_teal_wash(surface, teal, text, subtext).map(|(t, wash)| (t, teal, wash)))
}

pub(super) fn wash(palette: &Palette, spotlit: bool) -> Option<(u8, u8, u8)> {
    let (_, target, mut ground) = base_wash(palette, spotlit)?;
    if spotlit && base_wash(palette, false).map(|(_, _, rest)| rest) == Some(ground) {
        // Rounding can collapse the two strengths on a theme sitting
        // exactly on a contrast floor. First strengthen toward the same
        // target until one RGB step separates them; only then walk teal's
        // lightness scale for another legible colour.
        let teal = rgb(palette.teal)?;
        let text = rgb(palette.text)?;
        let subtext = rgb(palette.subtext0)?;
        for step in 1..=1000 {
            let candidate = mix(ground, target, f64::from(step) / 1000.0);
            if candidate != ground && legible(text, subtext, candidate) {
                ground = candidate;
                break;
            }
        }
        if base_wash(palette, false).map(|(_, _, rest)| rest) == Some(ground) {
            for step in 0..=1000 {
                let candidate = scale_rgb(teal, 1.0 - f64::from(step) / 1000.0);
                if candidate != ground && legible(text, subtext, candidate) {
                    ground = candidate;
                    break;
                }
            }
        }
    }
    Some(ground)
}
