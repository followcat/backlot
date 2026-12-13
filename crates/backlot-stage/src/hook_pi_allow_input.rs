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
}

pub(super) fn check_shell_invocation(
    args: &[String],
    io: &SegmentIo<'_>,
    depth: usize,
    cwd: &Path,
    ctx: &AllowCtx<'_>,
) -> bool {
    let mut i = 0usize;
    let mut dash_c = false;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            i += 1;
            break;
        }
        if a.starts_with('-') && !a.starts_with("--") && a.len() > 1 {
            if a[1..].contains('c') {
                dash_c = true;
            }
            if a == "-o" || a == "+o" {
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if a.starts_with("--") {
            i += 1;
            continue;
        }
        break;
    }
    if ctx.tier == RoleTier::ProducerWriter {
        // Only inline `-c` code or a static stdin heredoc/here-string is
        // proven; a script file and an interactive shell are not.
        if dash_c {
            let Some(script) = args.get(i) else {
                return false;
            };
            return super::cmd_safe(script, depth + 1, cwd, ctx);
        }
        if args.get(i).is_some() {
            return false;
        }
        if io.here_strings.is_empty() && io.heredocs.is_empty() {
            return false;
        }
        return io
            .here_strings
            .iter()
            .map(String::as_str)
            .chain(io.heredocs.iter().copied())
            .all(|body| super::cmd_safe(body, depth + 1, cwd, ctx));
    }
    if dash_c {
        let Some(script) = args.get(i) else {
            return false;
        };
        if !super::cmd_safe(script, depth + 1, cwd, ctx) {
            return false;
        }
    } else if let Some(script_path) = args.get(i) {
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
    io.here_strings
        .iter()
        .map(String::as_str)
        .chain(io.heredocs.iter().copied())
        .all(|body| super::cmd_safe(body, depth + 1, cwd, ctx))
}

fn positionals(args: &[String]) -> Vec<&str> {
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
            if matches!(s, "-W" | "-X" | "-I" | "-r" | "--require" | "--import") {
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
    if ctx.tier == RoleTier::ProducerWriter {
        return check_fixed_interpreter(prog, args, io);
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
                || args.iter().any(|a| matches!(a.as_str(), "--eval" | "eval"))));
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
    let mut pos = positionals(args);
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

/// Markers that prove a Python snippet can write, execute, reach the network,
/// probe the environment or shell-expand into something else. Plain text and
/// JSON reads (`sys.stdin`, `json`, `re`, `str.replace`) stay clear.
const PYTHON_UNSAFE_MARKERS: &[&str] = &[
    "open(",
    ".write(",
    ".writelines(",
    ".write_text(",
    ".write_bytes(",
    ".read_text(",
    ".read_bytes(",
    ".truncate(",
    ".unlink(",
    ".mkdir(",
    ".rmdir(",
    ".rename(",
    ".chmod(",
    ".touch(",
    "os.remove(",
    "os.unlink(",
    "os.rename(",
    "os.replace(",
    "os.mkdir(",
    "os.makedirs(",
    "os.rmdir(",
    "os.chmod(",
    "os.chown(",
    "os.chflags(",
    "os.symlink(",
    "os.link(",
    "os.truncate(",
    "os.write(",
    "os.read(",
    "os.listdir(",
    "os.scandir(",
    "os.walk(",
    "tempfile",
    "mkstemp",
    "mkdtemp",
    "NamedTemporaryFile",
    "shutil",
    "subprocess",
    "os.system",
    "os.popen",
    "popen(",
    "os.exec",
    "os.spawn",
    "os.fork",
    "pty.",
    "pathlib",
    "glob(",
    "ctypes",
    "cffi",
    "socket",
    "urllib",
    "requests.",
    "httpx",
    "aiohttp",
    "http.client",
    "ftplib",
    "smtplib",
    "telnetlib",
    "paramiko",
    "websocket",
    "eval(",
    "exec(",
    "breakpoint(",
    "runpy",
    "pdb",
    "code.interact",
    "FileHandler",
    "__builtins__",
    "__import__",
    "importlib",
    "pickle",
    "dill",
    "marshal",
    "yaml",
    "sqlite3",
    "zipfile",
    "tarfile",
    "putenv(",
    "os.environ",
    "os.getenv",
    "getenv(",
    "$",
    "`",
    "\0",
];

fn readonly_python_snippet(snippet: &str) -> bool {
    !PYTHON_UNSAFE_MARKERS
        .iter()
        .any(|marker| snippet.contains(marker))
}

fn python_dash_c_shape(args: &[String]) -> bool {
    args.first().is_some_and(|arg| {
        arg.starts_with('-') && !arg.starts_with("--") && arg.len() > 1 && arg[1..].contains('c')
    })
}

fn check_fixed_interpreter(prog: &str, args: &[String], io: &SegmentIo<'_>) -> bool {
    if !matches!(prog, "python" | "python3") {
        return false;
    }
    if has_short_flag(args, 'm') {
        return false;
    }
    let snippets = crate::hook_pi_deny_cmds::inline_interp_snippets(args, prog);
    if !snippets.is_empty() {
        return python_dash_c_shape(args)
            && snippets
                .iter()
                .all(|snippet| readonly_python_snippet(snippet));
    }
    let pos = positionals(args);
    if !(pos.is_empty() || pos.first().copied() == Some("-")) {
        return false;
    }
    let mut code: Vec<&str> = io.here_strings.iter().map(String::as_str).collect();
    code.extend(io.heredocs.iter().copied());
    if code.is_empty() {
        return args
            .iter()
            .all(|arg| matches!(arg.as_str(), "-V" | "--version"));
    }
    code.iter().all(|snippet| readonly_python_snippet(snippet))
}
