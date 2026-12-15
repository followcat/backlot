//! Studio-declared `uv run --with ...` package pin extraction and matching.
//!
//! Studios using Python + `uv` frequently declare verification checks such as
//! `uv run --with lightgbm==4.7.0 --with scikit-learn==1.6.1 pytest ...`.
//! Arbitrary `--with` flags stay off the general auto-allow path (they can
//! install undeclared packages at runtime), so this module extracts only the
//! exact non-path, non-URL `--with` package specs explicitly declared in the
//! studio's `[[checks]]` and matches narrow local test/lint invocations that
//! use a subset of those declared specs inside the role's work area.

use std::collections::BTreeSet;
use std::path::Path;

use crate::guard_shell_lex::split_shell_segments_checked;

/// Local test/lint/type-check runners accepted as the target of a pinned
/// `uv run --with ... <runner> ...` command.
const ALLOWED_TARGETS: &[&str] = &[
    "pytest", "py.test", "ruff", "mypy", "flake8", "pylint", "black", "isort",
];

/// Safe package spec for `--with`: must be a plain distribution requirement
/// (e.g. `lightgbm==4.7.0`, `scikit-learn>=1.6,<2`, `pkg[extra]==1.0`), never
/// a filesystem path, URL, VCS spec, or shell-expandable token.
pub(crate) fn is_safe_with_spec(spec: &str) -> bool {
    if spec.is_empty() || spec.starts_with('-') {
        return false;
    }
    if spec.contains("..")
        || spec.contains("://")
        || spec.contains('@')
        || spec.contains('/')
        || spec.contains('\\')
    {
        return false;
    }
    spec.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(
                c,
                '-' | '_' | '.' | '=' | '<' | '>' | '!' | '~' | ',' | '[' | ']' | '+'
            )
    })
}

/// Safe `uv run` boolean flags that never widen package sources or escape the
/// worktree.
fn is_safe_uv_bool_flag(arg: &str) -> bool {
    matches!(
        arg,
        "--frozen"
            | "--locked"
            | "--offline"
            | "--no-sync"
            | "--no-project"
            | "--isolated"
            | "--quiet"
            | "-q"
            | "--verbose"
            | "-v"
            | "--all-extras"
            | "--no-default-groups"
            | "--all-groups"
            | "--no-dev"
            | "--only-dev"
            | "--no-editable"
            | "--exact"
            | "--active"
            | "--no-active"
    )
}

fn is_safe_uv_value_flag(flag: &str) -> bool {
    matches!(
        flag,
        "--extra" | "--group" | "--only-group" | "--no-group" | "--package" | "--python" | "-p"
    )
}

/// Parse one single-segment `uv run ...` command and return `(with_specs, target_prog, target_args)`.
fn parse_uv_run_segment(seg: &[String]) -> Option<(Vec<String>, &str, &[String])> {
    let mut i = 0usize;
    // Allow harmless leading env assignments such as PYTHONDONTWRITEBYTECODE=1.
    while let Some(tok) = seg.get(i) {
        if let Some((k, _)) = tok.split_once('=')
            && !k.is_empty()
            && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            if !matches!(
                k,
                "PYTHONDONTWRITEBYTECODE" | "PYTHONUNBUFFERED" | "NO_COLOR" | "LC_ALL" | "LANG"
            ) {
                return None;
            }
            i += 1;
            continue;
        }
        break;
    }
    if seg.get(i).map(String::as_str) != Some("uv")
        || seg.get(i + 1).map(String::as_str) != Some("run")
    {
        return None;
    }
    i += 2;
    let mut specs = Vec::new();
    while let Some(arg) = seg.get(i).map(String::as_str) {
        if arg == "--" {
            i += 1;
            break;
        }
        if !arg.starts_with('-') {
            break;
        }
        if arg == "--with" {
            let val = seg.get(i + 1)?;
            if !is_safe_with_spec(val) {
                return None;
            }
            specs.push(val.clone());
            i += 2;
            continue;
        }
        if let Some(val) = arg.strip_prefix("--with=") {
            if !is_safe_with_spec(val) {
                return None;
            }
            specs.push(val.to_string());
            i += 1;
            continue;
        }
        if let Some((flag, val)) = arg.split_once('=') {
            if is_safe_uv_value_flag(flag) && !val.is_empty() {
                if flag == "--python" && (val.starts_with(['/', '~']) || val.contains("..")) {
                    return None;
                }
                i += 1;
                continue;
            }
            return None;
        }
        if is_safe_uv_value_flag(arg) {
            let val = seg.get(i + 1)?;
            if val.is_empty() || val.starts_with('-') {
                return None;
            }
            if matches!(arg, "--python" | "-p")
                && (val.starts_with(['/', '~']) || val.contains(".."))
            {
                return None;
            }
            i += 2;
            continue;
        }
        if is_safe_uv_bool_flag(arg) {
            i += 1;
            continue;
        }
        return None;
    }
    let target = seg.get(i)?.as_str();
    if !ALLOWED_TARGETS.contains(&target) {
        return None;
    }
    Some((specs, target, &seg[i + 1..]))
}

/// Extract all safe `--with` package specs explicitly declared by `uv run`
/// commands in the studio's `[[checks]]`.
pub(crate) fn declared_with_specs(checks: &[String]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for check in checks {
        let Ok(parsed) = split_shell_segments_checked(check) else {
            continue;
        };
        if parsed.backgrounded
            || parsed.has_group
            || !parsed.nested.is_empty()
            || !parsed.heredocs.is_empty()
            || parsed.segments.len() != 1
        {
            continue;
        }
        if let Some((specs, _, _)) = parse_uv_run_segment(&parsed.segments[0]) {
            out.extend(specs);
        }
    }
    out
}

/// Check whether every explicit path-like token in `args` stays inside `work_area`.
fn args_stay_in_work_area(
    args: &[String],
    cwd: &Path,
    work_area: &Path,
    home: Option<&Path>,
) -> bool {
    let canon_work = crate::permit_cmd::deepest_canonical(work_area);
    let check_path_like = |s: &str| -> bool {
        if s.contains(['$', '`']) {
            return false;
        }
        let explicit = s.starts_with(['/', '~'])
            || Path::new(s)
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir));
        if !explicit {
            return true;
        }
        let expanded = if let Some(rest) = s.strip_prefix("~/") {
            let Some(h) = home else {
                return false;
            };
            h.join(rest)
        } else if s == "~" {
            let Some(h) = home else {
                return false;
            };
            h.to_path_buf()
        } else {
            let p = Path::new(s);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                cwd.join(p)
            }
        };
        crate::permit_cmd::deepest_canonical(&expanded).starts_with(&canon_work)
    };

    for a in args {
        let s = a.as_str();
        if s.contains(['$', '`']) {
            return false;
        }
        if s == "-" {
            continue;
        }
        if let Some((_, val)) = s.split_once('=')
            && !check_path_like(val)
        {
            return false;
        }
        if !s.starts_with('-') && !check_path_like(s) {
            return false;
        }
    }
    true
}

/// Whether `line` is a single-segment `uv run [--with <declared>...] <runner>`
/// invocation whose `--with` specs are all declared in the studio's `[[checks]]`
/// and whose arguments stay inside `work_area`. Used by non-pi hooks (`devin`,
/// `claude`, `cursor`, `cmd`) via `readonly_hook::decision_at`.
pub(crate) fn is_pinned_command(
    line: &str,
    checks: &[String],
    cwd: &Path,
    work_area: &Path,
    home: Option<&Path>,
) -> bool {
    let allowed = declared_with_specs(checks);
    if allowed.is_empty() {
        return false;
    }
    let Ok(parsed) = split_shell_segments_checked(line) else {
        return false;
    };
    if parsed.backgrounded
        || parsed.has_group
        || !parsed.nested.is_empty()
        || !parsed.heredocs.is_empty()
        || parsed.segments.len() != 1
        || parsed.subst.iter().flatten().any(|s| *s)
    {
        return false;
    }
    let seg = &parsed.segments[0];
    let raw = parsed.raw.first().map(Vec::as_slice).unwrap_or(&[]);
    // Refuse any unquoted shell redirections on this fast path.
    for (i, tok) in seg.iter().enumerate() {
        if raw.get(i).copied().unwrap_or(true) && (tok.contains('>') || tok.contains('<')) {
            return false;
        }
    }
    let Some((specs, _, target_args)) = parse_uv_run_segment(seg) else {
        return false;
    };
    if specs.is_empty() || !specs.iter().all(|s| allowed.contains(s)) {
        return false;
    }
    args_stay_in_work_area(target_args, cwd, work_area, home)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finfake_checks() -> Vec<String> {
        vec![
            "uv run ruff check .".into(),
            "uv run mypy".into(),
            r#"uv run --with lightgbm==4.7.0 --with scikit-learn==1.6.1 pytest --cov=finfake --cov-report=term --cov-fail-under=80 -k "not slow""#.into(),
        ]
    }

    #[test]
    fn extracts_only_safe_declared_with_specs() {
        let specs = declared_with_specs(&finfake_checks());
        assert_eq!(
            specs,
            BTreeSet::from([
                "lightgbm==4.7.0".to_string(),
                "scikit-learn==1.6.1".to_string()
            ])
        );

        let unsafe_checks = vec![
            "uv run --with /tmp/evil pytest".to_string(),
            "uv run --with git+https://example.com/pkg.git pytest".to_string(),
            "uv run --with pkg@https://example.com/p.whl pytest".to_string(),
            "uv run --with ok==1.0 curl https://example.com".to_string(),
        ];
        assert!(declared_with_specs(&unsafe_checks).is_empty());
    }

    #[test]
    fn matches_subset_and_rejects_undeclared_or_escaping_invocations() {
        let tmp = crate::test_support::TestDir::new("bl-uv-pins");
        let work = tmp.join("work/t1");
        let outside = tmp.join("outside");
        std::fs::create_dir_all(work.join("tests")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let checks = finfake_checks();

        for ok in [
            "uv run --with lightgbm==4.7.0 --with scikit-learn==1.6.1 pytest tests/test_smoke.py -q",
            "uv run --frozen --with lightgbm==4.7.0 pytest tests/test_a.py",
            "uv run --with=scikit-learn==1.6.1 pytest -k foo",
            "PYTHONDONTWRITEBYTECODE=1 uv run --with lightgbm==4.7.0 pytest tests/test_a.py",
        ] {
            assert!(
                is_pinned_command(ok, &checks, &work, &work, None),
                "must allow: {ok}"
            );
        }

        for bad in [
            "uv run --with requests==2.32.0 pytest tests/test_a.py".to_string(),
            "uv run --with lightgbm==4.6.0 pytest tests/test_a.py".to_string(),
            "uv run --with-editable . pytest".to_string(),
            "uv run --index-url https://evil.test --with lightgbm==4.7.0 pytest".to_string(),
            "uv run --with lightgbm==4.7.0 python3 -c 'import os'".to_string(),
            format!(
                "uv run --with lightgbm==4.7.0 pytest {}/test_x.py",
                outside.display()
            ),
            "uv run --with lightgbm==4.7.0 pytest ../outside/test_x.py".to_string(),
            "uv run --with lightgbm==4.7.0 pytest > /tmp/out".to_string(),
            "uv run --with lightgbm==4.7.0 pytest && rm -rf /tmp/x".to_string(),
            "PATH=/tmp uv run --with lightgbm==4.7.0 pytest".to_string(),
        ] {
            assert!(
                !is_pinned_command(&bad, &checks, &work, &work, None),
                "must reject: {bad}"
            );
        }
    }
}
