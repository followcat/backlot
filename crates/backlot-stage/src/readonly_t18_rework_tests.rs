//! Regression tests for `t18` supervision verdict findings #1–#6 and advisories.

use std::os::unix::fs::symlink;
use std::path::Path;

use crate::guard_git_parse::parse_git_invocation;
use crate::guard_probes::is_read_only_git_cmd;
use crate::permit_cmd::secret_path;
use crate::readonly_t15_t16_tests::{allow, deny, setup};

fn ensure_escape_symlink(work: &Path, outside_secret: &Path) {
    let esc = work.join("escape.txt");
    if symlink_or_file_absent(&esc) {
        let _ = symlink(outside_secret, &esc);
    }
}

fn symlink_or_file_absent(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_err()
}

#[test]
fn t18_1_option_value_dashdash_prescan() {
    let fx = setup();
    let esc = fx.work.parent().unwrap().join("outside/secret.txt");
    if esc.exists() {
        ensure_escape_symlink(&fx.work, &esc);
    }

    for cmd in [
        "tar -tf Cargo.toml --exclude -- --use-compress-p=cat",
        "tar -tf Cargo.toml --exclude -- --checkpoint-a=exec:id",
        "tar -tf Cargo.toml --exclude -- --index-f=/tmp/x",
        "tar -tf Cargo.toml --exclude -- --index-f=",
        "tar -t --exclude -- -fCargo.toml",
        "tar -t --exclude -- -f/etc/passwd",
        "tree -L 1 -H host-a -I -- --hintro=Cargo.toml",
        "tree -L 1 -I -- -o ''",
        "rg -g -- --ignore-file=/etc/passwd x",
        "rg -g -- --ignore-file=Cargo.toml x",
        "grep --exclude -- --exclude-from=Cargo.toml x f.txt",
        "fdfind --and -- --ignore-file=Cargo.toml note",
        "fdfind --and -- --base-directory /etc note",
        "fd --and -- --ignore-file=/etc/passwd note",
        "fd --and -- --base-directory /etc note",
        "file -F -- -m Cargo.toml",
        "file -F -- -fCargo.toml",
        "file -F -- -f/etc/passwd",
        "jq -n --arg x -- -f Cargo.toml",
        "jq -n --arg x -- --from-file Cargo.toml",
    ] {
        deny(&fx, cmd);
    }

    for cmd in [
        "ls -- f.txt",
        "grep -n -- -x f.txt",
        "rg -n -- -x f.txt",
        "tree -L 1 -- sub",
        "cut --bytes=1,3 f.txt",
        "tree -H host-a -T hdr -L 1 sub",
    ] {
        allow(&fx, cmd);
    }
}

#[test]
fn t18_2_rg_short_value_flags_and_files_mode() {
    let fx = setup();
    for cmd in [
        "rg -r -- /etc --files",
        "rg -r -- /etc --passthru -e '^$'",
        "rg -d -- /etc --files",
        "rg -M -- /etc --files",
        "rg --files /etc",
        "rg -q -Z x f.txt",
    ] {
        deny(&fx, cmd);
    }

    for cmd in ["rg -r ok -d 1 -M 80 -e a f.txt", "rg --files sub"] {
        allow(&fx, cmd);
    }
}

#[test]
fn t18_3_tar_short_value_flags_and_allowlist() {
    let fx = setup();
    for cmd in [
        "tar -tf Cargo.toml -K -- --use-compress-p=cat",
        "tar -tf Cargo.toml -V -- --use-compress-p=cat",
        "tar -tf Cargo.toml -b -- --use-compress-p=cat",
        "tar -tf Cargo.toml -H -- --use-compress-p=cat",
        "tar -tf Cargo.toml -N -- --use-compress-p=cat",
        "tar -tf Cargo.toml -L -- --use-compress-p=cat",
        "tar -tf Cargo.toml -K Cargo.toml",
        "tar -tf Cargo.toml -H pax",
    ] {
        deny(&fx, cmd);
    }

    for cmd in [
        "tar -tf f.txt",
        "tar -C sub -tf note.txt",
        "tar -tvzf f.txt",
    ] {
        allow(&fx, cmd);
    }
}

#[test]
fn t18_4_git_value_options_and_branch_list() {
    let fx = setup();
    for cmd in [
        "git blame --since -- --contents=/etc/passwd Cargo.toml",
        "git blame -S /etc/passwd Cargo.toml",
        "git blame -S -- --contents=/etc/passwd Cargo.toml",
        "git ls-files -o -x -- -X/etc/passwd",
        "git branch --sort --list -- --unknown",
        "git branch --format --list --sort -- --unknown",
        "git branch --sort --list",
        "git branch -- --list",
        "git -C -- status",
    ] {
        deny(&fx, cmd);
    }

    for cmd in [
        "git branch --list",
        "git branch -l",
        "git branch --show-current",
        "git ls-files -o -x '*.tmp'",
        "git blame --since=2020-01-01 Cargo.toml",
    ] {
        allow(&fx, cmd);
    }

    for (argv, expect_ro) in [
        (&["git", "branch", "--list"][..], true),
        (&["git", "branch", "--show-current"][..], true),
        (&["git", "branch", "-a"][..], true),
        (
            &["git", "branch", "--sort", "--list", "--", "new-branch"][..],
            false,
        ),
        (&["git", "branch", "--", "--list"][..], false),
        (&["git", "branch", "--", "new-branch"][..], false),
        (&["git", "branch", "-a", "new-branch"][..], false),
        (
            &["git", "branch", "--contains", "HEAD", "new-branch"][..],
            false,
        ),
    ] {
        let owned: Vec<String> = argv[1..].iter().map(|s| (*s).to_string()).collect();
        let parsed = parse_git_invocation(&owned);
        assert_eq!(
            is_read_only_git_cmd(&parsed),
            expect_ro,
            "unexpected is_read_only_git_cmd for {argv:?}"
        );
    }
}

#[test]
fn t18_5_wildcard_bracket_escape_mismatch() {
    let fx = setup();
    let esc = fx.work.parent().unwrap().join("outside/secret.txt");
    ensure_escape_symlink(&fx.work, &esc);

    for cmd in [
        "cat .[g\\\\]it",
        "cat .[g\\]it/config",
        "cat .[e\\]nv",
        "cat .[e\\\\]nv",
        "cat [e\\]scape.txt",
        "cat [e\\\\]scape.txt",
        "cat .[x\\]e]nv",
        "cat [x\\]e]scape.txt",
        "cat [x\"]\"e]scape.txt",
        "cat .[.\\\\]",
        "cat '.[.\\]'",
        "cat '[a\\]b]'",
        "cat [unclosed",
        "cat f[a]b]",
    ] {
        deny(&fx, cmd);
    }

    for cmd in ["cat [af].txt", "ls [af].txt", "cat [a-f].txt"] {
        allow(&fx, cmd);
    }
}

#[test]
fn t18_6_secret_path_ssh_key_wildcard_suffix() {
    let fx = setup();
    for p in [
        ".ssh/id_rsa_backup",
        "/home/user/.ssh/id_ed25519_work",
        "keys/id_ecdsa-prod",
        "keys/id_dsa_legacy",
        "id_rsa",
        "id_rsa.pub",
        "id_ed25519_ci",
    ] {
        assert!(secret_path(Path::new(p)), "expected secret_path for {p}");
    }

    std::fs::write(fx.work.join("id_rsa_backup"), "key\n").unwrap();
    deny(&fx, "cat id_rsa_backup");
    std::fs::write(fx.work.join("id_ed25519_work"), "key\n").unwrap();
    deny(&fx, "cat id_ed25519_work");
}
