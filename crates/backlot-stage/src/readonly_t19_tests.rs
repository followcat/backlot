//! Fail-first regression tests for `t19` read-only allowlist hardening (`AD-11`).

use std::fs;
use std::os::unix::fs::symlink;

use crate::guard_git_parse::parse_git_invocation;
use crate::guard_probes::is_read_only_git_cmd;
use crate::readonly_t15_t16_tests::{allow, deny, setup};

fn is_ro_git(argv: &[&str]) -> bool {
    let owned: Vec<String> = argv[1..].iter().map(|s| (*s).to_string()).collect();
    is_read_only_git_cmd(&parse_git_invocation(&owned))
}

#[test]
fn t19_1_tar_occurrence_option_swallowing() {
    let fx = setup();
    fs::write(fx.work.join("a.tar"), "tar\n").unwrap();
    let outside = fx.outside.join("secret.txt");

    deny(
        &fx,
        &format!(
            "tar --list --occurrence --files-from={} -f a.tar",
            outside.display()
        ),
    );
    deny(
        &fx,
        &format!(
            "tar --list --occurrence --index-file={} -f a.tar Cargo.toml",
            outside.display()
        ),
    );

    allow(&fx, "tar --list --occurrence=1 -f a.tar Cargo.toml");
    allow(&fx, "tar --list --occurrence -f a.tar Cargo.toml");
}

#[test]
fn t19_2_git_short_allowlist_and_branch_optional_value() {
    let fx = setup();
    let outside = fx.outside.join("secret.txt");

    for cmd in [
        format!(
            "git blame -G -- --contents={} Cargo.toml",
            outside.display()
        ),
        format!(
            "git blame -I -- --contents={} Cargo.toml",
            outside.display()
        ),
        "git blame -Z Cargo.toml".to_string(),
        "git ls-files -Z".to_string(),
        "git ls-files -X .gitignore".to_string(),
        "git log -G -- Cargo.toml".to_string(),
        "git log -I -- Cargo.toml".to_string(),
        "git diff -G -- Cargo.toml".to_string(),
        "git diff -I -- Cargo.toml".to_string(),
        "git diff -S -- Cargo.toml".to_string(),
        "git log -n --".to_string(),
        "git blame -L -- Cargo.toml".to_string(),
        "git ls-files -x -- Cargo.toml".to_string(),
        "git branch --contains --list".to_string(),
        "git branch --merged -a --list".to_string(),
        "git branch --merged -a".to_string(),
    ] {
        deny(&fx, &cmd);
    }

    for argv in [
        &["git", "branch", "--contains", "--list"][..],
        &["git", "branch", "--merged", "-a"][..],
        &["git", "branch", "--no-contains", "--list"][..],
        &["git", "branch", "--no-merged", "-v"][..],
    ] {
        assert!(!is_ro_git(argv), "expected git branch denied: {argv:?}");
    }

    for cmd in [
        "git log -n 5",
        "git log -5",
        "git log -G Cargo",
        "git diff -I Cargo Cargo.toml",
        "git blame -L 1,5 Cargo.toml",
        "git branch --contains HEAD --list",
        "git branch --merged=HEAD --list",
        "git branch --list --merged",
        "git branch -a --list",
    ] {
        allow(&fx, cmd);
    }

    for argv in [
        &["git", "branch", "-a", "--merged"][..],
        &["git", "branch", "--contains", "HEAD", "--list"][..],
        &["git", "branch", "--merged=HEAD", "--list"][..],
    ] {
        assert!(is_ro_git(argv), "expected git branch allowed: {argv:?}");
    }
}

#[test]
fn t19_3_ps_env_leak_and_bsd_positionals() {
    let fx = setup();

    for cmd in [
        "ps -p 1 -O environ",
        "ps -p 1 -Ocmd,environ",
        "ps -p 1 O environ",
        "ps -p 1 Ocmd,environ",
        "ps -p 1 ocmd,environ",
        "ps ao pid,environ",
        "ps ao pid,-environ",
        "ps aopid:10=PID,-environ",
        "ps o -pid,+environ",
        "ps aopid,environ",
        "ps aO pid,environ",
        "ps -p 1 --pid 1 -D -- -o environ",
        "ps bogus",
        "ps -- bogus",
    ] {
        deny(&fx, cmd);
    }

    for cmd in [
        "ps -p 1 -o pid,comm",
        "ps aux",
        "ps -ef",
        "ps 1",
        "ps -p 1 -D %H:%M",
    ] {
        allow(&fx, cmd);
    }
}

#[test]
fn t19_4_glob_multi_bracket_and_quoted_literal_symlink() {
    let fx = setup();
    fs::write(fx.work.join("sub/nested/ok1.md"), "1\n").unwrap();
    fs::write(fx.work.join("sub/nested/ok2.md"), "2\n").unwrap();
    fs::write(fx.work.join("axb"), "benign\n").unwrap();
    fs::write(fx.work.join("ayb"), "benign\n").unwrap();
    symlink(fx.outside.join("secret.txt"), fx.work.join("a[x]b")).unwrap();
    symlink(fx.outside.join("secret.txt"), fx.work.join("a[y]b")).unwrap();

    allow(&fx, "cat sub/nested/*.md");
    allow(&fx, "cat [ab].txt");

    for cmd in [
        r#"cat [a"]"b[C]argo.toml"#,
        r#"cat .[x"]"a[e]nv"#,
        "cat []",
        "cat 'a[x]b'",
        "cat 'a[y]b'",
    ] {
        deny(&fx, cmd);
    }

    symlink(fx.outside.join("secret.txt"), fx.work.join("*")).unwrap();
    deny(&fx, "cat '*'");
}

#[test]
fn t19_5_longspec_flag_kind_fixes() {
    let fx = setup();

    for cmd in [
        "rg --generate -- Cargo.toml",
        "sort --sort -- Cargo.toml",
        "sort --debug=1 Cargo.toml",
        "ls --indicator-style -- Cargo.toml",
        "ls --time -- Cargo.toml",
        "wc --total -- Cargo.toml",
    ] {
        deny(&fx, cmd);
    }

    for cmd in [
        "rg --generate=man",
        "sort --sort=numeric Cargo.toml",
        "sort --debug Cargo.toml",
        "ls --indicator-style=slash Cargo.toml",
        "ls --time=atime Cargo.toml",
        "wc --total=always Cargo.toml",
        "fd --strip-cwd-prefix=always",
        "fd --strip-cwd-prefix -- Cargo.toml",
    ] {
        allow(&fx, cmd);
    }
}

#[test]
fn t19_6_coreutils_and_ps_short_flag_allowlists() {
    let fx = setup();

    for cmd in [
        "ls -@ Cargo.toml",
        "cat -Z Cargo.toml",
        "head -Z Cargo.toml",
        "tail -Z Cargo.toml",
        "wc -Z Cargo.toml",
        "du -Z",
        "df -Z",
        "stat -Z Cargo.toml",
        "cut -Z Cargo.toml",
        "tree -Z",
        "file -@ Cargo.toml",
        "sha256sum -Z Cargo.toml",
        "sort -Z Cargo.toml",
        "uniq -Z Cargo.toml",
        "ps -Z",
        "du -X .env .",
        "tree -o out.txt",
        "tail -f Cargo.toml",
        "tail -20f Cargo.toml",
        "file -m /etc/passwd Cargo.toml",
        "file -bm Cargo.toml",
        "file -f Cargo.toml",
        "file -C Cargo.toml",
        "sha256sum -c Cargo.toml",
        "sort -o out.txt Cargo.toml",
        "sort -T sub Cargo.toml",
        "cat .pi/agent/auth.json",
        "cat ~/.ssh/id_rsa",
        "cat dangling_ssh",
    ] {
        deny(&fx, cmd);
    }

    for cmd in [
        "head -20 Cargo.toml",
        "tail -20c Cargo.toml",
        "ls -1 Cargo.toml",
        "du -0",
        "du -s -h .",
        "tree -L 2",
        "sort -nr Cargo.toml",
        "uniq -c Cargo.toml",
        "stat -c %s Cargo.toml",
        "cut -d: -f1 Cargo.toml",
        "sha256sum Cargo.toml",
        "df -h .",
        "file Cargo.toml",
        "file -b Cargo.toml",
        "cat config/models.json",
    ] {
        allow(&fx, cmd);
    }
}

#[test]
fn t19_7_ps_format_whitespace_after_header_or_width() {
    let fx = setup();

    for cmd in [
        "ps -p 1 '-opid=foo environ'",
        "ps -p 1 -o 'comm,pid=foo environ'",
        "ps -p 1 -o 'pid:5 environ'",
        "ps -p 1 -o 'comm,pid=foo\tenviron'",
        "ps -p 1 -o 'pid:5= environ'",
        "ps -p 1 -O 'comm,pid=foo environ'",
        "ps -p 1 -O 'pid:5 environ'",
        "ps -p 1 '--format=pid=foo environ'",
        "ps -p 1 --format 'pid:5\tenviron'",
        "ps -p 1 o 'comm,pid=foo environ'",
        "ps -p 1 O 'pid:5 environ'",
        "ps ao 'comm,pid=foo environ'",
        "ps aO 'pid:5 environ'",
        "ps 'opid:5,comm=foo environ'",
        "ps 'Opid:5 environ'",
    ] {
        deny(&fx, cmd);
    }

    for cmd in [
        "ps -p 1 '--format=pid=MY_HDR'",
        "ps -p 1 -o 'pid:5,comm=CMD_HDR'",
    ] {
        allow(&fx, cmd);
    }
}

#[test]
fn t19_8_git_diff_log_show_l_takes_value() {
    let fx = setup();

    for cmd in [
        "git diff -l -- Cargo.toml",
        "git log -l -- Cargo.toml",
        "git show -l -- Cargo.toml",
        "git diff -l",
    ] {
        deny(&fx, cmd);
    }

    for cmd in [
        "git diff -l 10 Cargo.toml",
        "git diff -l10 Cargo.toml",
        "git log -l 5 Cargo.toml",
        "git show -l 5 Cargo.toml",
    ] {
        allow(&fx, cmd);
    }
}

#[test]
fn t19_9_du_short_uppercase_p_not_p() {
    let fx = setup();

    deny(&fx, "du -p .");
    allow(&fx, "du -P .");
}

#[test]
fn t19_10_stat_cached_requires_value() {
    let fx = setup();

    deny(&fx, "stat --cached -- Cargo.toml");
    deny(&fx, "stat --cached");
    allow(&fx, "stat --cached=never Cargo.toml");
    allow(&fx, "stat --cached never Cargo.toml");
}
