//! Shared shell option parser for both guard layers (C2B-07 rework).
//!
//! A shell invocation may hide its `-c` script behind login, `shopt`, verbosity
//! or rc-file flags. Both the `agy` line guard and the `pi` hard-deny hook must
//! read the same script out of the argument list, so this parser is the one
//! place that understands the flag grammar. Anything it cannot parse safely
//! is reported as unsupported and the callers fail closed.
//!
//! Flags are read per shell because they disagree: `bash` takes an operand for
//! `-O` while `zsh` treats `-O` as a boolean `CORRECT_ALL` flag, and `zsh` ends
//! option processing at `-b`. Unknown or foreign flags are refused rather than
//! guessed, so an ambiguous cluster can never hide the script.

pub(crate) enum ShellScript<'a> {
    /// No `-c`; the shell reads a script file or stdin.
    None,
    /// The command string selected by `-c`.
    Inline(&'a str),
    /// Flags the guard cannot parse; callers must refuse.
    Unsupported,
}

/// `bash` long options that never consume the following argument.
const BASH_LONG_BARE: &[&str] = &[
    "--debugger",
    "--help",
    "--login",
    "--noediting",
    "--norc",
    "--noprofile",
    "--posix",
    "--pretty-print",
    "--restricted",
    "--verbose",
    "--version",
];

/// Short boolean flags accepted in every shell the guards know.
const SHORT_BARE: &[char] = &['e', 'u', 'x', 'v', 'f', 'i', 'l', 'n', 's'];

/// A plain option name (`pipefail`, `extglob`), never a flag or a path.
fn is_option_name(tok: &str) -> bool {
    let mut chars = tok.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The argument index consumed by an `-o`/`-O` operand, if it is a safe name.
fn option_operand(args: &[String], i: usize) -> Option<usize> {
    match args.get(i + 1) {
        Some(next) if is_option_name(next) => Some(i + 1),
        _ => None,
    }
}

/// Extract the `-c` command string from `shell`'s arguments.
///
/// `-c` selects the first non-option argument as the script; the parser keeps
/// walking option flags after it (`bash -c -e '...'`) and knows which flags
/// consume an operand (`-o`/`+o`, `bash` `-O`/`+O`) or a file
/// (`bash --rcfile`, `--init-file`).
pub(crate) fn inline_script<'a>(shell: &str, args: &'a [String]) -> ShellScript<'a> {
    let bash = shell == "bash";
    let mut i = 0usize;
    let mut saw_c = false;
    let mut end_flags = false;
    while i < args.len() {
        let arg = args[i].as_str();
        if end_flags {
            return if saw_c {
                ShellScript::Inline(arg)
            } else {
                ShellScript::None
            };
        }
        if arg == "--" || arg == "-" {
            // A lone dash before `-c` means the shell reads stdin, not a
            // later option string; after `-c` it ends option processing.
            if !saw_c {
                return ShellScript::None;
            }
            end_flags = true;
            i += 1;
            continue;
        }
        if arg == "+" {
            // A bare `+` is not the script: `/bin/sh` and `bash` run the
            // following argument instead, so reading `+` as the command
            // string would hide the real payload.
            return ShellScript::Unsupported;
        }
        if let Some(long) = arg.strip_prefix("--") {
            if !bash {
                return ShellScript::Unsupported;
            }
            if matches!(long, "rcfile" | "init-file") {
                if saw_c {
                    return ShellScript::Unsupported;
                }
                match args.get(i + 1) {
                    Some(next) if !next.starts_with(['-', '+']) => i += 2,
                    _ => return ShellScript::Unsupported,
                }
                continue;
            }
            if let Some(value) = long
                .strip_prefix("rcfile=")
                .or_else(|| long.strip_prefix("init-file="))
            {
                if saw_c || value.is_empty() {
                    return ShellScript::Unsupported;
                }
                i += 1;
                continue;
            }
            if BASH_LONG_BARE.contains(&arg) {
                i += 1;
                continue;
            }
            // An unknown long option may consume the script; refuse it.
            return ShellScript::Unsupported;
        }
        if arg.starts_with('-') || arg.starts_with('+') {
            let signed_minus = arg.starts_with('-');
            let cluster = &arg[1..];
            let mut at = 0usize;
            while at < cluster.len() {
                let ch = cluster[at..].chars().next().unwrap_or(' ');
                let tail = &cluster[at + ch.len_utf8()..];
                match ch {
                    'c' if signed_minus => saw_c = true,
                    'o' => {
                        // An attached tail can hide a `c` flag (`-oc errexit`
                        // runs `-c`), so only a separated operand name is
                        // accepted.
                        if !tail.is_empty() {
                            return ShellScript::Unsupported;
                        }
                        i = match option_operand(args, i) {
                            Some(next) => next,
                            None => return ShellScript::Unsupported,
                        };
                        break;
                    }
                    'O' if bash => {
                        if !tail.is_empty() {
                            return ShellScript::Unsupported;
                        }
                        i = match option_operand(args, i) {
                            Some(next) => next,
                            None => return ShellScript::Unsupported,
                        };
                        break;
                    }
                    ch if SHORT_BARE.contains(&ch) => {}
                    _ => return ShellScript::Unsupported,
                }
                at += ch.len_utf8();
            }
            i += 1;
            continue;
        }
        if saw_c {
            return ShellScript::Inline(arg);
        }
        // A script file before `-c` does not stop the hook from looking
        // for a later `-c` flag; keeping the scan fail-closed matters more
        // than shell-precise argument ordering.
        i += 1;
    }
    if saw_c {
        // `-c` with no command string is never a usable invocation.
        ShellScript::Unsupported
    } else {
        ShellScript::None
    }
}
