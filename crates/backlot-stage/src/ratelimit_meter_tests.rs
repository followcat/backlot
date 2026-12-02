//! Usage-meter regression tests: a quota meter below 100% is
//! information, not a rate limit; at 100% it is the limit itself.

use super::*;
use hc_proto::terminal::Status;

const NOON: u64 = 86_400_000 * 20_000 + 12 * 3_600_000;
const PANEL: &str = include_str!("../tests/fixtures/devin/usage-panel.txt");
const DEVIN_BANNER: &str = include_str!("../tests/fixtures/devin/start-banner.txt");
const AGY_PANEL: &str = include_str!("../tests/fixtures/agy/quota-panel.txt");
const DEVIN_PROSE: &str = include_str!("../tests/fixtures/devin/retry-prose.txt");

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

/// Devin 3000.16 prints `Pro · 78% remaining (resets in 16h 43m)` at
/// every start. A freshly started role's screen is short, so the banner
/// sits in the fresh tail; it is information, not a limit.
#[test]
fn devin_start_banner_is_not_a_limit() {
    assert_eq!(
        limited(&reporting("done"), DEVIN_BANNER, Work::Waiting, NOON),
        None
    );
    let empty = DEVIN_BANNER.replace("78% remaining", "0% remaining");
    assert!(limited(&reporting("done"), &empty, Work::Waiting, NOON).is_some());
}

/// agy's `Models & Quota` panel names weekly limits in its labels and
/// footer while every meter is far from empty: no limit, no escalation.
/// A meter at 0 % is the limit; a weekly one escalates at once.
#[test]
fn agy_quota_panel_is_not_a_limit_until_a_meter_is_empty() {
    assert_eq!(
        limited(&reporting("idle"), AGY_PANEL, Work::Waiting, NOON),
        None
    );

    let five_hour = AGY_PANEL.replace("97.69%", "0%");
    let hit = limited(&reporting("idle"), &five_hour, Work::Waiting, NOON)
        .expect("an empty five-hour meter is a limit");
    assert!(!hit.escalate_now, "a five-hour meter is not a weekly limit");

    let weekly = AGY_PANEL.replace("98.84%", "0.00%");
    let hit = limited(&reporting("idle"), &weekly, Work::Waiting, NOON)
        .expect("an empty weekly meter is a limit");
    assert!(hit.escalate_now, "an empty weekly meter goes to the person");
}

/// A Devin actor's delivery summary said "retry after flush". The way-out
/// phrase in prose is not a limit: the idle role is not held, and no
/// `continue` goes to it.
#[test]
fn devin_prose_with_retry_after_is_not_a_limit() {
    assert_eq!(
        limited(&reporting("done"), DEVIN_PROSE, Work::Waiting, NOON),
        None
    );
    let banner = format!("{DEVIN_PROSE}\n Rate limit reached. Retry after 30s\n");
    assert!(limited(&reporting("done"), &banner, Work::Waiting, NOON).is_some());
}
