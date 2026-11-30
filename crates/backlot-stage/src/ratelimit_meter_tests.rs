//! Usage-meter regression tests: a quota meter below 100% is
//! information, not a rate limit; at 100% it is the limit itself.

use super::*;
use hc_proto::terminal::Status;

const NOON: u64 = 86_400_000 * 20_000 + 12 * 3_600_000;
const PANEL: &str = include_str!("../tests/fixtures/devin/usage-panel.txt");

fn reporting(state: &str) -> LiveTerminal {
    LiveTerminal {
        status: Some(Status {
            state: state.into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
fn devin_usage_panel_under_100_is_not_a_limit() {
    assert_eq!(
        limited(&reporting("done"), PANEL, Work::Waiting, NOON),
        None
    );

    let at_clock = PANEL
        .replace("resets in 4h 14m", "resets at 16:14 UTC")
        .replace("resets in 6d 4h", "resets at 18:00 UTC");
    assert_eq!(
        limited(&reporting("done"), &at_clock, Work::Waiting, NOON),
        None
    );

    // A real limit on the same screen still wins over the meter. The
    // measured Devin banner is inline here; there is no captured Devin
    // limit fixture file to reuse.
    let devin_limit = "Reached free model rate limit for free model, \
                       your limit will reset in 54 minutes";
    let combined = format!("{PANEL}\n{devin_limit}");
    assert!(limited(&reporting("done"), &combined, Work::Waiting, NOON).is_some());
}

#[test]
fn devin_usage_panel_at_100_is_a_limit_with_the_full_reset() {
    let full = PANEL.replace("2% used", "100% used");
    let hit =
        limited(&reporting("done"), &full, Work::Waiting, NOON).expect("a 100% meter is the limit");
    assert_eq!(hit.reset_at_ms, Some(NOON + (4 * 60 + 14) * 60_000));
}
