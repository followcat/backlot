//! The experimental studio's teal ground. Kept outside `elevation.rs`
//! so the elevation derivation stays within the file-size budget; the
//! public token wrapper remains beside `spotlight_wash`.
//!
//! The rule: `surface` mixed toward `teal`, 0.08 at rest and 0.14 when
//! spotlit, pulled back in 0.005 steps until `text` and `subtext0` keep
//! their floors on the wash. A floor is 4.5:1 for `text` and 3:1 for
//! `subtext0` — or 92% of that token's own contrast on `surface` when the
//! theme itself sits below it (solarized, one-dark, tokyo-night-day). A
//! low-contrast theme therefore gets a quiet tint near its own surface,
//! never an extreme colour bought to meet a floor its surface misses.
//!
//! The rest mix stops at 0.04, below which the tint stops reading; a theme
//! with no legible rest mix has no wash (`None`) and only the `exp` tag
//! marks it. The spotlit mix stops 0.03 above the rest mix; a theme too
//! tight for that keeps its rest wash while current, where the gold frame
//! already marks the current studio.
use ratatui::style::Color;

use super::elevation::{contrast_ratio, mix};
use super::palette::Palette;

type Rgb = (u8, u8, u8);

const REST: f64 = 0.08;
const SPOTLIT: f64 = 0.14;
const QUIETEST: f64 = 0.04;
const SPOT_GAP: f64 = 0.03;
const STEP: f64 = 0.005;
/// A theme below a floor keeps this share of its own contrast.
const OWN_SHARE: f64 = 0.92;

fn rgb(color: Color) -> Option<Rgb> {
    match color {
        Color::Rgb(r, g, b) => Some((r, g, b)),
        _ => None,
    }
}

/// The colours and floors one theme's wash is measured against.
struct Inks {
    surface: Rgb,
    teal: Rgb,
    text: Rgb,
    subtext: Rgb,
    text_floor: f64,
    subtext_floor: f64,
}

impl Inks {
    fn of(palette: &Palette) -> Option<Self> {
        let elev = palette.elevation();
        if elev.is_terminal_16 {
            return None;
        }
        let surface = rgb(elev.surface)?;
        let text = rgb(palette.text)?;
        let subtext = rgb(palette.subtext0)?;
        Some(Self {
            surface,
            teal: rgb(palette.teal)?,
            text,
            subtext,
            text_floor: text_floor(text, surface),
            subtext_floor: subtext_floor(subtext, surface),
        })
    }

    fn legible(&self, wash: Rgb) -> bool {
        wash != self.surface
            && contrast_ratio(self.text, wash) >= self.text_floor
            && contrast_ratio(self.subtext, wash) >= self.subtext_floor
    }

    /// The strongest legible mix from `from` down to `to`, inclusive.
    fn strongest(&self, from: f64, to: f64) -> Option<(f64, Rgb)> {
        let steps = ((from - to) / STEP).round().max(0.0) as u32;
        (0..=steps)
            .map(|i| from - f64::from(i) * STEP)
            .map(|t| (t, mix(self.surface, self.teal, t)))
            .find(|&(_, wash)| self.legible(wash))
    }
}

/// `text`'s floor on a wash: 4.5:1, or 92% of its own contrast on
/// `surface` when the theme itself sits below that.
pub(super) fn text_floor(text: Rgb, surface: Rgb) -> f64 {
    (OWN_SHARE * contrast_ratio(text, surface)).min(4.5)
}

/// `subtext0`'s floor on a wash: 3:1, or 92% of its own contrast.
pub(super) fn subtext_floor(subtext: Rgb, surface: Rgb) -> f64 {
    (OWN_SHARE * contrast_ratio(subtext, surface)).min(3.0)
}

pub(super) fn wash(palette: &Palette, spotlit: bool) -> Option<Rgb> {
    let inks = Inks::of(palette)?;
    let (rest_t, rest) = inks.strongest(REST, QUIETEST)?;
    if !spotlit {
        return Some(rest);
    }
    Some(
        inks.strongest(SPOTLIT, rest_t + SPOT_GAP)
            .map_or(rest, |(_, wash)| wash),
    )
}
