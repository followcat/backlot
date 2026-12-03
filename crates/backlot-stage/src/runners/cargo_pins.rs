//! Studio-pinned cargo invocation support.
//!
//! A studio can pin its Rust verification shape in the declared checks
//! (`RUSTUP_TOOLCHAIN=… CARGO_TARGET_DIR=… <home>/.cargo/bin/cargo …`).
//! This module derives that one shape, prepares the matching actor launch
//! environment, and recognizes only the benign cargo subcommands actors are
//! expected to run. It deliberately does not unwrap arbitrary wrappers or
//! env-prefixed commands.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use backlot_model::event::CheckDecl;

use crate::guard_shell_lex::split_shell_segments_checked;

/// The cargo toolchain context shared by a studio's declared checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CargoPins {
    pub(crate) toolchain: String,
    /// The target dir exactly as the check spells it after shell quote
    /// removal (`$HOME/.cache/backlot-target` in the pinned form).
    pub(crate) target_dir: String,
    /// The cargo executable exactly as the check spells it after shell
    /// quote removal (`$HOME/.cargo/bin/cargo` in the pinned form).
    pub(crate) cargo: String,
}

const SUBCOMMANDS: &[&str] = &["fmt", "test", "clippy"];

fn safe_token(s: &str) -> bool {
    !s.is_empty()
        && !s.chars().any(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    '\'' | '"'
                        | ';'
                        | '&'
                        | '|'
                        | '<'
                        | '>'
                        | '$' /* checked again below for the allowed prefix */
                        | '`'
                        | '('
                        | ')'
                        | '{'
                        | '}'
                        | '*'
                        | '?'
                        | '['
                        | ']'
                        | ','
                        | ':'
                        | '\\'
                )
        })
}

fn safe_path_token(s: &str) -> bool {
    let rest = s
        .strip_prefix("$HOME")
        .or_else(|| s.strip_prefix("${HOME}"))
        .unwrap_or(s);
    safe_token(rest) && !rest.contains("..") && !s.contains("$(") && !s.contains('`')
}

fn home_expanded(token: &str, home: &str) -> Option<String> {
    if let Some(rest) = token.strip_prefix("$HOME/") {
        return Some(format!("{home}/{rest}"));
    }
    if let Some(rest) = token.strip_prefix("${HOME}/") {
        return Some(format!("{home}/{rest}"));
    }
    token.starts_with('/').then(|| token.to_string())
}

fn parse_segment(seg: &[String]) -> Option<CargoPins> {
    let mut toolchain = None;
    let mut target_dir = None;
    let mut i = 0usize;
    while let Some(tok) = seg.get(i) {
        let Some((name, value)) = tok.split_once('=') else {
            break;
        };
        match name {
            "RUSTUP_TOOLCHAIN" => toolchain = Some(value.to_string()),
            "CARGO_TARGET_DIR" => target_dir = Some(value.to_string()),
            _ => return None,
        }
        i += 1;
    }
    let toolchain = toolchain?;
    let target_dir = target_dir?;
    let cargo = seg.get(i)?.clone();
    let sub = seg.get(i + 1)?;
    if !SUBCOMMANDS.contains(&sub.as_str()) {
        return None;
    }
    if !toolchain
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))
    {
        return None;
    }
    if !safe_path_token(&target_dir) || !safe_path_token(&cargo) {
        return None;
    }
    if !(target_dir.starts_with('/')
        || target_dir.starts_with("$HOME/")
        || target_dir.starts_with("${HOME}/"))
    {
        return None;
    }
    if !(cargo.starts_with('/') || cargo.starts_with("$HOME/") || cargo.starts_with("${HOME}/"))
        || !cargo.ends_with("/.cargo/bin/cargo")
    {
        return None;
    }
    Some(CargoPins {
        toolchain,
        target_dir,
        cargo,
    })
}

/// The one consistent pinned cargo context named by cargo `fmt`, `test` or
/// `clippy` check commands. Conflicting or non-cargo check shapes derive
/// nothing rather than guessing.
pub(crate) fn from_checks(checks: &[CheckDecl]) -> Option<CargoPins> {
    let mut found = None;
    for check in checks {
        let Ok(parsed) = split_shell_segments_checked(&check.run) else {
            continue;
        };
        if parsed.nested.is_empty()
            && parsed.heredocs.is_empty()
            && !parsed.backgrounded
            && parsed.segments.len() == 1
            && let Some(pins) = parse_segment(&parsed.segments[0])
        {
            match &found {
                None => found = Some(pins),
                Some(prev) if *prev == pins => {}
                Some(_) => return None,
            }
        }
    }
    found
}

impl CargoPins {
    fn expanded_target(&self, home: &str) -> Option<String> {
        home_expanded(&self.target_dir, home)
    }

    fn expanded_cargo(&self, home: &str) -> Option<String> {
        home_expanded(&self.cargo, home)
    }

    /// Environment values for a launched actor. Values are expanded because
    /// `terminal.run` env entries are not shell-expanded.
    pub(crate) fn launch_env(&self, home: &str) -> Option<BTreeMap<String, String>> {
        let target = self.expanded_target(home)?;
        if !Path::new(&target).is_absolute() {
            return None;
        }
        Some(BTreeMap::from([
            ("RUSTUP_TOOLCHAIN".into(), self.toolchain.clone()),
            ("CARGO_TARGET_DIR".into(), target),
        ]))
    }

    /// Narrow command stems for runner-native allow rules. Both the shell
    /// spelling actors are told to copy and the quote-normalized spelling are
    /// included; no env wrapper, wildcard subcommand, or other cargo verb is.
    pub(crate) fn command_stems(&self) -> Vec<String> {
        let mut out = BTreeSet::new();
        for sub in SUBCOMMANDS {
            out.insert(format!(
                "RUSTUP_TOOLCHAIN={} CARGO_TARGET_DIR=\"{}\" \"{}\" {}",
                self.toolchain, self.target_dir, self.cargo, sub
            ));
            out.insert(format!(
                "RUSTUP_TOOLCHAIN={} CARGO_TARGET_DIR={} {} {}",
                self.toolchain, self.target_dir, self.cargo, sub
            ));
        }
        out.into_iter().collect()
    }
}

/// `path` with the conventional cargo bin directory first, unless already
/// present. The caller still puts the role shim directory ahead of the whole
/// result, so this never displaces the guard shim.
pub(crate) fn path_with_cargo_bin(path: &str, home: &str) -> Option<String> {
    if !home.starts_with('/') || home.contains(':') {
        return None;
    }
    let cargo_bin = format!("{home}/.cargo/bin");
    if path.split(':').any(|part| part == cargo_bin) {
        return Some(path.to_string());
    }
    if path.is_empty() {
        return Some(cargo_bin);
    }
    Some(format!("{cargo_bin}:{path}"))
}

/// Overlay the studio's pinned cargo context on one runner environment.
/// Returns whether a consistent pin was applied. Explicit runner entries are
/// replaced because the declared checks are the studio's own verification
/// contract; unrelated variables are untouched.
pub(crate) fn overlay_launch_env(
    env: &mut BTreeMap<String, String>,
    checks: &[CheckDecl],
    home: &str,
) -> bool {
    let Some(pinned) = from_checks(checks).and_then(|pins| pins.launch_env(home)) else {
        return false;
    };
    env.extend(pinned);
    true
}

/// Path/config selectors would make the same cargo verb operate outside the
/// actor's checkout or under a different cargo configuration. The pinned
/// in-role forms never need them, so they stay on the normal permission path.
fn args_keep_cargo_in_worktree(args: &[String]) -> bool {
    const BAD: &[&str] = &[
        "--manifest-path",
        "--target-dir",
        "--config",
        "--unstable-options",
        "-Z",
    ];
    !args.iter().any(|arg| {
        BAD.iter().any(|bad| {
            arg == bad
                || arg
                    .strip_prefix(bad)
                    .is_some_and(|rest| rest.starts_with('='))
        })
    })
}

fn parse_invocation(line: &str) -> Option<(CargoPins, String, Vec<String>)> {
    let parsed = split_shell_segments_checked(line).ok()?;
    if !parsed.nested.is_empty()
        || !parsed.heredocs.is_empty()
        || parsed.backgrounded
        || parsed.segments.len() != 1
    {
        return None;
    }
    let seg = &parsed.segments[0];
    let mut toolchain = None;
    let mut target_dir = None;
    let mut i = 0usize;
    while let Some(tok) = seg.get(i) {
        let Some((name, value)) = tok.split_once('=') else {
            break;
        };
        match name {
            "RUSTUP_TOOLCHAIN" => toolchain = Some(value.to_string()),
            "CARGO_TARGET_DIR" => target_dir = Some(value.to_string()),
            _ => return None,
        }
        i += 1;
    }
    let cargo = seg.get(i)?.clone();
    let sub = seg.get(i + 1)?.clone();
    if !SUBCOMMANDS.contains(&sub.as_str()) {
        return None;
    }
    Some((
        CargoPins {
            toolchain: toolchain?,
            target_dir: target_dir?,
            cargo,
        },
        sub,
        seg[i + 2..].to_vec(),
    ))
}

fn pinned_invocation(line: &str, checks: &[CheckDecl], home: &str) -> Option<Vec<String>> {
    let pins = from_checks(checks)?;
    let (got, _, args) = parse_invocation(line)?;
    let expanded = CargoPins {
        toolchain: pins.toolchain.clone(),
        target_dir: pins.expanded_target(home).unwrap_or_default(),
        cargo: pins.expanded_cargo(home).unwrap_or_default(),
    };
    (got == pins || got == expanded).then_some(args)
}

/// Whether `line` is exactly the studio's pinned cargo shape running a
/// benign `fmt`, `test` or `clippy` verb. Quote removal is the only
/// normalization; wrappers, extra env assignments, chaining and other cargo
/// verbs never match.
pub(crate) fn is_pinned_command(line: &str, checks: &[CheckDecl], home: &str) -> bool {
    pinned_invocation(line, checks, home).is_some_and(|args| args_keep_cargo_in_worktree(&args))
}

fn plain_shape_invocation(line: &str) -> Option<Vec<String>> {
    let parsed = split_shell_segments_checked(line).ok()?;
    if !parsed.nested.is_empty()
        || !parsed.heredocs.is_empty()
        || parsed.backgrounded
        || parsed.segments.len() != 1
    {
        return None;
    }
    let seg = &parsed.segments[0];
    (seg.first().is_some_and(|cmd| cmd == "cargo")
        && seg
            .get(1)
            .is_some_and(|sub| SUBCOMMANDS.contains(&sub.as_str())))
    .then(|| seg[2..].to_vec())
}

/// Whether `line` is plain `cargo fmt|test|clippy`, regardless of whether
/// the launch environment is correctly pinned. Enforcement needs this wider
/// recognition because runner-native prefix rules have the same width.
pub(crate) fn is_plain_cargo_shape(line: &str) -> bool {
    plain_shape_invocation(line).is_some()
}

fn plain_invocation(
    line: &str,
    checks: &[CheckDecl],
    home: &str,
    toolchain: Option<&str>,
    target_dir: Option<&str>,
    path: Option<&str>,
) -> Option<Vec<String>> {
    let pins = from_checks(checks)?;
    if toolchain != Some(pins.toolchain.as_str())
        || target_dir != pins.expanded_target(home).as_deref()
    {
        return None;
    }
    let bin = pins
        .expanded_cargo(home)
        .and_then(|cargo| PathBuf::from(cargo).parent().map(Path::to_path_buf))?;
    if !path.is_some_and(|p| p.split(':').any(|part| Path::new(part) == bin)) {
        return None;
    }
    plain_shape_invocation(line)
}

/// Whether `line` is one of the narrow pinned cargo shapes before argument
/// safety is considered. The hook uses this to keep runner-native prefix
/// rules from applying outside the actor work area.
pub(crate) fn is_any_pinned_cargo_shape(
    line: &str,
    checks: &[CheckDecl],
    home: &str,
    _toolchain: Option<&str>,
    _target_dir: Option<&str>,
    _path: Option<&str>,
) -> bool {
    pinned_invocation(line, checks, home).is_some() || is_plain_cargo_shape(line)
}

/// Whether a pinned exact or plain cargo command carries a path/config
/// selector even though the same verb without one would auto-allow. Runner
/// native prefix rules cannot express a missing argument, so the pre-tool
/// hook must refuse this shape before the native rule is consulted.
pub(crate) fn pinned_cargo_path_selector(
    line: &str,
    checks: &[CheckDecl],
    home: &str,
    _toolchain: Option<&str>,
    _target_dir: Option<&str>,
    _path: Option<&str>,
) -> bool {
    pinned_invocation(line, checks, home).is_some_and(|args| !args_keep_cargo_in_worktree(&args))
        || plain_shape_invocation(line).is_some_and(|args| !args_keep_cargo_in_worktree(&args))
}

/// Whether `line` is plain `cargo fmt|test|clippy` under a launch
/// environment carrying the studio's pinned context. Unlike the absolute
/// env-prefixed spelling this goes through the role's cargo shim, but the
/// same verb limit applies and the environment must really carry the pin.
pub(crate) fn is_plain_pinned_command(
    line: &str,
    checks: &[CheckDecl],
    home: &str,
    toolchain: Option<&str>,
    target_dir: Option<&str>,
    path: Option<&str>,
) -> bool {
    plain_invocation(line, checks, home, toolchain, target_dir, path)
        .is_some_and(|args| args_keep_cargo_in_worktree(&args))
}

/// Whether `cwd` is the work area or inside it, using canonical paths when
/// they exist and the exact lexical paths otherwise.
pub(crate) fn inside_work_area(cwd: &Path, work_area: &Path) -> bool {
    let c = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let w = std::fs::canonicalize(work_area).unwrap_or_else(|_| work_area.to_path_buf());
    c.starts_with(w)
}
