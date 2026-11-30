//! Usage-meter lines are quota information, not limit evidence until
//! the meter is full. Only their own `resets in/at` clause is gated
//! this way; explicit limit wording elsewhere still counts.

use std::sync::OnceLock;

use regex::Regex;

fn meter_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(\d+)(?:\.\d+)?%\s+used\b.*\bresets?\s+(?:in|at)\b")
            .expect("usage meter regex compiles")
    })
}

/// Whether a line containing `resets in`/`resets at` may use that
/// clause as limit evidence. A `<n>% used … resets …` meter suppresses
/// it while `n` is under 100; at 100 the meter itself is the limit.
pub(crate) fn reset_counts_on(line: &str) -> bool {
    let mut metered = false;
    for caps in meter_regex().captures_iter(line) {
        metered = true;
        let percent = caps
            .get(1)
            .and_then(|m| m.as_str().parse::<u64>().ok())
            .unwrap_or(0);
        if percent >= 100 {
            return true;
        }
    }
    !metered
}

#[cfg(test)]
mod tests {
    use super::reset_counts_on;

    #[test]
    fn meter_reset_counts_only_at_100() {
        assert!(!reset_counts_on("daily  ■■■ 2% used · resets in 4h 14m"));
        assert!(!reset_counts_on(
            "weekly ■■■ 99% used … resets at 12:00 utc"
        ));
        assert!(reset_counts_on("daily  ■■■ 100% used · resets in 4h 14m"));
        assert!(reset_counts_on("usage limit resets in 4h"));
    }
}
