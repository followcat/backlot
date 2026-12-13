//! Shared shell option parser for both guard layers (C2B-07 rework).
//!
//! A shell invocation may hide its `-c` script behind login, `shopt`, verbosity
//! or rc-file flags. Both the `agy` line guard and the `pi` hard-deny hook must
//! read the same script out of the argument list, so this parser is the one
//! place that understands the flag grammar. Anything it cannot parse safely
//! is reported as unsupported and the callers fail closed.

pub(crate) enum ShellScript<'a> {
    /// No `-c`; the shell reads a script file or stdin.
    None,
    /// The command string selected by `-c`.
    Inline(&'a str),
    /// Flags the guard cannot parse; callers must refuse.
    Unsupported,
}

/// Extract the `-c` command string from shell arguments.
///
/// `-c` selects the first non-option argument as the script; the parser keeps
/// walking option flags after it (`bash -c -e '...'`) and knows which flags
/// consume an operand (`-o`/`+o`, `-O`/`+O`, `--rcfile`, `--init-file`).
pub(crate) fn inline_script(args: &[String]) -> ShellScript<'_> {
    let mut i = 0usize;
    let mut saw_c = false;
    let mut end_flags = false;
    while i < args.len() {
        let arg = args[i].as_str();
        if !end_flags && arg == "--" {
            if !saw_c {
                return ShellScript::None;
            }
            end_flags = true;
            i += 1;
            continue;
        }
        if end_flags {
            return if saw_c {
                ShellScript::Inline(arg)
            } else {
                ShellScript::None
            };
        }
        if arg == "-" {
            if !saw_c {
                return ShellScript::None;
            }
            end_flags = true;
            i += 1;
            continue;
        }
        if arg.starts_with("--") {
            if matches!(arg, "--rcfile" | "--init-file") {
                // Consume the filename operand even when it looks like a flag.
                i += 2;
                continue;
            }
            // Every other long option (known or not) is a bare flag here.
            i += 1;
            continue;
        }
        if arg == "+" || !(arg.starts_with('-') || arg.starts_with('+')) {
            if saw_c {
                return ShellScript::Inline(arg);
            }
            // A script file before `-c` does not stop the hook from looking
            // for a later `-c` flag; keeping the scan fail-closed matters more
            // than shell-precise argument ordering.
            i += 1;
            continue;
        }
        let cluster = &arg[1..];
        let mut at = 0usize;
        while let Some(ch) = cluster[at..].chars().next() {
            match ch {
                'o' | 'O' => {
                    // `-o optname`, `+O optname`; an attached tail is
                    // accepted as an option name by bash/zsh but rejected
                    // fail-closed here because the same cluster can hide a
                    // `c` flag (`-oc errexit`).
                    if cluster[at + ch.len_utf8()..].is_empty() {
                        if args.get(i + 1).is_none() {
                            return ShellScript::Unsupported;
                        }
                        i += 1;
                    } else {
                        return ShellScript::Unsupported;
                    }
                    break;
                }
                'c' if arg.starts_with('-') => saw_c = true,
                _ => {}
            }
            at += ch.len_utf8();
        }
        i += 1;
    }
    if saw_c {
        // `-c` with no command string is never a usable invocation.
        ShellScript::Unsupported
    } else {
        ShellScript::None
    }
}
