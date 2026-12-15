//! Path, redirection, server-indicator, and heredoc helpers for `hook_pi_deny`.

use std::path::{Path, PathBuf};

use crate::permit_cmd::secret_path;

pub(super) struct DenyCtx<'a> {
    pub role: &'a str,
    pub work_area: Option<&'a Path>,
    pub canon_work: Option<&'a Path>,
    pub state_dir: Option<&'a Path>,
    pub canon_state: Option<&'a Path>,
    pub home: Option<&'a Path>,
    /// The role's `$ROLE_SCRATCH_DIR` / `$TMPDIR` expansions name the
    /// role's own directories only while the command line never
    /// reassigns or unsets either name. A reassignment would make the
    /// shell expand a different path than this check, so expansion is
    /// then refused and the write stays denied (fail-closed).
    pub role_vars_stable: bool,
    pub protected_paths: &'a [String],
}

#[derive(Clone, Debug)]
pub(super) enum TrackedCwd {
    /// One or more possible resolved working directories.
    Known(Vec<PathBuf>),
    /// No initial cwd or work area was provided; fall back to ambient `current_dir`.
    Ambient,
    /// A `cd`/`pushd`/`popd` had a dynamic or unresolvable target, so relative
    /// write redirections cannot be verified outside studio state.
    Unknown,
}

impl TrackedCwd {
    pub(super) fn from_initial(initial: Option<&Path>) -> Self {
        match initial {
            Some(p) => match resolve_abs(p) {
                Ok(resolved) => Self::Known(vec![resolved]),
                Err(_) => Self::Unknown,
            },
            None => Self::Ambient,
        }
    }
}

/// Whether every occurrence of `ROLE_SCRATCH_DIR` / `TMPDIR` in `cmd` is
/// the `$VAR` or `${VAR}` expansion form and no mutating shell builtin
/// (`printf`, `read`, `unset`, `export`, `declare`, `typeset`, `local`,
/// `readonly`, `eval`, `mapfile`, `readarray`, `getopts`, `source`, `.`)
/// or assignment can rewrite either name (matching `guard_synth::home_stable`).
pub(crate) fn role_vars_stable(cmd: &str) -> bool {
    role_vars_stable_depth(cmd, 0)
}

fn role_vars_stable_depth(cmd: &str, depth: usize) -> bool {
    if depth > 4 {
        return false;
    }
    let Ok(preprocessed) = crate::hook_pi_deny_redirs::preprocess_redirs(cmd) else {
        return false;
    };
    let Ok(parsed) = crate::guard_shell_lex::split_shell_segments_checked(&preprocessed) else {
        return false;
    };
    if !parsed
        .segments
        .iter()
        .flatten()
        .all(|tok| role_var_token_stable(tok))
    {
        return false;
    }
    parsed
        .nested
        .iter()
        .all(|nest| role_vars_stable_depth(nest, depth + 1))
}

fn is_mutating_builtin(base: &str) -> bool {
    matches!(
        base,
        "export"
            | "declare"
            | "typeset"
            | "local"
            | "readonly"
            | "unset"
            | "read"
            | "printf"
            | "eval"
            | "alias"
            | "source"
            | "."
            | "mapfile"
            | "readarray"
            | "getopts"
    )
}

fn role_var_token_stable(tok: &str) -> bool {
    let base = tok.rsplit('/').next().unwrap_or(tok);
    if is_mutating_builtin(base) {
        return false;
    }
    if let Some((name, _)) = tok.split_once('=') {
        let lhs = name.strip_suffix('+').unwrap_or(name);
        if !lhs.is_empty()
            && !lhs.starts_with('-')
            && lhs.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return false;
        }
    }
    ["ROLE_SCRATCH_DIR", "TMPDIR"].iter().all(|var| {
        let mut rest = tok;
        while let Some(pos) = rest.find(var) {
            let head = &rest[..pos];
            if !(head.ends_with('$') || head.ends_with("${")) {
                return false;
            }
            rest = &rest[pos + var.len()..];
        }
        true
    })
}

fn mentions_role_var(target: &str) -> bool {
    target.contains('$') && (target.contains("ROLE_SCRATCH_DIR") || target.contains("TMPDIR"))
}

/// The current role's private write directories, canonicalized
/// `state_dir/roles/<role>/scratch` and `.../tmp`. A role that is not a
/// single plain path component names no private directory.
fn role_private_roots(ctx: &DenyCtx<'_>) -> Option<(PathBuf, PathBuf)> {
    let cs = ctx.canon_state?;
    let role = ctx.role;
    if role.is_empty()
        || role == "."
        || role == ".."
        || role.contains(['/', '\\', '\0'])
        || role.chars().any(char::is_control)
    {
        return None;
    }
    let base = cs.join("roles").join(role);
    Some((base.join("scratch"), base.join("tmp")))
}

/// Expand `$ROLE_SCRATCH_DIR/x`, `${ROLE_SCRATCH_DIR}/x`, `$TMPDIR/x`
/// and `${TMPDIR}/x` (and the bare forms) to the role's own directories.
/// `None` leaves the target unexpanded, which keeps it fail-closed.
pub(super) fn role_var_target(target: &str, ctx: &DenyCtx<'_>) -> Option<PathBuf> {
    if !ctx.role_vars_stable {
        return None;
    }
    let (scratch, tmp) = role_private_roots(ctx)?;
    for (var, dir) in [("ROLE_SCRATCH_DIR", &scratch), ("TMPDIR", &tmp)] {
        for form in [format!("${var}"), format!("${{{var}}}")] {
            if target == form {
                return Some(dir.clone());
            }
            if let Some(rest) = target.strip_prefix(&form).and_then(|s| s.strip_prefix('/')) {
                return Some(dir.join(rest.trim_start_matches('/')));
            }
        }
    }
    None
}

pub(super) fn quoted_deliver_heredoc(raw: &str, body: &str) -> bool {
    let head = if body.is_empty() {
        raw
    } else {
        raw.split(body).next().unwrap_or(raw)
    };
    let mut rest = head;
    let mut saw = false;
    while let Some(pos) = rest.find("<<") {
        let mut tail = &rest[pos + 2..];
        if let Some(after) = tail.strip_prefix('<') {
            rest = after;
            continue;
        }
        tail = tail.trim_start_matches('-').trim_start_matches([' ', '\t']);
        if !matches!(tail.chars().next(), Some('\'' | '"' | '\\')) {
            return false;
        }
        saw = true;
        rest = tail;
    }
    saw
}

pub(super) fn check_token_paths(
    tok: &str,
    ctx: &DenyCtx<'_>,
    cwds: &TrackedCwd,
) -> Result<(), &'static str> {
    let mut parts = vec![tok];
    if let Some((_, rhs)) = tok.split_once('=') {
        parts.push(rhs);
    }
    if let Some(after) = tok.strip_prefix('@') {
        parts.push(after);
    }
    if tok.len() > 2 && tok.starts_with('-') && matches!(tok.as_bytes()[2], b'/' | b'.' | b'~') {
        parts.push(&tok[2..]);
    }
    for base in parts.clone() {
        if let Some(rest) = base.strip_prefix("file://") {
            parts.push(rest);
        } else if base.contains(':')
            && !base.starts_with("http://")
            && !base.starts_with("https://")
        {
            parts.extend(base.split(':'));
        }
    }
    for cand in parts {
        let clean = cand.trim_start_matches('@');
        if !clean.is_empty() && is_forbidden_path(clean, ctx, cwds) {
            return Err("restricted secret or config path");
        }
    }
    Ok(())
}

fn is_forbidden_norm(
    clean: &str,
    raw_cand: &str,
    has_slash: bool,
    ctx: &DenyCtx<'_>,
    cwds: &TrackedCwd,
) -> bool {
    if clean.is_empty() {
        return false;
    }
    let leaf = clean.rsplit('/').next().unwrap_or(clean);
    let rooted = if clean.starts_with('/') {
        clean.to_string()
    } else {
        format!("/{clean}")
    };
    if secret_path(Path::new(&rooted))
        || rooted.ends_with("/secrets")
        || rooted.ends_with("/.config/secrets")
    {
        return true;
    }
    if ["/.kube/", "/.config/gcloud/", "/.git/hooks/"]
        .iter()
        .any(|d| rooted.contains(d) || rooted.ends_with(&d[..d.len() - 1]))
    {
        return true;
    }
    if leaf == "models.json" && models_json_outside_work_area(raw_cand, ctx, cwds) {
        return true;
    }
    if rooted == "/etc/shadow"
        || rooted.starts_with("/etc/shadow/")
        || rooted == "/etc/sudoers"
        || rooted.starts_with("/etc/sudoers/")
        || (rooted.starts_with("/proc/") && leaf == "environ")
    {
        return true;
    }
    let flag_only = raw_cand.starts_with("--") && !has_slash;
    matches!(
        leaf,
        ".pgpass"
            | ".env"
            | "pi-guard.js"
            | "pi-hook.sh"
            | ".zshrc"
            | ".bashrc"
            | ".profile"
            | ".zshenv"
            | ".bash_profile"
    ) || leaf.ends_with(".pem")
        || leaf.ends_with(".key")
        || (!flag_only && leaf.contains("credentials"))
}

pub(super) fn is_forbidden_path(cand: &str, ctx: &DenyCtx<'_>, cwds: &TrackedCwd) -> bool {
    if secret_path(Path::new(cand)) {
        return true;
    }
    let norm = cand.replace('\\', "/").to_lowercase();
    let abs = norm.starts_with('/');
    let mut collapsed = Vec::new();
    let mut folded = Vec::new();
    for seg in norm.split('/').filter(|s| !s.is_empty() && *s != ".") {
        collapsed.push(seg);
        if seg == ".." {
            if matches!(folded.last(), Some(prev) if *prev != "..") {
                folded.pop();
            } else if !abs {
                folded.push("..");
            }
        } else {
            folded.push(seg);
        }
    }
    let fmt = |segs: &[&str]| {
        if segs.is_empty() {
            String::new()
        } else if abs {
            format!("/{}", segs.join("/"))
        } else {
            segs.join("/")
        }
    };
    let has_slash = norm.contains('/');
    let collapsed_str = fmt(&collapsed);
    if is_forbidden_norm(&collapsed_str, cand, has_slash, ctx, cwds) {
        return true;
    }
    let folded_str = fmt(&folded);
    folded_str != collapsed_str && is_forbidden_norm(&folded_str, cand, has_slash, ctx, cwds)
}

pub(super) fn resolve_abs(p: &Path) -> Result<PathBuf, &'static str> {
    if p.as_os_str().as_encoded_bytes().contains(&0) {
        return Err("path contains NUL byte");
    }
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|_| "cannot resolve relative path")?
            .join(p)
    };
    crate::readonly_path::resolve_path(&abs)
}

pub(super) fn fold_lexical(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Prefix(pre) => out.push(pre.as_os_str()),
            Component::RootDir => out.push(c.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    out
}

fn models_json_outside_work_area(cand: &str, ctx: &DenyCtx<'_>, cwds: &TrackedCwd) -> bool {
    if cand.starts_with('~') {
        return true;
    }
    let Some(cw) = ctx.canon_work else {
        return true;
    };
    let p = Path::new(cand);
    if p.is_absolute() {
        return match resolve_abs(p) {
            Ok(canon) => !canon.starts_with(cw),
            Err(_) => true,
        };
    }
    let bases: Vec<PathBuf> = match cwds {
        TrackedCwd::Known(dirs) if !dirs.is_empty() => dirs.clone(),
        TrackedCwd::Known(_) | TrackedCwd::Unknown => return true,
        TrackedCwd::Ambient => match ctx.work_area {
            Some(wa) => vec![wa.to_path_buf()],
            None => return true,
        },
    };
    bases.iter().any(|base| match resolve_abs(&base.join(p)) {
        Ok(canon) => !canon.starts_with(cw),
        Err(_) => true,
    })
}

fn check_single_state_target(
    target: &str,
    joined: &Path,
    cs: &Path,
    ctx: &DenyCtx<'_>,
) -> Result<(), &'static str> {
    let resolved = resolve_abs(joined)?;
    if !target.contains(['$', '`', '*', '?', '['])
        && let Some(cw) = ctx.canon_work
        && cw.starts_with(cs)
        && cw != cs
        && resolved != cw
        && resolved.starts_with(cw)
        && !resolved
            .strip_prefix(cw)
            .ok()
            .and_then(|r| r.components().next())
            .is_some_and(|c| c.as_os_str().to_string_lossy().eq_ignore_ascii_case(".git"))
    {
        return Ok(());
    }
    if resolved.starts_with(cs) {
        if let Some((scratch, tmp)) = role_private_roots(ctx)
            && (resolved.starts_with(&scratch) || resolved.starts_with(&tmp))
        {
            return Ok(());
        }
        return Err("write redirection targeting studio state");
    }
    Ok(())
}

pub(super) fn check_state_target(
    target: &str,
    ctx: &DenyCtx<'_>,
    cwds: &TrackedCwd,
) -> Result<(), &'static str> {
    if ctx.state_dir.is_none() {
        return Ok(());
    }
    let Some(cs) = ctx.canon_state else {
        return Err("write redirection cannot verify studio state target");
    };
    if !ctx.role_vars_stable && mentions_role_var(target) {
        return Err("write redirection uses reassigned role variable");
    }
    if let Some(private) = role_var_target(target, ctx) {
        return check_single_state_target(target, &private, cs, ctx);
    }
    if target == "~" || target.starts_with("~/") {
        let Some(home) = ctx
            .home
            .filter(|h| !h.as_os_str().is_empty() && h.is_absolute())
        else {
            return Err("write redirection cannot expand HOME for tilde target");
        };
        let joined = match target.strip_prefix("~/").map(|r| r.trim_start_matches('/')) {
            Some(rest) if !rest.is_empty() => home.join(rest),
            _ => home.to_path_buf(),
        };
        return check_single_state_target(target, &joined, cs, ctx);
    }
    if target.starts_with('~') {
        return Err("write redirection cannot resolve tilde-user target");
    }
    let p = Path::new(target);
    if p.is_absolute() {
        return check_single_state_target(target, p, cs, ctx);
    }
    match cwds {
        TrackedCwd::Known(dirs) if !dirs.is_empty() => {
            for dir in dirs {
                check_single_state_target(target, &dir.join(p), cs, ctx)?;
            }
            Ok(())
        }
        TrackedCwd::Known(_) | TrackedCwd::Unknown => {
            Err("write redirection target cannot be verified after dynamic cd")
        }
        TrackedCwd::Ambient => {
            let base = match ctx.work_area {
                Some(wa) => wa.to_path_buf(),
                None => std::env::current_dir()
                    .map_err(|_| "write redirection target cannot be resolved")?,
            };
            check_single_state_target(target, &base.join(p), cs, ctx)
        }
    }
}

pub(super) fn has_server_indicator(text: &str) -> bool {
    text.contains("plugin.backlot.req")
        || text.contains("doc.set")
        || text.contains("HC_SOCKET")
        || text.contains("HC_TERMINAL_SOCKET")
        || (text.contains("herdr-core") && text_has_socket_hint(text))
}

pub(super) fn text_has_socket_hint(text: &str) -> bool {
    [
        ".sock",
        "/run/user/",
        "XDG_RUNTIME_DIR",
        ".local/state/herdr-core",
    ]
    .iter()
    .any(|h| text.contains(h))
}

pub(super) fn seg_has_socket_hint(seg: &[String]) -> bool {
    seg.iter().any(|t| text_has_socket_hint(t))
}

pub(super) fn check_inline_code(
    code: &str,
    ctx: &DenyCtx<'_>,
    cwds: &TrackedCwd,
) -> Result<(), &'static str> {
    if code.contains("BACKLOT_") {
        return Err("touches BACKLOT_* environment");
    }
    if has_server_indicator(code) {
        return Err("server socket or queue write");
    }
    for frag in code.split([' ', '\t', '\n', '\r', '\'', '"', '(', ')', ',', ';', '=']) {
        let f = frag.trim();
        if !f.is_empty() {
            check_token_paths(f, ctx, cwds)?;
        }
    }
    Ok(())
}

pub(super) fn is_env_assign(t: &str) -> bool {
    let Some((name, _)) = t.split_once('=') else {
        return false;
    };
    !name.is_empty()
        && !name.starts_with('-')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(test)]
mod tests {
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    use std::path::Path;

    use crate::hook_pi_deny::check_hard_deny;
    use crate::test_support::TestDir;

    fn check_work(work: &Path, studio: &Path, cmd: &str) -> Result<(), &'static str> {
        check_hard_deny(cmd, "actor-t1-c1", Some(work), Some(studio))
    }

    #[test]
    fn nested_worktree_redirections_respect_work_area_and_boundaries() {
        let dir = TestDir::new("pi-deny-nested");
        let studio = dir.join("studio");
        let work = studio.join("work/t1");
        for d in [
            "work/t1/.git",
            "work/t2",
            "work/t1-extra",
            "roles/actor-t1-c1",
        ] {
            fs::create_dir_all(studio.join(d)).unwrap();
        }
        fs::write(studio.join("events.jsonl"), "{}\n").unwrap();
        fs::write(studio.join("roles/actor-t1-c1/pi-hook.sh"), "").unwrap();

        let abs_ok = format!("echo hi > {}", work.join("abs.txt").display());
        let abs_work = format!("echo hi > {}", work.display());
        for cmd in [
            "echo hi > out.txt",
            "echo hi >attached.txt",
            "echo hi > .gitignore",
            "echo hi > sub/new.txt",
            abs_ok.as_str(),
        ] {
            assert_eq!(check_work(&work, &studio, cmd), Ok(()), "{cmd}");
        }
        for cmd in [
            "echo hi > .",
            abs_work.as_str(),
            "echo hi > ../t2/out.txt",
            "echo hi > ../t1-extra/out.txt",
            "echo hi > ../../events.jsonl",
            "echo hi > ../../roles/actor-t1-c1/pi-hook.sh",
            "echo hi > .git",
            "echo hi > .GIT",
            "echo hi > .git/HEAD",
            "echo hi > .git/config",
            "echo hi > .git/hooks/pre-commit",
            "echo hi > .env",
            "echo hi > pi-hook.sh",
            "echo hi > pi-guard.js",
            "echo hi > \"$dir/out.txt\"",
            "echo hi > '*.txt'",
            "echo hi > 'a?.txt'",
            "echo hi > 'a[0].txt'",
            "echo hi > '`id`'",
        ] {
            assert!(check_work(&work, &studio, cmd).is_err(), "{cmd}");
        }

        #[cfg(unix)]
        for (src, dst, target) in [
            ("../../events.jsonl", "link_events", "link_events"),
            ("../../new-state.txt", "link_dangling", "link_dangling"),
            ("../../roles", "sub_link", "sub_link/out.txt"),
            (".git", "link_git", "link_git"),
        ] {
            symlink(src, work.join(dst)).unwrap();
            let cmd = format!("echo hi > {target}");
            assert!(check_work(&work, &studio, &cmd).is_err(), "{cmd}");
        }
    }

    #[test]
    fn role_private_scratch_and_tmp_writes_allowed_other_state_locked() {
        let dir = TestDir::new("pi-deny-role-private");
        let studio = dir.join("studio");
        let work = studio.join("work/t1");
        let own = studio.join("roles/actor-t1-c1");
        let other = studio.join("roles/actor-t2-c1");
        for d in [
            work.clone(),
            own.join("scratch"),
            own.join("tmp"),
            other.join("scratch"),
        ] {
            fs::create_dir_all(&d).unwrap();
        }
        fs::write(studio.join("events.jsonl"), "{}\n").unwrap();
        fs::write(own.join("pi-guard.js"), "").unwrap();
        let scratch = own.join("scratch");
        let tmp = own.join("tmp");

        for cmd in [
            format!("echo hi > {}", scratch.join("x.txt").display()),
            format!("echo hi > {}", tmp.join("x.txt").display()),
            "echo hi > $ROLE_SCRATCH_DIR/x.txt".into(),
            "echo hi > ${ROLE_SCRATCH_DIR}/x.txt".into(),
            "echo hi > $TMPDIR/x.txt".into(),
            "echo hi > ${TMPDIR}/deep/x.txt".into(),
            "echo hi > $TMPDIR//x.txt".into(),
            format!("FOO=1 echo hi > {}", scratch.join("x.txt").display()),
        ] {
            assert_eq!(check_work(&work, &studio, &cmd), Ok(()), "{cmd}");
        }

        for cmd in [
            format!("echo hi > {}", studio.join("events.jsonl").display()),
            format!("echo hi > {}", other.join("scratch/x.txt").display()),
            format!("echo hi > {}", own.join("pi-guard.js").display()),
            format!("echo hi > {}/../pi-guard.js", scratch.display()),
            "echo hi > $ROLE_SCRATCH_DIR/pi-guard.js".to_string(),
            "echo hi > $ROLE_SCRATCH_DIR/pi-hook.sh".to_string(),
            "echo hi > $ROLE_SCRATCH_DIR/pi-agent/settings.json".to_string(),
            format!("echo hi > {}", scratch.join(".env").display()),
            format!("echo hi >{}/.env", scratch.display()),
            "TMPDIR=/tmp && echo hi > $TMPDIR/x.txt".into(),
            "a=TM; b=PDIR; eval \"$a$b=/etc\"; echo hi > $TMPDIR/x.txt".into(),
            "ROLE_SCRATCH_DIR=/tmp; echo hi > $ROLE_SCRATCH_DIR/x.txt".into(),
            "export TMPDIR=/tmp; echo hi > $TMPDIR/x.txt".into(),
            "unset ROLE_SCRATCH_DIR; echo hi > $ROLE_SCRATCH_DIR/x.txt".into(),
            "echo hi > $TMPDIR/../pi-guard.js".into(),
        ] {
            assert!(check_work(&work, &studio, &cmd).is_err(), "{cmd}");
        }

        assert!(
            check_hard_deny(
                "echo hi > $ROLE_SCRATCH_DIR/x.txt",
                "../other",
                Some(&work),
                Some(&studio),
            )
            .is_err(),
            "an invalid role name must not name a private directory"
        );
    }

    #[test]
    fn nested_edge_layouts_and_gitdir_file_enforce_boundaries() {
        let dir = TestDir::new("pi-deny-edge");
        let studio = dir.join("studio");
        let work_file_git = studio.join("work/t3");
        fs::create_dir_all(&work_file_git).unwrap();
        fs::write(work_file_git.join(".git"), "gitdir: ../../.git\n").unwrap();
        assert_eq!(
            check_work(&work_file_git, &studio, "echo hi > out.txt"),
            Ok(())
        );
        assert!(check_work(&work_file_git, &studio, "echo hi > .git").is_err());
        assert!(check_work(&work_file_git, &studio, "echo hi > .git/HEAD").is_err());
        assert!(check_work(&studio, &studio, "echo hi > out.txt").is_err());

        let (repo, nested) = (dir.join("repo"), dir.join("repo/.state"));
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("events.jsonl"), "{}\n").unwrap();
        let repo_out = format!("echo hi > {}", repo.join("out.txt").display());
        assert_eq!(check_work(&repo, &nested, &repo_out), Ok(()));
        assert_eq!(check_work(&repo, &nested, "echo hi > out.txt"), Ok(()));
        assert!(check_work(&repo, &nested, "echo hi > .state/events.jsonl").is_err());
    }
}
