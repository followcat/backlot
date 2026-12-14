//! Conservative static proof for inline Python: ASCII token scan, a
//! dangerous-name deny set, and a module allowlist with a check for local
//! modules shadowing the standard library. Anything unusual reaches the
//! interactive prompt.

use std::path::Path;

/// Modules whose use in an inline script cannot reach files, processes,
/// sockets, the environment or dynamic execution.
const SAFE_MODULES: &[&str] = &[
    "collections",
    "csv",
    "datetime",
    "decimal",
    "difflib",
    "fractions",
    "itertools",
    "json",
    "math",
    "pprint",
    "re",
    "statistics",
    "string",
    "sys",
    "textwrap",
    "unicodedata",
];

/// The only `sys` attributes fixed-role code may name.
const SAFE_SYS_ATTRS: &[&str] = &[
    "argv",
    "exit",
    "stderr",
    "stdin",
    "stdout",
    "version",
    "version_info",
];

/// Names that are dangerous as builtins, module objects, frame internals or
/// dynamic attribute escapes. Non-imported modules cannot be referenced here,
/// but blocking their names keeps a local variable from becoming one.
const FORBIDDEN_WORDS: &[&str] = &[
    "open",
    "exec",
    "eval",
    "compile",
    "getattr",
    "setattr",
    "delattr",
    "globals",
    "locals",
    "vars",
    "dir",
    "format",
    "format_map",
    "breakpoint",
    "breakpointhook",
    "help",
    "input",
    "memoryview",
    "type",
    "object",
    "super",
    "hasattr",
    "main",
    "remote_exec",
    "class",
    "classmethod",
    "staticmethod",
    "property",
    "Formatter",
    "vformat",
    "get_field",
    "attrgetter",
    "methodcaller",
    "FunctionType",
    "CodeType",
    "basicConfig",
    "FileHandler",
    "FileIO",
    "BufferedWriter",
    "BufferedRandom",
    "TextIOWrapper",
    "fdopen",
    "linecache",
    "inspect",
    "traceback",
    "excepthook",
    "unraisablehook",
    "addaudithook",
    "audit",
    "monitoring",
    "reconfigure",
    "detach",
    "fileno",
    "unlink",
    "remove",
    "rmdir",
    "mkdir",
    "makedirs",
    "rename",
    "replace",
    "chmod",
    "chown",
    "symlink",
    "link",
    "truncate",
    "write_text",
    "write_bytes",
    "write",
    "writelines",
    "os",
    "io",
    "logging",
    "codecs",
    "bltns",
    "enum",
    "types",
    "random",
    "copyreg",
    "operator",
    "system",
    "popen",
    "spawn",
    "fork",
    "execve",
    "environ",
    "getenv",
    "putenv",
    "unsetenv",
    "modules",
    "path",
    "meta_path",
    "path_hooks",
    "path_importer_cache",
    "settrace",
    "setprofile",
    "f_globals",
    "f_builtins",
    "f_locals",
    "gi_frame",
    "cr_frame",
    "ag_frame",
    "tb_frame",
    "frame",
    "importlib",
    "builtins",
    "pickle",
    "dill",
    "marshal",
    "shelve",
    "sqlite3",
    "ctypes",
    "cffi",
    "socket",
    "subprocess",
    "shutil",
    "pathlib",
    "tempfile",
    "zipfile",
    "tarfile",
    "urllib",
    "requests",
    "httpx",
    "aiohttp",
    "http",
    "ftplib",
    "smtplib",
    "telnetlib",
    "paramiko",
    "pty",
    "resource",
    "posix",
    "nt",
    "execv",
    "execl",
    "execvp",
    "execvpe",
    "execlp",
    "execlpe",
    "execle",
    "posix_spawn",
    "posix_spawnp",
    "spawnl",
    "spawnv",
    "runpy",
    "gc",
    "pdb",
    "code",
    "codeop",
    "glob",
    "ssl",
    "webbrowser",
    "mmap",
    "signal",
    "fcntl",
    "tty",
    "termios",
    "readline",
    "rlcompleter",
    "antigravity",
    "turtle",
    "tkinter",
];

fn words(snippet: &str) -> impl Iterator<Item = &str> {
    snippet
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
}

fn has_word(snippet: &str, needle: &str) -> bool {
    words(snippet).any(|word| word == needle)
}

fn module_is_safe(module: &str, cwd: &Path) -> bool {
    if module.is_empty() || !SAFE_MODULES.contains(&module) {
        return false;
    }
    // Dotted imports would reach transitive submodules with broader handles;
    // only the exact top-level module is allowed.
    let base = module;
    // A module file in the current directory shadows the standard library for
    // `python -c` and script runs; ask instead of executing it.
    let py = cwd.join(format!("{base}.py"));
    let pyc = cwd.join(format!("{base}.pyc"));
    let dir = cwd.join(base);
    if py.exists() || pyc.exists() || dir.exists() {
        return false;
    }
    let Ok(entries) = cwd.read_dir() else {
        return false;
    };
    !entries.flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        name.starts_with(&format!("{base}."))
            && [".so", ".pyd", ".dylib"]
                .iter()
                .any(|suffix| name.ends_with(suffix))
    })
}

fn import_list_is_safe(rest: &str, cwd: &Path) -> bool {
    let code = rest.split('#').next().unwrap_or(rest);
    for part in code.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return false;
        }
        let mut fields = part.split_whitespace();
        let Some(module) = fields.next() else {
            return false;
        };
        if !module_is_safe(module, cwd) {
            return false;
        }
        let tail = fields.collect::<Vec<_>>();
        if module == "sys" && !tail.is_empty() {
            return false;
        }
        match tail.as_slice() {
            [] | ["as", _] => {}
            _ => return false,
        }
    }
    true
}

fn from_import_is_safe(rest: &str, cwd: &Path) -> bool {
    let Some((module, names)) = rest.split_once(" import ") else {
        return false;
    };
    let module = module.trim();
    if !module_is_safe(module, cwd) {
        return false;
    }
    let names = names.split('#').next().unwrap_or("").trim();
    let names = names
        .strip_prefix('(')
        .and_then(|inner| inner.strip_suffix(')'))
        .unwrap_or(names)
        .trim();
    if names.is_empty() || names.contains('*') {
        return false;
    }
    for clause in names.split(',') {
        let mut fields = clause.split_whitespace();
        let Some(name) = fields.next() else {
            return false;
        };
        let tail = fields.collect::<Vec<_>>();
        match tail.as_slice() {
            [] | ["as", _] => {}
            _ => return false,
        }
        // `fractions`, `statistics` and other safe modules re-export `sys`;
        // importing it from anywhere but `sys` hands back an unrestricted
        // module object.
        if name == "sys" && module != "sys" {
            return false;
        }
        if module == "sys" && !SAFE_SYS_ATTRS.contains(&name) {
            return false;
        }
    }
    true
}

fn split_python_statements(snippet: &str) -> Option<Vec<(bool, String)>> {
    if snippet.contains("\"\"\"") || snippet.contains("'''") {
        return None;
    }
    let normalized = snippet.replace("\r\n", "\n");
    let mut stmts = Vec::new();
    for phys in normalized.split(['\n', '\r']) {
        let indented = phys.starts_with([' ', '\t']);
        let mut quote: Option<char> = None;
        let mut escaped = false;
        let mut cur = String::new();
        for c in phys.chars() {
            if let Some(q) = quote {
                if escaped {
                    escaped = false;
                    cur.push(c);
                } else if c == '\\' {
                    escaped = true;
                    cur.push(c);
                } else if c == q {
                    quote = None;
                    cur.push(c);
                } else {
                    cur.push(c);
                }
            } else {
                match c {
                    '\\' => return None,
                    '#' => break,
                    '\'' | '"' => {
                        quote = Some(c);
                        cur.push(c);
                    }
                    ';' => {
                        let trimmed = cur.trim();
                        if !trimmed.is_empty() {
                            stmts.push((indented, trimmed.to_string()));
                        }
                        cur.clear();
                    }
                    _ => cur.push(c),
                }
            }
        }
        if quote.is_some() || escaped {
            return None;
        }
        let trimmed = cur.trim();
        if !trimmed.is_empty() {
            stmts.push((indented, trimmed.to_string()));
        }
    }
    Some(stmts)
}

fn sys_usage_is_safe(stmts: &[(bool, String)]) -> bool {
    for (indented, line) in stmts {
        if !indented && is_import_line(line) {
            continue;
        }
        for (start, _) in line.match_indices("sys") {
            let before = line[..start].chars().next_back();
            let after = line[start + 3..].chars().next();
            if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
                || after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                continue;
            }
            if line[..start].trim_end().ends_with('.') {
                return false;
            }
            let Some(rest) = line[start + 3..].trim_start().strip_prefix('.') else {
                return false;
            };
            let attr: String = rest
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !SAFE_SYS_ATTRS.contains(&attr.as_str()) {
                return false;
            }
        }
    }
    true
}

/// `import`/`from` only introduce an import statement when a separator
/// follows; `fromx = sys` starts like `from` but binds the bare module.
fn is_import_line(line: &str) -> bool {
    ["import", "from"].iter().any(|keyword| {
        line.strip_prefix(*keyword)
            .is_some_and(|rest| rest.chars().next().is_some_and(char::is_whitespace))
    })
}

fn imports_are_safe(stmts: &[(bool, String)], cwd: &Path) -> bool {
    for (indented, line) in stmts {
        if !indented {
            if let Some(rest) = line.strip_prefix("import")
                && rest.chars().next().is_some_and(char::is_whitespace)
            {
                if !import_list_is_safe(rest, cwd) {
                    return false;
                }
                continue;
            }
            if let Some(rest) = line.strip_prefix("from")
                && rest.chars().next().is_some_and(char::is_whitespace)
            {
                if !from_import_is_safe(rest, cwd) {
                    return false;
                }
                continue;
            }
        }
        if has_word(line, "import") || has_word(line, "from") {
            return false;
        }
    }
    true
}

/// Prove that a Python snippet can only read text/stdin and produce output.
/// Non-ASCII source, dunder access, dynamic attribute escapes, unsafe names,
/// unsafe imports and local module shadowing all fail closed.
pub(super) fn readonly_snippet(snippet: &str, cwd: &Path) -> bool {
    if snippet.contains('\0')
        || !snippet.is_ascii()
        || snippet.contains("__")
        || snippet.contains('$')
        || snippet.contains('`')
        || snippet.contains('@')
        || [
            "f\"", "f'", "F\"", "F'", "rf\"", "rf'", "fr\"", "fr'", "RF\"", "RF'", "FR\"", "FR'",
            "rF\"", "rF'", "Rf\"", "Rf'", "fR\"", "fR'",
        ]
        .iter()
        .any(|prefix| snippet.contains(prefix))
    {
        return false;
    }
    if snippet
        .chars()
        .any(|c| c.is_ascii_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return false;
    }
    for word in words(snippet) {
        if word.starts_with('_') || FORBIDDEN_WORDS.contains(&word) {
            return false;
        }
    }
    let Some(stmts) = split_python_statements(snippet) else {
        return false;
    };
    if !sys_usage_is_safe(&stmts) {
        return false;
    }
    imports_are_safe(&stmts, cwd)
}

#[cfg(test)]
#[path = "hook_pi_allow_python_tests.rs"]
mod tests;
