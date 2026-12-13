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
    const VALUE_FLAGS: &[&str] = &[
        "-H",
        "--header",
        "-q",
        "--jq",
        "-t",
        "--template",
        "--cache",
        "-p",
        "--preview",
        "--hostname",
        "--input",
    ];
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            break;
        }
        if a == "-X" || a == "--method" {
            match args.get(i + 1).map(String::as_str) {
                Some(m) if m.eq_ignore_ascii_case("GET") => {
                    i += 2;
                    continue;
                }
                _ => return true,
            }
        }
        if let Some(m) = a.strip_prefix("--method=") {
            if !m.eq_ignore_ascii_case("GET") {
                return true;
            }
            i += 1;
            continue;
        }
        if let Some(m) = a.strip_prefix("-X")
            && !m.is_empty()
        {
            if !m.eq_ignore_ascii_case("GET") {
                return true;
            }
            i += 1;
            continue;
        }
        if a == "--field"
            || a == "--raw-field"
            || a.starts_with("--field=")
            || a.starts_with("--raw-field=")
            || a.starts_with("-f")
            || a.starts_with("-F")
        {
            return true;
        }
        if VALUE_FLAGS.contains(&a) {
            i += 2;
            continue;
        }
        i += 1;
    }
    false
}

fn classify_gh(args: &[String]) -> Option<(&'static str, bool)> {
    const ROOT_VALUE_FLAGS: &[&str] = &["-R", "--repo", "--hostname"];
    if args
        .iter()
        .take_while(|a| a.as_str() != "--")
        .any(|a| a == "--help" || a == "-h")
    {
        return None;
    }
    let (_, sub) = next_positional(args, ROOT_VALUE_FLAGS)?;
    let idx = args.iter().position(|a| a == sub)?;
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
        "repo" | "release" | "gist" => match action {
            Some("view" | "list") => None,
            _ => Some(("gh write", false)),
        },
        "issue" => match action {
            Some("view" | "list" | "status") => None,
            _ => Some(("gh write", false)),
        },
        "secret" => Some(("gh write", false)),
        "workflow" => {
            matches!(action, Some("run" | "enable" | "disable")).then_some(("gh write", false))
        }
        "api" => gh_api_is_write(rest).then_some(("gh write", false)),
        _ => None,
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
            is_package_publish_refused(args).then_some(("publish", false))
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

/// `nc`/`ncat` `-U` and socat's `UNIX-*` addresses reach a local socket
/// whatever its path: the core's own socket is one command away.
fn talks_to_a_unix_socket(args: &[String]) -> bool {
    args.iter().any(|a| {
        a == "--unixsock"
            || (a.starts_with('-') && !a.starts_with("--") && a[1..].contains('U'))
            || a == "UNIX"
            || a.starts_with("UNIX-")
    })
}

/// `backlot server run|start|stop|adopt|service` and `backlot machine install` are the person's.
fn backlot_person_only_rule(args: &[String]) -> Option<&'static str> {
    const VALUE_FLAGS: &[&str] = &[
        "--session",
        "-s",
        "--socket",
        "--studio",
        "--as",
        "--core",
        "--remote",
    ];
    let (idx, sub) = next_positional(args, VALUE_FLAGS)?;
    let (_, action) = next_positional(&args[idx + 1..], VALUE_FLAGS)?;
    match (sub, action) {
        ("server", "run" | "start" | "stop" | "adopt" | "service") => Some("server control"),
        ("machine", "install") => Some("machine install"),
        ("studio", "member") => Some("studio member add"),
        _ => None,
    }
}

fn is_package_publish_refused(args: &[String]) -> bool {
    const VALUE_FLAGS: &[&str] = &[
        "-C",
        "--prefix",
        "--cwd",
        "--dir",
        "--filter",
        "-F",
        "--userconfig",
        "--cache",
        "--cache-folder",
        "--registry",
        "--access",
        "--workspace",
        "-w",
        "--tag",
        "--otp",
        "--config",
        "--network-timeout",
        "--mutex",
    ];
    // The first two positional words, skipping option words and their
    // values: `npm|pnpm|bun publish` and Yarn Berry's `yarn npm publish`
    // are both publish forms.
    let mut positionals: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < args.len() && positionals.len() < 2 {
        let a = args[i].as_str();
        if a == "--" {
            return false;
        }
        if VALUE_FLAGS.contains(&a) {
            i += 2;
            continue;
        }
        if a.starts_with('-') {
            i += 1;
            continue;
        }
        positionals.push(a);
        i += 1;
    }
    matches!(positionals.as_slice(), ["publish"] | ["npm", "publish"])
}

fn is_cargo_refused(args: &[String]) -> bool {
    const VALUE_FLAGS: &[&str] = &[
        "-C",
        "--manifest-path",
        "--target-dir",
        "--color",
        "--config",
        "-Z",
        "--explain",
        "--jobs",
        "-j",
        "--target",
    ];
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
        if VALUE_FLAGS.contains(&a) {
            i += 2;
            continue;
        }
        if a.starts_with('-') {
            i += 1;
            continue;
        }
        return a == "publish";
    }
    false
}
