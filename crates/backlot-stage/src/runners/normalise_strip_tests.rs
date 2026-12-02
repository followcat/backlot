//! Screen normalisation runs on every role's screen on every tick, so it
//! must never panic: a panic there ends the whole stage or server. These
//! tests feed it multi-byte text right next to clocks, counters and
//! durations.

use super::normalise::normalise_screen;
use super::normalise_strip::{strip_clocks, strip_durations, strip_token_counters};

#[test]
fn a_bare_clock_followed_by_cjk_text_is_stripped_without_panicking() {
    assert_eq!(strip_clocks("17:52 已完成", true), " 已完成");
    assert_eq!(strip_clocks("9:05已完成", true), "已完成");
    assert_eq!(strip_clocks("done 12:30:45 下午", true), "done  下午");
    assert_eq!(strip_clocks("[10:11]已完成", false), "已完成");
}

#[test]
fn am_and_pm_still_strip_after_the_fix() {
    assert_eq!(strip_clocks("at 9:05 PM, done", true), "at , done");
    assert_eq!(strip_clocks("at 9:05pm", true), "at ");
}

#[test]
fn no_mix_of_multibyte_text_and_volatile_tokens_panics() {
    const PARTS: &[&str] = &[
        "17:52",
        "9:05",
        "12:30:45",
        "[10:11]",
        "↑ 1.2k",
        "↓",
        "147",
        "1.2",
        "3m",
        "2 ",
        " ",
        "已完成",
        "下午",
        "é",
        "🙂",
        "am",
        "PM",
        "tokens",
        "s",
        "minutes",
        ":",
        ".",
    ];
    const RUNNERS: &[&str] = &[
        "agy", "claude", "codex", "devin", "cmd", "opencode", "cline", "cursor", "fake",
    ];
    for a in PARTS {
        for b in PARTS {
            for c in PARTS {
                let s = format!("{a}{b}{c}");
                strip_clocks(&s, true);
                strip_clocks(&s, false);
                strip_durations(&s);
                strip_token_counters(&s);
                for runner in RUNNERS {
                    normalise_screen(runner, &s);
                }
            }
        }
    }
}
