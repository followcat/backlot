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

/// A help token is only provable as the whole argument list at its level:
/// the CLI stops at it, so it must not hide any other token.
fn is_standalone_help(args: &[String]) -> bool {
    args.len() == 1 && is_help(&args[0])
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

/// Words reach this layer after quote removal but before parameter, brace or
/// glob expansion. `$name`, `${name}`, `{a,b}`, `*` and `[` therefore change
/// the argv the shell runs after the proof, so they are refused here.
fn check_literal(args: &[String]) -> Result<(), &'static str> {
    if args
        .iter()
        .any(|arg| arg.contains(['$', '`', '*', '?', '[', ']', '{', '}']))
    {
        return Err("backlot arguments cannot use shell expansion or globs");
    }
    Ok(())
}

/// `--repo` names a filesystem path, so it goes through the shared read-root
/// proof; [`check_literal`] has already refused syntax the shell would expand
/// into a different path after this check.
fn check_repo_path(
    value: &str,
    cwd: &Path,
    roots: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), &'static str> {
    check_value(value)?;
    crate::readonly_path::check_path(value, cwd, roots, home)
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
    check_literal(args)?;
    let Some(first) = args.first().map(String::as_str) else {
        return Err("bare backlot opens the interactive client");
    };
    if is_help(first) {
        return if is_standalone_help(args) {
            Ok(())
        } else {
            Err("backlot help takes no other arguments")
        };
    }
    if matches!(first, "-V" | "--version") {
        return if args.len() == 1 {
            Ok(())
        } else {
            Err("global version takes no arguments")
        };
    }
    match first {
        "guide" => check_guide(&args[1..]),
        "status" => check_status(&args[1..]),
        "records" => check_records(&args[1..]),
        "msg" => check_msg(&args[1..]),
        "house-rule" => check_house_rule(&args[1..]),
        "repo-note" => check_repo_note(&args[1..], cwd, roots, home),
        "design" => check_design(&args[1..]),
        "artifact" => check_artifact(&args[1..]),
        "evidence" => check_evidence(&args[1..]),
        _ => Err("backlot subcommand is not read-only"),
    }
}

/// `guide [<topic>] [--grep <word>] [--full]`
fn check_guide(args: &[String]) -> Result<(), &'static str> {
    if is_standalone_help(args) {
        return Ok(());
    }
    let mut p = Parser::new(args);
    let mut topic = false;
    while let Some(arg) = p.next() {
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
    if is_standalone_help(args) {
        return Ok(());
    }
    let mut p = Parser::new(args);
    while let Some(arg) = p.next() {
        if !matches!(arg, "--all" | "--json" | "--full") {
            return Err("status accepts --all/--json/--full only");
        }
    }
    Ok(())
}

/// `records [--all] [--kind <task_kind>] [--json]`
fn check_records(args: &[String]) -> Result<(), &'static str> {
    if is_standalone_help(args) {
        return Ok(());
    }
    let mut p = Parser::new(args);
    while let Some(arg) = p.next() {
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
    if is_standalone_help(args) {
        return Ok(());
    }
    let Some(sub) = args.first().map(String::as_str) else {
        return Err("missing msg subcommand");
    };
    if sub != "show" {
        return Err("msg subcommand is not read-only");
    }
    let rest = &args[1..];
    if is_standalone_help(rest) {
        return Ok(());
    }
    let mut p = Parser::new(rest);
    let mut seq = false;
    while let Some(arg) = p.next() {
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
    if is_standalone_help(args) {
        return Ok(());
    }
    let Some(sub) = args.first().map(String::as_str) else {
        return Err("missing house-rule subcommand");
    };
    let rest = &args[1..];
    match sub {
        "list" => {
            if is_standalone_help(rest) {
                return Ok(());
            }
            let mut p = Parser::new(rest);
            while let Some(arg) = p.next() {
                if arg != "--json" {
                    return Err("house-rule list accepts --json only");
                }
            }
            Ok(())
        }
        "show" => {
            if is_standalone_help(rest) {
                return Ok(());
            }
            check_house_rule_show(rest)
        }
        _ => Err("house-rule subcommand is not read-only"),
    }
}

fn check_house_rule_show(args: &[String]) -> Result<(), &'static str> {
    let mut p = Parser::new(args);
    let mut id = false;
    while let Some(arg) = p.next() {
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
/// `--member` is an opaque member name, but `--repo` is a filesystem path and
/// must stay inside the read roots (including after an actor `cd`).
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
    if is_standalone_help(args) {
        return Ok(());
    }
    let Some(sub) = args.first().map(String::as_str) else {
        return Err("missing repo-note subcommand");
    };
    if !matches!(sub, "show" | "list") {
        return Err("repo-note subcommand is not read-only");
    }
    let rest = &args[1..];
    if is_standalone_help(rest) {
        return Ok(());
    }
    let mut p = Parser::new(rest);
    while let Some(arg) = p.next() {
        if arg == "--member" {
            p.value("--member")?;
            continue;
        }
        if let Some(value) = attached(arg, "--member") {
            check_value(value)?;
            continue;
        }
        if arg == "--repo" {
            check_repo_path(p.value("--repo")?, cwd, roots, home)?;
            continue;
        }
        if let Some(value) = attached(arg, "--repo") {
            check_repo_path(value, cwd, roots, home)?;
            continue;
        }
        return Err("repo-note show accepts --member/--repo only");
    }
    Ok(())
}

/// `design show [--json]`
fn check_design(args: &[String]) -> Result<(), &'static str> {
    if is_standalone_help(args) {
        return Ok(());
    }
    let Some(sub) = args.first().map(String::as_str) else {
        return Err("missing design subcommand");
    };
    if sub != "show" {
        return Err("design subcommand is not read-only");
    }
    let rest = &args[1..];
    if is_standalone_help(rest) {
        return Ok(());
    }
    let mut p = Parser::new(rest);
    while let Some(arg) = p.next() {
        if arg != "--json" {
            return Err("design show accepts --json only");
        }
    }
    Ok(())
}

/// `artifact list [--json] | path <id> | verify [<id>] [--json]`
fn check_artifact(args: &[String]) -> Result<(), &'static str> {
    if is_standalone_help(args) {
        return Ok(());
    }
    let Some(sub) = args.first().map(String::as_str) else {
        return Err("missing artifact subcommand");
    };
    let rest = &args[1..];
    match sub {
        "list" => {
            if is_standalone_help(rest) {
                return Ok(());
            }
            let mut p = Parser::new(rest);
            while let Some(arg) = p.next() {
                if arg != "--json" {
                    return Err("artifact list accepts --json only");
                }
            }
            Ok(())
        }
        "path" => {
            if is_standalone_help(rest) {
                return Ok(());
            }
            let mut p = Parser::new(rest);
            let mut id = false;
            while let Some(arg) = p.next() {
                if !arg.starts_with('-') && !arg.is_empty() && !id {
                    id = true;
                    continue;
                }
                return Err("artifact path accepts one <id> only");
            }
            if id {
                Ok(())
            } else {
                Err("artifact path needs an <id>")
            }
        }
        "verify" => {
            if is_standalone_help(rest) {
                return Ok(());
            }
            let mut p = Parser::new(rest);
            let mut id = false;
            while let Some(arg) = p.next() {
                if arg == "--json" {
                    continue;
                }
                if !arg.starts_with('-') && !arg.is_empty() && !id {
                    id = true;
                    continue;
                }
                return Err("artifact verify accepts at most one <id> and --json only");
            }
            Ok(())
        }
        _ => Err("artifact subcommand is not read-only"),
    }
}

/// `evidence status [--json] | check [--task <id>] [--json]`
fn check_evidence(args: &[String]) -> Result<(), &'static str> {
    if is_standalone_help(args) {
        return Ok(());
    }
    let Some(sub) = args.first().map(String::as_str) else {
        return Err("missing evidence subcommand");
    };
    let rest = &args[1..];
    match sub {
        "status" => {
            if is_standalone_help(rest) {
                return Ok(());
            }
            let mut p = Parser::new(rest);
            while let Some(arg) = p.next() {
                if arg != "--json" {
                    return Err("evidence status accepts --json only");
                }
            }
            Ok(())
        }
        "check" => {
            if is_standalone_help(rest) {
                return Ok(());
            }
            let mut p = Parser::new(rest);
            while let Some(arg) = p.next() {
                if arg == "--json" {
                    continue;
                }
                if arg == "--task" {
                    p.value("--task")?;
                    continue;
                }
                if let Some(value) = attached(arg, "--task") {
                    check_value(value)?;
                    continue;
                }
                return Err("evidence check accepts --task and --json only");
            }
            Ok(())
        }
        _ => Err("evidence subcommand is not read-only"),
    }
}
