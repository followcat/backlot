//! Usage-meter lines are quota information, not limit evidence until
//! the meter is full. Only their own `resets in/at` clause is gated
//! this way; explicit limit wording elsewhere still counts.
//!
//! Two meter shapes are measured: `<n>% used · resets in …` (Devin's
//! `/usage` panel) and `<n>% remaining (resets in …)` (the banner Devin
//! 3000.16 prints at every start). agy's `Models & Quota` panel is a
//! third, multi-line shape handled by [`quota_panel`].

use std::sync::OnceLock;

use regex::Regex;

fn used_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(\d+)(?:\.\d+)?%\s+used\b.*\bresets?\s+(?:in|at)\b")
            .expect("usage meter regex compiles")
    })
}

fn remaining_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(\d+(?:\.\d+)?)%\s+remaining\b.*\bresets?\s+(?:in|at)\b")
            .expect("remaining meter regex compiles")
    })
}

/// Whether a line containing `resets in`/`resets at` may use that
/// clause as limit evidence. A `<n>% used … resets …` meter suppresses
/// it while `n` is under 100, and a `<n>% remaining … resets …` meter
/// while `n` is above 0; a full meter is the limit itself.
pub(crate) fn reset_counts_on(line: &str) -> bool {
    let mut metered = false;
    for caps in used_regex().captures_iter(line) {
        metered = true;
        let percent = caps
            .get(1)
            .and_then(|m| m.as_str().parse::<u64>().ok())
            .unwrap_or(0);
        if percent >= 100 {
            return true;
        }
    }
    for caps in remaining_regex().captures_iter(line) {
        metered = true;
        let left = caps
            .get(1)
            .and_then(|m| m.as_str().parse::<f64>().ok())
            .unwrap_or(100.0);
        if left <= 0.0 {
            return true;
        }
    }
    !metered
}

/// What an open agy `Models & Quota` panel says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct QuotaPanel {
    /// Some meter in the panel shows 0 % remaining.
    pub empty: bool,
    /// A weekly or monthly meter shows 0 % remaining.
    pub long_empty: bool,
}

fn panel_meter_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\]\s*(\d+(?:\.\d+)?)%").expect("quota panel meter regex compiles")
    })
}

/// agy's quota panel, when it is on `lower` (already lowercased). Its
/// labels (`Weekly Limit Remaining`) and its footer ("models share a
/// weekly limit and a 5-hour limit") name limits without any limit
/// being hit, so while it is open only its own meters count: a meter
/// at 0 % is the limit, anything else is information. `None` when the
/// text shows no such panel.
pub(crate) fn quota_panel(lower: &str) -> Option<QuotaPanel> {
    if !(lower.contains("limit remaining") || lower.contains("models share a weekly limit")) {
        return None;
    }
    let mut panel = QuotaPanel {
        empty: false,
        long_empty: false,
    };
    // A meter whose label scrolled out of the text counts as weekly:
    // raising it to the person is the safe side of a wrong guess, an
    // auto-`continue` loop against a multi-day quota is not.
    let mut long = true;
    for line in lower.lines() {
        if line.contains("limit remaining") {
            long = line.contains("weekly") || line.contains("monthly");
            continue;
        }
        let Some(caps) = panel_meter_regex().captures(line) else {
            continue;
        };
        let left = caps
            .get(1)
            .and_then(|m| m.as_str().parse::<f64>().ok())
            .unwrap_or(100.0);
        if left <= 0.0 {
            panel.empty = true;
            panel.long_empty |= long;
        }
    }
    Some(panel)
}

#[cfg(test)]
mod tests {
    use super::{QuotaPanel, quota_panel, reset_counts_on};

    #[test]
    fn meter_reset_counts_only_at_100() {
        assert!(!reset_counts_on("daily  ■■■ 2% used · resets in 4h 14m"));
        assert!(!reset_counts_on(
            "weekly ■■■ 99% used … resets at 12:00 utc"
        ));
        assert!(reset_counts_on("daily  ■■■ 100% used · resets in 4h 14m"));
        assert!(reset_counts_on("usage limit resets in 4h"));
    }

    #[test]
    fn remaining_meter_counts_only_at_0() {
        assert!(!reset_counts_on(" pro · 78% remaining (resets in 16h 43m)"));
        assert!(!reset_counts_on(" pro · 0.5% remaining (resets in 2h)"));
        assert!(reset_counts_on(" pro · 0% remaining (resets in 16h 43m)"));
    }

    #[test]
    fn quota_panel_reads_its_own_meters() {
        assert_eq!(quota_panel("rate limit reached, resets in 4h"), None);
        let open = "  weekly limit remaining\n    [███░] 98.84%\n    refreshes in 6d\n  five hour limit remaining\n    [███░] 0%\n";
        assert_eq!(
            quota_panel(open),
            Some(QuotaPanel {
                empty: true,
                long_empty: false
            })
        );
        let unlabeled =
            "    [███░] 0%\n    refreshes in 6d\n  five hour limit remaining\n    [███░] 97%\n";
        assert_eq!(
            quota_panel(unlabeled),
            Some(QuotaPanel {
                empty: true,
                long_empty: true
            })
        );
        let week = open.replace("98.84%", "0.00%").replace("] 0%", "] 40%");
        assert_eq!(
            quota_panel(&week),
            Some(QuotaPanel {
                empty: true,
                long_empty: true
            })
        );
    }
}
