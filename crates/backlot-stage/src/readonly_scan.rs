//! Unified option, value, and positional scanner for read-only CLI programs.
//! All flag validators and operand extractors consume `ProgramScan` from a
//! single pass so `--` consumed as an option argument never stops scanning or
//! conceals subsequent flags and file operands.

use crate::readonly_flags::{LongSpec, long_spec};
use crate::readonly_short_flags::{
    PS_BSD_BOOLS, ShortKind, check_banned_short, short_value_kind, tar_short_allowed,
};

#[derive(Debug, Clone)]
pub(super) struct FlagOcc {
    pub(super) name: String,
    pub(super) attached: Option<String>,
    pub(super) values: Vec<String>,
}

#[derive(Debug, Default)]
pub(super) struct ProgramScan {
    pub(super) flags: Vec<FlagOcc>,
    pub(super) positionals: Vec<String>,
}

impl ProgramScan {
    pub(super) fn has_flag(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f.name == name)
    }

    /// Returns attached (`--flag=val`, `-oval`) and first separated (`--flag val`)
    /// option arguments across all occurrences matching `names`.
    pub(super) fn flag_values(&self, names: &[&str]) -> Vec<String> {
        let mut out = Vec::new();
        for f in &self.flags {
            if names.contains(&f.name.as_str()) {
                if let Some(v) = &f.attached {
                    out.push(v.clone());
                } else if let Some(v) = f.values.first() {
                    out.push(v.clone());
                }
            }
        }
        out
    }
}

fn spec_is_empty(spec: &LongSpec) -> bool {
    spec.value.is_empty() && spec.optarg.is_empty() && spec.boolean.is_empty()
}

fn take_next_value<'a>(
    args: &'a [String],
    idx: usize,
    missing_err: &'static str,
) -> Result<&'a String, &'static str> {
    let Some(next) = args.get(idx) else {
        return Err(missing_err);
    };
    if next == "--" {
        return Err("option argument cannot be '--'");
    }
    Ok(next)
}

fn scan_tar_bare(
    bare: &str,
    args: &[String],
    scan: &mut ProgramScan,
) -> Result<usize, &'static str> {
    if bare.is_empty() {
        return Err("tar without a mode");
    }
    let mut next_i = 1;
    for ch in bare.chars() {
        if !tar_short_allowed(ch) {
            return Err("tar short option is not read-only allowlisted");
        }
        if matches!(ch, 'f' | 'C') {
            let val = take_next_value(args, next_i, "tar option requires a value")?;
            scan.flags.push(FlagOcc {
                name: format!("-{ch}"),
                attached: None,
                values: vec![val.clone()],
            });
            next_i += 1;
        } else {
            scan.flags.push(FlagOcc {
                name: format!("-{ch}"),
                attached: None,
                values: vec![],
            });
        }
    }
    Ok(next_i)
}

fn scan_long_arg(
    prog: &str,
    spec: &LongSpec,
    args: &[String],
    i: usize,
    scan: &mut ProgramScan,
) -> Result<usize, &'static str> {
    let a = args[i].as_str();
    let (flag, eq_val) = match a.split_once('=') {
        Some((k, v)) => (k, Some(v)),
        None => (a, None),
    };
    if prog == "jq" && matches!(flag, "--arg" | "--argjson") {
        if eq_val.is_some() {
            return Err("jq two-argument option cannot take '='");
        }
        let v1 = take_next_value(args, i + 1, "jq option requires two arguments")?;
        let v2 = take_next_value(args, i + 2, "jq option requires two arguments")?;
        scan.flags.push(FlagOcc {
            name: flag.to_string(),
            attached: None,
            values: vec![v1.clone(), v2.clone()],
        });
        return Ok(i + 3);
    }
    if spec.value.contains(&flag) {
        if let Some(v) = eq_val {
            if prog == "ps" && flag != "--sort" && (v.is_empty() || v.starts_with('-')) {
                return Err("ps option value cannot be empty or start with '-'");
            }
            scan.flags.push(FlagOcc {
                name: flag.to_string(),
                attached: Some(v.to_string()),
                values: vec![],
            });
            return Ok(i + 1);
        }
        let next = take_next_value(args, i + 1, "option requires a value")?;
        if prog == "ps" && flag != "--sort" && (next.is_empty() || next.starts_with('-')) {
            return Err("ps option value cannot be empty or start with '-'");
        }
        scan.flags.push(FlagOcc {
            name: flag.to_string(),
            attached: None,
            values: vec![next.clone()],
        });
        return Ok(i + 2);
    }
    if spec.optarg.contains(&flag) || (eq_val.is_none() && spec.boolean.contains(&flag)) {
        scan.flags.push(FlagOcc {
            name: flag.to_string(),
            attached: eq_val.map(str::to_string),
            values: vec![],
        });
        return Ok(i + 1);
    }
    Err("unrecognised long option")
}

fn scan_short_cluster(
    prog: &str,
    args: &[String],
    i: usize,
    scan: &mut ProgramScan,
) -> Result<usize, &'static str> {
    let token = args[i].as_str();
    let cluster = &token[1..];
    // Obsolete GNU `head`/`tail` count syntax like `-20` or `-20c` embeds the
    // count ahead of unit/format letters and does not consume a following operand.
    if matches!(prog, "head" | "tail") && cluster.as_bytes()[0].is_ascii_digit() {
        if prog == "tail" && cluster.contains(['f', 'F']) {
            return Err("tail follow mode is not read-only bounded");
        }
        return Ok(i + 1);
    }
    let mut step = 1;
    for (idx, ch) in cluster.char_indices() {
        check_banned_short(prog, token, ch)?;
        let rest_start = idx + ch.len_utf8();
        let has_attached = rest_start < cluster.len();
        match short_value_kind(prog, ch) {
            ShortKind::NoAttachedValue => {
                if has_attached {
                    return Err("short option cannot take an attached value");
                }
                let next = take_next_value(args, i + 1, "option requires a value")?;
                if prog == "ps" && (next.is_empty() || next.starts_with('-')) {
                    return Err("ps option value cannot be empty or start with '-'");
                }
                scan.flags.push(FlagOcc {
                    name: format!("-{ch}"),
                    attached: None,
                    values: vec![next.clone()],
                });
                step = 2;
                break;
            }
            ShortKind::TakesValue => {
                if has_attached {
                    let tail = &cluster[rest_start..];
                    if prog == "ps" && tail.starts_with('-') {
                        return Err("ps option value cannot start with '-'");
                    }
                    scan.flags.push(FlagOcc {
                        name: format!("-{ch}"),
                        attached: Some(tail.to_string()),
                        values: vec![],
                    });
                } else {
                    let next = take_next_value(args, i + 1, "option requires a value")?;
                    if prog == "ps" && (next.is_empty() || next.starts_with('-')) {
                        return Err("ps option value cannot be empty or start with '-'");
                    }
                    scan.flags.push(FlagOcc {
                        name: format!("-{ch}"),
                        attached: None,
                        values: vec![next.clone()],
                    });
                    step = 2;
                }
                break;
            }
            ShortKind::Boolean => {
                scan.flags.push(FlagOcc {
                    name: format!("-{ch}"),
                    attached: None,
                    values: vec![],
                });
            }
        }
    }
    Ok(i + step)
}

fn scan_ps_bare(args: &[String], i: usize, scan: &mut ProgramScan) -> Result<usize, &'static str> {
    let token = args[i].as_str();
    if token.is_empty() {
        return Err("empty ps argument is not recognised");
    }
    if token.bytes().all(|b| b.is_ascii_digit()) {
        scan.positionals.push(token.to_string());
        return Ok(i + 1);
    }
    for (idx, ch) in token.char_indices() {
        if ch == 'e' {
            return Err("ps BSD flags print process environments");
        }
        let rest = &token[idx + ch.len_utf8()..];
        if matches!(ch, 'o' | 'O' | 'p' | 'q' | 't' | 'U' | 'k') {
            if rest.is_empty() {
                let next = take_next_value(args, i + 1, "ps option requires a value")?;
                if ch != 'k' && (next.is_empty() || next.starts_with('-')) {
                    return Err("ps option value cannot be empty or start with '-'");
                }
                scan.flags.push(FlagOcc {
                    name: ch.to_string(),
                    attached: None,
                    values: vec![next.clone()],
                });
                return Ok(i + 2);
            }
            if matches!(ch, 'p' | 'q' | 't' | 'U') {
                return Err("ps selector option cannot take an attached value");
            }
            if ch != 'k' && rest.starts_with('-') {
                return Err("ps option value cannot start with '-'");
            }
            scan.flags.push(FlagOcc {
                name: ch.to_string(),
                attached: Some(rest.to_string()),
                values: vec![],
            });
            return Ok(i + 1);
        }
        if !PS_BSD_BOOLS.contains(ch) {
            return Err("unrecognised ps BSD option or positional");
        }
        scan.flags.push(FlagOcc {
            name: ch.to_string(),
            attached: None,
            values: vec![],
        });
    }
    Ok(i + 1)
}

pub(super) fn scan_program(prog: &str, args: &[String]) -> Result<ProgramScan, &'static str> {
    let spec = long_spec(prog);
    let empty_spec = spec_is_empty(spec);
    let mut scan = ProgramScan::default();
    let mut i = 0;
    let mut plain = false;
    while i < args.len() {
        let a = args[i].as_str();
        if plain {
            scan.positionals.push(a.to_string());
            i += 1;
            continue;
        }
        if prog == "tar" && i == 0 && !a.starts_with('-') {
            i = scan_tar_bare(a, args, &mut scan)?;
            continue;
        }
        if a == "--" {
            plain = true;
            i += 1;
            continue;
        }
        if empty_spec {
            if !a.starts_with('-') || a == "-" {
                scan.positionals.push(a.to_string());
            }
            i += 1;
            continue;
        }
        if a.starts_with("--") {
            i = scan_long_arg(prog, spec, args, i, &mut scan)?;
            continue;
        }
        if a.starts_with('-') && a.len() > 1 {
            i = scan_short_cluster(prog, args, i, &mut scan)?;
            continue;
        }
        if prog == "ps" {
            i = scan_ps_bare(args, i, &mut scan)?;
            continue;
        }
        if prog == "tail" && a.starts_with('+') {
            return Err("obsolete '+' tail syntax cannot be read-only checked");
        }
        scan.positionals.push(a.to_string());
        i += 1;
    }
    Ok(scan)
}
