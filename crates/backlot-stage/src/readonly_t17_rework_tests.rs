//! Regression tests for `t16#1..5`, Audit fixes A–C, and `t17` rework fixes 2–9.

use std::os::unix::fs::symlink;
use std::path::Path;

use crate::permit_cmd::secret_path;
use crate::permit_rules::{Derivation, derive};
use crate::readonly_cmd::check_command;
use crate::readonly_t15_t16_tests::{allow, deny, setup};

#[test]
fn t16_1_and_2_rg_exec_and_git_diff_implicit() {
    let fx = setup();
    for cmd in [
        "rg --hostname-bin=/bin/id --hyperlink-format=default x",
        "rg --hostname-bin /bin/id --hyperlink-format=default x",
    ] {
        assert!(
            matches!(derive(cmd), Derivation::OnceOnly(_)),
            "expected once-only for `{cmd}`"
        );
    }
    for cmd in [
        "fd --ignore-file /etc/passwd note",
        "rg --ignore-file /etc/passwd x sub",
        "rg --ignore-file=escape.txt x sub",
        "fd --ignore-file /etc/passwd note sub",
        "git diff escape.txt /dev/null",
        "git diff .env",
        "git show HEAD:.env",
        "git show main:roles/actor-t1-c1/pi-agent/auth.json",
        "git diff --textconv a.txt f.txt",
        "git diff -O/etc/passwd a.txt f.txt",
        "git diff -O /etc/passwd a.txt f.txt",
        "git diff --no-index escape.txt a.txt",
    ] {
        deny(&fx, cmd);
    }
    for cmd in [
        "git status",
        "git diff config/models.json",
        "git diff main..HEAD",
        "git branch --show-current",
        "git show HEAD:config/models.json",
    ] {
        allow(&fx, cmd);
    }
}

#[test]
fn t16_3_gnu_long_abbreviations_file_and_sort() {
    let fx = setup();
    for cmd in [
        "wc --lines f.txt",
        "du --max-depth=1 sub",
        "grep --regexp=x f.txt",
        "tree --charset=ascii sub",
        "sort --reverse f.txt",
        "git diff --color=always a.txt f.txt",
    ] {
        allow(&fx, cmd);
    }
    for cmd in [
        "wc --f=-",
        "du --f=-",
        "du --exclude-=/etc/passwd sub",
        "grep --exclude-f=- x f.txt",
        "grep --reg=x escape.txt",
        "grep --reg x escape.txt",
        "file --files-f=-",
        "file --mag=/etc/passwd f.txt",
        "file -m/etc/passwd f.txt",
        "file -f/etc/passwd",
        "file -C f.txt",
        "file -iC f.txt",
        "file --co f.txt",
        "sha256sum --ch f.txt",
        "git diff --out=/tmp/x a.txt f.txt",
        "git diff --ext-d a.txt f.txt",
        "git diff --textc a.txt f.txt",
        "tree --unk sub",
        "sort -o/tmp/out f.txt",
        "sort -T/tmp f.txt",
        "sort -no/tmp/out f.txt",
    ] {
        deny(&fx, cmd);
    }
}

#[test]
fn t16_4_and_5_outer_glob_and_pre_c_git_dir() {
    let fx = setup();
    for cmd in [
        "fd --base-directory sub . out_dir/*",
        "fd --base-directory sub . 'out_dir/*'",
        "git -C sub diff -- out_dir/*",
        "git --git-dir=esc.git -C sub log",
        "git --git-dir esc.git -C sub log",
        "git --work-tree=esc_wt -C sub status",
        "git --work-tree esc_wt -C sub status",
    ] {
        deny(&fx, cmd);
    }
    allow(&fx, "git -C sub status");
    assert!(fx.outside.exists());
}

#[test]
fn audit_a_shared_value_flags_and_tail_follow() {
    let fx = setup();
    allow(&fx, "ls -n sub");
    allow(&fx, "ls -d sub");
    allow(&fx, "ls -t sub");
    allow(&fx, "cat -n f.txt");
    allow(&fx, "wc -c f.txt");
    for cmd in [
        "ls -n /etc",
        "ls -d /etc",
        "ls -t /etc",
        "ls -f /etc",
        "ls -H /etc",
        "cat -n /etc/passwd",
        "wc -c /etc/passwd",
        "wc -m /etc/passwd",
        "tail -f f.txt",
        "tail -F f.txt",
        "tail --follow f.txt",
        "tail -nf 5 f.txt",
        "grep -e x --color /etc/passwd",
        "jq --tab . /etc/passwd",
    ] {
        deny(&fx, cmd);
    }
}

#[test]
fn audit_c_secret_path_and_readonly_path_edge_cases() {
    let fx = setup();
    for secret in [
        "/home/user/.pi/agent/models.json",
        "/home/user/studio/roles/actor-t1-c1/pi-agent/auth.json",
        "/home/user/.omp/agent/models.yml",
        "/home/user/omp-agent/models.json",
        "/home/user/.cline/data.json",
        "/home/user/repo/.git/config",
        "/home/user/repo/pi-guard.js",
        "/home/user/repo/pi-hook.sh",
        "/home/user/.codex/auth.json",
        "/home/user/.aws/credentials",
        "/home/user/.config/gh/hosts.yml",
        "/home/user/.config/backlot/tok",
        "/proc/self/environ",
        "/home/user/.netrc",
        "/home/user/_netrc",
        "/home/user/.git-credentials",
        "/home/user/.npmrc",
        "/home/user/.pypirc",
        "/home/user/keys/id_rsa",
        "/home/user/keys/id_ed25519.pub",
        "/home/user/keys/id_ecdsa",
        "/home/user/.credentials.json",
    ] {
        assert!(secret_path(Path::new(secret)), "expected secret: {secret}");
    }
    for ok in [
        "/home/user/repo/config/models.json",
        "/home/user/studio/roles/actor-t1-c1/pi-sessions/s1.json",
        "config/models.json",
    ] {
        assert!(!secret_path(Path::new(ok)), "expected allowed: {ok}");
    }

    allow(&fx, "cat config/models.json");
    allow(&fx, "cat pi-sessions/s1.json");
    for cmd in [
        "cat git_link",
        "cat auth_link",
        "cat .git/config",
        "cat dangling_ssh",
        "cat loop_a",
        "ls .[!.]*",
        "ls [[.a.]]env",
        "ls [[=a=]]b",
        "head l[[:alpha:]]nk",
    ] {
        deny(&fx, cmd);
    }

    // Root boundary: cwd == sole root; `ls .*` matches `..` -> outside root.
    let single_root = vec![fx.work.clone()];
    assert!(
        check_command("ls .*", &fx.work, &single_root, Some(&fx.home)).is_err(),
        "root-boundary `ls .*` must reject parent escape"
    );
}

#[test]
fn t17_rework_find_and_git_hardening() {
    let fx = setup();
    symlink(fx.outside.join("secret.txt"), fx.work.join("foo:bar")).unwrap();

    for cmd in [
        "find -H -- sub -name '*.txt'",
        "find -- . -maxdepth 1",
        "git log -L1,5:sub/note.txt",
        "git diff -SFOO",
        "git log -Sfoo:bar",
        "git diff -GFOO:BAR a.txt f.txt",
        "git diff --output-indicator-new=+ --output-indicator-old=- --output-indicator-context=_ a.txt f.txt",
    ] {
        allow(&fx, cmd);
    }

    for cmd in [
        "find -H -- /etc/passwd -print",
        "find -- /etc -name x",
        "find . -files0-from=f.txt",
        "find . -files0-from=/etc/passwd",
        "find . --files0-from f.txt",
        "git log -L1,5:/etc/passwd",
        "git log -L:fn:.env",
        "git log -L1,5:escape.txt",
        "git log -L 1,5:escape.txt",
        "git log -Lfoo",
        "git log -pL1,5:/etc/passwd",
        "git ls-files -X escape.txt",
        "git ls-files -oX f.txt",
        "git blame -S /etc/passwd f.txt",
        "git blame -lS /etc/passwd f.txt",
        "git diff -uO/etc/passwd a.txt f.txt",
        "git diff -uO /etc/passwd a.txt f.txt",
        "git rev-parse --resolve-git-dir .git",
        "git rev-parse --resolve-git-dir=/etc",
        "git branch --list -vd main",
        "git branch -l -aD tmp",
        "git branch --list -vm old new",
        "git branch --list -vM old new",
        "git branch --list -vc old new",
        "git branch --list -vC old new",
        "git branch --list -vu main",
        "git branch --list -vf main",
        "git branch --list -vt main",
        "git show HEAD:a:escape.txt",
        "git show :0:escape.txt",
        "git show :/foo:.env",
        "git show HEAD^{tree}:escape.txt",
        "git show HEAD^{commit}:.env",
        "git diff foo:bar",
        "git diff --no-index foo:bar a.txt",
    ] {
        deny(&fx, cmd);
    }
}

#[test]
fn t17_rework_jq_file_wildcard_tar_ignore_file_and_secret_path() {
    let fx = setup();
    for cmd in [
        "jq -r . f.txt",
        "jq -L sub . f.txt",
        "file -m f.txt a.txt",
        "file --magic-file=f.txt a.txt",
        "tar tf f.txt",
        "tar tzf f.txt",
        "tar tvjf f.txt",
        "tar -tvJf f.txt",
        "tar -C sub -tf note.txt",
    ] {
        allow(&fx, cmd);
    }

    for cmd in [
        "jq -f/etc/passwd .",
        "jq -cf /etc/passwd .",
        "jq -rf escape.txt .",
        "jq -L/etc .",
        "jq -rL /etc .",
        "jq -f",
        "jq -L",
        "file -m /usr/share/misc/magic:/etc/passwd f.txt",
        "file -m f.txt:/etc/passwd f.txt",
        "file --magic-file=f.txt:escape.txt f.txt",
        "file -m :f.txt f.txt",
        "file -m f.txt: f.txt",
        "file -m '' f.txt",
        "cat l[]a]nk",
        "cat l[!]]nk",
        "cat l[\\]a]nk",
        "ls []e]scape.txt",
        "ls [!]]*scape.txt",
        "ls [\\]e]scape.txt",
        "tar tCf /etc f.txt",
        "tar -tf f.txt -T /etc/passwd",
        "tar -tf f.txt -T/etc/passwd",
        "tar -T /etc/passwd -tf f.txt",
        "tar -X /etc/passwd -tf f.txt",
        "tar -tf f.txt -X/etc/passwd",
        "tar -g /tmp/snap -tf f.txt",
        "tar -g/tmp/snap -tf f.txt",
        "tar tTf /etc/passwd f.txt",
        "tar tXf /etc/passwd f.txt",
        "tar tgf /tmp/snap f.txt",
        "tar -tTf /etc/passwd f.txt",
        "tar -tXf /etc/passwd f.txt",
        "tar -tgf /tmp/snap f.txt",
        "tar tif f.txt",
        "rg --ignore-file f.txt x sub",
        "rg --ignore-file=f.txt x sub",
        "fd --ignore-file f.txt note",
        "fd --ignore-file=f.txt note",
        "rg --ignore-file",
        "fd --ignore-file",
    ] {
        deny(&fx, cmd);
    }

    for secret in [
        "pi-guard.js",
        "pi-hook.sh",
        "/home/user/.credentials.yaml",
        ".credentials-prod.json",
        "/home/user/repo/.credentials",
    ] {
        assert!(secret_path(Path::new(secret)), "expected secret: {secret}");
    }
}
