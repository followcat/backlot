//! Strict read-only argument proof for `backlot`'s own CLI surface.
//!
//! `backlot` is a stateful command overall, so the read-only classifier admits
//! only subcommands whose implementation reads compiled docs, the ledger,
//! operator records or machine-local repo notes. Any other subcommand, flag or
//! positional fails closed and falls back to the interactive prompt; the
//! hard-deny layer still runs first, unchanged.

use std::path::{Path, PathBuf};

/// Flags the CLI answers before doing any work.
fn is_help(arg: &str) -> bool {
    matches!(arg, "-h" | "--help")
}

/// `--help`/-h only answers when it is the last token: the CLI would ignore
/// anything after it, so the proof refuses a help token that hides trailing
/// arguments instead of blessing them.
fn help_only(p: &Parser<'_>) -> Result<(), &'static str> {
    if p.at_end() {
        Ok(())
    } else {
        Err("backlot help must be the last argument")
    }
}

fn attached<'a>(arg: &'a str, flag: &str) -> Option<&'a str> {
    arg.strip_prefix(flag)?.strip_prefix('=')
}

/// A value that can follow `--flag value` or `--flag=value`: never empty and
/// never another option, so `--grep --full` cannot turn the flag into the
/// value of a later parse.
fn check_value(value: &str) -> Result<(), &'static str> {
    if value.is_empty() || value.starts_with('-') {
        return Err("backlot read-only flags need a non-option value");
    }
    Ok(())
}

struct Parser<'a> {
    args: &'a [String],
    i: usize,
}

impl<'a> Parser<'a> {
    fn new(args: &'a [String]) -> Self {
        Self { args, i: 0 }
    }

    fn next(&mut self) -> Option<&'a str> {
        let arg = self.args.get(self.i).map(String::as_str);
        self.i += 1;
        arg
    }

    fn at_end(&self) -> bool {
        self.i >= self.args.len()
    }

    fn value(&mut self, _flag: &str) -> Result<&'a str, &'static str> {
        let Some(value) = self.args.get(self.i).map(String::as_str) else {
            return Err("backlot read-only flag needs a value");
        };
        check_value(value)?;
        self.i += 1;
        Ok(value)
    }
}

pub(super) fn check_backlot(
    args: &[String],
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    let Some(first) = args.first().map(String::as_str) else {
        return Err("bare backlot opens the interactive client");
    };
    if is_help(first) || matches!(first, "-V" | "--version") {
        return if args.len() == 1 {
            Ok(())
        } else {
            Err("global help/version takes no arguments")
        };
    }
    match first {
        "guide" => check_guide(&args[1..]),
        "status" => check_status(&args[1..]),
        "records" => check_records(&args[1..]),
        "msg" => check_msg(&args[1..]),
        "house-rule" => check_house_rule(&args[1..]),
        "repo-note" => check_repo_note(&args[1..], cwd, roots, home),
        _ => Err("backlot subcommand is not read-only"),
    }
}

/// `guide [<topic>] [--grep <word>] [--full]`
fn check_guide(args: &[String]) -> Result<(), &'static str> {
    let mut p = Parser::new(args);
    let mut topic = false;
    while let Some(arg) = p.next() {
        if is_help(arg) {
            return help_only(&p);
        }
        if arg == "--full" {
            continue;
        }
        if arg == "--grep" {
            p.value("--grep")?;
            continue;
        }
        if let Some(value) = attached(arg, "--grep") {
            check_value(value)?;
            continue;
        }
        if arg.starts_with('-') || arg.is_empty() || topic {
            return Err("guide accepts one topic and --grep/--full only");
        }
        topic = true;
    }
    Ok(())
}

/// `status [--all] [--json] [--full]`
fn check_status(args: &[String]) -> Result<(), &'static str> {
    let mut p = Parser::new(args);
    while let Some(arg) = p.next() {
        if is_help(arg) {
            return help_only(&p);
        }
        if !matches!(arg, "--all" | "--json" | "--full") {
            return Err("status accepts --all/--json/--full only");
        }
    }
    Ok(())
}

/// `records [--all] [--kind <task_kind>] [--json]`
fn check_records(args: &[String]) -> Result<(), &'static str> {
    let mut p = Parser::new(args);
    while let Some(arg) = p.next() {
        if is_help(arg) {
            return help_only(&p);
        }
        if matches!(arg, "--all" | "--json") {
            continue;
        }
        if arg == "--kind" {
            p.value("--kind")?;
            continue;
        }
        if let Some(value) = attached(arg, "--kind") {
            check_value(value)?;
            continue;
        }
        return Err("records accepts --all/--kind/--json only");
    }
    Ok(())
}

/// `msg show <seq> [--json]`
fn check_msg(args: &[String]) -> Result<(), &'static str> {
    let mut p = Parser::new(args);
    let Some(sub) = p.next() else {
        return Err("missing msg subcommand");
    };
    if is_help(sub) {
        return help_only(&p);
    }
    if sub != "show" {
        return Err("msg subcommand is not read-only");
    }
    let mut seq = false;
    while let Some(arg) = p.next() {
        if is_help(arg) {
            return help_only(&p);
        }
        if arg == "--json" {
            continue;
        }
        let digits = arg.strip_prefix('#').unwrap_or(arg);
        if !seq && !arg.starts_with('-') && digits.parse::<u64>().is_ok() {
            seq = true;
            continue;
        }
        return Err("msg show accepts one <seq> and --json only");
    }
    if seq {
        Ok(())
    } else {
        Err("msg show needs a <seq>")
    }
}

/// `house-rule list|show <id> [--json]`
fn check_house_rule(args: &[String]) -> Result<(), &'static str> {
    let mut p = Parser::new(args);
    let Some(sub) = p.next() else {
        return Err("missing house-rule subcommand");
    };
    if is_help(sub) {
        return help_only(&p);
    }
    match sub {
        "list" => {
            while let Some(arg) = p.next() {
                if is_help(arg) {
                    return help_only(&p);
                }
                if arg != "--json" {
                    return Err("house-rule list accepts --json only");
                }
            }
            Ok(())
        }
        "show" => check_house_rule_show(&mut p),
        _ => Err("house-rule subcommand is not read-only"),
    }
}

fn check_house_rule_show(p: &mut Parser<'_>) -> Result<(), &'static str> {
    let mut id = false;
    while let Some(arg) = p.next() {
        if is_help(arg) {
            return help_only(p);
        }
        if arg == "--json" {
            continue;
        }
        if arg == "--id" {
            p.value("--id")?;
            id = true;
            continue;
        }
        if let Some(value) = attached(arg, "--id") {
            check_value(value)?;
            id = true;
            continue;
        }
        if !arg.starts_with('-') && !arg.is_empty() && !id {
            id = true;
            continue;
        }
        return Err("house-rule show accepts one <id> and --json only");
    }
    if id {
        Ok(())
    } else {
        Err("house-rule show needs an <id>")
    }
}

/// `repo-note show [--member <name> | --repo <path>]`
///
/// `--repo` is a filesystem path argument, so it goes through the shared
/// read-root proof rather than being trusted as an opaque selector.
///
/// The task text also names `repo-note list`; the CLI has no `list` verb, so
/// that form exits with its own usage error and can never write. `show` is the
/// actual read-only verb.
fn check_repo_note(
    args: &[String],
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    let mut p = Parser::new(args);
    let Some(sub) = p.next() else {
        return Err("missing repo-note subcommand");
    };
    if is_help(sub) {
        return help_only(&p);
    }
    if !matches!(sub, "show" | "list") {
        return Err("repo-note subcommand is not read-only");
    }
    while let Some(arg) = p.next() {
        if is_help(arg) {
            return help_only(&p);
        }
        if arg == "--member" {
            p.value("--member")?;
            continue;
        }
        if arg == "--repo" {
            let value = p.value("--repo")?;
            crate::readonly_path::check_path(value, cwd, roots, home)?;
            continue;
        }
        if let Some(value) = attached(arg, "--member") {
            check_value(value)?;
            continue;
        }
        if let Some(value) = attached(arg, "--repo") {
            check_value(value)?;
            crate::readonly_path::check_path(value, cwd, roots, home)?;
            continue;
        }
        return Err("repo-note show accepts --member/--repo only");
    }
    Ok(())
}
