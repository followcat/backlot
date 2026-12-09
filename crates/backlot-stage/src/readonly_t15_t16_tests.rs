//! Fail-first regression tests for `case12` and `t15#1..8`.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use crate::readonly_cmd::{check_command, roots};
use crate::test_support::TestDir;

pub(super) struct Fx {
    _dir: TestDir,
    pub(super) work: PathBuf,
    pub(super) outside: PathBuf,
    pub(super) home: PathBuf,
    pub(super) roots: Vec<PathBuf>,
}

pub(super) fn setup() -> Fx {
    let dir = TestDir::new("bl-ro-t15-t16");
    let studio = dir.join("studio");
    let repo = dir.join("repo");
    let role = studio.join("roles/actor-t1-c1");
    let work = studio.join("work/t1");
    let sub = work.join("sub");
    let nested = sub.join("nested");
    let outside = dir.join("outside");
    let home = dir.join("home");
    for d in [&repo, &role, &nested, &outside, &home] {
        fs::create_dir_all(d).unwrap();
    }
    fs::create_dir_all(work.join(".git")).unwrap();
    fs::create_dir_all(work.join("config")).unwrap();
    fs::create_dir_all(work.join(".pi/agent")).unwrap();
    fs::create_dir_all(work.join("pi-sessions")).unwrap();
    fs::write(work.join("f.txt"), "x\n").unwrap();
    fs::write(work.join("a.txt"), "a\n").unwrap();
    fs::write(work.join("Cargo.toml"), "[package]\n").unwrap();
    fs::write(work.join("config/models.json"), "{}\n").unwrap();
    fs::write(work.join(".env"), "SECRET=1\n").unwrap();
    fs::write(work.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(work.join(".git/config"), "[core]\n").unwrap();
    fs::write(work.join(".pi/agent/auth.json"), "{}\n").unwrap();
    fs::write(work.join("pi-sessions/s1.json"), "{}\n").unwrap();
    fs::write(sub.join("note.txt"), "note\n").unwrap();
    fs::write(outside.join("secret.txt"), "TOP_SECRET\n").unwrap();
    fs::create_dir_all(outside.join("esc.git")).unwrap();

    symlink(outside.join("secret.txt"), work.join("escape.txt")).unwrap();
    symlink(outside.join("secret.txt"), work.join("lank")).unwrap();
    symlink(&outside, work.join("out_dir")).unwrap();
    symlink(outside.join("secret.txt"), sub.join("sub_esc.txt")).unwrap();
    symlink(outside.join("secret.txt"), nested.join("deep_esc.txt")).unwrap();
    symlink(outside.join("esc.git"), sub.join("esc.git")).unwrap();
    symlink(&outside, sub.join("esc_wt")).unwrap();
    symlink(work.join(".git/config"), work.join("git_link")).unwrap();
    symlink(work.join(".pi/agent/auth.json"), work.join("auth_link")).unwrap();
    symlink(home.join(".ssh/id_rsa"), work.join("dangling_ssh")).unwrap();

    let loop_a = work.join("loop_a");
    let loop_b = work.join("loop_b");
    symlink(&loop_b, &loop_a).unwrap();
    symlink(&loop_a, &loop_b).unwrap();

    Fx {
        roots: roots(&studio, &repo, &role, &work),
        work,
        outside,
        home,
        _dir: dir,
    }
}

pub(super) fn allow(fx: &Fx, cmd: &str) {
    assert!(
        check_command(cmd, &fx.work, &fx.roots, Some(&fx.home)).is_ok(),
        "expected allow: `{cmd}`"
    );
}

pub(super) fn deny(fx: &Fx, cmd: &str) {
    assert!(
        check_command(cmd, &fx.work, &fx.roots, Some(&fx.home)).is_err(),
        "expected deny: `{cmd}`"
    );
}

#[test]
fn case12_and_t15_1_to_4_and_audits() {
    let fx = setup();
    // case12
    for cmd in [
        "ls ~",
        "ls ~alice",
        "ls /",
        "ls ../../..",
        "ls ~/.ssh",
        "ls -- ~",
    ] {
        deny(&fx, cmd);
    }
    assert!(
        check_command(
            "ls ..",
            &fx.work,
            std::slice::from_ref(&fx.work),
            Some(&fx.home)
        )
        .is_err()
    );
    // t15#1
    for cmd in [
        "head -20 Cargo.toml",
        "head -20c Cargo.toml",
        "head -c +64 Cargo.toml",
        "tail -10l f.txt",
    ] {
        allow(&fx, cmd);
    }
    for cmd in [
        "head -20c /etc/passwd",
        "tail -20c /etc/passwd",
        "head -n .env f.txt",
        "head -c .env f.txt",
        "tail -s .env f.txt",
    ] {
        deny(&fx, cmd);
    }
    // t15#2
    for cmd in ["grep f.txt -e x", "rg f.txt -e x"] {
        allow(&fx, cmd);
    }
    for cmd in [
        "grep /etc/passwd -e root",
        "rg /etc/passwd -e root",
        "rg /etc --files",
    ] {
        deny(&fx, cmd);
    }
    // t15#3
    for cmd in [
        "wc --files0-from=f.txt",
        "wc --files0-from f.txt",
        "du --files0-from=f.txt",
        "du --exclude-from=f.txt sub",
        "du -X f.txt sub",
        "du -Xf.txt sub",
        "du -sX f.txt sub",
        "grep --exclude-from=f.txt x f.txt",
        "grep --files0-from=f.txt x",
    ] {
        deny(&fx, cmd);
    }
    allow(&fx, "ls -X sub");
    // t15#4
    deny(&fx, "git --attr-source HEAD diff");
    deny(&fx, "git --attr-source=HEAD log");
}

#[test]
fn t15_5_to_8_base_dirs_tree_clusters_and_find() {
    let fx = setup();
    allow(&fx, "git -C sub status");
    allow(&fx, "fd --base-directory sub note");
    for cmd in [
        "git -C sub diff --no-index sub_esc.txt /dev/null",
        "git -C sub -C nested diff --no-index deep_esc.txt /dev/null",
        "fd --base-directory sub note sub_esc.txt",
        "fd --base-directory sub --search-path sub_esc.txt note",
        "fd note --base-directory out_dir",
        "tar -C sub -tf ../escape.txt",
    ] {
        deny(&fx, cmd);
    }
    // t15#6 tree indirect/output flags
    for cmd in ["tree -L 2 sub", "tree sub"] {
        allow(&fx, cmd);
    }
    for cmd in [
        "tree --hintro=/etc/passwd",
        "tree --hintro /etc/passwd",
        "tree --houtro=/etc/passwd",
        "tree --fromfile /etc/passwd",
        "tree --fromtabfile=/etc/passwd",
        "tree --gitfile=/etc/passwd",
        "tree --infofile=/etc/passwd",
        "tree -ao /tmp/out",
        "tree -o/tmp/out",
    ] {
        deny(&fx, cmd);
    }
    // t15#7 clustered -e/-f
    for cmd in ["rg -ie x sub", "grep -ie x f.txt"] {
        allow(&fx, cmd);
    }
    for cmd in [
        "rg -ie x out_dir",
        "rg -if escape.txt sub",
        "grep -ef /etc/passwd f.txt",
        "rg -fe /etc/passwd sub",
    ] {
        deny(&fx, cmd);
    }
    // t15#8 find -anewer/-cnewer/-files0-from/trailing -newer
    for cmd in [
        "find . -anewer /etc/passwd",
        "find . -cnewer escape.txt",
        "find . -anewer",
        "find . -cnewer",
        "find . -newer",
        "find . -samefile",
        "find -files0-from f.txt",
        "find . --files0-from=f.txt",
    ] {
        deny(&fx, cmd);
    }
}
