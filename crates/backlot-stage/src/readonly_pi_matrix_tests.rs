//! Non-parser allow/deny matrices, symlink escape trees, and
//! heredoc/syntax evasion checks ported from `cdbbed31` for the Rust
//! `readonly_cmd` classifier.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use crate::readonly_cmd::check_command;
use crate::test_support::TestDir;

fn setup_workspace(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let work = dir.join("work");
    let outside = dir.join("outside");
    let home = dir.join("home");
    fs::create_dir_all(work.join("src")).unwrap();
    fs::create_dir_all(work.join("sub/nested_sub")).unwrap();
    fs::create_dir_all(work.join("sub dir")).unwrap();
    fs::create_dir_all(work.join("config")).unwrap();
    fs::create_dir_all(work.join(".git/hooks")).unwrap();
    fs::create_dir_all(work.join(".pi/agent")).unwrap();
    fs::create_dir_all(outside.join("nested")).unwrap();
    fs::create_dir_all(&home).unwrap();

    fs::write(work.join("Cargo.toml"), "[package]\n").unwrap();
    fs::write(work.join("README.md"), "readme\n").unwrap();
    fs::write(work.join("a.txt"), "a\n").unwrap();
    fs::write(work.join("b.txt"), "b\n").unwrap();
    fs::write(work.join("src/lib.rs"), "pub fn ok() {}\n").unwrap();
    fs::write(work.join("sub/note.txt"), "note\n").unwrap();
    fs::write(work.join("sub dir/file.txt"), "ok\n").unwrap();
    fs::write(work.join("config/models.json"), "{}\n").unwrap();
    fs::write(work.join(".env"), "SECRET=1\n").unwrap();
    fs::write(work.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(work.join(".git/config"), "[core]\n").unwrap();
    fs::write(work.join(".pi/agent/models.json"), "{}\n").unwrap();
    fs::write(work.join(".pi/agent/auth.json"), "{}\n").unwrap();
    fs::write(outside.join("secret.txt"), "TOP_SECRET\n").unwrap();
    fs::write(outside.join("nested/deep.txt"), "DEEP_SECRET\n").unwrap();

    symlink(work.join("src/lib.rs"), work.join("link_ok.rs")).unwrap();
    symlink(outside.join("secret.txt"), work.join("escape.txt")).unwrap();
    symlink(&outside, work.join("out_dir")).unwrap();
    symlink(work.join(".git/config"), work.join("git_link")).unwrap();
    symlink(work.join(".pi/agent/auth.json"), work.join("link_to_auth")).unwrap();
    symlink(outside.join("secret.txt"), work.join("sub/sub_esc.txt")).unwrap();
    symlink(
        outside.join("secret.txt"),
        work.join("sub/nested_sub/deep_esc.txt"),
    )
    .unwrap();
    symlink(&outside, work.join("sub/sub_esc_dir")).unwrap();
    symlink(outside.join("missing.txt"), work.join("dangling_esc")).unwrap();

    (work, outside, home)
}

#[test]
fn matrix_allows_worktree_relative_explicit_and_variant_shapes() {
    let dir = TestDir::new("bl-ro-pi-matrix-allow");
    let (work, _, home) = setup_workspace(&dir);
    let wt = work.to_string_lossy().into_owned();
    let roots = vec![work.clone()];

    let cases = [
        "ls".to_string(),
        "ls -la".into(),
        "ls -n src".into(),
        "ls -R src".into(),
        "ls src".into(),
        "ls .".into(),
        "ls ./src".into(),
        "ls -a src".into(),
        format!("ls {wt}"),
        format!("ls {wt}/src"),
        "ls src/*.rs".into(),
        "ls 'sub dir'".into(),
        "ls -I '*.log' src".into(),
        "ls -- src".into(),
        "wc -l Cargo.toml".into(),
        "wc -l src/*.rs".into(),
        "head -n 20 Cargo.toml".into(),
        "head -20 Cargo.toml".into(),
        "head -c 64 Cargo.toml".into(),
        "head -n 5 config/models.json".into(),
        "cat src/lib.rs".into(),
        "cat \"sub dir/file.txt\"".into(),
        format!("cat {wt}/src/lib.rs"),
        "cat config/models.json".into(),
        "cat link_ok.rs".into(),
        "ls link_ok.rs".into(),
        "tail -n 5 README.md".into(),
        "stat src/lib.rs".into(),
        "file src/lib.rs".into(),
        "du -sh src".into(),
        "tree -L 2 src".into(),
        "cut -d: -f1 Cargo.toml".into(),
        "sha256sum Cargo.toml".into(),
        "find src -name '*.rs'".into(),
        "fd -t f ok src".into(),
        "fd -e rs '.ok' src".into(),
        "rg -n ok src".into(),
        "rg -n ok src/lib.rs".into(),
        "rg -g '*.rs' ok src".into(),
        "grep -rn ok src".into(),
        "grep -n ok src/lib.rs".into(),
        "grep -e ok src/lib.rs".into(),
        "git status".into(),
        "git diff main..HEAD".into(),
        "git diff config/models.json".into(),
        "git diff --no-index a.txt b.txt".into(),
        "git diff --no-index --color=always a.txt b.txt".into(),
        "git diff --no-index -U3 a.txt b.txt".into(),
        "git diff --no-index -M50% a.txt b.txt".into(),
        "git diff --no-index -S ok a.txt b.txt".into(),
        "git -C sub status".into(),
        "fd --base-directory sub note".into(),
    ];
    for cmd in &cases {
        assert!(
            check_command(cmd, &work, &roots, Some(&home)).is_ok(),
            "expected allow: `{cmd}`"
        );
    }
}

#[test]
fn matrix_denies_outside_symlinks_globs_secrets_and_evasions() {
    let dir = TestDir::new("bl-ro-pi-matrix-deny");
    let (work, _, home) = setup_workspace(&dir);
    let wt = work.to_string_lossy().into_owned();
    let other_wt = dir.join("work-other").to_string_lossy().into_owned();
    let roots = vec![work.clone()];

    let cases = [
        "ls /etc".to_string(),
        "ls /tmp".into(),
        "ls -n /etc".into(),
        "ls -w 80 /etc".into(),
        "cat /etc/passwd".into(),
        "cat \"/etc/passwd\"".into(),
        "head -n 5 /etc/passwd".into(),
        "head --lines=/etc/passwd".into(),
        "tail /var/log/syslog".into(),
        "wc -l /etc/passwd".into(),
        "stat /etc/passwd".into(),
        "file /etc/passwd".into(),
        "du -sh /var".into(),
        "tree /etc".into(),
        "cut -d: -f1 /etc/passwd".into(),
        "sha256sum /etc/passwd".into(),
        "ls ..".into(),
        "cat ../outside/secret.txt".into(),
        "ls src/../../etc".into(),
        format!("cat {other_wt}/secret"),
        "FOO=1 ls /etc".into(),
        "command ls /etc".into(),
        "/bin/ls /etc".into(),
        "cat ~".into(),
        "ls ~/Documents".into(),
        "ls ~/*".into(),
        "ls /etc/*".into(),
        "ls ../*".into(),
        "ls .*".into(),
        "ls .??*".into(),
        "ls .pi/*".into(),
        "ls src/../*".into(),
        "cat .env".into(),
        format!("cat {wt}/.env"),
        "cat .pi/agent/models.json".into(),
        "cat .pi/agent/auth.json".into(),
        "cat escape.txt".into(),
        "ls escape.txt".into(),
        "head -n 5 escape.txt".into(),
        "grep SECRET escape.txt".into(),
        "rg SECRET escape.txt".into(),
        "find escape.txt -type f".into(),
        "cat out_dir/secret.txt".into(),
        "cat out_dir/missing.txt".into(),
        "ls out_dir/nested".into(),
        "fd ok out_dir".into(),
        "fd --search-path out_dir ok".into(),
        "rg SECRET out_dir".into(),
        "cat git_link".into(),
        "cat link_to_auth".into(),
        "cat dangling_esc".into(),
        "git diff --no-index escape.txt src/lib.rs".into(),
        "git -C out_dir diff --no-index a b".into(),
        "cat \"unclosed".into(),
        "ls 'unclosed".into(),
        "ls $(pwd)".into(),
        "ls $HOME".into(),
        "cd /tmp && ls".into(),
        "cd .. && cat secret.txt".into(),
        "ls src && cd /tmp".into(),
        "head Cargo.toml | cat /etc/passwd".into(),
    ];
    for cmd in &cases {
        assert!(
            check_command(cmd, &work, &roots, Some(&home)).is_err(),
            "expected deny: `{cmd}`"
        );
    }
}

#[test]
fn glob_allows_dotfile_worktree_and_denies_escaped_sub_globs_and_outside_cwd() {
    let dir = TestDir::new("bl-ro-pi-matrix-globs");
    let (work, outside, home) = setup_workspace(&dir);
    let roots = vec![work.clone()];

    // Clean worktree with dotfiles (`.env`, `.git`) allows `ls *`, since POSIX `*` skips leading `.`.
    let clean = dir.join("clean");
    fs::create_dir_all(clean.join("src")).unwrap();
    fs::create_dir_all(clean.join("sub")).unwrap();
    fs::write(clean.join("src/lib.rs"), "ok\n").unwrap();
    fs::write(clean.join("sub/ok.txt"), "ok\n").unwrap();
    fs::write(clean.join(".env"), "SECRET=1\n").unwrap();
    assert!(check_command("ls *", &clean, std::slice::from_ref(&clean), Some(&home)).is_ok());

    assert!(check_command("ls src/*", &work, &roots, Some(&home)).is_ok());
    assert!(check_command("cat src/*.rs", &work, &roots, Some(&home)).is_ok());
    // `sub/` contains `sub_esc.txt` & `sub_esc_dir` -> outside, so `sub/*` and `sub/*.txt` fail.
    assert!(check_command("cat sub/*.txt", &work, &roots, Some(&home)).is_err());
    assert!(check_command("ls sub/*", &work, &roots, Some(&home)).is_err());
    assert!(check_command("grep note sub/*.txt", &work, &roots, Some(&home)).is_err());

    // cwd bounds
    assert!(check_command("ls .", &work.join("src"), &roots, Some(&home)).is_ok());
    assert!(check_command("ls .", &outside, &roots, Some(&home)).is_err());
    assert!(check_command("ls .", &work.join("out_dir"), &roots, Some(&home)).is_err());
}
