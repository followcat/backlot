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
//! recursively and `#{E:...}` can synthesize `#(command)` from it.

/// Global flags that scope which server or terminal a query reads; they
/// start no server and run no command.
const GLOBAL_VALUE_FLAGS: &[&str] = &["-L", "-S", "-T"];

/// Global flags with no side effect worth denying: colour/UTF-8
/// compatibility, login-shell compatibility and "do not start a server".
const GLOBAL_BARE_FLAGS: &[&str] = &["-2", "-l", "-N", "-u"];

/// The read-only query family and its aliases. Only these subcommands are
/// allowed by name; prefixes, unknown names and every control, exec or
/// mutating subcommand stay refused. Content-bearing queries
/// (`capture-pane`, `show-buffer`, `show-environment`, `show-prompt-history`)
/// are deliberately absent: they would hand the person's screen or
/// environment to the role.
const READ_ONLY_QUERIES: &[&str] = &[
    "display",
    "display-message",
    "has",
    "has-session",
    "list-buffers",
    "list-clients",
    "list-commands",
    "list-keys",
    "list-panes",
    "list-sessions",
    "list-windows",
    "ls",
    "lsb",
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

/// Why this `tmux` invocation must be refused, or `None` when it is one of
/// the read-only queries. Both the `agy` guard rules and the `pi` hard-deny
/// hook consult this one function, so the two layers cannot drift.
pub(crate) fn refusal(args: &[String]) -> Option<&'static str> {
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
    if matches!(sub.as_str(), "display" | "display-message")
        && let Some(rule) = display_query_refusal(rest)
    {
        return Some(rule);
    }
    for a in rest {
        if a.contains(';') {
            // tmux splits a command sequence on `;` tokens.
            return Some(SEQUENCE_RULE);
        }
        if a.contains('#') {
            // Formats expand `#(command)` and `#{E:...}` expands a second
            // time, so even a string without a literal `#(` can execute.
            // Roles control no format content at all.
            return Some(FORMAT_RULE);
        }
    }
    None
}

/// `display`/`display-message` only count as a query in print mode; without
/// `-p` they write into the person's status area. Unknown flags are refused
/// rather than guessed at, and `-I` forwards stdin into a pane.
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
            "-a" | "-v" => {}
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
    (!printed).then_some(CONTROL_RULE)
}
