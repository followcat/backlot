//! C2B-03: explicit push URLs resolve through git's real rewrite rules —
//! `pushInsteadOf` first (even against a longer `insteadOf`), longest prefix
//! within a kind — without any network call.

use std::path::{Path, PathBuf};
use std::process::Command;

use backlot_model::event::PushPolicy;

use crate::cli::Env;
use crate::guard_git::GitContext;
use crate::test_support::TestDir;

use super::{is_remote_name, operand_target};

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Alice")
        .env("GIT_AUTHOR_EMAIL", "alice@example.com")
        .env("GIT_COMMITTER_NAME", "Alice")
        .env("GIT_COMMITTER_EMAIL", "alice@example.com")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn repo(root: &Path) -> PathBuf {
    let dir = root.join("repo");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-b", "main"]);
    std::fs::write(dir.join("f"), "base\n").unwrap();
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-m", "base"]);
    dir
}

#[test]
fn push_instead_of_beats_a_longer_instead_of_and_wins_longest_prefix() {
    let dir = TestDir::new("backlot-url-rewrite");
    let repo = repo(dir.path());
    let env = Env::default();
    let policy = PushPolicy::default();
    let ctx = GitContext::bare(&policy, &repo, &env);
    let raw = "https://github.com/acme/shop.git";

    assert_eq!(operand_target(raw, &repo, &ctx), raw);

    // A longer `insteadOf` prefix alone rewrites the operand.
    git(
        &repo,
        &[
            "config",
            "url.https://mirror.example/.insteadOf",
            "https://github.com/acme/",
        ],
    );
    assert_eq!(
        operand_target(raw, &repo, &ctx),
        "https://mirror.example/shop.git"
    );

    // A shorter `pushInsteadOf` prefix still wins for a push.
    git(
        &repo,
        &[
            "config",
            "url.https://push.example/.pushInsteadOf",
            "https://github.com/",
        ],
    );
    assert_eq!(
        operand_target(raw, &repo, &ctx),
        "https://push.example/acme/shop.git"
    );

    // Within `pushInsteadOf`, the longest matching prefix wins.
    git(
        &repo,
        &[
            "config",
            "url.https://deep.example/.pushInsteadOf",
            "https://github.com/acme/",
        ],
    );
    assert_eq!(
        operand_target(raw, &repo, &ctx),
        "https://deep.example/shop.git"
    );

    // A rewrite whose base contains a space survives the `--null` parsing.
    git(
        &repo,
        &[
            "config",
            "url.file:///tmp/my repo/.pushInsteadOf",
            "file:///raw/",
        ],
    );
    assert_eq!(
        operand_target("file:///raw/shop.git", &repo, &ctx),
        "file:///tmp/my repo/shop.git"
    );
}

#[test]
fn remote_names_and_explicit_operands_are_told_apart() {
    for name in ["origin", "upstream", "host-a"] {
        assert!(is_remote_name(name), "{name}");
    }
    for operand in [
        "https://host-a/alice/acme-shop.git",
        "git@host-a:alice/acme-shop.git",
        "/tmp/acme-shop",
        "../acme-shop",
        "~/acme-shop",
        "acme-shop.git",
        "",
    ] {
        assert!(!is_remote_name(operand), "{operand:?}");
    }
}
