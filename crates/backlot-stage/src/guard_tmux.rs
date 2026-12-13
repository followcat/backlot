//! `tmux` policy shared by both guard layers (finding C2B-07 in
//! `reports/231-t6-d1-report.md`, dedupe key
//! `tmux-run-shell+proc-guard-bypass`).
//!
//! The shell-session utility reaches every server the person owns and
//! `run-shell`/`send-keys`/`source-file` spawn work outside the role's
//! process tree, where the process gate cannot see it. A guarded role
//! therefore gets the read-only query family and nothing else: everything
//! unknown, abbreviated or content-bearing is refused fail-closed. Roles
//! control no part of the format language, because tmux expands formats
//! recursively and `#{E:...}` can synthesize `#(command)` from it. The shell
//! also expands `$`/backticks and word-splits substitutions after this layer
//! sees the tokens, so any expansion in a `tmux` segment is refused before
//! the argument list is trusted.

/// Global flags that scope which server or terminal a query reads; they
/// start no server and run no command.
const GLOBAL_VALUE_FLAGS: &[&str] = &["-L", "-S", "-T"];

/// Global flags with no side effect worth denying: colour/UTF-8
/// compatibility, login-shell compatibility and "do not start a server".
const GLOBAL_BARE_FLAGS: &[&str] = &["-2", "-l", "-N", "-u"];

/// The read-only query family and its aliases. Only these subcommands are
/// allowed by name; prefixes, unknown names and every control, exec or
/// mutating subcommand stay refused. Content-bearing queries
/// (`capture-pane`, `show-buffer`, `list-buffers`, `show-environment`,
/// `show-prompt-history`) are deliberately absent: they would hand the
/// person's screen, paste buffers or environment to the role.
const READ_ONLY_QUERIES: &[&str] = &[
    "display",
    "display-message",
    "has",
    "has-session",
    "list-clients",
    "list-commands",
    "list-keys",
    "list-panes",
    "list-sessions",
    "list-windows",
    "ls",
    "lsc",
    "lscm",
    "lsk",
    "lsp",
    "lsw",
    "show",
    "show-hooks",
    "show-messages",
    "show-options",
    "show-window-options",
    "showmsgs",
    "showw",
];

const CONTROL_RULE: &str = "tmux control surface";
const FORMAT_RULE: &str = "tmux format string";
const SEQUENCE_RULE: &str = "tmux command sequence";
const EXPANSION_RULE: &str = "tmux shell expansion";
const GLOB_RULE: &str = "tmux glob or escape";

/// Why this `tmux` invocation must be refused, or `None` when it is one of
/// the read-only queries. Both the `agy` guard rules and the `pi` hard-deny
/// hook consult this one function, so the two layers cannot drift.
pub(crate) fn refusal(args: &[String]) -> Option<&'static str> {
    if let Some(rule) = expansion_rule(args) {
        return Some(rule);
    }
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            i += 1;
            break;
        }
        if matches!(a, "-V" | "-h") {
            // Version and usage exit before any server is touched; a
            // trailing command would still reach it, so require last place.
            return if i + 1 == args.len() {
                None
            } else {
                Some(CONTROL_RULE)
            };
        }
        if GLOBAL_VALUE_FLAGS.contains(&a) {
            if i + 1 == args.len() {
                return Some(CONTROL_RULE);
            }
            i += 2;
            continue;
        }
        if GLOBAL_BARE_FLAGS.contains(&a) {
            i += 1;
            continue;
        }
        if a.starts_with('-') {
            // `-C`/`-c`/`-f`/`-D`/`-v` and unknown or clustered flags.
            return Some(CONTROL_RULE);
        }
        break;
    }
    let Some(sub) = args.get(i) else {
        // Bare `tmux` starts or attaches a session.
        return Some(CONTROL_RULE);
    };
    if !READ_ONLY_QUERIES.contains(&sub.as_str()) {
        return Some(CONTROL_RULE);
    }
    let rest = &args[i + 1..];
    if matches!(sub.as_str(), "display" | "display-message") {
        return display_query_refusal(rest);
    }
    query_args_refusal(sub, rest)
}

/// Reject a `;`, `#`, `$`, backtick or glob/brace/escape character anywhere in
/// the argument list. The shell word-splits and expands those after the guard
/// has lexed the line, tmux splits a command sequence on `;` tokens, and a
/// matching worktree file name would otherwise become an argument.
fn expansion_rule(args: &[String]) -> Option<&'static str> {
    for a in args {
        if a.contains(['$', '`']) {
            return Some(EXPANSION_RULE);
        }
        if a.contains(';') {
            return Some(SEQUENCE_RULE);
        }
        if a.contains('#') {
            // Formats expand `#(command)` and `#{E:...}` expands a second
            // time, so even a string without a literal `#(` can execute.
            return Some(FORMAT_RULE);
        }
        if a.contains(['*', '?', '[', ']', '{', '}', '~', '\\']) {
            return Some(GLOB_RULE);
        }
    }
    None
}

/// `display`/`display-message` only count as a query in print mode; without
/// `-p` they write into the person's status area. Unknown flags and `-I`
/// (stdin forwarding) are refused rather than guessed at, and the optional
/// format argument stays out because roles control no format content.
fn display_query_refusal(rest: &[String]) -> Option<&'static str> {
    let mut printed = false;
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].as_str();
        if a == "--" || !a.starts_with('-') {
            break;
        }
        match a {
            "-p" => printed = true,
            "-v" => {}
            "-I" => return Some(CONTROL_RULE),
            "-c" | "-d" | "-t" => {
                if i + 1 == rest.len() {
                    return Some(CONTROL_RULE);
                }
                i += 1;
            }
            _ => return Some(CONTROL_RULE),
        }
        i += 1;
    }
    if !printed {
        return Some(CONTROL_RULE);
    }
    let trailing = &rest[i..];
    if trailing.is_empty() || (trailing.len() == 1 && trailing[0] == "--") {
        None
    } else {
        Some(FORMAT_RULE)
    }
}

/// After the subcommand: each query has its own strict allowlist of bare and
/// value flags. `-F`/`-f` carry a role-controlled format or filter, clustered
/// short flags (`-aFplain`) smuggle one past a prefix check, and unknown
/// flags are refused rather than guessed safe. Positional arguments stay
/// limited to the optional option name of the `show` family.
fn query_args_refusal(sub: &str, rest: &[String]) -> Option<&'static str> {
    let (bare, value, positional_limit) = query_allowlist(sub);
    let mut positionals = 0usize;
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].as_str();
        if a == "--" {
            positionals += rest.len() - i - 1;
            break;
        }
        if a.starts_with('-') {
            if value.contains(&a) {
                if i + 1 == rest.len() {
                    return Some(CONTROL_RULE);
                }
                i += 2;
                continue;
            }
            if !bare.contains(&a) {
                return Some(CONTROL_RULE);
            }
            i += 1;
            continue;
        }
        positionals += 1;
        i += 1;
    }
    (positionals > positional_limit).then_some(FORMAT_RULE)
}

/// `(bare flags, value flags, positional limit)` for each read-only query.
fn query_allowlist(sub: &str) -> (&'static [&'static str], &'static [&'static str], usize) {
    match sub {
        "ls" | "list-sessions" => (&[], &["-t"], 0),
        "lsc" | "list-clients" => (&[], &["-t"], 0),
        "lscm" | "list-commands" => (&[], &[], 0),
        "lsk" | "list-keys" => (&["-a", "-A", "-K", "-N"], &["-T"], 0),
        "lsp" | "list-panes" => (&["-a", "-s"], &["-t"], 0),
        "lsw" | "list-windows" => (&["-a"], &["-t"], 0),
        "has" | "has-session" => (&[], &["-t"], 0),
        "show" | "show-options" => (
            &["-A", "-g", "-H", "-p", "-q", "-s", "-v", "-w"],
            &["-t"],
            1,
        ),
        "show-hooks" => (&["-g", "-w"], &["-t"], 1),
        "show-messages" | "showmsgs" => (&["-J", "-T"], &[], 0),
        "showw" | "show-window-options" => (&["-g", "-v"], &["-t"], 1),
        _ => (&[], &[], 0),
    }
}
