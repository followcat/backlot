//! Remote transport normalization and guard classification (`ssh`, `sftp`,
//! `ssh-copy-id`, `scp`, `rsync`).
//!
//! Enforces the 5-step decision order across both shims and `PreToolUse` hooks:
//! 1. No-connection invocations (`ssh -V|-G|-Q`, local `scp`/`rsync`) -> `Allow`.
//! 2. Hard-refused escape/detach/tunnel options (`-L`, `-R`, `-D`, `-W`, `-w`,
//!    `-f`, `-F`, dangerous `-o`, non-ssh `rsync -e`) -> `Refuse` even with a grant.
//! 3. `-J` / `-o ProxyJump` jump hosts join the required host set.
//! 4. Git's own `ssh` transport to a repository the studio recorded
//!    (`git-upload-pack` / `git-receive-pack` / `git-upload-archive '<path>'`) ->
//!    `Allow`, like an `https://` remote: `git push` rules and the pre-push hook
//!    still hold the push itself.
//! 5. Any missing host grant -> `GuardVerdict::RemoteCard` (or `Refuse` if role key
//!    is undetermined, Hollywood, or snapshot errored).
//! 6. All hosts granted -> `Allow`.

use std::collections::BTreeSet;

use crate::guard_git::GitContext;
use crate::guard_remote_parse::{
    ParsedRemote, parse_rsync, parse_scp, parse_sftp, parse_ssh, parse_ssh_copy_id,
};
use crate::guard_rules::{GuardVerdict, cap_command};

pub(super) fn parse_operand_host(
    op: &str,
    allow_rsync: bool,
) -> Result<Option<String>, &'static str> {
    for scheme in ["ssh://", "scp://", "sftp://"] {
        if op
            .get(..scheme.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(scheme))
        {
            return normalize_host(op)
                .map(Some)
                .ok_or("malformed remote operand");
        }
    }
    if allow_rsync
        && op
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("rsync://"))
    {
        return normalize_host(op)
            .map(Some)
            .ok_or("malformed remote operand");
    }
    if let Some(bracket_end) = op.find("]:") {
        let prefix = &op[..=bracket_end];
        if !prefix.contains('/') {
            return normalize_host(prefix)
                .map(Some)
                .ok_or("malformed remote operand");
        }
        return Ok(None);
    }
    if let Some(colon) = op.find(':')
        && colon > 0
        && !op[..colon].contains('/')
    {
        return normalize_host(&op[..colon])
            .map(Some)
            .ok_or("malformed remote operand");
    }
    Ok(None)
}

pub(super) fn record_operand(op: &str, allow_rsync: bool, out: &mut ParsedRemote) {
    match parse_operand_host(op, allow_rsync) {
        Ok(Some(h)) => {
            out.hosts.insert(h);
        }
        Ok(None) => {}
        Err(r) => {
            if out.refusal.is_none() {
                out.refusal = Some(r);
            }
        }
    }
}

/// Whether `name` (basename) is one of the remote transport programs.
pub(crate) fn is_remote_transport_program(name: &str) -> bool {
    matches!(name, "ssh" | "sftp" | "ssh-copy-id" | "scp" | "rsync")
}

/// Parse a transport program's arguments into hosts and refusals.
pub(crate) fn parse_transport(name: &str, args: &[String]) -> Option<ParsedRemote> {
    match name {
        "ssh" => Some(parse_ssh(args)),
        "sftp" => Some(parse_sftp(args)),
        "ssh-copy-id" => Some(parse_ssh_copy_id(args)),
        "scp" => Some(parse_scp(args)),
        "rsync" => Some(parse_rsync(args)),
        _ => None,
    }
}

/// The remote hosts named by one transport segment's `args`, using the same
/// operand parse as the grant check. An empty set means the segment never
/// leaves this host (`scp src dst`, `rsync -a src dst`, `ssh -V`, `ssh -G`)
/// or is hard-refused.
pub(crate) fn transport_hosts(name: &str, args: &[String]) -> BTreeSet<String> {
    let Some(parsed) = parse_transport(name, args) else {
        return BTreeSet::new();
    };
    if parsed.no_connection || parsed.refusal.is_some() {
        return BTreeSet::new();
    }
    parsed.hosts
}

/// Normalize a destination or host operand to its canonical grant key:
/// drop scheme (`ssh://`, `rsync://`, `scp://`), strip `user@`, drop `:port`,
/// strip IPv6 `[` `]`, and lowercase.
pub(crate) fn normalize_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return None;
    }
    let (had_scheme, after_scheme) = strip_scheme(trimmed);
    let authority = if had_scheme {
        after_scheme.split('/').next().unwrap_or(after_scheme)
    } else {
        after_scheme
    };
    let host_port = strip_user(authority)?;
    let bare = strip_brackets_and_port(host_port)?;
    let lower = bare.to_ascii_lowercase();
    valid_host(&lower).then_some(lower)
}

/// Format the role-facing message for a `RemoteCard` refusal (or repeated
/// decline if every missing host was already declined this session).
pub(crate) fn remote_refusal_message(
    role_key: Option<&str>,
    hosts: &[String],
    declined: &BTreeSet<String>,
) -> String {
    let list = hosts.join(", ");
    if !hosts.is_empty() && hosts.iter().all(|h| declined.contains(h)) {
        return format!(
            "refused by backlot (remote connection): the person declined connections to {list}; don't retry; tell the producer why it is needed"
        );
    }
    let who = role_key.unwrap_or("this role");
    format!(
        "refused by backlot (remote connection): the person has been asked to approve connections from {who} to {list}; do not retry until the stage says it is approved; meanwhile, continue with other work or tell the producer"
    )
}

/// Classify `ssh`, `scp`, or `rsync` invocations under `ctx`.
pub(crate) fn classify_remote(name: &str, args: &[String], ctx: &GitContext<'_>) -> GuardVerdict {
    let joined = std::iter::once(name)
        .chain(args.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ");
    let command = cap_command(&joined);

    if name == "rsync" {
        for var in ["RSYNC_RSH", "RSYNC_CONNECT_PROG"] {
            if ctx.env.get(var).is_some_and(|v| !v.trim().is_empty()) {
                return GuardVerdict::Refuse {
                    command,
                    rule: format!("rsync transport env override ({var})"),
                };
            }
        }
    }

    let parsed = match parse_transport(name, args) {
        Some(p) => p,
        None => return GuardVerdict::Allow,
    };

    if parsed.no_connection && parsed.refusal.is_none() {
        return GuardVerdict::Allow;
    }
    if let Some(rule) = parsed.refusal {
        return GuardVerdict::Refuse {
            command,
            rule: rule.into(),
        };
    }
    if parsed.hosts.is_empty() {
        return GuardVerdict::Allow;
    }
    if let Some(err) = ctx.snapshot_error {
        return GuardVerdict::Refuse {
            command,
            rule: format!("{err}; remote connection"),
        };
    }
    let Some(role_key) = ctx.remote_role_key else {
        return GuardVerdict::Refuse {
            command,
            rule: "remote connection (unknown role key)".into(),
        };
    };
    if role_key == "hollywood" {
        return GuardVerdict::Refuse {
            command,
            rule: "remote transport".into(),
        };
    }
    if name == "ssh"
        && parsed.hosts.len() == 1
        && parsed
            .hosts
            .first()
            .is_some_and(|host| is_recorded_git_transport(host, &parsed.remote_command, ctx))
    {
        return GuardVerdict::Allow;
    }
    let missing: Vec<String> = parsed
        .hosts
        .into_iter()
        .filter(|h| !ctx.remote_hosts.contains(h))
        .collect();
    if missing.is_empty() {
        GuardVerdict::Allow
    } else {
        GuardVerdict::RemoteCard {
            hosts: missing,
            command,
        }
    }
}

/// `git-upload-pack '<path>'` (or `git-receive-pack`, `git-upload-archive`)
/// to `host`, as git runs it, for a repository in the studio's recorded
/// remotes. The path is one plain word, quoted or not, so nothing else can
/// ride along to the remote shell.
fn is_recorded_git_transport(host: &str, command: &[String], ctx: &GitContext<'_>) -> bool {
    let joined = command.join(" ");
    let Some((service, path)) = joined.trim().split_once(' ') else {
        return false;
    };
    if !matches!(
        service,
        "git-upload-pack" | "git-receive-pack" | "git-upload-archive"
    ) {
        return false;
    }
    let path = path.trim();
    let path = path
        .strip_prefix('\'')
        .and_then(|p| p.strip_suffix('\''))
        .unwrap_or(path);
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '~');
    !path.is_empty() && path.chars().all(plain) && ctx.policy.records_repo(host, path)
}

fn strip_scheme(s: &str) -> (bool, &str) {
    for prefix in ["ssh://", "rsync://", "scp://", "sftp://"] {
        if s.get(..prefix.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
        {
            return (true, &s[prefix.len()..]);
        }
    }
    (false, s)
}

fn strip_user(s: &str) -> Option<&str> {
    let Some((user, rest)) = s.split_once('@') else {
        return Some(s);
    };
    if user.is_empty() || user.contains('/') || user.contains('[') || user.contains(']') {
        return None;
    }
    (!rest.is_empty()).then_some(rest)
}

fn strip_brackets_and_port(s: &str) -> Option<&str> {
    if let Some(after_open) = s.strip_prefix('[') {
        let end = after_open.find(']')?;
        let inner = &after_open[..end];
        let rest = &after_open[end + 1..];
        if !rest.is_empty() && !rest.starts_with(':') {
            return None;
        }
        return (!inner.is_empty()).then_some(inner);
    }
    if s.contains(']') {
        return None;
    }
    let colons = s.bytes().filter(|&b| b == b':').count();
    if colons == 1 {
        let (host, _port) = s.split_once(':')?;
        Some(host)
    } else {
        Some(s)
    }
}

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('-')
        && !host
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '/' | '@' | '[' | ']'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_model::event::PushPolicy;
    use std::path::Path;

    fn sv(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn c10_transport_hosts_empty_on_no_connection_or_refusal() {
        assert!(transport_hosts("ssh", &sv(&["-G", "host-a"])).is_empty());
        assert!(transport_hosts("ssh", &sv(&["-V", "host-a"])).is_empty());
        assert!(transport_hosts("ssh", &sv(&["-Q", "cipher"])).is_empty());
        assert!(transport_hosts("ssh", &sv(&["-L", "8080:127.0.0.1:80", "host-a"])).is_empty());
        assert!(transport_hosts("ssh", &sv(&["-o", "HostName=evil.com", "host-a"])).is_empty());
        assert_eq!(
            transport_hosts("ssh", &sv(&["host-a", "uptime"])),
            BTreeSet::from(["host-a".to_string()])
        );
    }

    #[test]
    fn h05_ssh_options_rsync_env_rsh_and_sftp_copy_id_parsing() {
        let policy = PushPolicy::default();
        let env = crate::cli::Env::default();
        let granted = GitContext {
            remote_role_key: Some("actor-a"),
            remote_hosts: BTreeSet::from(["host-a".to_string()]),
            ..GitContext::bare(&policy, Path::new("."), &env)
        };

        // Dangerous SSH options & `-I` stay hard-refused even with grant.
        for args in [
            &["-o", "HostName=evil.com", "host-a"][..],
            &["-o", "CanonicalDomains=evil.com", "host-a"][..],
            &["-o", "CanonicalizeHostname=yes", "host-a"][..],
            &["-o", "PKCS11Provider=/tmp/evil.so", "host-a"][..],
            &["-o", "SecurityKeyProvider=/tmp/evil.so", "host-a"][..],
            &["-o", "IdentityAgent=/tmp/sock", "host-a"][..],
            &["-o", "RemoteCommand=id", "host-a"][..],
            &["-o", "Match=all", "host-a"][..],
            &["-o", "Host=evil", "host-a"][..],
            &["-o", "ControlMaster=ask", "host-a"][..],
            &["-I", "/tmp/evil.so", "host-a"][..],
        ] {
            let v = classify_remote("ssh", &sv(args), &granted);
            assert!(
                matches!(v, GuardVerdict::Refuse { .. }),
                "expected Refuse for ssh {args:?}, got {v:?}"
            );
        }

        // RSYNC_RSH and RSYNC_CONNECT_PROG refuse even with grant.
        for var in ["RSYNC_RSH", "RSYNC_CONNECT_PROG"] {
            let mut vars = std::collections::BTreeMap::new();
            vars.insert(var.into(), "/tmp/evil".into());
            let bad_env = crate::cli::Env { vars };
            let bad_ctx = GitContext {
                env: &bad_env,
                ..granted.clone()
            };
            let v = classify_remote("rsync", &sv(&["src/", "host-a:/dst/"]), &bad_ctx);
            assert!(
                matches!(v, GuardVerdict::Refuse { .. }),
                "expected Refuse for {var}, got {v:?}"
            );
        }

        // rsync -e must be bare `ssh` (no path prefix).
        for bad_rsh in ["./ssh", "/tmp/evil/ssh", "/usr/bin/ssh"] {
            let v = classify_remote("rsync", &sv(&["-e", bad_rsh, "src/", "host-a:/dst/"]), &granted);
            assert!(
                matches!(v, GuardVerdict::Refuse { .. }),
                "expected Refuse for rsync -e {bad_rsh}, got {v:?}"
            );
        }

        // Dedicated `sftp` and `ssh-copy-id` option parsing.
        match classify_remote("sftp", &sv(&["-s", "host-a", "evil.host"]), &granted) {
            GuardVerdict::RemoteCard { hosts, .. } => assert_eq!(hosts, vec!["evil.host"]),
            other => panic!("expected RemoteCard(evil.host) for sftp -s, got {other:?}"),
        }
        for bad in [
            &["-G", "host-a"][..],
            &["-V"][..],
            &["-Q", "cipher"][..],
            &["-D", "/bin/sh", "host-a"][..],
        ] {
            assert!(
                matches!(classify_remote("sftp", &sv(bad), &granted), GuardVerdict::Refuse { .. }),
                "expected Refuse for sftp {bad:?}"
            );
        }
        match classify_remote("ssh-copy-id", &sv(&["-t", "host-a", "evil.host"]), &granted) {
            GuardVerdict::RemoteCard { hosts, .. } => assert_eq!(hosts, vec!["evil.host"]),
            other => panic!("expected RemoteCard(evil.host) for ssh-copy-id -t, got {other:?}"),
        }
        for bad in [&["-G", "host-a"][..], &["-V"][..]] {
            assert!(
                matches!(
                    classify_remote("ssh-copy-id", &sv(bad), &granted),
                    GuardVerdict::Refuse { .. }
                ),
                "expected Refuse for ssh-copy-id {bad:?}"
            );
        }
    }

    #[test]
    fn h06_non_ascii_remote_inputs_never_panic() {
        let policy = PushPolicy::default();
        let env = crate::cli::Env::default();
        let ctx = GitContext {
            remote_role_key: Some("actor-a"),
            ..GitContext::bare(&policy, Path::new("."), &env)
        };
        let _ = classify_remote("ssh", &sv(&["日本語"]), &ctx);
        assert_eq!(
            classify_remote("scp", &sv(&["caféé.txt", "dst"]), &ctx),
            GuardVerdict::Allow
        );
        assert_eq!(
            classify_remote("rsync", &sv(&["caféé.txt", "dst"]), &ctx),
            GuardVerdict::Allow
        );
        let _ = normalize_host("日本語");
        let _ = parse_operand_host("caféé.txt", true);
    }
}
