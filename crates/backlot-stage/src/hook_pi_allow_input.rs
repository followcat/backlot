//! Input-channel proof for shells and interpreters in the writable-actor
//! auto-allow classifier.

use std::path::Path;

use super::paths::inside_roots;
use super::{AllowCtx, RoleTier, SegmentIo};

pub(super) const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ash", "ksh", "mksh"];
pub(super) const INTERPRETERS: &[&str] = &[
    "python", "python3", "node", "perl", "ruby", "deno", "bun", "php", "lua",
];

fn has_short_flag(args: &[String], needle: char) -> bool {
    for a in args {
        if a == "--" {
            break;
        }
        if a.starts_with('-') && !a.starts_with("--") && a[1..].contains(needle) {
            return true;
        }
    }
    false
}

fn snippet_probes_env(snippet: &str) -> bool {
    super::progs::ENV_SNIPPET_MARKERS
        .iter()
        .any(|m| snippet.contains(m))
        || snippet
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|tok| tok == "ENV")
}

fn shell_has_rcfile_opt(prog: &str, args: &[String]) -> bool {
    let mut i = 0usize;
    while let Some(a) = args.get(i).map(String::as_str) {
        if a == "--" || a == "-" {
            break;
        }
        if matches!(a, "--rcfile" | "--init-file")
            || a.starts_with("--rcfile=")
            || a.starts_with("--init-file=")
        {
            return true;
        }
        if a.starts_with("--") {
            i += 1;
            continue;
        }
        if a.starts_with('-') || a.starts_with('+') {
            if a == "-o" || a == "+o" || (prog == "bash" && (a == "-O" || a == "+O")) {
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        break;
    }
    false
}

/// Extract `(reads_stdin_via_dash_s, script_path)` for a non-`-c` shell
/// invocation whose options have already been accepted by `shell_cli::inline_script`
/// and `shell_has_rcfile_opt`.
fn shell_script_positional<'a>(prog: &str, args: &'a [String]) -> (bool, Option<&'a str>) {
    let mut i = 0usize;
    let mut dash_s = false;
    while let Some(a) = args.get(i).map(String::as_str) {
        if a == "--" {
            return (dash_s, args.get(i + 1).map(String::as_str));
        }
        if a == "-" {
            return (true, None);
        }
        if a.starts_with("--") {
            i += 1;
            continue;
        }
        if a.starts_with('-') || a.starts_with('+') {
            if a == "-o" || a == "+o" || (prog == "bash" && (a == "-O" || a == "+O")) {
                i += 2;
                continue;
            }
            if a.starts_with('-') && a[1..].contains('s') {
                dash_s = true;
            }
            i += 1;
            continue;
        }
        return (dash_s, Some(a));
    }
    (dash_s, None)
}

pub(super) fn check_shell_invocation(
    prog: &str,
    args: &[String],
    io: &SegmentIo<'_>,
    depth: usize,
    cwd: &Path,
    compound: bool,
    ctx: &AllowCtx<'_>,
) -> bool {
    if ctx.tier != RoleTier::Actor {
        // Fixed shells accept only `-c <script>`, `-s`/bare static stdin,
        // or a director script file inside its write roots. Any other flag,
        // attached value or extra argument asks.
        return match args {
            [] => fixed_shell_stdin(io, depth, cwd, compound, ctx),
            [only] if only == "-s" => fixed_shell_stdin(io, depth, cwd, compound, ctx),
            [flag, script] if flag == "-c" => {
                if !io.here_strings.is_empty() || !io.heredocs.is_empty() {
                    return false;
                }
                if !super::paths::only_role_expansions(std::slice::from_ref(script)) {
                    return false;
                }
                if script.contains('$') && !ctx.role_vars_stable {
                    return false;
                }
                super::cmd_safe(script, depth + 1, cwd, compound, ctx)
            }
            [script] if !script.starts_with('-') => {
                ctx.tier == RoleTier::Director
                    && ctx.write_roots.iter().any(|root| cwd.starts_with(root))
                    && inside_roots(script, cwd, &ctx.write_roots, ctx)
            }
            _ => false,
        };
    }
    if shell_has_rcfile_opt(prog, args) {
        return false;
    }
    match crate::shell_cli::inline_script(prog, args) {
        crate::shell_cli::ShellScript::Unsupported => return false,
        crate::shell_cli::ShellScript::Inline(script) => {
            if !super::cmd_safe(script, depth + 1, cwd, compound, ctx) {
                return false;
            }
        }
        crate::shell_cli::ShellScript::None => {
            let (dash_s, script_path) = shell_script_positional(prog, args);
            if !dash_s && let Some(script_path) = script_path {
                if !inside_roots(script_path, cwd, &ctx.read_roots, ctx) {
                    return false;
                }
            } else if io.here_strings.is_empty()
                && io.heredocs.is_empty()
                && io.piped_stdin
                && !io.stdin_file
            {
                // A shell with no script reads its code from stdin; a pipe is
                // not a proven source, while a checked heredoc or an in-root
                // redirect is.
                return false;
            }
        }
    }
    if !io.heredocs_are_quoted() {
        // An unquoted delimiter expands `\` and variables before the shell
        // runs the body, so the raw token scan would prove other code.
        return false;
    }
    io.code_bodies()
        .all(|body| super::cmd_safe(body, depth + 1, cwd, compound, ctx))
}

fn fixed_shell_stdin(
    io: &SegmentIo<'_>,
    depth: usize,
    cwd: &Path,
    compound: bool,
    ctx: &AllowCtx<'_>,
) -> bool {
    if io.stdin_file || io.piped_stdin {
        return false;
    }
    if io.here_strings.is_empty() && io.heredocs.is_empty() {
        return false;
    }
    if !io.heredocs_are_quoted() {
        return false;
    }
    io.code_bodies().all(|body| {
        (!body.contains('$') || ctx.role_vars_stable)
            && super::paths::only_role_expansions(&[body.to_string()])
            && super::cmd_safe(body, depth + 1, cwd, compound, ctx)
    })
}

fn positionals<'a>(prog: &str, args: &'a [String]) -> Vec<&'a str> {
    let mut after_dd = false;
    let mut skip_next = false;
    let mut out = Vec::new();
    for a in args {
        let s = a.as_str();
        if skip_next {
            skip_next = false;
            continue;
        }
        if !after_dd && s == "--" {
            after_dd = true;
            continue;
        }
        if !after_dd && s.starts_with('-') && s != "-" {
            // Python's `-I` is a boolean isolated-mode flag and consumes no
            // value; Perl and Ruby `-I` take a library path, and `-W`/`-X`
            // take an operand only in Python.
            if (matches!(s, "-W" | "-X") && matches!(prog, "python" | "python3"))
                || matches!(s, "-r" | "--require" | "--import")
                || (s == "-I" && matches!(prog, "perl" | "ruby"))
            {
                skip_next = true;
            }
            continue;
        }
        out.push(s);
    }
    out
}

pub(super) fn check_interpreter(
    prog: &str,
    args: &[String],
    io: &SegmentIo<'_>,
    cwd: &Path,
    ctx: &AllowCtx<'_>,
) -> bool {
    for snippet in crate::hook_pi_deny_cmds::inline_interp_snippets(args, prog) {
        if snippet_probes_env(&snippet) {
            return false;
        }
    }
    if ctx.tier != RoleTier::Actor {
        return check_fixed_interpreter(prog, args, io, cwd, ctx);
    }
    // Inline here-doc/here-string code is not proven by an argv scan.
    if !io.here_strings.is_empty() || !io.heredocs.is_empty() {
        return false;
    }
    let has_inline = (matches!(prog, "python" | "python3")
        && (has_short_flag(args, 'c') || has_short_flag(args, 'm')))
        || (!matches!(prog, "python" | "python3")
            && (has_short_flag(args, 'e')
                || has_short_flag(args, 'E')
                || (matches!(prog, "node" | "bun")
                    && (has_short_flag(args, 'p')
                        || args
                            .iter()
                            .any(|a| a == "--print" || a.starts_with("--print="))))
                || (prog == "php"
                    && (has_short_flag(args, 'r')
                        || has_short_flag(args, 'B')
                        || has_short_flag(args, 'R')
                        || has_short_flag(args, 'F')))
                || args
                    .iter()
                    .any(|a| matches!(a.as_str(), "--eval" | "eval") || a.starts_with("--eval="))));
    if matches!(prog, "perl" | "ruby") && has_short_flag(args, 'i') {
        let start = if has_inline { 1 } else { 0 };
        let positionals: Vec<&str> = args
            .iter()
            .filter(|a| !a.starts_with('-'))
            .skip(start)
            .map(String::as_str)
            .collect();
        if !positionals
            .iter()
            .all(|p| inside_roots(p, cwd, &ctx.write_roots, ctx))
        {
            return false;
        }
    }
    if has_inline {
        return true;
    }
    let mut pos = positionals(prog, args);
    if matches!(prog, "deno" | "bun")
        && pos
            .first()
            .is_some_and(|p| matches!(*p, "run" | "test" | "check" | "lint" | "fmt"))
    {
        pos.remove(0);
    }
    match pos.first().copied() {
        Some("-") => !io.piped_stdin,
        Some(path) => inside_roots(path, cwd, &ctx.read_roots, ctx),
        None if io.piped_stdin => false,
        // No script argument and no stdin source: nothing to execute yet.
        None => true,
    }
}

fn safe_python_flag(c: char) -> bool {
    matches!(c, 'u' | 'B' | 'E' | 'I' | 'S' | 's' | 'O' | 'q')
}

/// Safe boolean flags only, up to the `-c` code or the first script/stdin
/// positional. Flags after `-c` are script argv and cannot change the
/// interpreter mode.
fn python_flags_are_safe(args: &[String]) -> bool {
    if args.len() == 1 && matches!(args[0].as_str(), "-V" | "--version") {
        return true;
    }
    let mut i = 0usize;
    while let Some(arg) = args.get(i).map(String::as_str) {
        if arg == "-" || !arg.starts_with('-') {
            return true;
        }
        if arg == "--" || arg.starts_with("--") {
            return false;
        }
        if arg[1..].contains('c') {
            let pos = arg[1..].find('c').unwrap_or(0);
            return arg[1..1 + pos].chars().all(safe_python_flag);
        }
        if arg[1..].chars().all(safe_python_flag) {
            i += 1;
            continue;
        }
        return false;
    }
    true
}

fn python_dash_c_shape(args: &[String]) -> bool {
    let mut i = 0usize;
    while let Some(arg) = args.get(i).map(String::as_str) {
        if arg == "-" || !arg.starts_with('-') {
            return false;
        }
        if arg == "--" || arg.starts_with("--") {
            return false;
        }
        if arg[1..].contains('c') {
            let pos = arg[1..].find('c').unwrap_or(0);
            return arg[1..1 + pos].chars().all(safe_python_flag);
        }
        if !arg[1..].chars().all(safe_python_flag) {
            return false;
        }
        i += 1;
    }
    false
}

/// Fixed roles only prove Python inline/text analysis. Other interpreters,
/// `-m` module execution, script files outside the director's write roots,
/// and unproven stdin scripts fall back to the prompt. Inline code must run
/// isolated (`-I`), which also implies `-P`: without it the cwd and `PYTHON*`
/// environment can shadow a safe module or load local code.
fn check_fixed_interpreter(
    prog: &str,
    args: &[String],
    io: &SegmentIo<'_>,
    cwd: &Path,
    ctx: &AllowCtx<'_>,
) -> bool {
    if !matches!(prog, "python" | "python3") {
        return false;
    }
    if args.len() == 1 && matches!(args[0].as_str(), "-V" | "--version") {
        return io.code_bodies().next().is_none() && !io.stdin_file && !io.piped_stdin;
    }
    if !python_flags_are_safe(args) {
        return false;
    }
    if has_short_flag(args, 'm') {
        return false;
    }
    let snippets = crate::hook_pi_deny_cmds::inline_interp_snippets(args, prog);
    if !snippets.is_empty() {
        // Inline code needs isolated mode (`-I`, which implies `-E`, `-P`
        // and `-s`): otherwise the cwd or `PYTHON*` variables can shadow a
        // safe module or load local code.
        return python_is_isolated(args)
            && python_dash_c_shape(args)
            && snippets
                .iter()
                .all(|snippet| super::pycheck::readonly_snippet(snippet, cwd));
    }
    let pos = positionals(prog, args);
    let code: Vec<&str> = io.code_bodies().collect();
    if !code.is_empty() {
        if io.stdin_file || io.piped_stdin {
            // `< file` or a pipe replaces fd 0, so the interpreter would
            // execute that source instead of the reviewed heredoc.
            return false;
        }
        if !io.heredocs_are_quoted() || !python_is_isolated(args) {
            // An unquoted heredoc expands `\` and variables before the
            // interpreter sees the source, so the token scan proves other
            // code than what runs. Missing `-I` leaves the cwd on sys.path.
            return false;
        }
        if !(pos.is_empty() || pos.first().copied() == Some("-")) {
            return false;
        }
        return code
            .iter()
            .all(|snippet| super::pycheck::readonly_snippet(snippet, cwd));
    }
    match pos.first().copied() {
        // A script file is worktree code; only the director may run it,
        // and only from its own write roots. Producer/writer scripts ask.
        Some("-") => false,
        Some(script) => {
            ctx.tier == RoleTier::Director
                && ctx.write_roots.iter().any(|root| cwd.starts_with(root))
                && inside_roots(script, cwd, &ctx.write_roots, ctx)
        }
        None => false,
    }
}

/// The `-I` flag (isolated mode) must appear in the interpreter flags before
/// any `-c` code or script positional. `-I` implies `-E`, `-P` and `-s`.
fn python_is_isolated(args: &[String]) -> bool {
    let mut i = 0usize;
    while let Some(arg) = args.get(i).map(String::as_str) {
        if arg == "-" || !arg.starts_with('-') {
            return false;
        }
        if arg == "--" || arg.starts_with("--") {
            return false;
        }
        let cluster = &arg[1..];
        if let Some(pos) = cluster.find('c') {
            return cluster[..pos].contains('I');
        }
        if cluster.contains('I') {
            return true;
        }
        i += 1;
    }
    false
}
