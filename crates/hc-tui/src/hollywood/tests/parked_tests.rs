//! A parked studio stays visible in Hollywood's overview as a quiet
//! parked frame, never as live or ready.

use crate::chrome::palette::Palette;
use crate::hollywood::frames_draw::studio_line;
use crate::hollywood::sheet::Conn;

use super::summary;

#[test]
fn parked_studio_overview_line_is_quiet_and_not_ready() {
    let mut sum = summary();
    let studio = &mut sum.studios[0];
    studio.ready_to_finish = true;
    studio.parked = Some(backlot_model::summary::ParkedSummary {
        by: "stage".into(),
        since_ms: 1,
        quiet_since_ms: Some(1),
        reason: None,
        mode: "auto".into(),
    });
    let palette = Palette::from_name("catppuccin").unwrap();
    let (mark, word, colour) = studio_line(studio, Conn::Online, true, false, 40, &palette);
    assert_eq!((mark, word), ("◦", "parked"));
    assert_eq!(colour, palette.overlay0);
}
