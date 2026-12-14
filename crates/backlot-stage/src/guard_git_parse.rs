//! Git command-line global-flag parsing and built-in subcommand list.

/// Parsed git invocation before subcommand execution.
#[derive(Debug, Clone)]
pub(crate) struct GitParsed {
    pub c_dirs: Vec<String>,
    /// Count of `-C` flags preceding the first global `--bare` flag (whose effective
    /// git dir is that prefix's working directory unless overridden by `--git-dir`/`GIT_DIR`).
    pub bare_c_dirs: Option<usize>,
    pub git_dir_flags: Vec<String>,
    pub work_tree_flags: Vec<String>,
    pub c_configs: Vec<(String, String)>,
    pub config_envs: Vec<String>,
    pub exec_path_override: bool,
    pub unknown_global_opt: Option<String>,
    pub subcmd: Option<String>,
    pub sub_args: Vec<String>,
}

const VALUE_GLOBAL_FLAGS: &[&str] = &[
    "-C",
    "-c",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--super-prefix",
    "--config-env",
    "--attr-source",
];

const STANDALONE_GLOBAL_FLAGS: &[&str] = &[
    "-v",
    "--version",
    "-h",
    "--help",
    "--html-path",
    "--man-path",
    "--info-path",
    "-p",
    "--paginate",
    "-P",
    "--no-pager",
    "--no-replace-objects",
    "--no-lazy-fetch",
    "--no-optional-locks",
    "--no-advice",
    "--literal-pathspecs",
    "--glob-pathspecs",
    "--noglob-pathspecs",
    "--icase-pathspecs",
];

/// Parse git global flags up to the first subcommand token.
pub(crate) fn parse_git_invocation(args: &[String]) -> GitParsed {
    let mut parsed = GitParsed {
        c_dirs: Vec::new(),
        bare_c_dirs: None,
        git_dir_flags: Vec::new(),
        work_tree_flags: Vec::new(),
        c_configs: Vec::new(),
        config_envs: Vec::new(),
        exec_path_override: false,
        unknown_global_opt: None,
        subcmd: None,
        sub_args: Vec::new(),
    };
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" || a == "--end-of-options" {
            i += 1;
            break;
        }
        if let Some(val) = a.strip_prefix("-C")
            && !val.is_empty()
        {
            parsed.c_dirs.push(val.to_string());
            i += 1;
            continue;
        }
        if let Some(val) = a.strip_prefix("-c")
            && !val.is_empty()
        {
            parsed.c_configs.push(split_kv(val));
            i += 1;
            continue;
        }
        if let Some(val) = a.strip_prefix("--git-dir=") {
            parsed.git_dir_flags.push(val.to_string());
            i += 1;
            continue;
        }
        if let Some(val) = a.strip_prefix("--work-tree=") {
            parsed.work_tree_flags.push(val.to_string());
            i += 1;
            continue;
        }
        if let Some(val) = a.strip_prefix("--config-env=") {
            parsed.config_envs.push(val.to_string());
            i += 1;
            continue;
        }
        if a == "--exec-path" || a.starts_with("--exec-path=") {
            parsed.exec_path_override = true;
            i += 1;
            continue;
        }
        if a.starts_with("--namespace=")
            || a.starts_with("--super-prefix=")
            || a.starts_with("--list-cmds=")
            || a.starts_with("--attr-source=")
        {
            i += 1;
            continue;
        }
        if VALUE_GLOBAL_FLAGS.contains(&a) {
            if let Some(val) = args.get(i + 1) {
                match a {
                    "-C" => parsed.c_dirs.push(val.clone()),
                    "-c" => parsed.c_configs.push(split_kv(val)),
                    "--git-dir" => parsed.git_dir_flags.push(val.clone()),
                    "--work-tree" => parsed.work_tree_flags.push(val.clone()),
                    "--config-env" => parsed.config_envs.push(val.clone()),
                    _ => {}
                }
                i += 2;
                continue;
            }
            parsed
                .unknown_global_opt
                .get_or_insert_with(|| a.to_string());
            i += 1;
            continue;
        }
        if a == "--bare" {
            parsed.bare_c_dirs.get_or_insert(parsed.c_dirs.len());
            i += 1;
            continue;
        }
        if STANDALONE_GLOBAL_FLAGS.contains(&a) {
            i += 1;
            continue;
        }
        if a.starts_with('-') {
            parsed
                .unknown_global_opt
                .get_or_insert_with(|| a.to_string());
            i += 1;
            continue;
        }
        parsed.subcmd = Some(a.to_string());
        parsed.sub_args = args[i + 1..].to_vec();
        return parsed;
    }
    if i < args.len() && parsed.subcmd.is_none() && !args[i].starts_with('-') {
        parsed.subcmd = Some(args[i].clone());
        parsed.sub_args = args[i + 1..].to_vec();
    }
    parsed
}

fn split_kv(raw: &str) -> (String, String) {
    match raw.split_once('=') {
        Some((k, v)) => (k.to_string(), v.to_string()),
        None => (raw.to_string(), String::new()),
    }
}

/// Built-in git commands that git never resolves via `alias.<name>`.
pub(crate) fn is_builtin_git_cmd(sub: &str) -> bool {
    const CMDS: &str = "add am apply archive bisect blame branch bundle cat-file \
        check-ignore checkout cherry-pick clean clone commit config describe diff \
        fetch for-each-ref format-patch fsck gc grep help init log ls-files \
        ls-remote ls-tree merge merge-base merge-tree mv notes pull push range-diff \
        rebase reflog remote reset restore rev-list rev-parse revert rm shortlog \
        show show-ref sparse-checkout stash status submodule switch symbolic-ref \
        tag update-ref version whatchanged worktree";
    CMDS.split_ascii_whitespace().any(|c| c == sub)
}

/// Low-level git transport / push / receive plumbing helpers that can bypass
/// `git push` classification and `pre-push` hooks.
pub(crate) fn is_blocked_git_transport_cmd(sub: &str) -> bool {
    matches!(
        sub,
        "send-pack"
            | "http-push"
            | "http-fetch"
            | "http-backend"
            | "receive-pack"
            | "upload-pack"
            | "upload-archive"
            | "daemon"
            | "shell"
            | "send-email"
    ) || sub.starts_with("remote-")
}

/// Re-encode global `-C`/`--bare`/`-c`/`--git-dir`/`--work-tree`/`--config-env` flags ahead of an expanded alias.
pub(crate) fn rebuild_global_prefix(parsed: &GitParsed) -> Vec<String> {
    let mut out = Vec::new();
    for (idx, d) in parsed.c_dirs.iter().enumerate() {
        if parsed.bare_c_dirs == Some(idx) {
            out.push("--bare".into());
        }
        out.extend(["-C".into(), d.clone()]);
    }
    if parsed.bare_c_dirs == Some(parsed.c_dirs.len()) {
        out.push("--bare".into());
    }
    for (k, v) in &parsed.c_configs {
        out.push("-c".into());
        if v.is_empty() {
            out.push(k.clone());
        } else {
            out.push(format!("{k}={v}"));
        }
    }
    for gd in &parsed.git_dir_flags {
        out.extend(["--git-dir".into(), gd.clone()]);
    }
    for wt in &parsed.work_tree_flags {
        out.extend(["--work-tree".into(), wt.clone()]);
    }
    for ce in &parsed.config_envs {
        out.extend(["--config-env".into(), ce.clone()]);
    }
    out
}

/// Option-arity-aware read-only check for `git branch` arguments.
pub(super) fn is_read_only_git_branch(args: &[String]) -> bool {
    let mut has_list = false;
    let mut has_show_current = false;
    let mut pos = 0usize;
    let mut after_dd = false;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if after_dd {
            pos += 1;
            i += 1;
            continue;
        }
        if a == "--" {
            after_dd = true;
            i += 1;
            continue;
        }
        if !a.starts_with('-') || a == "-" {
            pos += 1;
            i += 1;
            continue;
        }
        if !a.starts_with("--") {
            for c in a[1..].chars() {
                if c == 'l' {
                    has_list = true;
                } else if !matches!(c, 'a' | 'r' | 'v' | 'i' | 'q') {
                    return false;
                }
            }
            i += 1;
            continue;
        }
        let flag = a.split_once('=').map_or(a, |(k, _)| k);
        if flag == "--list" {
            has_list = true;
            i += 1;
            continue;
        }
        if flag == "--show-current" {
            has_show_current = true;
            i += 1;
            continue;
        }
        if !a.contains('=') && matches!(flag, "--sort" | "--format" | "--points-at") {
            let Some(next) = args.get(i + 1) else {
                return false;
            };
            if next == "--" {
                return false;
            }
            i += 2;
            continue;
        }
        if !a.contains('=')
            && matches!(
                flag,
                "--contains" | "--no-contains" | "--merged" | "--no-merged"
            )
        {
            if let Some(next) = args.get(i + 1) {
                if next.starts_with('-') {
                    return false;
                }
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if !matches!(
            flag,
            "--all"
                | "--remotes"
                | "--verbose"
                | "--ignore-case"
                | "--no-abbrev"
                | "--abbrev"
                | "--column"
                | "--no-column"
                | "--color"
                | "--no-color"
                | "--quiet"
                | "--sort"
                | "--format"
                | "--points-at"
                | "--contains"
                | "--no-contains"
                | "--merged"
                | "--no-merged"
        ) {
            return false;
        }
        i += 1;
    }
    (!has_show_current || (pos == 0 && !has_list)) && (has_list || pos == 0)
}

/// Allow read-only `git symbolic-ref` forms (single ref read with quiet/short/recurse flags).
pub(super) fn is_read_only_git_symbolic_ref(args: &[String]) -> bool {
    let mut after_dashdash = false;
    let mut positionals = 0usize;
    for arg in args {
        let s = arg.as_str();
        if after_dashdash {
            positionals += 1;
            continue;
        }
        if s == "--" {
            after_dashdash = true;
            continue;
        }
        if matches!(
            s,
            "-q" | "--quiet" | "--short" | "--no-short" | "--recurse" | "--no-recurse"
        ) || s
            .strip_prefix('-')
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b == b'q'))
        {
            continue;
        }
        if s.starts_with('-') {
            return false;
        }
        positionals += 1;
    }
    positionals == 1
}

/// True when `parsed` invokes `git diff --no-index` (with `--no-index` before `--`).
pub(crate) fn is_diff_no_index(parsed: &GitParsed) -> bool {
    parsed.subcmd.as_deref() == Some("diff")
        && parsed
            .sub_args
            .iter()
            .take_while(|a| a.as_str() != "--")
            .any(|a| a == "--no-index")
}
