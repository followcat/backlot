//! S7-4b helpers: role/manual log targets, prefix-scoped rotation that
//! keeps the stage's audit logs, and the 25-line / 1,500-byte report cap.

use std::fs;

use crate::check_output::{resolve_log_target, rotate_logs, truncate_front, truncate_report_body};
use crate::test_support::TestDir;

#[test]
fn log_targets_split_roles_from_the_manual_hub_logs() {
    let dir = TestDir::new("backlot-log-target");
    let (role_dir, prefix) = resolve_log_target(dir.path(), Some("actor-t1-c1"));
    assert_eq!(prefix, "");
    assert_eq!(role_dir, dir.path().join("roles/actor-t1-c1/check-runs"));
    let (manual_dir, prefix) = resolve_log_target(dir.path(), None);
    assert_eq!(prefix, "manual-");
    assert_eq!(manual_dir, dir.path().join("checks"));
    let (blank_dir, prefix) = resolve_log_target(dir.path(), Some("   "));
    assert_eq!(prefix, "manual-");
    assert_eq!(blank_dir, dir.path().join("checks"));
}

#[test]
fn rotation_scopes_the_manual_prefix_and_keeps_stage_audit_logs() {
    let dir = TestDir::new("backlot-log-rotate");
    let checks = dir.path().join("checks");
    fs::create_dir_all(&checks).unwrap();
    fs::write(checks.join("17-fmt.log"), "audit\n").unwrap();
    for ts in [10, 20, 30] {
        fs::write(checks.join(format!("manual-{ts}-lint.log")), "manual\n").unwrap();
    }
    rotate_logs(&checks, "manual-", 2).unwrap();
    assert!(checks.join("17-fmt.log").is_file(), "audit log survives");
    assert!(!checks.join("manual-10-lint.log").exists());
    assert!(checks.join("manual-20-lint.log").is_file());
    assert!(checks.join("manual-30-lint.log").is_file());
}

#[test]
fn report_bodies_at_the_boundary_are_verbatim() {
    let body: String = (1..=25).map(|i| format!("line {i}\n")).collect();
    assert_eq!(
        truncate_report_body(&body, "reports/t1-d1.md"),
        body.trim_end(),
        "25 lines / <= 1500 bytes stay verbatim"
    );
    let short = "one line\n\n";
    assert_eq!(truncate_report_body(short, ""), "one line");
}

#[test]
fn report_bodies_longer_than_25_lines_keep_20_and_a_pointer() {
    let body: String = (1..=30).map(|i| format!("line {i}\n")).collect();
    let out = truncate_report_body(&body, "reports/t1-d1.md");
    assert!(out.contains("... [truncated; full report: reports/t1-d1.md]"));
    assert!(out.contains("line 1\n") && out.contains("line 20\n"));
    assert!(!out.contains("line 21\n"), "{out}");
    assert!(!out.contains("line 30"), "{out}");
    assert!(out.lines().count() <= 21, "{out}");
}

#[test]
fn report_bodies_over_1500_bytes_truncate_on_a_char_boundary() {
    let body: String = (1..=30)
        .map(|i| format!("{i} 填充填充填充填充填充填充填充填充填充填充\n"))
        .collect();
    assert!(body.len() > 1_500, "fixture is long: {}", body.len());
    let out = truncate_report_body(&body, "reports/t1-d1.md");
    assert!(out.len() <= 1_500, "cap holds: {}", out.len());
    assert!(out.ends_with("... [truncated; full report: reports/t1-d1.md]"));
    assert!(out.chars().count() <= out.len(), "valid UTF-8 slicing");
}

#[test]
fn report_bodies_with_empty_or_oversized_pointer_names_fall_back_safely() {
    let body: String = (1..=30).map(|i| format!("line {i}\n")).collect();
    let out = truncate_report_body(&body, "");
    assert!(
        out.contains("... [truncated; full report: (none)]"),
        "{out}"
    );
    let huge = "x".repeat(1_500);
    let out = truncate_report_body(&body, &huge);
    assert!(
        out.starts_with("... [truncated; full report: x"),
        "oversized pointer returns the marker alone: {out}"
    );
    assert!(!out.contains("line 1"), "{out}");
}

#[test]
fn truncate_front_never_splits_a_multibyte_character() {
    let out = truncate_front("填充填充", 5);
    assert_eq!(out, "填");
    assert!(out.is_char_boundary(out.len()));
}
