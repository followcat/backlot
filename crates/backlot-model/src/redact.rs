//! Command and argv redaction for recorded refusals, outward requests,
//! cards, hooks, and previews.
//!
//! Masks only credentials (`***`) while keeping harmless flags such as
//! `ssh -p 2222` and non-secret usernames (`ssh://alice@host-a`) intact.

use crate::redact_spans::{
    Item, Mask, WordToken, apply_masks, collect_url_masks, is_outer_quoted, mask_after_eq,
    mask_after_short_opt_char, redact_urls_in_text, tokenize_shell,
};

const SENSITIVE_FLAGS: &[&str] = &["--password", "--passwd", "--token", "--secret", "--api-key"];

#[derive(Debug, Clone, Copy)]
enum MaskOp {
    WholeWord(usize),
    EqValue(usize),
    ShortOptSuffix(usize, usize),
}

enum SshpassArg {
    InlinePass(usize),
    NextPass,
    NextOther,
    DoneFlag,
}

/// Mask credentials in a shell command line with `***`.
pub fn redact_command(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let mut masks = Vec::new();
    collect_command_masks(raw, 0, 0, &mut masks);
    apply_masks(raw, masks)
}

/// Mask credentials in an OS argv vector with `***`.
pub fn redact_argv(argv: &[String]) -> Vec<String> {
    if argv.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<String> = argv.iter().map(|a| redact_urls_in_text(a)).collect();
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    let mut ops = Vec::new();
    collect_segment_ops(&refs, &mut ops);
    for op in ops {
        match op {
            MaskOp::WholeWord(idx) => out[idx] = "***".into(),
            MaskOp::EqValue(idx) => {
                if let Some(eq) = argv[idx].find('=') {
                    out[idx] = format!("{}***", &argv[idx][..=eq]);
                }
            }
            MaskOp::ShortOptSuffix(idx, prefix_len) => {
                if argv[idx].is_char_boundary(prefix_len) {
                    out[idx] = format!("{}***", &argv[idx][..prefix_len]);
                }
            }
        }
    }
    out
}

fn collect_command_masks(s: &str, base: usize, depth: usize, masks: &mut Vec<Mask>) {
    collect_url_masks(s, base, masks);
    let items = tokenize_shell(s);
    let mut seg: Vec<WordToken> = Vec::new();
    for item in items {
        match item {
            Item::Op => flush_segment(s, base, depth, &mut seg, masks),
            Item::Word(w) => seg.push(w),
        }
    }
    flush_segment(s, base, depth, &mut seg, masks);
}

fn flush_segment(
    s: &str,
    base: usize,
    depth: usize,
    seg: &mut Vec<WordToken>,
    masks: &mut Vec<Mask>,
) {
    if seg.is_empty() {
        return;
    }
    let refs: Vec<&str> = seg.iter().map(|w| w.unquoted.as_str()).collect();
    let mut ops = Vec::new();
    let prog_idx = collect_segment_ops(&refs, &mut ops);
    for op in ops {
        match op {
            MaskOp::WholeWord(idx) => {
                let w = &seg[idx];
                if w.start < w.end {
                    masks.push(Mask {
                        start: base + w.start,
                        end: base + w.end,
                        repl: "***",
                    });
                }
            }
            MaskOp::EqValue(idx) => mask_after_eq(s, base, &seg[idx], masks),
            MaskOp::ShortOptSuffix(idx, prefix_len) => {
                mask_after_short_opt_char(s, base, &seg[idx], prefix_len, masks);
            }
        }
    }
    if depth < 4 && prog_idx < seg.len() {
        redact_nested_script(s, base, depth, &seg[prog_idx..], masks);
    }
    seg.clear();
}

fn redact_nested_script(
    s: &str,
    base: usize,
    depth: usize,
    tail: &[WordToken],
    masks: &mut Vec<Mask>,
) {
    let prog = base_prog(&tail[0].unquoted);
    let script_tok = if prog == "eval" {
        tail.get(1)
    } else if matches!(prog, "sh" | "bash" | "zsh" | "dash" | "ash") {
        let mut j = 1usize;
        let mut found = None;
        while j < tail.len() {
            let a = tail[j].unquoted.as_str();
            if a == "--" || !a.starts_with('-') {
                break;
            }
            if a == "-o" || a == "+o" {
                j += 2;
                continue;
            }
            if !a.starts_with("--")
                && a[1..].chars().all(|c| c.is_ascii_alphabetic())
                && a.contains('c')
            {
                found = tail.get(j + 1);
                break;
            }
            j += 1;
        }
        found
    } else {
        None
    };
    let Some(w) = script_tok else {
        return;
    };
    let raw = &s[w.start..w.end];
    let (inner_start, inner_raw) = if is_outer_quoted(raw) {
        (w.start + 1, &s[w.start + 1..w.end - 1])
    } else {
        (w.start, raw)
    };
    if inner_raw == w.unquoted {
        collect_command_masks(inner_raw, base + inner_start, depth + 1, masks);
    }
}

/// Inspect one shell segment or argv slice across wrapper, env, sshpass, and
/// flag rules; returns the index of the wrapped non-wrapper command.
fn collect_segment_ops(words: &[&str], ops: &mut Vec<MaskOp>) -> usize {
    let mut k = 0usize;
    while k < words.len() {
        if let Some(name) = env_assign_name(words[k]) {
            if is_sensitive_env_name(name) {
                ops.push(MaskOp::EqValue(k));
            }
            k += 1;
            continue;
        }
        match base_prog(words[k]) {
            "env" => {
                k += 1;
                while k < words.len() {
                    let u = words[k];
                    if u == "--" {
                        k += 1;
                        break;
                    }
                    if let Some(name) = env_assign_name(u) {
                        if is_sensitive_env_name(name) {
                            ops.push(MaskOp::EqValue(k));
                        }
                        k += 1;
                        continue;
                    }
                    if matches!(
                        u,
                        "-u" | "--unset" | "-C" | "--chdir" | "-S" | "--split-string" | "--argv0"
                    ) {
                        k += if k + 1 < words.len() { 2 } else { 1 };
                        continue;
                    }
                    if u.starts_with('-') {
                        k += 1;
                        continue;
                    }
                    break;
                }
            }
            "sshpass" => {
                k += 1;
                while k < words.len() {
                    let u = words[k];
                    if u == "--" {
                        k += 1;
                        break;
                    }
                    if !u.starts_with('-') || u == "-" {
                        break;
                    }
                    match scan_sshpass_flag(u) {
                        Some(SshpassArg::InlinePass(prefix_len)) => {
                            ops.push(MaskOp::ShortOptSuffix(k, prefix_len));
                            k += 1;
                        }
                        Some(SshpassArg::NextPass) => {
                            if k + 1 < words.len() {
                                ops.push(MaskOp::WholeWord(k + 1));
                                k += 2;
                            } else {
                                k += 1;
                            }
                        }
                        Some(SshpassArg::NextOther) => {
                            k += if k + 1 < words.len() { 2 } else { 1 };
                        }
                        Some(SshpassArg::DoneFlag) | None => k += 1,
                    }
                }
            }
            "timeout" => {
                k = skip_opts(words, k + 1, &["-k", "--kill-after", "-s", "--signal"]);
                if k < words.len() {
                    k += 1;
                }
            }
            "nice" => k = skip_opts(words, k + 1, &["-n", "--adjustment"]),
            "command" => {
                k += 1;
                while k < words.len() {
                    if words[k] == "--" {
                        k += 1;
                        break;
                    }
                    if words[k].starts_with('-') {
                        k += 1;
                    } else {
                        break;
                    }
                }
            }
            "nohup" | "exec" | "time" => {
                k += 1;
                while k < words.len() && (words[k] == "--" || words[k] == "-p") {
                    let stop = words[k] == "--";
                    k += 1;
                    if stop {
                        break;
                    }
                }
            }
            "sudo" | "doas" => k = skip_opts(words, k + 1, &["-u", "-g", "-k"]),
            _ => break,
        }
    }

    let mut w = 0usize;
    while w < words.len() {
        let lower = words[w].to_ascii_lowercase();
        if SENSITIVE_FLAGS.contains(&lower.as_str()) {
            if w + 1 < words.len() {
                ops.push(MaskOp::WholeWord(w + 1));
                w += 2;
                continue;
            }
        } else if SENSITIVE_FLAGS
            .iter()
            .any(|f| lower.starts_with(f) && lower.as_bytes().get(f.len()) == Some(&b'='))
        {
            ops.push(MaskOp::EqValue(w));
        }
        w += 1;
    }
    k
}

fn scan_sshpass_flag(u: &str) -> Option<SshpassArg> {
    if !u.starts_with('-') || u.starts_with("--") || u == "-" {
        return None;
    }
    let bytes = u.as_bytes();
    for (j, &ch) in bytes.iter().enumerate().skip(1) {
        if ch == b'p' {
            return Some(if j + 1 < bytes.len() {
                SshpassArg::InlinePass(j + 1)
            } else {
                SshpassArg::NextPass
            });
        }
        if matches!(ch, b'f' | b'd' | b'P') {
            return Some(if j + 1 < bytes.len() {
                SshpassArg::DoneFlag
            } else {
                SshpassArg::NextOther
            });
        }
    }
    Some(SshpassArg::DoneFlag)
}

fn env_assign_name(tok: &str) -> Option<&str> {
    let (name, _) = tok.split_once('=')?;
    let mut chars = name.chars();
    let first = chars.next()?;
    ((first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_'))
    .then_some(name)
}

fn is_sensitive_env_name(name: &str) -> bool {
    let u = name.to_ascii_uppercase();
    u.contains("PASS") || u.contains("TOKEN") || u.contains("SECRET") || u.contains("KEY")
}

fn base_prog(tok: &str) -> &str {
    tok.rsplit('/').next().unwrap_or(tok)
}

fn skip_opts(words: &[&str], mut i: usize, val_flags: &[&str]) -> usize {
    while i < words.len() {
        if words[i] == "--" {
            return i + 1;
        }
        if val_flags.contains(&words[i]) {
            i += if i + 1 < words.len() { 2 } else { 1 };
            continue;
        }
        if words[i].starts_with('-') {
            i += 1;
            continue;
        }
        break;
    }
    i
}
