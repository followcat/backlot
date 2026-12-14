//! Command classification for the outward-action guard (D3):
//! decides whether a shimmed binary call is an outward write and
//! formats the single-line command text (capped at 200 chars).

use std::path::PathBuf;

use crate::guard_git::{GitContext, classify_git, classify_pre_push};

const COMMAND_CAP: usize = 200;

/// 4-way guard classification for outward commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GuardVerdict {
    Allow,
    Card { command: String, rule: String },
    RemoteCard { hosts: Vec<String>, command: String },
    Refuse { command: String, rule: String },
}

/// Full guard classification match including normalized `argv`, the
/// directory the command spawns in, and the directory it targets.
#[derive(Debug, Clone)]
pub(crate) struct GuardMatch {
    pub verdict: GuardVerdict,
    pub argv: Vec<String>,
    /// Where the command runs: the hook or shim directory after any shell
    /// `cd`, before any `git -C`.
    pub spawn_cwd: PathBuf,
    /// The directory the command targets, after `git -C` too. It stays
    /// separate from [`Self::spawn_cwd`] so a relative `-C repo` is never
    /// applied twice by a later card proposal or execution.
    pub effective_cwd: PathBuf,
}

/// Classify `(name, args)` using `PushPolicy`, `cwd`, and `env`.
#[cfg(test)]
pub(crate) fn classify_command(
    name: &str,
    args: &[String],
    policy: &backlot_model::event::PushPolicy,
    cwd: &std::path::Path,
    env: &crate::cli::Env,
) -> GuardVerdict {
    let info = crate::guard::load_studio_guard_info(env);
    let ctx = GitContext::from_info(&info, policy, cwd, env);
    classify_with_context(name, args, "", &ctx).verdict
}

/// Classify `(name, args, stdin)` with full studio/role context.
pub(crate) fn classify_with_context(
    name: &str,
    args: &[String],
    stdin: &str,
    ctx: &GitContext<'_>,
) -> GuardMatch {
    if name == "git" {
        let (verdict, argv, eff_cwd) = classify_git(args, ctx);
        return GuardMatch {
            verdict,
            argv,
            spawn_cwd: ctx.cwd.to_path_buf(),
            effective_cwd: eff_cwd,
        };
    }
    if name == "git-push" {
        let mut argv = Vec::with_capacity(args.len() + 2);
        argv.push("git".into());
        argv.push("push".into());
        argv.extend(args.iter().cloned());
        return GuardMatch {
            verdict: classify_pre_push(args, stdin, ctx),
            argv,
            spawn_cwd: ctx.cwd.to_path_buf(),
            effective_cwd: ctx.cwd.to_path_buf(),
        };
    }
    let mut argv = Vec::with_capacity(args.len() + 1);
    argv.push(name.to_string());
    argv.extend(args.iter().cloned());
    if crate::guard_remote::is_remote_transport_program(name) {
        return GuardMatch {
            verdict: crate::guard_remote::classify_remote(name, args, ctx),
            argv,
            spawn_cwd: ctx.cwd.to_path_buf(),
            effective_cwd: ctx.cwd.to_path_buf(),
        };
    }
    let verdict = match (classify_non_git(name, args), ctx.snapshot_error) {
        (GuardVerdict::Card { command, rule }, Some(err)) => GuardVerdict::Refuse {
            command,
            rule: format!("{err}; {rule}"),
        },
        (v, _) => v,
    };
    GuardMatch {
        verdict,
        argv,
        spawn_cwd: ctx.cwd.to_path_buf(),
        effective_cwd: ctx.cwd.to_path_buf(),
    }
}

/// Redact credentials and format `raw` on one line capped at [`COMMAND_CAP`] characters.
pub(crate) fn cap_command(raw: &str) -> String {
    let redacted = backlot_model::redact::redact_command(raw);
    let single: String = redacted
        .chars()
        .map(|c| {
            if matches!(c, '\r' | '\n' | '\0') {
                ' '
            } else {
                c
            }
        })
        .collect();
    single.trim().chars().take(COMMAND_CAP).collect()
}

fn next_positional<'a>(args: &'a [String], value_flags: &[&str]) -> Option<(usize, &'a str)> {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            return args.get(i + 1).map(|s| (i + 1, s.as_str()));
        }
        if value_flags.contains(&a) {
            i += 2;
            continue;
        }
        if a.starts_with('-') {
            i += 1;
            continue;
        }
        return Some((i, a));
    }
    None
}

fn gh_api_is_write(args: &[String]) -> bool {
    const LONG_VALUE_FLAGS: &[&str] = &[
        "--header",
        "--jq",
        "--template",
        "--cache",
        "--preview",
        "--hostname",
    ];
    const LONG_BOOL_FLAGS: &[&str] = &[
        "--include",
        "--paginate",
        "--silent",
        "--verbose",
        "--slurp",
    ];
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            break;
        }
        if a.starts_with("--") {
            let (flag, eq_val) = match a.split_once('=') {
                Some((k, v)) => (k, Some(v)),
                None => (a, None),
            };
            match flag {
                "--method" => {
                    let method = match eq_val {
                        Some(v) => v,
                        None => match args.get(i + 1).map(String::as_str) {
                            Some(m) => {
                                i += 1;
                                m
                            }
                            None => return true,
                        },
                    };
                    if !method.eq_ignore_ascii_case("GET") {
                        return true;
                    }
                }
                "--field" | "--raw-field" | "--input" => return true,
                f if LONG_VALUE_FLAGS.contains(&f) => {
                    if eq_val.is_none() {
                        if args.get(i + 1).is_none() {
                            return true;
                        }
                        i += 1;
                    }
                }
                f if LONG_BOOL_FLAGS.contains(&f) => {}
                _ => return true,
            }
            i += 1;
            continue;
        }
        if a.starts_with('-') && a.len() > 1 {
            let mut chars = a[1..].chars();
            let mut step = 1usize;
            while let Some(c) = chars.next() {
                match c {
                    'i' => {}
                    'f' | 'F' => return true,
                    'X' => {
                        let tail = chars.as_str();
                        let method = if !tail.is_empty() {
                            tail.strip_prefix('=').unwrap_or(tail)
                        } else {
                            step = 2;
                            match args.get(i + 1).map(String::as_str) {
                                Some(m) => m,
                                None => return true,
                            }
                        };
                        if !method.eq_ignore_ascii_case("GET") {
                            return true;
                        }
                        break;
                    }
                    'H' | 'q' | 'p' | 't' => {
                        if chars.as_str().is_empty() {
                            if args.get(i + 1).is_none() {
                                return true;
                            }
                            step = 2;
                        }
                        break;
                    }
                    _ => return true,
                }
            }
            i += step;
            continue;
        }
        i += 1;
    }
    false
}

fn gh_is_help_only(args: &[String]) -> bool {
    if args.is_empty() {
        return true;
    }
    if matches!(args[0].as_str(), "help" | "version" | "--version") {
        return true;
    }
    let mut i = 0;
    let mut saw_help = false;
    let mut words = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            return false;
        }
        if a == "--help" || a == "-h" {
            saw_help = true;
            i += 1;
            continue;
        }
        if matches!(a, "-R" | "--repo" | "--hostname") {
            if args.get(i + 1).is_none() {
                return false;
            }
            i += 2;
            continue;
        }
        if a.starts_with("--repo=")
            || a.starts_with("--hostname=")
            || (a.starts_with("-R") && a.len() > 2)
        {
            i += 1;
            continue;
        }
        if a.starts_with('-') {
            return false;
        }
        words += 1;
        if words > 3 {
            return false;
        }
        i += 1;
    }
    saw_help
}

fn classify_gh(args: &[String]) -> Option<(&'static str, bool)> {
    const ROOT_VALUE_FLAGS: &[&str] = &["-R", "--repo", "--hostname"];
    if gh_is_help_only(args) {
        return None;
    }
    let Some((idx, sub)) = next_positional(args, ROOT_VALUE_FLAGS) else {
        return Some(("gh write", false));
    };
    let rest = &args[idx + 1..];
    let action = next_positional(rest, ROOT_VALUE_FLAGS).map(|(_, a)| a);
    match sub {
        "pr" => match action {
            Some("create") => Some(("gh pr create", true)),
            // A merge changes the remote PR, not the role's checkout, and
            // the person approves it as a card — only in the one form that
            // pins the repository and the head commit; other gh writes stay
            // refused.
            Some("merge") => Some(if crate::hcard_outward_merge::merge_args(args).is_ok() {
                ("gh pr merge", true)
            } else {
                (crate::hcard_outward_merge::MERGE_OUTSIDE_FORM, false)
            }),
            Some("view" | "list" | "status" | "diff" | "checks") => None,
            _ => Some(("gh write", false)),
        },
        "repo" | "release" | "gist" | "workflow" => match action {
            Some("view" | "list") => None,
            _ => Some(("gh write", false)),
        },
        "run" => match action {
            Some("view" | "list" | "watch") => None,
            _ => Some(("gh write", false)),
        },
        "issue" => match action {
            Some("view" | "list" | "status") => None,
            _ => Some(("gh write", false)),
        },
        "status" => None,
        "auth" => match action {
            Some("status") => None,
            _ => Some(("gh write", false)),
        },
        "search" => match action {
            Some("code" | "commits" | "issues" | "prs" | "repos") => None,
            _ => Some(("gh write", false)),
        },
        "api" => gh_api_is_write(rest).then_some(("gh write", false)),
        _ => Some(("gh write", false)),
    }
}

fn classify_non_git(name: &str, args: &[String]) -> GuardVerdict {
    let hit = match name {
        "gh" => classify_gh(args),
        "hc" => is_hc_refused(args).then_some(("hc control", false)),
        "socat" | "nc" | "ncat" => (names_server_socket(args) || talks_to_a_unix_socket(args))
            .then_some(("server socket", false)),
        "systemd-run" => Some(("detaching from the role's tree", false)),
        "tmux" => crate::guard_tmux::refusal(args).map(|rule| (rule, false)),
        "backlot" => backlot_person_only_rule(args).map(|r| (r, false)),
        "npm" | "pnpm" | "yarn" | "bun" => {
            is_package_publish_refused(name, args).then_some(("publish", false))
        }
        "cargo" => is_cargo_refused(args).then_some(("publish", false)),
        _ => None,
    };
    let Some((rule, is_card)) = hit else {
        return GuardVerdict::Allow;
    };
    let joined = std::iter::once(name)
        .chain(args.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ");
    let command = cap_command(&joined);
    if is_card {
        GuardVerdict::Card {
            command,
            rule: rule.into(),
        }
    } else {
        GuardVerdict::Refuse {
            command,
            rule: rule.into(),
        }
    }
}

/// Legacy refusal check for `refused_command` callers: returns `Some(cmd)` on
/// `Refuse`, `Card`, or `RemoteCard` for non-git commands.
#[cfg(test)]
pub(crate) fn refused_command(name: &str, args: &[String]) -> Option<String> {
    if name == "git-push" {
        let raw = match args.first().map(|s| s.trim()).filter(|s| !s.is_empty()) {
            Some(remote) => format!("git push {remote}"),
            None => "git push".into(),
        };
        return Some(cap_command(&raw));
    }
    if crate::guard_remote::is_remote_transport_program(name) {
        let policy = backlot_model::event::PushPolicy::default();
        let env = crate::cli::Env::default();
        let ctx = GitContext {
            remote_role_key: Some("actor-a"),
            ..GitContext::bare(&policy, std::path::Path::new("."), &env)
        };
        return match crate::guard_remote::classify_remote(name, args, &ctx) {
            GuardVerdict::Allow => None,
            GuardVerdict::Card { command, .. }
            | GuardVerdict::RemoteCard { command, .. }
            | GuardVerdict::Refuse { command, .. } => Some(command),
        };
    }
    match classify_non_git(name, args) {
        GuardVerdict::Allow => None,
        GuardVerdict::Card { command, .. }
        | GuardVerdict::RemoteCard { command, .. }
        | GuardVerdict::Refuse { command, .. } => Some(command),
    }
}

/// Inspect a shell command line (such as `agy`'s `run_command` `CommandLine`)
/// and return the formatted refused command if any segment invokes one.
#[cfg(test)]
pub(crate) fn refused_command_line(line: &str) -> Option<String> {
    crate::guard_shell::refused_command_line(line)
}

fn is_hc_refused(args: &[String]) -> bool {
    const VALUE_FLAGS: &[&str] = &["--session", "-s", "--socket", "--on"];
    let Some((idx, sub)) = next_positional(args, VALUE_FLAGS) else {
        return false;
    };
    match sub {
        "update" | "machine" | "run" | "exec" | "send" | "keys" | "connect" => true,
        "server" => next_positional(&args[idx + 1..], VALUE_FLAGS)
            .is_some_and(|(_, action)| action == "stop"),
        _ => false,
    }
}

/// Words that name the person's queue or core socket: the shimmed socket
/// tools are refused on any of them.
const SOCKET_WORD_TOKENS: &[&str] = &[
    "plugin.backlot.",
    "doc.set",
    "herdr-core",
    "HC_SOCKET",
    "HC_TERMINAL_SOCKET",
];

fn names_server_socket(args: &[String]) -> bool {
    args.iter()
        .any(|w| SOCKET_WORD_TOKENS.iter().any(|t| w.contains(t)))
}

/// `nc`/`ncat` `-U` and socat's `UNIX:`/`UNIX-*`/`GOPEN:`/`ABSTRACT-*` addresses
/// reach a local socket whatever its path: the core's own socket is one command away.
fn talks_to_a_unix_socket(args: &[String]) -> bool {
    args.iter().any(|a| {
        if a == "--unixsock" || (a.starts_with('-') && !a.starts_with("--") && a[1..].contains('U'))
        {
            return true;
        }
        a.split("!!").any(|part| {
            let lower = part.to_ascii_lowercase();
            lower == "unix"
                || lower.starts_with("unix:")
                || lower.starts_with("unix-")
                || lower.starts_with("gopen:")
                || lower.starts_with("abstract:")
                || lower.starts_with("abstract-")
        })
    })
}

/// Person-only `backlot` subcommands (aligned with `proc_guard::check_backlot_args`).
fn backlot_person_only_rule(args: &[String]) -> Option<&'static str> {
    const VALUE_FLAGS: &[&str] = &[
        "--session",
        "-s",
        "--socket",
        "--studio",
        "--as",
        "--core",
        "--remote",
        "--task",
        "--server",
        "--via",
        "--person",
        "--decision",
        "--reason",
    ];
    let (idx, sub) = next_positional(args, VALUE_FLAGS)?;
    let action = next_positional(&args[idx + 1..], VALUE_FLAGS).map(|(_, a)| a);
    match (sub, action) {
        ("server", Some("run" | "start" | "stop" | "adopt" | "service")) => Some("server control"),
        ("machine", Some("install")) => Some("machine install"),
        ("card", Some("apply" | "cancel")) => Some("card apply/cancel"),
        ("perms" | "permit", Some("revoke")) => Some("permit revoke"),
        ("hollywood", Some("switch" | "setup")) => Some("hollywood control"),
        ("design", Some("sign")) => Some("design sign"),
        ("studio", Some("member")) => Some("studio member add"),
        ("studio", Some("prune" | "delete")) => Some("studio admin"),
        ("approve", _) => Some("permission approval"),
        _ => None,
    }
}

fn is_package_publish_refused(name: &str, args: &[String]) -> bool {
    let before_dd: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .take_while(|a| *a != "--")
        .collect();
    if before_dd.is_empty() {
        return false;
    }
    // Only exempt bare, unflagged safe script/inspection invocations such as
    // `npm run publish` or `yarn npm run publish` where `publish` names a local
    // script rather than a registry mutation.
    if matches!(
        before_dd[0],
        "run" | "run-script" | "test" | "t" | "help" | "info" | "view" | "show" | "explain" | "why"
    ) {
        return false;
    }
    if name == "yarn" && before_dd.first() == Some(&"npm") && before_dd.get(1) == Some(&"run") {
        return false;
    }
    let has_publish_word = before_dd
        .iter()
        .any(|w| matches!(*w, "publish" | "unpublish" | "deprecate" | "dist-tag"));
    if has_publish_word {
        return true;
    }
    if name == "yarn" {
        if let Some(npm_pos) = before_dd.iter().position(|w| *w == "npm")
            && before_dd[npm_pos + 1..].contains(&"tag")
        {
            return true;
        }
    }
    false
}

fn is_builtin_non_publish_cargo_cmd(sub: &str) -> bool {
    matches!(
        sub,
        "build"
            | "b"
            | "check"
            | "c"
            | "clean"
            | "doc"
            | "d"
            | "new"
            | "init"
            | "add"
            | "remove"
            | "run"
            | "r"
            | "test"
            | "t"
            | "bench"
            | "update"
            | "search"
            | "fetch"
            | "fix"
            | "fmt"
            | "clippy"
            | "metadata"
            | "tree"
            | "verify-project"
            | "locate-project"
            | "pkgid"
            | "rustc"
            | "rustdoc"
            | "vendor"
            | "version"
            | "help"
            | "report"
            | "read-manifest"
    )
}

fn cargo_config_overrides_alias(val: &str) -> bool {
    let lower = val.to_ascii_lowercase();
    lower.contains("alias.") || lower.contains("[alias]") || lower.contains("alias=")
}

fn is_cargo_refused(args: &[String]) -> bool {
    const LONG_VALUE_FLAGS: &[&str] = &[
        "--manifest-path",
        "--target-dir",
        "--color",
        "--explain",
        "--jobs",
        "--target",
    ];
    let mut saw_config = false;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            return false;
        }
        if a.starts_with('+') {
            i += 1;
            continue;
        }
        if a == "--config" {
            saw_config = true;
            let Some(val) = args.get(i + 1) else {
                return true;
            };
            if cargo_config_overrides_alias(val) {
                return true;
            }
            i += 2;
            continue;
        }
        if let Some(val) = a.strip_prefix("--config=") {
            saw_config = true;
            if cargo_config_overrides_alias(val) {
                return true;
            }
            i += 1;
            continue;
        }
        if LONG_VALUE_FLAGS.contains(&a) {
            i += 2;
            continue;
        }
        if a.starts_with("--") {
            i += 1;
            continue;
        }
        if a.starts_with('-') && a.len() > 1 {
            let mut step = 1usize;
            let mut chars = a[1..].chars();
            while let Some(c) = chars.next() {
                if matches!(c, 'C' | 'Z' | 'j') {
                    if chars.as_str().is_empty() {
                        step = 2;
                    }
                    break;
                }
            }
            i += step;
            continue;
        }
        if matches!(a, "publish" | "yank" | "owner" | "login" | "logout") {
            return true;
        }
        return saw_config && !is_builtin_non_publish_cargo_cmd(a);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sv(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn h08_backlot_person_only_flags_and_subcommands() {
        for blocked in [
            &["--task", "t1", "server", "stop"][..],
            &["--server", "host-b", "card", "apply", "c1"][..],
            &["--via", "ssh", "card", "cancel", "c1"][..],
            &["approve", "actor-t1-c1", "allow"][..],
            &["--task", "t1", "approve"][..],
            &["permit", "revoke", "p1"][..],
            &["perms", "revoke", "p1"][..],
            &["design", "sign"][..],
            &["hollywood", "switch"][..],
            &["hollywood", "setup"][..],
            &["studio", "prune", "--all-finished", "--force"][..],
            &["studio", "delete", "acme"][..],
        ] {
            assert!(
                matches!(
                    classify_non_git("backlot", &sv(blocked)),
                    GuardVerdict::Refuse { .. }
                ),
                "H-08 must refuse backlot {blocked:?}"
            );
        }
        for allowed in [
            &["status"][..],
            &["server", "status"][..],
            &["card", "list"][..],
            &["--task", "t1", "deliver"][..],
        ] {
            assert_eq!(
                classify_non_git("backlot", &sv(allowed)),
                GuardVerdict::Allow,
                "H-08 must allow backlot {allowed:?}"
            );
        }
    }

    #[test]
    fn h09_gh_package_managers_cargo_and_socat_hardening() {
        // `gh`: `-h` as flag value cannot spoof help; index bug fixed; `gh api` `--input` and
        // clustered short flags caught; non-allowlisted subcommands refused.
        assert!(matches!(
            classify_non_git("gh", &sv(&["pr", "create", "--title", "-h"])),
            GuardVerdict::Card { .. }
        ));
        assert!(matches!(
            classify_non_git("gh", &sv(&["-R", "pr", "pr", "create", "--title", "x"])),
            GuardVerdict::Card { .. }
        ));
        for bad_gh in [
            &["pr", "merge", "1", "--body", "-h"][..],
            &["pr", "merge", "1", "--body", "--help"][..],
            &["api", "--input", "body.json", "repos/a/b"][..],
            &["api", "--input=body.json", "repos/a/b"][..],
            &["api", "-iX", "DELETE", "repos/a/b"][..],
            &["api", "-iXPOST", "repos/a/b"][..],
            &["api", "-if", "k=v", "repos/a/b"][..],
            &["api", "-iF", "k=v", "repos/a/b"][..],
            &["alias", "set", "p", "pr merge"][..],
            &["ssh-key", "add", "k.pub"][..],
            &["gpg-key", "add", "k.asc"][..],
            &["variable", "set", "K", "-b", "V"][..],
            &["run", "cancel", "123"][..],
            &["run", "rerun", "123"][..],
            &["label", "create", "bug"][..],
            &["cache", "delete", "123"][..],
            &["extension", "install", "owner/ext"][..],
            &["auth", "login"][..],
            &["auth", "token"][..],
            &["repo", "delete", "acme/shop"][..],
        ] {
            assert!(
                matches!(
                    classify_non_git("gh", &sv(bad_gh)),
                    GuardVerdict::Refuse { .. }
                ),
                "H-09 must refuse gh {bad_gh:?}"
            );
        }

        // Package managers fail closed behind unknown flags & workspaces.
        for (prog, args) in [
            ("npm", &["--loglevel", "info", "publish"][..]),
            ("npm", &["--loglevel", "run", "publish"][..]),
            ("npm", &["unpublish", "pkg@1.0.0"][..]),
            ("npm", &["deprecate", "pkg@1.0.0", "old"][..]),
            ("npm", &["dist-tag", "add", "pkg@1.0.0", "latest"][..]),
            ("pnpm", &["--reporter", "silent", "publish"][..]),
            ("bun", &["--env-file", ".env", "publish"][..]),
            ("yarn", &["workspaces", "foreach", "npm", "publish"][..]),
            ("yarn", &["workspace", "pkg", "npm", "publish"][..]),
        ] {
            assert!(
                matches!(
                    classify_non_git(prog, &sv(args)),
                    GuardVerdict::Refuse { .. }
                ),
                "H-09 must refuse {prog} {args:?}"
            );
        }

        // Cargo clustered short options, yank/owner/login, and `--config` alias overrides.
        for bad_cargo in [
            &["+nightly", "-vC", ".", "publish"][..],
            &["+nightly", "-vC.", "publish"][..],
            &["-qZ", "unstable-options", "publish"][..],
            &["yank", "--version", "0.1.0"][..],
            &["owner", "--add", "alice"][..],
            &["login"][..],
            &["--config", r#"alias.p=["publish"]"#, "p"][..],
            &["--config=alias.p=publish", "p"][..],
            &["--config", "./evil.toml", "p"][..],
        ] {
            assert!(
                matches!(
                    classify_non_git("cargo", &sv(bad_cargo)),
                    GuardVerdict::Refuse { .. }
                ),
                "H-09 must refuse cargo {bad_cargo:?}"
            );
        }
        assert_eq!(
            classify_non_git("cargo", &sv(&["--config", "net.offline=true", "test"])),
            GuardVerdict::Allow
        );

        // `socat` case-insensitive unix/gopen/abstract socket addresses.
        for bad_socat in [
            &["-", "UNIX:/tmp/hc.sock"][..],
            &["-", "unix:/tmp/hc.sock"][..],
            &["-", "unix-connect:/tmp/hc.sock"][..],
            &["-", "GOPEN:/tmp/hc.sock"][..],
            &["-", "gopen:/tmp/hc.sock"][..],
            &["-", "ABSTRACT-CONNECT:hc"][..],
            &["-", "abstract-client:hc"][..],
            &["STDIO!!unix:/tmp/hc.sock", "TCP:127.0.0.1:1"][..],
        ] {
            assert!(
                matches!(
                    classify_non_git("socat", &sv(bad_socat)),
                    GuardVerdict::Refuse { .. }
                ),
                "H-09 must refuse socat {bad_socat:?}"
            );
        }
    }
}
