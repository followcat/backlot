//! Opt-in worktree auto-allow for narrow plain test, lint, typecheck and format checks.

use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Pytest,
    Ruff(bool),
    Mypy,
    Pyright,
    Cargo(bool),
    Tsc,
    Eslint,
    Vitest,
    Go,
}

#[derive(Clone, Copy)]
struct Ctx<'a>(&'a Path, &'a Path, bool);

#[rustfmt::skip]
const FORBIDDEN_FLAGS: &[&str] = &[
    "--command", "--exec", "-exec", "-toolexec", "--toolexec", "--confcutdir", "--override-ini",
    "--config", "--config-file", "--pyproject", "--plugin", "--plugins", "--rulesdir",
    "--resolve-plugins-relative-to", "--manifest-path", "--target-dir", "--rootdir", "--ini",
    "--output", "--out", "--out-dir", "--outFile", "--outDir", "--tsBuildInfoFile",
    "--custom-typeshed-dir", "--python-executable", "--setup-file", "--eval", "-modfile", "-overlay",
];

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
        "cargo" if sub == Some("fmt") => Some((Tool::Cargo(true), &tokens[2..])),
        "cargo" if matches!(sub, Some("test" | "clippy" | "check")) => {
            Some((Tool::Cargo(false), &tokens[2..]))
        }
        "go" if matches!(sub, Some("test" | "vet")) => Some((Tool::Go, &tokens[2..])),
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
    let (mut i, mut saw_no_emit, mut saw_check, mut dd) = (0, false, false, 0usize);
    while let Some(tok) = args.get(i).map(String::as_str) {
        if tok == "--" {
            dd += 1;
            i += 1;
            continue;
        }
        let is_f = |s: &str| s.eq_ignore_ascii_case("false");
        if dd == 0
            && (tok.strip_prefix("--noEmit=").is_some_and(is_f)
                || (tok == "--noEmit" && args.get(i + 1).is_some_and(|v| is_f(v))))
        {
            return false;
        }
        saw_no_emit |= dd == 0 && tok == "--noEmit";
        saw_check |= tok == "--check" && (dd == 0 || (tool == Tool::Cargo(true) && dd == 1));
        if !tok.starts_with('-') {
            let cand = match tool {
                Tool::Pytest => tok.split_once("::").map_or(tok, |(p, _)| p),
                Tool::Go => tok.strip_suffix("/...").unwrap_or(tok),
                _ => tok,
            };
            if !valid_path(cand, false, ctx) {
                return false;
            }
            i += 1;
        } else if matches!(tok, "-p" | "--project") {
            if !args.get(i + 1).is_some_and(|v| proj_ok(tool, v, ctx)) {
                return false;
            }
            i += 2;
        } else if !flag_ok(tool, tok, ctx) {
            return false;
        } else {
            i += 1;
        }
    }
    (tool != Tool::Tsc || saw_no_emit)
        && (!ctx.2 || !matches!(tool, Tool::Ruff(true) | Tool::Cargo(true)) || saw_check)
}

fn ro_bad(tool: Tool, h: &str) -> bool {
    matches!(
        (tool, h),
        (Tool::Ruff(_), "--fix" | "--unsafe-fixes")
            | (Tool::Ruff(false), "--fix-only" | "--add-noqa")
            | (
                Tool::Cargo(false),
                "--fix" | "--fix-allow-dirty" | "--fix-allow-staged"
            )
            | (Tool::Eslint, "--fix" | "--fix-dry-run" | "--fix-type")
    )
}

fn flag_ok(tool: Tool, tok: &str, ctx: Ctx<'_>) -> bool {
    let head = tok.split_once('=').map_or(tok, |(h, _)| h);
    let go_h = &head[usize::from(tool == Tool::Go && head.starts_with("--"))..];
    let short_bad = |p| !tok.starts_with("--") && tok.starts_with(p);
    let sym =
        |s: &str| (1..s.len()).all(|i| !s.is_char_boundary(i) || valid_path(&s[i..], false, ctx));
    if !valid_path(tok, false, ctx)
        || !valid_path(head, false, ctx)
        || head.contains(['/', '\\', '~'])
        || FORBIDDEN_FLAGS.contains(&head)
        || FORBIDDEN_FLAGS.contains(&go_h)
        || (tool == Tool::Tsc && (matches!(head, "--build" | "-b") || short_bad("-b")))
        || (tool == Tool::Go && (matches!(go_h, "-c" | "-e" | "-Z") || go_h.starts_with("-o")))
        || (tool != Tool::Go && ["-c", "-o", "-e", "-Z"].iter().any(|p| short_bad(p)))
        || (ctx.2 && ro_bad(tool, head))
        || (!tok.starts_with("--") && (!sym(head) || !sym(tok)))
    {
        return false;
    }
    if let Some((_, v)) = tok.split_once('=') {
        return matches!(head, "-p" | "--project") && proj_ok(tool, v, ctx)
            || !matches!(head, "-p" | "--project") && val_ok(tool, v, ctx);
    }
    !(tool != Tool::Go && short_bad("-p") && tok.len() > 2) || proj_ok(tool, &tok[2..], ctx)
}

fn val_ok(tool: Tool, v: &str, ctx: Ctx<'_>) -> bool {
    (!v.starts_with('-') || flag_ok(tool, v, ctx))
        && (v.is_empty() || valid_path(v, false, ctx))
        && v.split_once('=')
            .is_none_or(|(l, r)| val_ok(tool, l, ctx) && val_ok(tool, r, ctx))
}

fn proj_ok(tool: Tool, val: &str, ctx: Ctx<'_>) -> bool {
    let force = matches!(tool, Tool::Tsc | Tool::Pyright) || val.starts_with('.');
    val != "--" && (!val.starts_with('-') || flag_ok(tool, val, ctx)) && valid_path(val, force, ctx)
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
