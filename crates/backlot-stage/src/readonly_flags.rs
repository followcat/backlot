//! Per-program option-value and GNU `--long` option allowlists for the
//! read-only shell classifier. Every `--*` token before `--` must match
//! an exact known flag (no GNU `getopt_long` unambiguous prefix guessing).

use crate::readonly_flags_ext::ext_long_spec;
use crate::readonly_flags_specs::{
    CAT_LONG, CUT_LONG, DF_LONG, DU_LONG, FILE_LONG, HEAD_LONG, LS_LONG, SHA256SUM_LONG, SORT_LONG,
    STAT_LONG, TAIL_LONG, TREE_LONG, UNIQ_LONG, WC_LONG,
};
use crate::readonly_scan::ProgramScan;

pub(super) struct LongSpec {
    /// `--flag <val>` and `--flag=<val>` (non-path or separately checked)
    pub(super) value: &'static [&'static str],
    /// `--flag` or `--flag=<val>`; never consumes the following word
    pub(super) optarg: &'static [&'static str],
    /// `--flag` boolean only (`=...` rejected)
    pub(super) boolean: &'static [&'static str],
}

const EMPTY_SPEC: LongSpec = LongSpec {
    value: &[],
    optarg: &[],
    boolean: &[],
};

pub(super) fn long_spec(prog: &str) -> &'static LongSpec {
    if let Some(ext) = ext_long_spec(prog) {
        return ext;
    }
    match prog {
        "ls" => &LS_LONG,
        "cat" => &CAT_LONG,
        "head" => &HEAD_LONG,
        "tail" => &TAIL_LONG,
        "wc" => &WC_LONG,
        "du" => &DU_LONG,
        "df" => &DF_LONG,
        "stat" => &STAT_LONG,
        "cut" => &CUT_LONG,
        "tree" => &TREE_LONG,
        "file" => &FILE_LONG,
        "sha256sum" => &SHA256SUM_LONG,
        "sort" => &SORT_LONG,
        "uniq" => &UNIQ_LONG,
        _ => &EMPTY_SPEC,
    }
}

fn is_count_val(val: &str) -> bool {
    !val.is_empty()
        && val
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        && val.bytes().any(|b| b.is_ascii_digit())
}

pub(super) fn validate_program_flags(prog: &str, scan: &ProgramScan) -> Result<(), &'static str> {
    if !matches!(prog, "head" | "tail") {
        return Ok(());
    }
    for occ in &scan.flags {
        let is_count = matches!(occ.name.as_str(), "--lines" | "--bytes" | "-n" | "-c")
            || (prog == "tail" && matches!(occ.name.as_str(), "--sleep-interval" | "-s"));
        if !is_count {
            continue;
        }
        let Some(val) = occ
            .attached
            .as_deref()
            .or_else(|| occ.values.first().map(String::as_str))
        else {
            return Err("count option requires a value");
        };
        if !is_count_val(val) {
            return Err("count option expects a numeric value");
        }
    }
    Ok(())
}
