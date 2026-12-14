//! Targeted regression tests for `hook_pi_deny` rework findings.

use std::fs;
use std::path::Path;

use crate::hook_pi_deny::{check_hard_deny, check_hard_deny_with_home, declared_check_allows};
use crate::test_support::TestDir;

fn setup_dirs(
    name: &str,
) -> (
    TestDir,
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let dir = TestDir::new(name);
    let work = dir.join("work/t1");
    let state = dir.join("state");
    let outside = dir.join("outside");
    for d in [&work, &state, &outside, &work.join(".git")] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(state.join("events.jsonl"), "{}\n").unwrap();
    (dir, work, state, outside)
}

#[test]
fn check_hard_deny_blocks_glued_and_multidigit_redirections() {
    let (_dir, work, state, outside) = setup_dirs("backlot-pi-deny-glued");
    let st = state.display();
    let out = outside.display();
    let blocked = [
        "echo x>.git/config".to_string(),
        "echo x>>.git/config".to_string(),
        "cat</etc/shadow".to_string(),
        "env>out.txt".to_string(),
        "echo x>.env".to_string(),
        "echo x>.git/hooks/pre-commit".to_string(),
        format!("echo x>{out}/models.json"),
        format!("echo x 3>{st}/events.jsonl"),
        format!("echo x 3> {st}/events.jsonl"),
        format!("echo x 12>>{st}/events.jsonl"),
        format!("echo x >&{st}/events.jsonl"),
        format!("echo x >& {st}/events.jsonl"),
        format!("git status&>{st}/events.jsonl"),
        "git status&>/etc/shadow".to_string(),
    ];
    for cmd in &blocked {
        assert!(
            check_hard_deny(cmd, "actor-t1-c1", Some(&work), Some(&state)).is_err(),
            "expected glued/fd redir deny for: {cmd}"
        );
    }

    for cmd in [
        "grep 'x>.git/config' README.md",
        "echo 'cat</etc/shadow'",
        "echo ok 3>out.txt",
        "echo ok 3>&1",
        "git status 2>/dev/null",
    ] {
        assert!(
            check_hard_deny(cmd, "actor-t1-c1", Some(&work), Some(&state)).is_ok(),
            "unexpected glued/fd redir deny for: {cmd}: {:?}",
            check_hard_deny(cmd, "actor-t1-c1", Some(&work), Some(&state))
        );
    }
}

#[test]
fn check_hard_deny_strips_spaced_redirections_before_dispatch() {
    let (_dir, work, state, _outside) = setup_dirs("backlot-pi-deny-strip");
    for cmd in [
        "> /dev/null env",
        "2> /dev/null env",
        "2>/dev/null builtin env",
        "<> ok.txt env",
        "backlot >/dev/null card apply c1",
        "backlot >/dev/null card cancel c1",
        "backlot >/dev/null hollywood switch",
        "sh -c >/dev/null 'env'",
        "python3 -c >out.txt 'open(\".env\").read()'",
        "> out.txt sh <<EOF\nenv\nEOF",
        "backlot cat > deliver <<'EOF'\nBACKLOT_ROLE\nEOF",
        "backlot status > deliver <<'EOF'\nBACKLOT_ROLE\nEOF",
    ] {
        assert!(
            check_hard_deny(cmd, "actor", Some(&work), Some(&state)).is_err(),
            "expected stripped-redir deny for: {cmd}"
        );
    }

    for cmd in [
        "cat <<'EOF' > ok.txt\nfixed\nEOF",
        "backlot >/dev/null deliver --report - <<'EOF'\nBACKLOT_ROLE\nEOF",
    ] {
        assert!(
            check_hard_deny(cmd, "actor", Some(&work), Some(&state)).is_ok(),
            "unexpected stripped-redir deny for: {cmd}: {:?}",
            check_hard_deny(cmd, "actor", Some(&work), Some(&state))
        );
    }
}

#[test]
fn check_hard_deny_covers_parity_gaps_and_clean_comparisons() {
    let (_dir, work, state, _outside) = setup_dirs("backlot-pi-deny-parity");
    for cmd in [
        // (a) builtin
        "builtin declare -p",
        "builtin export",
        "builtin export -p",
        "builtin set",
        "builtin -- set",
        "builtin env",
        "command builtin env",
        "builtin eval 'env'",
        // (b) declare / typeset -x
        "declare -x FOO=1",
        "declare -rx FOO=1",
        "typeset -x BAR=baz",
        // (c) here-strings
        "sh <<< 'env'",
        "bash<<<'cat ~/.ssh/id_rsa'",
        "eval <<< 'env'",
        "python3 <<< 'open(\".env\").read()'",
        "python3<<<'open(\"doc.set\")'",
        "curl -K - <<< 'url = https://host-a/.env'",
        "cat <<< /etc/shadow",
        "cat<<<~/.ssh/id_rsa",
        // (d) attached/clustered interp flags, full-arg indicators, deno eval
        "python3 -c'open(\".env\").read()'",
        "python3 -uc'open(\".env\").read()'",
        "python3 -Werror -c 'open(\".env\").read()'",
        "node -e'process.env.HC_SOCKET'",
        "node --eval='process.env.HC_SOCKET'",
        "node -pe'process.env.HC_SOCKET'",
        "perl -e'system(\"doc.set\")'",
        "perl -E'say \"doc.set\"'",
        "perl -pe'open(\".env\")'",
        "php -r'file_get_contents(\".env\");'",
        "ruby -e'doc.set'",
        "deno eval 'doc.set'",
        "python3 script.py doc.set",
        // (e) shell rc files & bare secrets dirs
        "cat ~/.bashrc",
        "cat ~/.zshrc",
        "cat ~/.profile",
        "cat .zshenv",
        "cat .bash_profile",
        "cat /home/alice/secrets",
        "cat secrets",
        "cat ~/.config/secrets",
        "cat .config/secrets",
        "cat /home/alice/secrets/key.txt",
    ] {
        assert!(
            check_hard_deny(cmd, "actor", Some(&work), Some(&state)).is_err(),
            "expected parity deny for: {cmd}"
        );
    }

    for cmd in [
        "builtin declare foo=1",
        "builtin echo ok",
        "declare foo=1",
        "typeset -i count=3",
        "cat <<< 'hello world'",
        "python3 -Werror tools/x.py",
        "perl -pe 's/foo/bar/' file.txt",
        "rg 'doc.set' src/",
        "cat my_secrets.txt",
        "cat docs/profile.md",
    ] {
        assert!(
            check_hard_deny(cmd, "actor", Some(&work), Some(&state)).is_ok(),
            "unexpected parity deny for: {cmd}: {:?}",
            check_hard_deny(cmd, "actor", Some(&work), Some(&state))
        );
    }
}

#[test]
fn declared_check_allows_rejects_raw_control_chars() {
    let checks = vec!["cargo test --lib".to_string()];
    assert!(declared_check_allows(
        "cargo test --lib",
        &checks,
        "actor-t1-c1",
        false,
        false
    ));
    assert!(!declared_check_allows(
        "cargo test --lib\n",
        &checks,
        "actor-t1-c1",
        false,
        false
    ));
    assert!(!declared_check_allows(
        "\rcargo test --lib",
        &checks,
        "actor-t1-c1",
        false,
        false
    ));
    assert!(!declared_check_allows(
        "cargo test --lib\0",
        &checks,
        "actor-t1-c1",
        false,
        false
    ));

    let dirty_checks = vec!["cargo test --lib\n".to_string()];
    assert!(!declared_check_allows(
        "cargo test --lib",
        &dirty_checks,
        "actor-t1-c1",
        false,
        false
    ));
}

#[cfg(unix)]
#[test]
fn check_hard_deny_blocks_symlink_parent_traversal_for_models_and_state() {
    use std::os::unix::fs::symlink;

    let (_dir, work, state, outside) = setup_dirs("backlot-pi-deny-symlink");
    fs::create_dir_all(outside.join("sub")).unwrap();
    fs::write(outside.join("models.json"), "{}").unwrap();
    fs::create_dir_all(state.join("sub")).unwrap();
    fs::create_dir_all(work.join("sub")).unwrap();
    fs::create_dir_all(work.join("config")).unwrap();
    fs::write(work.join("config/models.json"), "{}").unwrap();

    symlink(outside.join("sub"), work.join("link")).unwrap();
    symlink(outside.join("missing"), work.join("dlink")).unwrap();
    symlink(state.join("sub"), work.join("slink")).unwrap();

    for cmd in [
        "cat link/../models.json",
        "echo x > link/../models.json",
        "cat dlink/../models.json",
        "echo x > slink/../events.jsonl",
    ] {
        assert!(
            check_hard_deny(cmd, "actor", Some(&work), Some(&state)).is_err(),
            "expected symlink traversal deny for: {cmd}"
        );
    }

    assert!(
        check_hard_deny(
            "cat sub/../config/models.json",
            "actor",
            Some(&work),
            Some(&state)
        )
        .is_ok()
    );
    assert!(
        check_hard_deny(
            "cat docs/models.json",
            "actor",
            Some(Path::new(&work)),
            Some(&state)
        )
        .is_ok()
    );
}

fn assert_deny(cmd: &str, deny: bool, work: &Path, state: &Path) {
    assert_eq!(
        check_hard_deny(cmd, "actor", Some(work), Some(state)).is_err(),
        deny,
        "{cmd}"
    );
}

#[test]
fn check_hard_deny_blocks_chained_fd_and_numeric_redirs() {
    let (_dir, work, state, _outside) = setup_dirs("chained-fd-num");
    let st = state.display();
    for p in [
        "2>&1>",
        "<&0>",
        "2>&1>>",
        "2>&1&>",
        "2>& 1>",
        ">12>",
        ">12>34>",
        "cat <<<12>",
        "cat 2>&1<<<'x'>",
    ] {
        assert_deny(
            &format!("echo x {p}{st}/events.jsonl").replace("echo x cat ", "cat "),
            true,
            &work,
            &state,
        );
    }
    for cmd in [
        "2>&1>out env",
        "<&0>out env",
        ">12>out env",
        "2>&1<<<'x' env",
    ] {
        assert_deny(cmd, true, &work, &state);
    }
    for cmd in [
        "echo ok 2>&1>ok.txt",
        "cat <&0>ok.txt",
        "echo ok >12>ok.txt",
        "echo ok 3>ok.txt",
        "echo ok 12>>ok.txt",
    ] {
        assert_deny(cmd, false, &work, &state);
    }
}

#[test]
fn check_hard_deny_checks_node_long_print_flag() {
    let (_dir, work, state, _outside) = setup_dirs("node-long-print");
    for cmd in [
        r#"node --print 'require("fs").readFileSync(".env")'"#,
        "node --print='process.env.HC_SOCKET'",
        "node --print 'BACKLOT_ROLE'",
    ] {
        assert_deny(cmd, true, &work, &state);
    }
    for cmd in ["node --print '1 + 1'", "node --print='1 + 1'"] {
        assert_deny(cmd, false, &work, &state);
    }
}

#[cfg(unix)]
#[test]
fn check_hard_deny_handles_tilde_state_fail_closed() {
    let dir = TestDir::new("backlot-tilde-state");
    let (work, home) = (dir.path().join("work"), dir.path().join("home"));
    let (state, link_dir) = (home.join("state"), home.join("link"));
    fs::create_dir_all(&work).unwrap();
    fs::create_dir_all(state.join("sub")).unwrap();
    fs::write(state.join("events.jsonl"), "{}\n").unwrap();
    std::os::unix::fs::symlink(state.join("sub"), &link_dir).unwrap();
    let is_denied =
        |cmd, h| check_hard_deny_with_home(cmd, "actor", Some(&work), Some(&state), h).is_err();

    for cmd in [
        "echo x > ~alice/out.txt",
        "echo x > ~/state/events.jsonl",
        "echo x > ~//state/events.jsonl",
        "echo x > ~/link/../events.jsonl",
    ] {
        assert!(is_denied(cmd, Some(&home)), "{cmd}");
    }
    for h in [&state, &link_dir] {
        assert!(is_denied("echo x > ~", Some(h)));
    }
    for bad_home in [None, Some(Path::new("rel/home"))] {
        assert!(is_denied("echo x > ~/out.txt", bad_home));
        assert!(is_denied("echo x > ~", bad_home));
    }
    assert!(!is_denied("echo ok > ~", Some(&home)));
    assert!(!is_denied("echo ok > ~/out.txt", Some(&home)));
}

#[test]
fn check_hard_deny_handles_attached_and_bundled_shell_options() {
    let (_dir, work, state, _outside) = setup_dirs("shell-opt-flags");
    let deny = [
        "sh -onoclobber -c 'env'",
        "bash -Onocaseglob -c 'env'",
        "sh -o c -c 'env'",
        "bash -eonoclobber -c 'env'",
        "sh -ce 'env'",
        "sh -co noclobber 'env'",
        "sh -c -- 'env'",
        // Attached/clustered option names are ambiguous and can hide `-c`.
        "bash -Onocaseglob -c 'pytest -q'",
        "bash -Onocaseglob",
        "sh -oc errexit 'pytest -q'",
        "bash -Oc extglob 'pytest -q'",
    ];
    for cmd in deny {
        assert_deny(cmd, true, &work, &state);
    }
    for cmd in [
        "sh -o noclobber -c 'pytest -q'",
        "bash -O nocaseglob -c 'pytest -q'",
        "bash -O nocaseglob",
        "bash -- -c 'env'",
    ] {
        assert_deny(cmd, false, &work, &state);
    }
}
