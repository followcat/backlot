//! Opt-in worktree auto-allow for narrow plain test, lint, typecheck and format checks.

use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CargoCmd {
    Test,
    Clippy,
    Check,
    Fmt,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Pytest,
    Ruff(bool),
    Mypy,
    Pyright,
    Cargo(CargoCmd),
    Tsc,
    Eslint,
    Vitest,
    Go(bool),
}

#[derive(Clone, Copy)]
struct Ctx<'a>(&'a Path, &'a Path, bool);

/// Per-tool strict flag allowlists. Anything not explicitly listed here is
/// rejected fail-closed so code-execution, plugin-loading, config-override,
/// and file-writing flags cannot slip through.
struct FlagSpec {
    short_bools: &'static str,
    short_vals: &'static str,
    short_projs: &'static str,
    long_bools: &'static [&'static str],
    long_vals: &'static [&'static str],
    long_projs: &'static [&'static str],
}

const PYTEST_SPEC: FlagSpec = FlagSpec {
    short_bools: "vqxsl",
    short_vals: "kmr",
    short_projs: "",
    long_bools: &[
        "--verbose",
        "--quiet",
        "--exitfirst",
        "--failed-first",
        "--ff",
        "--last-failed",
        "--lf",
        "--new-first",
        "--nf",
        "--showlocals",
        "--no-header",
        "--no-summary",
        "--collect-only",
        "--co",
        "--strict-markers",
        "--strict-config",
        "--disable-warnings",
        "--full-trace",
        "--stepwise",
        "--sw",
    ],
    long_vals: &[
        "--maxfail",
        "--tb",
        "--durations",
        "--durations-min",
        "--color",
        "--capture",
        "--show-capture",
        "--ignore",
        "--ignore-glob",
        "--deselect",
        "--timeout",
    ],
    long_projs: &[],
};

const RUFF_CHECK_SPEC: FlagSpec = FlagSpec {
    short_bools: "qvs",
    short_vals: "",
    short_projs: "",
    long_bools: &[
        "--quiet",
        "--verbose",
        "--silent",
        "--no-fix",
        "--diff",
        "--statistics",
        "--exit-zero",
        "--exit-non-zero-on-fix",
        "--no-cache",
        "--isolated",
        "--show-fixes",
        "--preview",
        "--no-respect-gitignore",
        "--force-exclude",
        "--no-force-exclude",
        "--fix",
        "--fix-only",
        "--unsafe-fixes",
        "--add-noqa",
    ],
    long_vals: &[
        "--select",
        "--ignore",
        "--extend-select",
        "--extend-ignore",
        "--output-format",
        "--target-version",
        "--line-length",
        "--exclude",
        "--extend-exclude",
    ],
    long_projs: &[],
};

const RUFF_FMT_SPEC: FlagSpec = FlagSpec {
    short_bools: "qvs",
    short_vals: "",
    short_projs: "",
    long_bools: &[
        "--check",
        "--diff",
        "--quiet",
        "--verbose",
        "--silent",
        "--no-cache",
        "--isolated",
        "--preview",
        "--force-exclude",
        "--no-force-exclude",
        "--no-respect-gitignore",
    ],
    long_vals: &[
        "--target-version",
        "--line-length",
        "--exclude",
        "--extend-exclude",
        "--range",
    ],
    long_projs: &[],
};

const MYPY_SPEC: FlagSpec = FlagSpec {
    short_bools: "v",
    short_vals: "m",
    short_projs: "p",
    long_bools: &[
        "--strict",
        "--strict-equality",
        "--verbose",
        "--show-error-codes",
        "--no-error-summary",
        "--error-summary",
        "--pretty",
        "--no-pretty",
        "--show-column-numbers",
        "--show-error-context",
        "--hide-error-context",
        "--no-color-output",
        "--color-output",
        "--ignore-missing-imports",
        "--follow-imports-for-stubs",
        "--disallow-untyped-defs",
        "--check-untyped-defs",
        "--warn-unused-ignores",
        "--warn-redundant-casts",
        "--warn-return-any",
        "--warn-unreachable",
        "--no-incremental",
        "--no-namespace-packages",
        "--namespace-packages",
        "--explicit-package-bases",
        "--no-site-packages",
        "--show-traceback",
    ],
    long_vals: &[
        "--module",
        "--python-version",
        "--platform",
        "--follow-imports",
        "--exclude",
        "--enable-error-code",
        "--disable-error-code",
    ],
    long_projs: &["--package"],
};

const PYRIGHT_SPEC: FlagSpec = FlagSpec {
    short_bools: "",
    short_vals: "",
    short_projs: "p",
    long_bools: &[
        "--verbose",
        "--stats",
        "--warnings",
        "--outputjson",
        "--skipunannotated",
    ],
    long_vals: &["--pythonversion", "--pythonplatform", "--level"],
    long_projs: &["--project"],
};

const CARGO_SPEC: FlagSpec = FlagSpec {
    short_bools: "qvr",
    short_vals: "jF",
    short_projs: "p",
    long_bools: &[
        "--workspace",
        "--all",
        "--lib",
        "--bins",
        "--examples",
        "--tests",
        "--benches",
        "--all-targets",
        "--doc",
        "--all-features",
        "--no-default-features",
        "--release",
        "--locked",
        "--frozen",
        "--offline",
        "--quiet",
        "--verbose",
        "--no-run",
        "--no-fail-fast",
        "--future-incompat-report",
        "--keep-going",
        "--ignore-rust-version",
        "--fix",
        "--allow-dirty",
        "--allow-staged",
        "--fix-allow-dirty",
        "--fix-allow-staged",
    ],
    long_vals: &[
        "--exclude",
        "--bin",
        "--example",
        "--test",
        "--bench",
        "--features",
        "--jobs",
        "--profile",
        "--target",
        "--color",
        "--message-format",
    ],
    long_projs: &["--package"],
};

const CARGO_FMT_SPEC: FlagSpec = FlagSpec {
    short_bools: "qv",
    short_vals: "",
    short_projs: "p",
    long_bools: &["--all", "--check", "--quiet", "--verbose"],
    long_vals: &["--message-format", "--color"],
    long_projs: &["--package"],
};

const ESLINT_SPEC: FlagSpec = FlagSpec {
    short_bools: "q",
    short_vals: "",
    short_projs: "",
    long_bools: &[
        "--quiet",
        "--no-error-on-unmatched-pattern",
        "--no-inline-config",
        "--no-ignore",
        "--no-warn-ignored",
        "--color",
        "--no-color",
        "--fix",
        "--fix-dry-run",
    ],
    long_vals: &["--ext", "--max-warnings", "--fix-type"],
    long_projs: &[],
};

const VITEST_SPEC: FlagSpec = FlagSpec {
    short_bools: "",
    short_vals: "t",
    short_projs: "",
    long_bools: &[
        "--silent",
        "--no-color",
        "--passWithNoTests",
        "--pass-with-no-tests",
        "--no-file-parallelism",
        "--hideSkippedTests",
        "--hide-skipped-tests",
        "--allowOnly",
        "--allow-only",
        "--changed",
        "--globals",
    ],
    long_vals: &[
        "--testNamePattern",
        "--test-name-pattern",
        "--reporter",
        "--bail",
        "--maxConcurrency",
        "--max-concurrency",
        "--testTimeout",
        "--test-timeout",
        "--hookTimeout",
        "--hook-timeout",
        "--pool",
        "--shard",
        "--retry",
    ],
    long_projs: &["--project"],
};

const VITEST_BUILTIN_REPORTERS: &[&str] = &[
    "default",
    "verbose",
    "dot",
    "basic",
    "tap",
    "tap-flat",
    "json",
    "hanging-process",
];

const GO_TEST_BOOLS: &[&str] = &[
    "-v",
    "-race",
    "-short",
    "-cover",
    "-json",
    "-failfast",
    "-fullpath",
    "-benchmem",
    "-a",
    "-n",
    "-x",
];
const GO_TEST_VALS: &[&str] = &[
    "-count",
    "-run",
    "-skip",
    "-bench",
    "-benchtime",
    "-timeout",
    "-parallel",
    "-p",
    "-tags",
    "-mod",
    "-covermode",
    "-coverpkg",
    "-shuffle",
    "-list",
    "-cpu",
    "-fuzztime",
    "-vet",
];
const GO_VET_BOOLS: &[&str] = &["-v", "-n", "-x", "-json"];
const GO_VET_VALS: &[&str] = &["-tags", "-mod", "-p"];

pub(crate) fn is_allowed(command: &str, cwd: &Path, work_area: &Path, ro: bool) -> bool {
    let (Ok(c), Ok(w)) = (std::fs::canonicalize(cwd), std::fs::canonicalize(work_area)) else {
        return false;
    };
    if !c.starts_with(&w) || bad_shell(command) {
        return false;
    }
    let Ok(p) = crate::guard_shell_lex::split_shell_segments_checked(command) else {
        return false;
    };
    if p.backgrounded
        || !p.nested.is_empty()
        || !p.heredocs.is_empty()
        || p.segments.is_empty()
        || p.has_group
        || !p
            .seps
            .iter()
            .all(|s| *s == crate::guard_shell_lex::SegSep::Pipe)
    {
        return false;
    }
    let first = &p.segments[0];
    let mut argv_owned: Vec<String> = Vec::with_capacity(first.len());
    for (idx, tok) in first.iter().enumerate() {
        if tok == "2>&1" && idx + 1 == first.len() && idx > 0 {
            continue;
        }
        argv_owned.push(tok.clone());
    }
    let argv = argv_owned.as_slice();
    if argv.is_empty() {
        return false;
    }
    for pipe_seg in &p.segments[1..] {
        let Some(filter) = pipe_seg.first().map(String::as_str) else {
            return false;
        };
        if !matches!(
            filter,
            "grep" | "rg" | "head" | "tail" | "wc" | "sort" | "uniq" | "cut" | "tr"
        ) || crate::readonly_cmd::check_segment(pipe_seg, &c, std::slice::from_ref(&w), None)
            .is_err()
        {
            return false;
        }
    }
    if argv.iter().any(|t| {
        t.chars()
            .any(|c| matches!(c, '<' | '>' | '$' | '`') || c.is_control())
    }) {
        return false;
    }
    let head = argv[0].as_str();
    if crate::permit_rules::assignment(head) || head.contains(['=', '/', '\\']) {
        return false;
    }
    let ctx = Ctx(&c, &w, ro);
    match head {
        "uv" => argv.get(1).is_some_and(|s| s == "run") && check_uv(&argv[2..], ctx),
        "npx" if argv.get(1).is_some_and(|s| s == "--no") => {
            let skip = 2 + usize::from(argv.get(2).is_some_and(|s| s == "--"));
            split_tool(&argv[skip..]).is_some_and(|(t, a)| {
                matches!(t, Tool::Tsc | Tool::Eslint | Tool::Vitest) && check_args(t, a, ctx)
            })
        }
        "npx" => false,
        _ => split_tool(argv).is_some_and(|(t, a)| check_args(t, a, ctx)),
    }
}

fn bad_shell(cmd: &str) -> bool {
    let bytes = cmd.as_bytes();
    let (mut sq, mut dq, mut esc, mut i) = (false, false, false, 0usize);
    while i < bytes.len() {
        let Some(ch) = cmd[i..].chars().next() else {
            break;
        };
        let step = ch.len_utf8();
        if matches!(ch, '\n' | '\r' | '\0') || (ch.is_control() && ch != '\t') {
            return true;
        }
        if esc {
            esc = false;
        } else if sq {
            sq = ch != '\'';
        } else if dq {
            if matches!(ch, '$' | '`') {
                return true;
            }
            (esc, dq) = (ch == '\\', ch != '"');
        } else if ch == '2'
            && cmd[i..].starts_with("2>&1")
            && (i == 0 || bytes[i - 1].is_ascii_whitespace())
            && bytes
                .get(i + 4)
                .is_none_or(|b| b.is_ascii_whitespace() || *b == b'|')
        {
            i += 4;
            continue;
        } else if (ch == '|' && bytes.get(i + 1) == Some(&b'|')) || ";&()<>$`{}".contains(ch) {
            return true;
        } else {
            (esc, sq, dq) = (ch == '\\', ch == '\'', ch == '"');
        }
        i += step;
    }
    false
}

fn split_tool(tokens: &[String]) -> Option<(Tool, &[String])> {
    let head = tokens.first()?.as_str();
    if head.starts_with('-') || head.contains(['/', '\\', '=']) {
        return None;
    }
    let sub = tokens.get(1).map(String::as_str);
    match head {
        "pytest" => Some((Tool::Pytest, &tokens[1..])),
        "mypy" => Some((Tool::Mypy, &tokens[1..])),
        "pyright" => Some((Tool::Pyright, &tokens[1..])),
        "tsc" => Some((Tool::Tsc, &tokens[1..])),
        "eslint" => Some((Tool::Eslint, &tokens[1..])),
        "ruff" if sub == Some("check") => Some((Tool::Ruff(false), &tokens[2..])),
        "ruff" if sub == Some("format") => Some((Tool::Ruff(true), &tokens[2..])),
        "vitest" if sub == Some("run") => Some((Tool::Vitest, &tokens[2..])),
        "cargo" if sub == Some("fmt") => Some((Tool::Cargo(CargoCmd::Fmt), &tokens[2..])),
        "cargo" if sub == Some("test") => Some((Tool::Cargo(CargoCmd::Test), &tokens[2..])),
        "cargo" if sub == Some("clippy") => Some((Tool::Cargo(CargoCmd::Clippy), &tokens[2..])),
        "cargo" if sub == Some("check") => Some((Tool::Cargo(CargoCmd::Check), &tokens[2..])),
        "go" if sub == Some("test") => Some((Tool::Go(false), &tokens[2..])),
        "go" if sub == Some("vet") => Some((Tool::Go(true), &tokens[2..])),
        "python" | "python3" if sub == Some("-m") => match tokens.get(2).map(String::as_str) {
            Some("pytest") => Some((Tool::Pytest, &tokens[3..])),
            Some("mypy") => Some((Tool::Mypy, &tokens[3..])),
            _ => None,
        },
        _ => None,
    }
}

fn check_uv(rest: &[String], ctx: Ctx<'_>) -> bool {
    let (mut i, mut offline) = (0, false);
    let mut sub_cwd = ctx.0.to_path_buf();
    let ok_val = |v: &str, c: Ctx<'_>| v != "--" && !v.starts_with('-') && valid_path(v, false, c);
    let set_dir = |v: &str, cur: &mut std::path::PathBuf| -> bool {
        let c = Ctx(cur, ctx.1, ctx.2);
        if v == "--" || v.starts_with('-') || !valid_path(v, true, c) {
            return false;
        }
        let Ok(resolved) = crate::readonly_path::resolve_path(&cur.join(v)) else {
            return false;
        };
        if !resolved.starts_with(ctx.1) {
            return false;
        }
        *cur = resolved;
        true
    };
    while let Some(arg) = rest.get(i).map(String::as_str) {
        if arg == "--" || !arg.starts_with('-') {
            i += usize::from(arg == "--");
            break;
        }
        match arg {
            "--offline" | "--no-sync" => {
                offline = true;
                i += 1;
            }
            "--frozen" | "--locked" | "-q" | "--quiet" | "--no-dev" | "--all-extras" => i += 1,
            "--directory" if rest.get(i + 1).is_some_and(|v| set_dir(v, &mut sub_cwd)) => i += 2,
            _ if arg
                .strip_prefix("--directory=")
                .is_some_and(|v| set_dir(v, &mut sub_cwd)) =>
            {
                i += 1;
            }
            "--extra" | "--group"
                if rest
                    .get(i + 1)
                    .is_some_and(|v| ok_val(v, Ctx(&sub_cwd, ctx.1, ctx.2))) =>
            {
                i += 2;
            }
            _ if arg.split_once('=').is_some_and(|(k, v)| {
                matches!(k, "--extra" | "--group") && ok_val(v, Ctx(&sub_cwd, ctx.1, ctx.2))
            }) =>
            {
                i += 1;
            }
            _ => return false,
        }
    }
    let eff_ctx = Ctx(&sub_cwd, ctx.1, ctx.2);
    offline
        && rest
            .get(i)
            .is_some_and(|h| matches!(h.as_str(), "pytest" | "ruff" | "mypy"))
        && split_tool(&rest[i..]).is_some_and(|(t, a)| check_args(t, a, eff_ctx))
}

fn check_args(tool: Tool, args: &[String], ctx: Ctx<'_>) -> bool {
    match tool {
        Tool::Tsc => check_tsc_args(args, ctx),
        Tool::Go(is_vet) => check_go_args(is_vet, args, ctx),
        _ => check_spec_args(tool, args, ctx),
    }
}

fn check_tsc_args(args: &[String], ctx: Ctx<'_>) -> bool {
    let mut i = 0usize;
    let mut saw_no_emit = false;
    let mut after_dd = false;
    while let Some(tok) = args.get(i).map(String::as_str) {
        if !after_dd && tok == "--" {
            after_dd = true;
            i += 1;
            continue;
        }
        if after_dd || !tok.starts_with('-') {
            if !valid_path(tok, false, ctx) {
                return false;
            }
            i += 1;
            continue;
        }
        if !valid_path(tok, false, ctx) {
            return false;
        }
        let (head, eq_val) = match tok.split_once('=') {
            Some((h, v)) => (h, Some(v)),
            None => (tok, None),
        };
        if head.contains(['/', '\\', '~']) {
            return false;
        }
        if head == "-p" {
            let Some(val) = eq_val.or_else(|| args.get(i + 1).map(String::as_str)) else {
                return false;
            };
            if !proj_ok(Tool::Tsc, val, ctx) {
                return false;
            }
            i += if eq_val.is_some() { 1 } else { 2 };
            continue;
        }
        if !head.starts_with("--") {
            // Only `-p` is allowed as a short flag on tsc (`-b`, `-I`, etc. stay refused).
            return false;
        }
        let lower = head.to_ascii_lowercase();
        match lower.as_str() {
            "--noemit" => {
                if let Some(v) = eq_val {
                    if !v.eq_ignore_ascii_case("true") {
                        return false;
                    }
                    saw_no_emit = true;
                    i += 1;
                } else if let Some(next) = args.get(i + 1).map(String::as_str)
                    && (next.eq_ignore_ascii_case("false") || next.eq_ignore_ascii_case("true"))
                {
                    if next.eq_ignore_ascii_case("false") {
                        return false;
                    }
                    saw_no_emit = true;
                    i += 2;
                } else {
                    saw_no_emit = true;
                    i += 1;
                }
            }
            "--project" => {
                let Some(val) = eq_val.or_else(|| args.get(i + 1).map(String::as_str)) else {
                    return false;
                };
                if !proj_ok(Tool::Tsc, val, ctx) {
                    return false;
                }
                i += if eq_val.is_some() { 1 } else { 2 };
            }
            "--pretty" | "--strict" | "--skiplibcheck" | "--skipdefaultlibcheck" => {
                if let Some(v) = eq_val
                    && !(v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("false"))
                {
                    return false;
                }
                i += 1;
            }
            "--jsx" | "--lib" | "--module" | "--moduleresolution" | "--target" | "--types" => {
                let Some(val) = eq_val.or_else(|| args.get(i + 1).map(String::as_str)) else {
                    return false;
                };
                if !plain_val_ok(val, ctx) {
                    return false;
                }
                i += if eq_val.is_some() { 1 } else { 2 };
            }
            _ => return false,
        }
    }
    saw_no_emit
}

fn check_go_args(is_vet: bool, args: &[String], ctx: Ctx<'_>) -> bool {
    let bools = if is_vet { GO_VET_BOOLS } else { GO_TEST_BOOLS };
    let vals = if is_vet { GO_VET_VALS } else { GO_TEST_VALS };
    let mut i = 0usize;
    let mut after_dd = false;
    while let Some(tok) = args.get(i).map(String::as_str) {
        if !after_dd && tok == "--" {
            after_dd = true;
            i += 1;
            continue;
        }
        if after_dd || !tok.starts_with('-') {
            let cand = tok.strip_suffix("/...").unwrap_or(tok);
            if !valid_path(cand, false, ctx) {
                return false;
            }
            i += 1;
            continue;
        }
        if !valid_path(tok, false, ctx) {
            return false;
        }
        let (head, eq_val) = match tok.split_once('=') {
            Some((h, v)) => (h, Some(v)),
            None => (tok, None),
        };
        if head.contains(['/', '\\', '~']) {
            return false;
        }
        // Go accepts `-flag` and `--flag` interchangeably.
        let norm = if head.starts_with("--") {
            &head[1..]
        } else {
            head
        };
        if bools.contains(&norm) {
            if let Some(v) = eq_val
                && !matches!(v, "true" | "false")
            {
                return false;
            }
            i += 1;
            continue;
        }
        if vals.contains(&norm) {
            let Some(val) = eq_val.or_else(|| args.get(i + 1).map(String::as_str)) else {
                return false;
            };
            if norm == "-mod" && !matches!(val, "readonly" | "vendor" | "mod") {
                return false;
            }
            if norm == "-vet" && val != "off" {
                return false;
            }
            if !plain_val_ok(val, ctx) {
                return false;
            }
            i += if eq_val.is_some() { 1 } else { 2 };
            continue;
        }
        return false;
    }
    true
}

fn spec_for(tool: Tool) -> &'static FlagSpec {
    match tool {
        Tool::Pytest => &PYTEST_SPEC,
        Tool::Ruff(false) => &RUFF_CHECK_SPEC,
        Tool::Ruff(true) => &RUFF_FMT_SPEC,
        Tool::Mypy => &MYPY_SPEC,
        Tool::Pyright => &PYRIGHT_SPEC,
        Tool::Cargo(CargoCmd::Fmt) => &CARGO_FMT_SPEC,
        Tool::Cargo(_) => &CARGO_SPEC,
        Tool::Eslint => &ESLINT_SPEC,
        Tool::Vitest => &VITEST_SPEC,
        Tool::Tsc | Tool::Go(_) => unreachable!(),
    }
}

fn check_spec_args(tool: Tool, args: &[String], ctx: Ctx<'_>) -> bool {
    let spec = spec_for(tool);
    let mut i = 0usize;
    let mut saw_check = false;
    let mut dd = 0usize;
    while let Some(tok) = args.get(i).map(String::as_str) {
        if tok == "--" {
            dd += 1;
            if dd > 1 {
                return false;
            }
            i += 1;
            continue;
        }
        if dd > 0 {
            if !check_post_dd(tool, args, &mut i, &mut saw_check, ctx) {
                return false;
            }
            continue;
        }
        if !tok.starts_with('-') {
            let cand = match tool {
                Tool::Pytest => tok.split_once("::").map_or(tok, |(p, _)| p),
                _ => tok,
            };
            if !valid_path(cand, false, ctx) {
                return false;
            }
            i += 1;
            continue;
        }
        if !valid_path(tok, false, ctx) {
            return false;
        }
        if tok.starts_with("--") {
            let (head, eq_val) = match tok.split_once('=') {
                Some((h, v)) => (h, Some(v)),
                None => (tok, None),
            };
            if head.contains(['/', '\\', '~']) || (ctx.2 && ro_bad(tool, head)) {
                return false;
            }
            if head == "--check" {
                saw_check = true;
            }
            if spec.long_bools.contains(&head) {
                if let Some(v) = eq_val
                    && !(v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("false"))
                {
                    return false;
                }
                i += 1;
                continue;
            }
            if spec.long_projs.contains(&head) {
                let Some(val) = eq_val.or_else(|| args.get(i + 1).map(String::as_str)) else {
                    return false;
                };
                if !proj_ok(tool, val, ctx) {
                    return false;
                }
                i += if eq_val.is_some() { 1 } else { 2 };
                continue;
            }
            if spec.long_vals.contains(&head) {
                let Some(val) = eq_val.or_else(|| args.get(i + 1).map(String::as_str)) else {
                    return false;
                };
                if !tool_val_ok(tool, head, val, ctx) {
                    return false;
                }
                i += if eq_val.is_some() { 1 } else { 2 };
                continue;
            }
            return false;
        }
        // Short option or cluster: inspect every character strictly, and reject
        // any embedded outside/escape path slice (e.g. `-rf/outside`, `-rescape_link`).
        if tok.len() < 2
            || !(1..tok.len())
                .all(|k| !tok.is_char_boundary(k) || valid_path(&tok[k..], false, ctx))
        {
            return false;
        }
        let rest = &tok[1..];
        let mut took_next = false;
        for (off, ch) in rest.char_indices() {
            if spec.short_bools.contains(ch) {
                continue;
            }
            if spec.short_projs.contains(ch) {
                let attached = &rest[off + ch.len_utf8()..];
                let val = if let Some(v) = attached.strip_prefix('=') {
                    v
                } else if !attached.is_empty() {
                    attached
                } else {
                    let Some(next) = args.get(i + 1).map(String::as_str) else {
                        return false;
                    };
                    took_next = true;
                    next
                };
                if !proj_ok(tool, val, ctx) {
                    return false;
                }
                break;
            }
            if spec.short_vals.contains(ch) {
                let attached = &rest[off + ch.len_utf8()..];
                let val = if let Some(v) = attached.strip_prefix('=') {
                    v
                } else if !attached.is_empty() {
                    attached
                } else {
                    let Some(next) = args.get(i + 1).map(String::as_str) else {
                        return false;
                    };
                    took_next = true;
                    next
                };
                let flag_name = format!("-{ch}");
                if !tool_val_ok(tool, &flag_name, val, ctx) {
                    return false;
                }
                break;
            }
            return false;
        }
        i += if took_next { 2 } else { 1 };
    }
    !ctx.2 || !matches!(tool, Tool::Ruff(true) | Tool::Cargo(CargoCmd::Fmt)) || saw_check
}

fn check_post_dd(
    tool: Tool,
    args: &[String],
    i: &mut usize,
    saw_check: &mut bool,
    ctx: Ctx<'_>,
) -> bool {
    let tok = args[*i].as_str();
    match tool {
        Tool::Cargo(CargoCmd::Fmt) => {
            if tok == "--check" {
                *saw_check = true;
                *i += 1;
                return true;
            }
            if matches!(
                tok,
                "-l" | "--files-with-diff" | "-v" | "--verbose" | "-q" | "--quiet"
            ) {
                *i += 1;
                return true;
            }
            if tok == "--color" {
                if args
                    .get(*i + 1)
                    .is_some_and(|v| matches!(v.as_str(), "auto" | "always" | "never"))
                {
                    *i += 2;
                    return true;
                }
                return false;
            }
            if let Some(v) = tok.strip_prefix("--color=") {
                if matches!(v, "auto" | "always" | "never") {
                    *i += 1;
                    return true;
                }
                return false;
            }
            false
        }
        Tool::Cargo(CargoCmd::Clippy) => {
            if matches!(
                tok,
                "-D" | "-W"
                    | "-A"
                    | "-F"
                    | "--deny"
                    | "--warn"
                    | "--allow"
                    | "--forbid"
                    | "--cap-lints"
            ) {
                if args.get(*i + 1).is_some_and(|v| is_lint_name(v)) {
                    *i += 2;
                    return true;
                }
                return false;
            }
            if let Some((k, v)) = tok.split_once('=')
                && matches!(
                    k,
                    "--deny" | "--warn" | "--allow" | "--forbid" | "--cap-lints"
                )
                && is_lint_name(v)
            {
                *i += 1;
                return true;
            }
            false
        }
        Tool::Cargo(CargoCmd::Test) => {
            if !tok.starts_with('-') {
                if !valid_path(tok, false, ctx) {
                    return false;
                }
                *i += 1;
                return true;
            }
            if matches!(
                tok,
                "--nocapture"
                    | "--exact"
                    | "--ignored"
                    | "--include-ignored"
                    | "--list"
                    | "--quiet"
                    | "-q"
                    | "--show-output"
            ) {
                *i += 1;
                return true;
            }
            if matches!(tok, "--test-threads" | "--skip" | "--color" | "--format") {
                if args.get(*i + 1).is_some_and(|v| plain_val_ok(v, ctx)) {
                    *i += 2;
                    return true;
                }
                return false;
            }
            if let Some((k, v)) = tok.split_once('=')
                && matches!(k, "--test-threads" | "--skip" | "--color" | "--format")
                && plain_val_ok(v, ctx)
            {
                *i += 1;
                return true;
            }
            false
        }
        Tool::Cargo(CargoCmd::Check) => false,
        _ => {
            if tok.starts_with('-') {
                return false;
            }
            let cand = match tool {
                Tool::Pytest => tok.split_once("::").map_or(tok, |(p, _)| p),
                _ => tok,
            };
            if !valid_path(cand, false, ctx) {
                return false;
            }
            *i += 1;
            true
        }
    }
}

fn is_lint_name(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':'))
}

fn ro_bad(tool: Tool, h: &str) -> bool {
    matches!(
        (tool, h),
        (Tool::Ruff(_), "--fix" | "--unsafe-fixes")
            | (Tool::Ruff(false), "--fix-only" | "--add-noqa")
            | (
                Tool::Cargo(_),
                "--fix"
                    | "--allow-dirty"
                    | "--allow-staged"
                    | "--fix-allow-dirty"
                    | "--fix-allow-staged"
            )
            | (Tool::Eslint, "--fix" | "--fix-dry-run" | "--fix-type")
    )
}

fn tool_val_ok(tool: Tool, flag: &str, val: &str, ctx: Ctx<'_>) -> bool {
    if tool == Tool::Vitest && flag == "--reporter" {
        return VITEST_BUILTIN_REPORTERS.contains(&val);
    }
    if tool == Tool::Pytest && flag == "-r" {
        return !val.is_empty() && val.bytes().all(|b| b.is_ascii_alphabetic());
    }
    plain_val_ok(val, ctx)
}

fn plain_val_ok(v: &str, ctx: Ctx<'_>) -> bool {
    !v.is_empty()
        && v != "--"
        && !v.starts_with('-')
        && valid_path(v, false, ctx)
        && v.split_once('=')
            .is_none_or(|(l, r)| plain_val_ok(l, ctx) && plain_val_ok(r, ctx))
}

fn proj_ok(tool: Tool, val: &str, ctx: Ctx<'_>) -> bool {
    let force = matches!(tool, Tool::Tsc | Tool::Pyright) || val.starts_with('.');
    !val.is_empty() && val != "--" && !val.starts_with('-') && valid_path(val, force, ctx)
}

fn valid_path(raw: &str, force: bool, ctx: Ctx<'_>) -> bool {
    if raw.is_empty() || raw.starts_with('~') {
        return false;
    }
    let path_like = force
        || raw.contains(['/', '\\'])
        || matches!(raw, "." | "..")
        || ctx.0.join(raw).symlink_metadata().is_ok();
    !path_like
        || crate::readonly_path::resolve_path(&ctx.0.join(raw)).is_ok_and(|p| p.starts_with(ctx.1))
}
