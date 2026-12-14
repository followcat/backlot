//! Classification, hard-refusal, wrapper, multi-host/jump, and fail-closed
//! tests for remote transport (`ssh`, `scp`, `rsync`).

use std::collections::BTreeSet;
use std::path::Path;

use backlot_model::event::PushPolicy;

use crate::cli::Env;
use crate::guard_git::GitContext;
use crate::guard_remote::{normalize_host, remote_refusal_message};
use crate::guard_rules::{GuardVerdict, cap_command};
use crate::guard_shell::classify_command_line_with_ctx;

fn ctx_with<'a>(
    policy: &'a PushPolicy,
    env: &'a Env,
    role_key: Option<&'a str>,
    hosts: &[&str],
) -> GitContext<'a> {
    GitContext {
        remote_role_key: role_key,
        remote_hosts: hosts.iter().map(|s| (*s).to_string()).collect(),
        ..GitContext::bare(policy, Path::new("."), env)
    }
}

#[test]
fn host_normalization_strips_scheme_user_port_path_and_brackets() {
    assert_eq!(normalize_host("host-a").as_deref(), Some("host-a"));
    assert_eq!(normalize_host("HOST-A").as_deref(), Some("host-a"));
    assert_eq!(normalize_host("alice@HOST-A").as_deref(), Some("host-a"));
    assert_eq!(
        normalize_host("ssh://alice@HOST-A:2222").as_deref(),
        Some("host-a")
    );
    assert_eq!(
        normalize_host("rsync://Alice@Host-A:873/mod/sub").as_deref(),
        Some("host-a")
    );
    assert_eq!(normalize_host("[::1]").as_deref(), Some("::1"));
    assert_eq!(normalize_host("alice@[::1]:2222").as_deref(), Some("::1"));
    assert_eq!(
        normalize_host("[2001:DB8::1]").as_deref(),
        Some("2001:db8::1")
    );
}

#[test]
fn classification_table_before_and_after_grants() {
    let policy = PushPolicy::default();
    let env = Env::default();

    // No-connection invocations are Allow even with zero grants.
    for cmd in [
        "ssh -V",
        "ssh -G host-a",
        "ssh -Q cipher",
        "scp a.txt b.txt",
        "rsync -av ./src ./dst",
        "rsync -av ./a:b /tmp/c:d",
    ] {
        let ctx = ctx_with(&policy, &env, Some("actor-a"), &[]);
        assert_eq!(
            classify_command_line_with_ctx(cmd, &ctx).verdict,
            GuardVerdict::Allow,
            "expected Allow for `{cmd}` without grant"
        );
    }

    // Remote invocations require a grant for the normalized host, and pass once granted.
    let cases = [
        ("ssh host-a uptime", "host-a"),
        ("ssh alice@host-a -p 2222 id", "host-a"),
        ("ssh host-a", "host-a"),
        ("scp f alice@host-a:/x", "host-a"),
        ("scp -P 2 host-a:/a .", "host-a"),
        ("rsync -av d/ host-a:/x", "host-a"),
        ("sftp host-a", "host-a"),
        ("sftp alice@host-a:dir", "host-a"),
        ("ssh-copy-id alice@host-a", "host-a"),
        ("rsync host-a::mod/ d", "host-a"),
        ("rsync rsync://host-a/m d", "host-a"),
        ("rsync -e 'ssh -p 2' d host-a:/x", "host-a"),
        ("sshpass -e ssh host-a uptime", "host-a"),
        ("sshpass -p secret ssh host-a id", "host-a"),
        ("sshpass -f /tmp/pw scp a host-a:/tmp/", "host-a"),
        ("sshpass -d 3 rsync -av d/ host-a:/dst/", "host-a"),
        ("env X=1 timeout 5 ssh host-a uptime", "host-a"),
        ("nice -n 5 nohup command -p ssh host-a id", "host-a"),
        ("ssh [::1] uptime", "::1"),
        ("ssh -p 2222 Alice@HOST-A uname -a", "host-a"),
        ("rsync -e ssh src/ [::1]:/dst/", "::1"),
    ];
    for (cmd, want_host) in cases {
        let ungranted = ctx_with(&policy, &env, Some("actor-a"), &[]);
        match classify_command_line_with_ctx(cmd, &ungranted).verdict {
            GuardVerdict::RemoteCard { hosts, .. } => {
                assert_eq!(hosts, vec![want_host.to_string()], "for `{cmd}`");
            }
            other => panic!("expected RemoteCard for `{cmd}`, got {other:?}"),
        }
        let granted = ctx_with(&policy, &env, Some("actor-a"), &[want_host]);
        assert_eq!(
            classify_command_line_with_ctx(cmd, &granted).verdict,
            GuardVerdict::Allow,
            "expected Allow for `{cmd}` once `{want_host}` is granted"
        );
    }
}

#[test]
fn dangerous_options_stay_hard_refused_even_with_grant() {
    let policy = PushPolicy::default();
    let env = Env::default();
    let granted = ctx_with(&policy, &env, Some("actor-a"), &["host-a", "jump"]);

    for cmd in [
        "ssh -L 8080:localhost:80 host-a id",
        "ssh -R 9000:localhost:90 host-a id",
        "ssh -D 1080 host-a id",
        "ssh -W host-b:22 host-a",
        "ssh -w 0:0 host-a",
        "ssh -f host-a sleep 10",
        "ssh -F /tmp/ssh_cfg host-a id",
        "ssh -o ProxyCommand='nc host-b 22' host-a id",
        "ssh -oLocalCommand='id' host-a id",
        "ssh -o 'PermitLocalCommand yes' host-a id",
        "ssh -o KnownHostsCommand=/bin/true host-a id",
        "ssh -o ControlMaster=yes host-a id",
        "ssh -o 'ControlPersist 10m' host-a id",
        "ssh -o ControlMaster=auto host-a id",
        "ssh -M host-a id",
        "ssh -S /tmp/s host-a id",
        "ssh -o ControlPath=/tmp/s host-a id",
        "ssh -o ForkAfterAuthentication=yes host-a id",
        "ssh -o 'ForkAfterAuthentication yes' host-a id",
        "ssh -o Include=/tmp/extra.conf host-a id",
        "ssh -o LocalForward='8080 localhost:80' host-a id",
        "ssh -o RemoteForward=9000:localhost:90 host-a id",
        "ssh -o DynamicForward=1080 host-a id",
        "ssh -o Tunnel=yes host-a id",
        "ssh -o TunnelDevice=0:0 host-a id",
        "ssh -o StreamLocalBindUnlink=yes host-a id",
        "scp -F /tmp/ssh_cfg f host-a:/x",
        "scp -S /tmp/x f host-a:/x",
        "scp -o ProxyCommand=nc f host-a:/x",
        "rsync -e 'ssh -R 1:x:2' d host-a:/x",
        "rsync -e 'sh -c id' d host-a:/x",
    ] {
        let v = classify_command_line_with_ctx(cmd, &granted).verdict;
        assert!(
            matches!(v, GuardVerdict::Refuse { .. }),
            "expected hard Refuse with grant for `{cmd}`, got {v:?}"
        );
    }

    // `ssh -V` stays a no-connection query, and a local scp stays local.
    for cmd in ["ssh -V", "scp a.txt b.txt"] {
        assert_eq!(
            classify_command_line_with_ctx(cmd, &granted).verdict,
            GuardVerdict::Allow,
            "`{cmd}` must stay allowed"
        );
    }

    // Remote flags AFTER destination belong to the remote command and stay allowed when granted.
    assert_eq!(
        classify_command_line_with_ctx("ssh host-a grep -f pattern /tmp/log", &granted).verdict,
        GuardVerdict::Allow
    );
}

#[test]
fn multiple_hosts_and_jump_hosts_check_missing_only() {
    let policy = PushPolicy::default();
    let env = Env::default();

    // Only host-a granted -> -J jump host-a still asks for `jump`.
    let partial = ctx_with(&policy, &env, Some("actor-a"), &["host-a"]);
    match classify_command_line_with_ctx("ssh -J alice@jump host-a id", &partial).verdict {
        GuardVerdict::RemoteCard { hosts, .. } => assert_eq!(hosts, vec!["jump"]),
        other => panic!("expected RemoteCard naming jump, got {other:?}"),
    }
    match classify_command_line_with_ctx("ssh -o ProxyJump=jump host-a id", &partial).verdict {
        GuardVerdict::RemoteCard { hosts, .. } => assert_eq!(hosts, vec!["jump"]),
        other => panic!("expected RemoteCard naming jump, got {other:?}"),
    }
    let both = ctx_with(&policy, &env, Some("actor-a"), &["host-a", "jump"]);
    assert_eq!(
        classify_command_line_with_ctx("ssh -J alice@jump host-a id", &both).verdict,
        GuardVerdict::Allow
    );

    // Two remote operands in scp list both missing hosts.
    let none = ctx_with(&policy, &env, Some("actor-a"), &[]);
    match classify_command_line_with_ctx("scp a:/x b:/y", &none).verdict {
        GuardVerdict::RemoteCard { hosts, .. } => {
            assert_eq!(hosts, vec!["a".to_string(), "b".to_string()]);
        }
        other => panic!("expected RemoteCard naming a and b, got {other:?}"),
    }
}

#[test]
fn unknown_role_key_hollywood_and_snapshot_error_fail_closed() {
    let policy = PushPolicy::default();
    let env = Env::default();

    let unknown = ctx_with(&policy, &env, None, &[]);
    assert!(matches!(
        classify_command_line_with_ctx("ssh host-a id", &unknown).verdict,
        GuardVerdict::Refuse { .. }
    ));

    let hollywood = ctx_with(&policy, &env, Some("hollywood"), &["host-a"]);
    assert!(matches!(
        classify_command_line_with_ctx("ssh host-a id", &hollywood).verdict,
        GuardVerdict::Refuse { .. }
    ));

    let errored = GitContext {
        snapshot_error: Some("missing snapshot"),
        ..ctx_with(&policy, &env, Some("actor-a"), &["host-a"])
    };
    assert!(matches!(
        classify_command_line_with_ctx("ssh host-a id", &errored).verdict,
        GuardVerdict::Refuse { .. }
    ));
}

#[test]
fn refusal_message_follows_contract_without_suggesting_workarounds() {
    let declined = BTreeSet::new();
    let msg = remote_refusal_message(Some("actor-a"), &["host-a".into()], &declined);
    assert!(
        msg.contains("the person has been asked to approve connections from actor-a to host-a")
    );
    assert!(msg.contains("do not retry until the stage says it is approved"));
    assert!(msg.contains("continue with other work or tell the producer"));
    assert!(!msg.contains("ask --run"));
    assert!(!msg.contains("by hand"));

    let declined_set = BTreeSet::from(["host-a".to_string()]);
    let declined_msg = remote_refusal_message(Some("actor-a"), &["host-a".into()], &declined_set);
    assert!(declined_msg.contains("the person declined connections to host-a"));
    assert!(declined_msg.contains("don't retry"));
    assert!(declined_msg.contains("tell the producer why it is needed"));
}

#[test]
fn cap_command_redacts_secrets_and_preserves_ssh_port() {
    let cases = [
        (
            "sshpass -p S3cret ssh root@192.0.2.10 uptime",
            "sshpass -p *** ssh root@192.0.2.10 uptime",
        ),
        (
            "sshpass -p 'S3cret pass' ssh root@192.0.2.10 uptime",
            "sshpass -p *** ssh root@192.0.2.10 uptime",
        ),
        (
            "sshpass -pS3cret ssh -p 2222 host-a uptime",
            "sshpass -p*** ssh -p 2222 host-a uptime",
        ),
        (
            "ssh -p 2222 root@192.0.2.10 uptime",
            "ssh -p 2222 root@192.0.2.10 uptime",
        ),
        (
            "SSHPASS=S3cret sshpass -e ssh host-a uptime",
            "SSHPASS=*** sshpass -e ssh host-a uptime",
        ),
        (
            "env db_password='p w' API_KEY=\"k 2\" tok_token=t9 AUTH_PASSWD=a SECRET_X=b cmd",
            "env db_password=*** API_KEY=*** tok_token=*** AUTH_PASSWD=*** SECRET_X=*** cmd",
        ),
        (
            "scp ssh://alice:S3cret@host-a:2222/a rsync://bob:pw2@host-b/m",
            "scp ssh://***@host-a:2222/a rsync://***@host-b/m",
        ),
        (
            "ssh ssh://alice@host-a uptime",
            "ssh ssh://alice@host-a uptime",
        ),
        (
            "curl --password S3cret --passwd=S2 --token 't 3' --secret=S4 --api-key \"k 5\" https://example.com",
            "curl --password *** --passwd=*** --token *** --secret=*** --api-key *** https://example.com",
        ),
        (
            "bash -c \"SSHPASS=S3cret sshpass -p S2 ssh -p 2222 host-a uptime\"",
            "bash -c \"SSHPASS=*** sshpass -p *** ssh -p 2222 host-a uptime\"",
        ),
        (
            "timeout 5 env --unset=HOME SSHPASS=S3cret sshpass -ep'pw s' ssh -p 2222 host-a",
            "timeout 5 env --unset=HOME SSHPASS=*** sshpass -ep*** ssh -p 2222 host-a",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(cap_command(input), expected, "input={input}");
    }
    let argv = [
        "SSHPASS=S3cret",
        "sshpass",
        "-p",
        "S2",
        "ssh",
        "-p",
        "2222",
        "ssh://alice:S3@host-a",
        "--token",
        "T9",
    ]
    .into_iter()
    .map(String::from)
    .collect::<Vec<_>>();
    assert_eq!(
        backlot_model::redact::redact_argv(&argv),
        vec![
            "SSHPASS=***",
            "sshpass",
            "-p",
            "***",
            "ssh",
            "-p",
            "2222",
            "ssh://***@host-a",
            "--token",
            "***",
        ]
    );
}
