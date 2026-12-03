//! A stdin `--report -` may carry one fenced `findings-json` block as its
//! findings source, so a readonly audit actor can submit a
//! `changes-requested` verdict without writing a findings file of its own.
//! A file-backed `--report` never reads a block as findings: there it is
//! ordinary report text.

use backlot_model::event::{Cause, Finding};

use crate::cli::Fail;

const OPEN: &str = "```findings-json";
const CLOSE: &str = "```";

pub(crate) const DUPLICATE: &str =
    "--findings: cannot be used with a findings-json block in --report -";
pub(crate) const MULTIPLE: &str = "--report -: expected at most one findings-json block";

#[derive(Clone, Copy)]
enum State {
    Text,
    Other,
    Findings,
}

/// The body of every fenced `findings-json` block in `report`, in order.
///
/// Matching is exact and line-oriented: the opening line is exactly
/// `OPEN` and the closing line exactly `CLOSE`, each after trimming trailing
/// whitespace. Any other fence is report text and its interior is never
/// scanned, so a `findings-json` line inside another block is not a source.
pub(crate) fn blocks(report: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut body: Vec<&str> = Vec::new();
    let mut state = State::Text;
    for line in report.lines() {
        let trimmed = line.trim_end();
        match state {
            State::Text if trimmed == OPEN => state = State::Findings,
            State::Text if trimmed.starts_with("```") => state = State::Other,
            State::Other if trimmed == CLOSE => state = State::Text,
            State::Findings if trimmed == CLOSE => {
                found.push(body.join("\n"));
                body.clear();
                state = State::Text;
            }
            State::Findings => body.push(line),
            State::Text | State::Other => {}
        }
    }
    found
}

/// Parse one block body as the findings array and reject an unknown cause,
/// with `--report -` wording. The same schema and cause rules as
/// `--findings <file>`; the caller leaves the block in the report.
pub(crate) fn parse_block(block: &str) -> Result<Vec<Finding>, Fail> {
    let findings: Vec<Finding> = serde_json::from_str(block).map_err(|e| {
        Fail::usage(format!(
            "--report -: findings-json block is invalid JSON: {e}"
        ))
    })?;
    match findings.iter().find(|f| f.cause == Cause::Unknown) {
        Some(f) => Err(Fail::usage(format!(
            "--report -: finding '{}' has an unknown cause; use one of the ledger causes",
            f.id
        ))),
        None => Ok(findings),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(fields: &str) -> String {
        format!("# audit verdict\n\nprose\n\n```findings-json\n{fields}\n```\n")
    }

    #[test]
    fn one_block_is_extracted_without_its_fences() {
        let report = body(r#"[{"id":"F1","summary":"s","severity":"high"}]"#);
        let blocks = blocks(&report);
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            blocks[0],
            r#"[{"id":"F1","summary":"s","severity":"high"}]"#
        );
    }

    #[test]
    fn no_block_is_none() {
        assert!(blocks("# audit\n\nplain prose\n").is_empty());
    }

    #[test]
    fn two_blocks_are_both_seen_so_the_caller_can_refuse() {
        let report = format!("{}{}", body("[]"), body("[]"));
        assert_eq!(blocks(&report).len(), 2);
    }

    #[test]
    fn opening_line_matches_exactly_after_trailing_whitespace() {
        assert_eq!(blocks("```findings-json   \n[]\n```\n").len(), 1);
        assert!(blocks("  ```findings-json\n[]\n```\n").is_empty());
    }

    #[test]
    fn a_block_inside_another_fence_is_report_text() {
        let report = "```text\n```findings-json\n[]\n```\n```\n";
        assert!(blocks(report).is_empty(), "{}", blocks(report).join("|"));
    }

    #[test]
    fn other_fences_are_ignored() {
        let report = "```sh\necho hi\n```\n\n```findings-json\n[]\n```\n";
        assert_eq!(blocks(report).len(), 1);
    }

    #[test]
    fn malformed_json_uses_the_stdin_report_wording() {
        let err = parse_block("{not json").unwrap_err();
        assert!(
            err.message()
                .starts_with("--report -: findings-json block is invalid JSON: "),
            "{}",
            err.message()
        );
    }

    #[test]
    fn unknown_cause_uses_the_stdin_report_wording() {
        let err = parse_block(r#"[{"id":"F1","summary":"s","severity":"high","cause":"made_up"}]"#)
            .unwrap_err();
        assert_eq!(
            err.message(),
            "--report -: finding 'F1' has an unknown cause; use one of the ledger causes"
        );
    }

    #[test]
    fn a_valid_block_parses_with_evidence() {
        let parsed = parse_block(
            r#"[{"id":"F1","summary":"s","severity":"high","cause":"delivery_defect","evidence":"acceptance X vs code Y"}]"#,
        )
        .unwrap();
        assert_eq!(parsed.len(), 1);
        assert!(parsed[0].has_valid_evidence());
    }
}
