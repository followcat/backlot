//! Regression tests for `pi` permission panel hint recognition (`work_pi`).

use backlot_model::summary::Work;

use super::{find_panel, pi_permission_dialog, yes_selected};
use crate::permit;
use crate::runners::{self, work, work_state};

fn turn1_frame(hint_line: &str) -> String {
    let border = "─".repeat(80);
    format!(
        "{border}\n\
         \n\
         \x20backlot permission: python3 tools/x.py\n\
         \x20Run this shell command?\n\
         \n\
         \x20→ Yes\n\
         \x20  No\n\
         \n\
         {hint_line}\n\
         \n\
         {border}\n\
         /home/user/acme-shop (main)\n\
         1.1%/128k (auto)  mock-model\n"
    )
}

fn assert_recognized_turn1(frame: &str, label: &str) {
    assert_eq!(
        work_state("pi", frame),
        Work::Blocked,
        "{label}: work_state"
    );
    assert!(
        work::recognized_permission("pi", frame),
        "{label}: recognized_permission"
    );
    assert!(pi_permission_dialog(frame), "{label}: pi_permission_dialog");
    assert!(yes_selected(frame), "{label}: yes_selected");
    assert_eq!(
        runners::prompt_detail("pi", frame).as_deref(),
        Some("python3 tools/x.py"),
        "{label}: prompt_detail"
    );
    assert!(
        permit::prompt_block("pi", frame).is_some(),
        "{label}: prompt_block"
    );
    let lines: Vec<&str> = frame.lines().collect();
    assert!(find_panel(&lines).is_some(), "{label}: find_panel");
}

fn assert_rejected_panel(frame: &str, label: &str) {
    assert!(
        !work::recognized_permission("pi", frame),
        "{label}: recognized_permission must reject"
    );
    assert!(
        !pi_permission_dialog(frame),
        "{label}: pi_permission_dialog must reject"
    );
    assert!(!yes_selected(frame), "{label}: yes_selected must reject");
    assert_eq!(
        runners::prompt_detail("pi", frame),
        None,
        "{label}: prompt_detail must reject"
    );
    assert_eq!(
        permit::prompt_block("pi", frame),
        None,
        "{label}: prompt_block must reject"
    );
    let lines: Vec<&str> = frame.lines().collect();
    assert!(
        find_panel(&lines).is_none(),
        "{label}: find_panel must reject"
    );
}

#[test]
fn pi_190_turn1_escape_ctrl_c_cancel_panel() {
    let frame = turn1_frame(" ↑↓ navigate  enter select  escape/ctrl+c cancel");
    assert_recognized_turn1(&frame, "pi 1.9.0 Turn 1 escape/ctrl+c cancel");
}

#[test]
fn pi_190_narrow_wrapped_escape_ctrl_c_cancel_panel() {
    let frame = turn1_frame(" ↑↓ navigate  enter select  escape/ctrl+c\ncancel");
    assert_recognized_turn1(&frame, "narrow-wrapped escape/ctrl+c\\ncancel");
}

#[test]
fn pi_hint_accepts_esc_and_escape_cancel_variants() {
    for (label, hint) in [
        ("esc cancel", " ↑↓ navigate  enter select  esc cancel"),
        ("escape cancel", " ↑↓ navigate  enter select  escape cancel"),
    ] {
        let frame = turn1_frame(hint);
        assert_recognized_turn1(&frame, label);
    }
}

#[test]
fn pi_hint_rejects_missing_or_mismatched_cancel_phrases() {
    let cases = [
        (
            "missing cancel text (dismiss)",
            " ↑↓ navigate  enter select  dismiss",
        ),
        (
            "esc cancel without enter select",
            " ↑↓ navigate  esc cancel",
        ),
        (
            "escape/ctrl+c cancel without enter select",
            " ↑↓ navigate  escape/ctrl+c cancel",
        ),
        (
            "escape cancel without enter select",
            " ↑↓ navigate  escape cancel",
        ),
        (
            "non-matching phrasing (escaped cancel)",
            " ↑↓ navigate  enter select  escaped cancel",
        ),
        (
            "non-matching phrasing (ctrl+c cancel only)",
            " ↑↓ navigate  enter select  ctrl+c cancel",
        ),
    ];
    for (label, hint) in cases {
        let frame = turn1_frame(hint);
        assert_rejected_panel(&frame, label);
    }
}
