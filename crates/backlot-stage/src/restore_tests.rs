//! `backlot studio list --archived` and `backlot studio restore` (L7,
//! M3): a deleted studio's ledger lists from `archive/` and comes
//! back as a finished studio, refusing a name already taken.

use std::fs;

use crate::cli::Env;
use crate::cli_testkit::*;
use crate::store;

/// A git repo at `path` with one commit.
fn git_repo(path: &std::path::Path) {
    fs::create_dir_all(path).unwrap();
    git(path, &["init", "-b", "main"]);
    fs::write(path.join("README.md"), "base\n").unwrap();
    git(path, &["add", "."]);
    git(path, &["commit", "-m", "base"]);
}

/// A finished studio named `name` with one requirement, then deleted
/// — archived to `archive/<name>-<stamp>/`.
fn archived_studio(scratch: &Scratch, env: &Env, repo_name: &str, name: &str) {
    let repo = scratch.files.join(repo_name);
    git_repo(&repo);
    let cast = fixture(scratch, &format!("cast-{name}.toml"), CAST_TOML);
    let req = fixture(scratch, &format!("req-{name}.md"), "# req\n");
    ok(
        env,
        &format!(
            "studio new --studio {name} --title {name} --repo {} --cast {cast}",
            repo.display()
        ),
    );
    ok(
        env,
        &format!("req revise --studio {name} --file {req} --summary shop --as producer"),
    );
    ok(
        env,
        &format!("studio finish --studio {name} --reason done --as user"),
    );
    ok(env, &format!("studio delete {name} --as user"));
}

/// `studio list` no longer shows the deleted studio; `--archived`
/// shows it with its stamp, repo and last requirement summary.
#[test]
fn archived_studios_list_after_delete() {
    let (scratch, env) = scratch();
    archived_studio(&scratch, &env, "repo-shop", "acme-shop");

    // The live list is empty.
    let live = ok(&env, "studio list");
    assert!(!live.contains("acme-shop"), "{live}");

    let json = ok(&env, "studio list --archived --json");
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let rows = v["archived"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{json}");
    let row = &rows[0];
    assert!(
        row["name"].as_str().unwrap().starts_with("acme-shop-"),
        "{json}"
    );
    assert_eq!(row["studio"], "acme-shop", "{json}");
    assert!(
        !row["stamp"].as_str().unwrap().is_empty(),
        "the stamp is carried: {json}"
    );
    // The ledger records the canonical repo path; on macOS the temp
    // dir sits behind the `/var` → `/private/var` link.
    let repo = scratch.files.join("repo-shop");
    crate::test_support::assert_same_path(row["repo"].as_str().unwrap_or(""), &repo);
    assert_eq!(row["requirement"], "shop", "{json}");

    let table = ok(&env, "studio list --archived");
    for want in ["acme-shop", "shop", "repo-shop"] {
        assert!(table.contains(want), "table misses '{want}': {table}");
    }
    assert!(table.contains("stamp"), "{table}");
}

/// `studio restore` brings an archived studio back as a finished
/// studio; a second restore of the same name refuses, and `--name`
/// renames it.
#[test]
fn restore_brings_a_studio_back_finished() {
    let (scratch, env) = scratch();
    archived_studio(&scratch, &env, "repo-shop", "acme-shop");
    let archived_name = store::archived_studios(&scratch.dir).unwrap()[0].0.clone();

    // A dry run changes nothing.
    let dry = ok(
        &env,
        &format!("studio restore {archived_name} --dry-run --as user"),
    );
    assert!(dry.contains("would restore"), "{dry}");
    assert!(!store::studio_dir(&scratch.dir, "acme-shop").exists());

    let out = ok(&env, &format!("studio restore {archived_name} --as user"));
    assert!(out.contains("restored"), "{out}");
    let dir = store::studio_dir(&scratch.dir, "acme-shop");
    assert!(dir.join("events.jsonl").is_file());

    // It comes back finished and listed as its own studio.
    let list = ok(&env, "studio list");
    assert!(list.contains("acme-shop"), "{list}");
    assert!(list.contains("finished"), "{list}");
    let state = store::load_state(&dir).unwrap();
    assert!(state.finished.is_some());

    // The name is taken now: a second restore refuses, `--name` works.
    let err = refused(&env, &format!("studio restore {archived_name} --as user"));
    assert!(err.contains("already exists"), "{err}");
    let err = refused(
        &env,
        &format!("studio restore {archived_name} --name acme-shop --as user"),
    );
    assert!(err.contains("already exists"), "{err}");
    let out = ok(
        &env,
        &format!("studio restore {archived_name} --name acme-shop-copy --as user"),
    );
    assert!(out.contains("acme-shop-copy"), "{out}");
    assert!(store::studio_dir(&scratch.dir, "acme-shop-copy").is_dir());
}

/// Only the user restores; a working role is refused.
#[test]
fn restore_is_the_users() {
    let (_scratch, env) = scratch();
    let err = refused(&env, "studio restore whatever --as producer");
    assert!(err.contains("the user"), "{err}");
}

/// Whether no staged restore tree is left under `<base>/staging`.
fn staging_is_empty(base: &std::path::Path) -> bool {
    match fs::read_dir(base.join("staging")) {
        Ok(mut entries) => entries.next().is_none(),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// The archive of the one studio `archived_studio` finished.
fn only_archive(base: &std::path::Path) -> std::path::PathBuf {
    store::archived_studios(base).unwrap()[0].1.clone()
}

/// A copy that fails on one unreadable entry leaves no half-populated
/// `studios/<name>` and no staged tree, so fixing the entry and retrying
/// succeeds.
#[test]
fn a_failed_restore_leaves_no_half_studio_and_a_retry_succeeds() {
    use std::os::unix::fs::PermissionsExt;

    let (scratch, env) = scratch();
    archived_studio(&scratch, &env, "repo-shop", "acme-shop");
    let archived_name = store::archived_studios(&scratch.dir).unwrap()[0].0.clone();
    let secret = only_archive(&scratch.dir).join("reports/secret.md");
    fs::create_dir_all(secret.parent().unwrap()).unwrap();
    fs::write(&secret, "private\n").unwrap();
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).unwrap();

    let err = refused(&env, &format!("studio restore {archived_name} --as user"));
    assert!(
        err.contains("secret.md"),
        "the refusal names the unreadable entry: {err}"
    );
    let dest = store::studio_dir(&scratch.dir, "acme-shop");
    assert!(
        !dest.exists(),
        "a failed restore left a half studio, so a retry is refused: {}",
        dest.display()
    );
    assert!(
        staging_is_empty(&scratch.dir),
        "a failed restore left its staging tree behind"
    );

    fs::set_permissions(&secret, fs::Permissions::from_mode(0o644)).unwrap();
    let out = ok(&env, &format!("studio restore {archived_name} --as user"));
    assert!(out.contains("restored"), "{out}");
    assert!(dest.join("events.jsonl").is_file());
    assert!(
        dest.join("reports/secret.md").is_file(),
        "the retry copies every entry"
    );
}

/// A symlink in the archive is refused by name — never silently skipped
/// — and the failed attempt leaves neither a destination nor staging.
#[test]
fn a_symlink_in_the_archive_is_refused_not_skipped() {
    let (scratch, env) = scratch();
    archived_studio(&scratch, &env, "repo-shop", "acme-shop");
    let archived_name = store::archived_studios(&scratch.dir).unwrap()[0].0.clone();
    let archive = only_archive(&scratch.dir);
    fs::create_dir_all(archive.join("reports")).unwrap();
    std::os::unix::fs::symlink("/home/user/elsewhere", archive.join("reports/link.md")).unwrap();

    let err = refused(&env, &format!("studio restore {archived_name} --as user"));
    assert!(
        err.contains("symlink") && err.contains("link.md"),
        "the symlink refusal names it: {err}"
    );
    let dest = store::studio_dir(&scratch.dir, "acme-shop");
    assert!(!dest.exists(), "a refused restore left a half studio");
    assert!(
        staging_is_empty(&scratch.dir),
        "a refused restore left its staging tree behind"
    );

    fs::remove_file(archive.join("reports/link.md")).unwrap();
    let out = ok(&env, &format!("studio restore {archived_name} --as user"));
    assert!(out.contains("restored"), "{out}");
}

/// M-18 regression: restoring into a base where `<base>/studios/` does not yet
/// exist creates the parent directory before renaming the staged copy.
#[test]
fn restore_succeeds_when_studios_parent_directory_does_not_exist() {
    let (scratch, env) = scratch();
    archived_studio(&scratch, &env, "repo-shop", "acme-shop");
    let archived_name = store::archived_studios(&scratch.dir).unwrap()[0].0.clone();
    let studios_dir = scratch.dir.join("studios");
    if studios_dir.exists() {
        fs::remove_dir_all(&studios_dir).unwrap();
    }
    assert!(!studios_dir.exists());

    let out = ok(&env, &format!("studio restore {archived_name} --as user"));
    assert!(out.contains("restored"), "{out}");
    assert!(store::studio_dir(&scratch.dir, "acme-shop").join("events.jsonl").is_file());
}
