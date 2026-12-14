//! Regression tests for allowing `;` after a proven `cd` in the read-only
//! command classifier (#421 item 5, W0-L4).

use std::fs;
use std::path::PathBuf;

use crate::readonly_cmd::{check_command, roots};
use crate::test_support::TestDir;

struct Fx {
    _dir: TestDir,
    studio: PathBuf,
    cwd: PathBuf,
    repo: PathBuf,
    roots: Vec<PathBuf>,
    home: PathBuf,
    outside: PathBuf,
    other_role: PathBuf,
}

fn fixture() -> Fx {
    let dir = TestDir::new("backlot-readonly-cd-semi");
    let studio = dir.join("studio");
    let repo = dir.join("repo");
    let role = studio.join("roles/actor-t1-c1");
    let work = studio.join("work/t1");
    let sub = work.join("sub");
    let deep = sub.join("deep");
    let outside = dir.join("outside");
    let other_role = dir.join("state/roles/actor-t2-c1/scratch");
    for d in [&studio, &repo, &role, &sub, &deep, &outside, &other_role] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(work.join("f.txt"), "x\n").unwrap();
    fs::write(work.join("a"), "inside\n").unwrap();
    fs::write(work.join(".env"), "SECRET=1\n").unwrap();
    fs::write(work.join("archive.tar"), b"").unwrap();
    fs::write(repo.join("repo.txt"), "x\n").unwrap();
    fs::write(sub.join("s.txt"), "s\n").unwrap();
    fs::write(deep.join("d.txt"), "d\n").unwrap();
    fs::write(deep.join("a"), "inside\n").unwrap();
    fs::write(outside.join("secret.txt"), "x\n").unwrap();
    fs::write(other_role.join("note.txt"), "x\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, work.join("esc")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.join("secret.txt"), sub.join("a")).unwrap();
    Fx {
        roots: roots(&studio, &repo, &role, &work),
        studio,
        cwd: work,
        repo,
        home: dir.join("home"),
        outside,
        other_role,
        _dir: dir,
    }
}

fn ok(fx: &Fx, line: &str) {
    assert!(
        check_command(line, &fx.cwd, &fx.roots, Some(&fx.home)).is_ok(),
        "want read-only: {line}"
    );
}

fn no(fx: &Fx, line: &str) {
    assert!(
        check_command(line, &fx.cwd, &fx.roots, Some(&fx.home)).is_err(),
        "want refused: {line}"
    );
}

#[test]
fn semicolon_after_proven_cd_allows_readonly_tail() {
    let fx = fixture();
    let work = fx.cwd.display().to_string();
    let repo = fx.repo.display().to_string();
    ok(&fx, &format!("cd {work}; ls"));
    ok(&fx, &format!("cd {work}; git status"));
    ok(&fx, &format!("cd {work}; ls; git status"));
    ok(&fx, &format!("cd {work}; ls && rg foo | head -n 5"));
    ok(&fx, "cd sub; cat s.txt");
    ok(&fx, &format!("cd {repo}; ls"));
    ok(&fx, "cd sub && cd deep; cat d.txt");
    // `;` and `||` inside quoted arguments are not separators.
    ok(&fx, &format!("cd {repo}; rg \"a||b\" repo.txt"));
    ok(&fx, &format!("cd {repo}; rg 'a;b' repo.txt"));
    ok(&fx, "cd sub; ls 2>&1");
    ok(&fx, "cd sub && ls 2>&1 | wc -l");
    ok(&fx, "cd sub; ls # a;b is a comment");
}

#[test]
fn semicolon_after_proven_cd_keeps_deny_side_matrix() {
    let fx = fixture();
    let outside = fx.outside.display().to_string();
    let missing = fx.cwd.join("missing").display().to_string();
    let other = fx.other_role.join("note.txt").display().to_string();
    for bad in [
        format!("cd {outside}; ls"),
        format!("cd {missing}; ls"),
        "cd esc; ls".to_string(),
        "cd sub || ls".to_string(),
        "cd sub && ls || rg foo".to_string(),
        "cd sub | ls".to_string(),
        "cd sub; ls || cat s.txt".to_string(),
        "(cd sub; ls)".to_string(),
        "cd sub; (ls)".to_string(),
        "cd sub; touch x".to_string(),
        "cd sub; echo x > out".to_string(),
        "cd sub; env".to_string(),
        "cd sub; curl https://host-a/".to_string(),
        "cd sub; cat .env".to_string(),
        format!("cd sub; cat {other}"),
        "cd sub; $(echo ls)".to_string(),
        "cd sub\nls".to_string(),
        "cd sub".to_string(),
        "cd sub;".to_string(),
        "cd sub; ls; cd deep; ls".to_string(),
    ] {
        no(&fx, &bad);
    }
}

#[cfg(unix)]
#[test]
fn semicolon_after_and_chain_keeps_intermediate_cd_reachable() {
    let fx = fixture();
    // `work/a` and `work/sub/deep/a` are benign, but `work/sub/a` is a
    // symlink out of the roots. Once a `;` follows the `&&` list, a
    // successful `cd sub` (or a failed `cd deep`) makes `work/sub` a live
    // cwd for the tail, so it must stay in the checked set.
    no(&fx, "cd sub && ls; cat a");
    no(&fx, "cd sub && cd deep; cat a");
}

#[test]
fn semicolon_keeps_tight_root_cd_escape_refused() {
    let fx = fixture();
    let tight = vec![fx.cwd.clone()];
    let check = |line: &str| check_command(line, &fx.cwd, &tight, Some(&fx.home));
    // The pre-existing `&&` escape proof still narrows to the target.
    assert!(check("cd sub && cat ../f.txt").is_ok());
    // A `;` makes a failed `cd` reachable, so the outer cwd stays in scope.
    assert!(check("cd sub; cat ../f.txt").is_err());
    assert!(check("cd sub && ls; cat ../f.txt").is_err());
    assert!(check("cd sub && cd deep; cat ../s.txt").is_err());
}

#[test]
fn backlot_control_commands_stay_hard_denied_after_cd_semicolon() {
    let fx = fixture();
    let line = "cd sub; backlot card apply";
    no(&fx, line);
        assert!(
        crate::hook_pi_deny::check_hard_deny_with_home(
            line,
            "actor-t1-c1",
            Some(&fx.cwd),
            Some(&fx.studio),
            Some(&fx.home),
        )
        .is_err()
    );
}

#[test]
fn batch3_cd_semi_ansi_c_quoted_amp_and_symlink_cd_refused() {
    let fx = fixture();
    assert!(crate::readonly_cd_semi::raw_separators(r#"cd sub; echo $'\'' ; ls # '"#).is_none());
    no(&fx, r#"cd sub; echo $'\'' ; cat /etc/passwd # '"#);
    no(&fx, "cd sub; echo '>'&cat /etc/passwd");
    #[cfg(unix)]
    {
        let deep = fx.cwd.join("sub/deep");
        std::os::unix::fs::symlink(&deep, fx.cwd.join("lnk")).unwrap();
        no(&fx, "cd lnk; ls");
        no(&fx, "cd lnk/../../../..; cat etc/passwd");
    }
}
