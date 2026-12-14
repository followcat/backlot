//! Argument and operand parsing for `ssh`, `scp`, and `rsync`.

use std::collections::BTreeSet;

use super::guard_remote::{normalize_host, record_operand};

pub(super) struct ParsedRemote {
    pub(super) no_connection: bool,
    pub(super) refusal: Option<&'static str>,
    pub(super) hosts: BTreeSet<String>,
    /// The words after an `ssh` destination: the command run remotely.
    pub(super) remote_command: Vec<String>,
}

impl ParsedRemote {
    fn new() -> Self {
        Self {
            no_connection: false,
            refusal: None,
            hosts: BTreeSet::new(),
            remote_command: Vec::new(),
        }
    }
}

pub(super) fn parse_ssh(args: &[String]) -> ParsedRemote {
    let mut out = ParsedRemote::new();
    let Some((at, dest)) = scan_ssh_args(args, &mut out, true) else {
        if out.refusal.is_none() && out.hosts.is_empty() {
            out.no_connection = true;
        }
        return out;
    };
    out.remote_command = args[at + 1..].to_vec();
    if let Some(host) = normalize_host(&dest) {
        out.hosts.insert(host);
    } else if out.refusal.is_none() && !out.no_connection {
        out.refusal = Some("malformed ssh destination");
    }
    out
}

/// Parse OpenSSH option tokens (`ssh` or nested `rsync -e "ssh ..."`),
/// returning the first positional destination and its index when
/// `expect_dest` is true.
fn scan_ssh_args(
    args: &[String],
    out: &mut ParsedRemote,
    expect_dest: bool,
) -> Option<(usize, String)> {
    const BOOL_OPTS: &str = "1246AaCfGgKkMNnqsTtVvXxYy";
    const VAL_OPTS: &str = "BbcDEeFIiJlmOopQRSWw";
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            return expect_dest
                .then(|| args.get(i + 1).map(|d| (i + 1, d.clone())))
                .flatten();
        }
        if !a.starts_with('-') || a == "-" {
            return Some((i, a.to_string()));
        }
        let mut chars = a[1..].chars();
        let mut step = 1;
        while let Some(c) = chars.next() {
            if matches!(c, 'L' | 'R' | 'D' | 'W' | 'w') && out.refusal.is_none() {
                out.refusal = Some("ssh tunnel/port forwarding");
            } else if matches!(c, 'M' | 'S') && out.refusal.is_none() {
                // `-M` enables a control master, `-S` picks its socket.
                out.refusal = Some("detaching from the role's tree");
            } else if c == 'f' && out.refusal.is_none() {
                out.refusal = Some("detaching from the role's tree");
            } else if c == 'F' && out.refusal.is_none() {
                out.refusal = Some("ssh alternate config");
            } else if c == 'I' && out.refusal.is_none() {
                out.refusal = Some("ssh shared library provider");
            } else if matches!(c, 'V' | 'G' | 'Q') {
                out.no_connection = true;
            }
            if VAL_OPTS.contains(c) {
                let tail = chars.as_str();
                let val = if !tail.is_empty() {
                    tail.to_string()
                } else {
                    step = 2;
                    match args.get(i + 1) {
                        Some(v) => v.clone(),
                        None => {
                            if out.refusal.is_none() {
                                out.refusal = Some("malformed ssh option");
                            }
                            return None;
                        }
                    }
                };
                if c == 'o' {
                    check_ssh_option(&val, out);
                } else if c == 'J' {
                    add_jump_list(&val, out);
                }
                break;
            }
            if !BOOL_OPTS.contains(c) && out.refusal.is_none() {
                out.refusal = Some("unknown ssh option");
            }
        }
        i += step;
    }
    None
}

fn check_ssh_option(raw: &str, out: &mut ParsedRemote) {
    let trimmed = raw.trim();
    let (key, val) = match trimmed.find(['=', ' ', '\t']) {
        Some(idx) => (
            trimmed[..idx].trim(),
            trimmed[idx + 1..]
                .trim_start_matches(['=', ' ', '\t'])
                .trim(),
        ),
        None => {
            if out.refusal.is_none() {
                out.refusal = Some("malformed ssh option");
            }
            return;
        }
    };
    let lower = key.to_ascii_lowercase();
    match lower.as_str() {
        "localforward"
        | "remoteforward"
        | "dynamicforward"
        | "tunnel"
        | "tunneldevice"
        | "streamlocalbindunlink" => {
            if out.refusal.is_none() {
                out.refusal = Some("ssh tunnel/port forwarding");
            }
        }
        "proxycommand" | "localcommand" | "permitlocalcommand" | "knownhostscommand" => {
            if out.refusal.is_none() {
                out.refusal = Some("ssh local command execution");
            }
        }
        "hostname"
        | "canonicaldomains"
        | "canonicalizehostname"
        | "canonicalizefallbacklocal"
        | "canonicalizemaxdots"
        | "canonicalizepermittedcnames"
        | "match"
        | "host" => {
            if out.refusal.is_none() {
                out.refusal = Some("ssh host redirection");
            }
        }
        "pkcs11provider" | "securitykeyprovider" => {
            if out.refusal.is_none() {
                out.refusal = Some("ssh shared library provider");
            }
        }
        "identityagent" => {
            if out.refusal.is_none() {
                out.refusal = Some("ssh identity agent override");
            }
        }
        "remotecommand" => {
            if out.refusal.is_none() {
                out.refusal = Some("ssh remote command override");
            }
        }
        "controlmaster" => {
            let v = val.to_ascii_lowercase();
            if matches!(v.as_str(), "yes" | "auto" | "autoask" | "ask") && out.refusal.is_none() {
                out.refusal = Some("detaching from the role's tree");
            }
        }
        "controlpath" => {
            if out.refusal.is_none() {
                out.refusal = Some("detaching from the role's tree");
            }
        }
        "forkafterauthentication" => {
            if !val.eq_ignore_ascii_case("no") && out.refusal.is_none() {
                out.refusal = Some("detaching from the role's tree");
            }
        }
        "controlpersist" => {
            if !val.eq_ignore_ascii_case("no") && out.refusal.is_none() {
                out.refusal = Some("detaching from the role's tree");
            }
        }
        "include" => {
            if out.refusal.is_none() {
                out.refusal = Some("ssh alternate config");
            }
        }
        "proxyjump" if !val.eq_ignore_ascii_case("none") && !val.is_empty() => {
            add_jump_list(val, out);
        }
        _ => {}
    }
}

fn add_jump_list(raw: &str, out: &mut ParsedRemote) {
    for part in raw.split(',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        if let Some(h) = normalize_host(p) {
            out.hosts.insert(h);
        } else if out.refusal.is_none() {
            out.refusal = Some("malformed ssh jump host");
        }
    }
}

pub(super) fn parse_sftp(args: &[String]) -> ParsedRemote {
    const BOOL_OPTS: &str = "46AaCfNpqrv";
    const VAL_OPTS: &str = "BbcDFiJloPRSsX";
    let mut out = ParsedRemote::new();
    let mut i = 0;
    let mut dest: Option<String> = None;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            dest = args.get(i + 1).cloned();
            break;
        }
        if !a.starts_with('-') || a == "-" {
            dest = Some(a.to_string());
            break;
        }
        let mut chars = a[1..].chars();
        let mut step = 1;
        while let Some(c) = chars.next() {
            if c == 'F' && out.refusal.is_none() {
                out.refusal = Some("ssh alternate config");
            } else if c == 'S' && out.refusal.is_none() {
                out.refusal = Some("transport program override");
            } else if c == 'D' && out.refusal.is_none() {
                out.refusal = Some("sftp local server command");
            }
            if VAL_OPTS.contains(c) {
                let tail = chars.as_str();
                let val = if !tail.is_empty() {
                    tail.to_string()
                } else {
                    step = 2;
                    match args.get(i + 1) {
                        Some(v) => v.clone(),
                        None => {
                            if out.refusal.is_none() {
                                out.refusal = Some("malformed sftp option");
                            }
                            return out;
                        }
                    }
                };
                if c == 'o' {
                    check_ssh_option(&val, &mut out);
                } else if c == 'J' {
                    add_jump_list(&val, &mut out);
                }
                break;
            }
            if !BOOL_OPTS.contains(c) && out.refusal.is_none() {
                out.refusal = Some("unknown sftp option");
            }
        }
        i += step;
    }
    let Some(dest) = dest else {
        if out.refusal.is_none() && out.hosts.is_empty() {
            out.no_connection = true;
        }
        return out;
    };
    match super::guard_remote::parse_operand_host(&dest, false) {
        Ok(Some(host)) => {
            out.hosts.insert(host);
        }
        Ok(None) => {
            if let Some(host) = normalize_host(&dest) {
                out.hosts.insert(host);
            } else if out.refusal.is_none() {
                out.refusal = Some("malformed sftp destination");
            }
        }
        Err(r) => {
            if out.refusal.is_none() {
                out.refusal = Some(r);
            }
        }
    }
    out
}

pub(super) fn parse_ssh_copy_id(args: &[String]) -> ParsedRemote {
    const BOOL_OPTS: &str = "fnsh?x";
    const VAL_OPTS: &str = "Fopt";
    let mut out = ParsedRemote::new();
    let mut i = 0;
    let mut dest: Option<String> = None;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            dest = args.get(i + 1).cloned();
            break;
        }
        if !a.starts_with('-') || a == "-" {
            dest = Some(a.to_string());
            break;
        }
        let mut chars = a[1..].chars();
        let mut step = 1;
        while let Some(c) = chars.next() {
            if c == 'F' && out.refusal.is_none() {
                out.refusal = Some("ssh alternate config");
            }
            if c == 'i' {
                if chars.as_str().is_empty()
                    && i + 2 < args.len()
                    && !args[i + 1].starts_with('-')
                {
                    step = 2;
                }
                continue;
            }
            if VAL_OPTS.contains(c) {
                let tail = chars.as_str();
                let val = if !tail.is_empty() {
                    tail.to_string()
                } else {
                    step = 2;
                    match args.get(i + 1) {
                        Some(v) => v.clone(),
                        None => {
                            if out.refusal.is_none() {
                                out.refusal = Some("malformed ssh-copy-id option");
                            }
                            return out;
                        }
                    }
                };
                if c == 'o' {
                    check_ssh_option(&val, &mut out);
                }
                break;
            }
            if !BOOL_OPTS.contains(c) && out.refusal.is_none() {
                out.refusal = Some("unknown ssh-copy-id option");
            }
        }
        i += step;
    }
    let Some(dest) = dest else {
        if out.refusal.is_none() && out.hosts.is_empty() {
            out.no_connection = true;
        }
        return out;
    };
    if let Some(host) = normalize_host(&dest) {
        out.hosts.insert(host);
    } else if out.refusal.is_none() {
        out.refusal = Some("malformed ssh-copy-id destination");
    }
    out
}

pub(super) fn parse_scp(args: &[String]) -> ParsedRemote {
    const BOOL_OPTS: &str = "346ABCdOpqrRsTvh";
    const VAL_OPTS: &str = "cDFiJloPSX";
    let mut out = ParsedRemote::new();
    let mut after_dd = false;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if !after_dd && a == "--" {
            after_dd = true;
            i += 1;
            continue;
        }
        if !after_dd && a.starts_with('-') && a.len() > 1 {
            let mut step = 1;
            let mut chars = a[1..].chars();
            while let Some(c) = chars.next() {
                if c == 'F' && out.refusal.is_none() {
                    out.refusal = Some("ssh alternate config");
                }
                if c == 'S' && out.refusal.is_none() {
                    out.refusal = Some("transport program override");
                }
                if VAL_OPTS.contains(c) {
                    let tail = chars.as_str();
                    let val = if !tail.is_empty() {
                        tail.to_string()
                    } else {
                        step = 2;
                        match args.get(i + 1) {
                            Some(v) => v.clone(),
                            None => {
                                if out.refusal.is_none() {
                                    out.refusal = Some("malformed scp option");
                                }
                                return out;
                            }
                        }
                    };
                    if c == 'o' {
                        check_ssh_option(&val, &mut out);
                    } else if c == 'J' {
                        add_jump_list(&val, &mut out);
                    }
                    break;
                }
                if !BOOL_OPTS.contains(c) && out.refusal.is_none() {
                    out.refusal = Some("unknown scp option");
                }
            }
            i += step;
            continue;
        }
        record_operand(a, false, &mut out);
        i += 1;
    }
    if out.hosts.is_empty() && out.refusal.is_none() {
        out.no_connection = true;
    }
    out
}

pub(super) fn parse_rsync(args: &[String]) -> ParsedRemote {
    const LONG_VAL_OPTS: &[&str] = &[
        "--port",
        "--address",
        "--bwlimit",
        "--exclude",
        "--exclude-from",
        "--include",
        "--include-from",
        "--files-from",
        "--filter",
        "--compare-dest",
        "--copy-dest",
        "--link-dest",
        "--temp-dir",
        "--partial-dir",
        "--backup-dir",
        "--suffix",
        "--log-file",
        "--outbuf",
        "--iconv",
        "--chown",
        "--usermap",
        "--groupmap",
        "--chmod",
        "--rsync-path",
        "--remote-option",
        "--block-size",
        "--modify-window",
        "--max-size",
        "--min-size",
        "--max-delete",
        "--timeout",
        "--contimeout",
        "--sockopts",
        "--skip-compress",
        "--password-file",
        "--protocol",
        "--out-format",
        "--info",
        "--debug",
    ];
    let mut out = ParsedRemote::new();
    let mut after_dd = false;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if !after_dd && a == "--" {
            after_dd = true;
            i += 1;
            continue;
        }
        if !after_dd && let Some(rsh) = a.strip_prefix("--rsh=") {
            check_rsync_rsh(rsh, &mut out);
            i += 1;
            continue;
        }
        if !after_dd && a == "--rsh" {
            match args.get(i + 1) {
                Some(v) => check_rsync_rsh(v, &mut out),
                None if out.refusal.is_none() => out.refusal = Some("malformed rsync option"),
                None => {}
            }
            i += 2;
            continue;
        }
        if !after_dd && a.starts_with("--") {
            i += if LONG_VAL_OPTS.contains(&a) { 2 } else { 1 };
            continue;
        }
        if !after_dd && a.starts_with('-') && a.len() > 1 {
            let mut step = 1;
            let mut chars = a[1..].chars();
            while let Some(c) = chars.next() {
                if matches!(c, 'e' | 'f' | 'M' | 'T' | 'B') {
                    let tail = chars.as_str();
                    let val = if !tail.is_empty() {
                        tail.to_string()
                    } else {
                        step = 2;
                        match args.get(i + 1) {
                            Some(v) => v.clone(),
                            None => {
                                if out.refusal.is_none() {
                                    out.refusal = Some("malformed rsync option");
                                }
                                return out;
                            }
                        }
                    };
                    if c == 'e' {
                        check_rsync_rsh(&val, &mut out);
                    }
                    break;
                }
            }
            i += step;
            continue;
        }
        record_operand(a, true, &mut out);
        i += 1;
    }
    if out.hosts.is_empty() && out.refusal.is_none() {
        out.no_connection = true;
    }
    out
}

fn check_rsync_rsh(cmd: &str, out: &mut ParsedRemote) {
    let Ok(parsed) = crate::guard_shell_lex::split_shell_segments_checked(cmd) else {
        if out.refusal.is_none() {
            out.refusal = Some("rsync custom rsh");
        }
        return;
    };
    if !parsed.nested.is_empty() || !parsed.heredocs.is_empty() || parsed.segments.len() != 1 {
        if out.refusal.is_none() {
            out.refusal = Some("rsync custom rsh");
        }
        return;
    }
    let seg = &parsed.segments[0];
    let Some(prog) = seg.first() else {
        if out.refusal.is_none() {
            out.refusal = Some("rsync custom rsh");
        }
        return;
    };
    if prog != "ssh" {
        if out.refusal.is_none() {
            out.refusal = Some("rsync custom rsh");
        }
        return;
    }
    if scan_ssh_args(&seg[1..], out, false).is_some() && out.refusal.is_none() {
        out.refusal = Some("unexpected positional in rsync -e ssh");
    }
}
