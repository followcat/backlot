//! Conservative static proof for inline Python: ASCII token scan, a
//! dangerous-name deny set, and a module allowlist with a check for local
//! modules shadowing the standard library. Anything unusual reaches the
//! interactive prompt.

use std::path::Path;

/// Modules whose use in an inline script cannot reach files, processes,
/// sockets, the environment or dynamic execution.
const SAFE_MODULES: &[&str] = &[
    "base64",
    "collections",
    "csv",
    "datetime",
    "decimal",
    "difflib",
    "fractions",
    "hashlib",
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
    "class",
    "Formatter",
    "vformat",
    "attrgetter",
    "methodcaller",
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
    let base = module.split('.').next().unwrap_or("");
    if base.is_empty() || !SAFE_MODULES.contains(&base) {
        return false;
    }
    // A module file in the current directory shadows the standard library for
    // `python -c` and script runs; ask instead of executing it.
    let py = cwd.join(format!("{base}.py"));
    let pyc = cwd.join(format!("{base}.pyc"));
    let dir = cwd.join(base);
    if py.exists() || pyc.exists() || dir.exists() {
        return false;
    }
    let Ok(entries) = cwd.read_dir() else {
        return true;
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
        match fields.collect::<Vec<_>>().as_slice() {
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
    let names = names.trim();
    if names.is_empty() || names.contains('*') {
        return false;
    }
    if module.split('.').next() == Some("sys") && has_word(names, "path") {
        return false;
    }
    true
}

fn uses_sys_path(snippet: &str) -> bool {
    let mut previous = "";
    for word in words(snippet) {
        if previous == "sys" && word == "path" {
            return true;
        }
        previous = word;
    }
    false
}

fn imports_are_safe(snippet: &str, cwd: &Path) -> bool {
    for line in snippet.split(['\n', '\r', ';']) {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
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
    if uses_sys_path(snippet) {
        return false;
    }
    imports_are_safe(snippet, cwd)
}

#[cfg(test)]
mod tests {
    use super::readonly_snippet;
    use std::path::Path;

    #[test]
    fn safe_json_and_text_analysis_is_readonly() {
        let cwd = Path::new("/home/user/checkout");
        for code in [
            "import json,sys; print(json.dumps(json.load(sys.stdin)))",
            "import json as j; print(j.dumps({\"ok\": True}))",
            "from json import loads, dumps; print(dumps(loads('{}')))",
            "import re; print(re.findall('n', 'banana'))",
            "import sys; print(sys.stdin.read())",
            "print(1)",
        ] {
            assert!(readonly_snippet(code, cwd), "{code}");
        }
    }

    #[test]
    fn dynamic_file_exec_env_and_dynamic_escapes_are_refused() {
        let cwd = Path::new("/home/user/checkout");
        for code in [
            "from os import system; system('touch pwn')",
            "open ('pwn', 'w')",
            "from io import open as o; f = o('pwn', 'w')",
            "from os import environ; print(environ)",
            "print('{0.__class__}'.format(()))",
            "import sys; print(sys.modules)",
            "import sys; print(sys.path)",
            "getattr(1, 'real')",
            "import subprocess",
            "import json; print(json.__dict__)",
            "__import__('os')",
        ] {
            assert!(!readonly_snippet(code, cwd), "{code}");
        }
    }

    #[test]
    fn local_modules_shadowing_the_stdlib_are_refused() {
        let dir = crate::test_support::TestDir::new("bl-py-shadow");
        let cwd = dir.join("checkout");
        std::fs::create_dir_all(cwd.join("json")).unwrap();
        std::fs::write(cwd.join("json.py"), "raise SystemExit\n").unwrap();
        assert!(!readonly_snippet("import json; print(1)", &cwd));
        std::fs::remove_file(cwd.join("json.py")).unwrap();
        std::fs::remove_dir(cwd.join("json")).unwrap();
        assert!(readonly_snippet("import json; print(1)", &cwd));
    }
}
