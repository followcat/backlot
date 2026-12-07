//! Git's own `ssh` transport to a repository the studio recorded passes the
//! remote-connection guard without a card; anything else on the same host
//! still needs one.

use std::path::Path;

use backlot_model::event::PushPolicy;
use backlot_model::push_policy::RecordedRemote;

use crate::cli::Env;
use crate::guard_git::GitContext;
use crate::guard_rules::GuardVerdict;
use crate::guard_shell::classify_command_line_with_ctx;

fn policy() -> PushPolicy {
    let remote = |name: &str, url: &str| RecordedRemote {
        repo: None,
        name: name.into(),
        url: url.into(),
    };
    PushPolicy {
        remotes: vec![
            remote("origin", "https://github.com/acme/acme-shop.git"),
            remote("upstream", "git@github.com:acme/blog.git"),
        ],
        ..PushPolicy::default()
    }
}

fn verdict(cmd: &str, role: &str) -> GuardVerdict {
    let policy = policy();
    let env = Env::default();
    let ctx = GitContext {
        remote_role_key: Some(role),
        ..GitContext::bare(&policy, Path::new("."), &env)
    };
    classify_command_line_with_ctx(cmd, &ctx).verdict
}

#[test]
fn git_transport_to_a_recorded_repository_needs_no_card() {
    for cmd in [
        // As git runs it: one argument holding the service and the quoted path.
        "ssh -o SendEnv=GIT_PROTOCOL git@github.com \"git-upload-pack 'acme/acme-shop.git'\"",
        "ssh -o SendEnv=GIT_PROTOCOL git@github.com git-upload-pack 'acme/acme-shop.git'",
        "ssh git@github.com \"git-receive-pack 'acme/acme-shop.git'\"",
        "ssh -p 22 git@GitHub.com \"git-upload-pack '/acme/blog.git'\"",
        "ssh git@github.com \"git-upload-archive 'acme/blog'\"",
        "ssh -4 git@github.com git-upload-pack acme/acme-shop",
    ] {
        assert_eq!(verdict(cmd, "actor-a"), GuardVerdict::Allow, "{cmd}");
    }
}

#[test]
fn anything_else_on_the_host_still_needs_a_connection_card() {
    for cmd in [
        "ssh git@github.com \"git-upload-pack 'acme/other.git'\"",
        "ssh git@gitlab.com \"git-upload-pack 'acme/acme-shop.git'\"",
        "ssh git@github.com \"git-upload-pack 'acme/acme-shop.git'; touch x\"",
        "ssh git@github.com \"git-upload-pack 'acme/acme-shop.git' extra\"",
        "ssh git@github.com \"git-upload-pack 'acme/acme shop.git'\"",
        "ssh git@github.com uptime",
        "ssh git@github.com",
        "ssh -J host-b git@github.com \"git-upload-pack 'acme/acme-shop.git'\"",
    ] {
        assert!(
            matches!(verdict(cmd, "actor-a"), GuardVerdict::RemoteCard { .. }),
            "{cmd}: {:?}",
            verdict(cmd, "actor-a")
        );
    }
}

#[test]
fn hard_refusals_and_hollywood_still_hold_for_git_transport() {
    for cmd in [
        "ssh -L 1:a:2 git@github.com \"git-upload-pack 'acme/acme-shop.git'\"",
        "ssh -o ProxyCommand=nc git@github.com \"git-upload-pack 'acme/acme-shop.git'\"",
    ] {
        assert!(
            matches!(verdict(cmd, "actor-a"), GuardVerdict::Refuse { .. }),
            "{cmd}"
        );
    }
    assert!(matches!(
        verdict(
            "ssh git@github.com \"git-upload-pack 'acme/acme-shop.git'\"",
            "hollywood"
        ),
        GuardVerdict::Refuse { .. }
    ));
}
