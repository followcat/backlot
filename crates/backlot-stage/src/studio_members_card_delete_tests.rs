//! Tests for Hollywood `studio-new` cards, `studio delete` / `restore`,
//! and remote `--server` dispatch with `--member` and `--new-repo`.

use std::fs;
use std::path::Path;

use backlot_model::hollywood::HollywoodKind;
use backlot_model::members::{MemberSpec, NewRepoSpec};
use backlot_model::req_results::StudioNewResult;
use backlot_model::req_wire::ReqAction;
use hc_proto::client::Client;
use hc_proto::codec::Reader;
use serde_json::{Value, json};

use crate::cli_testkit::{commit_in, fixture, git, ok, refused, scratch};
use crate::daemon::Stage;
use crate::doc_req_studio_seed::{FAKE_CAST, Server, base_of};
use crate::store;

fn init_repo(dir: &Path, file: &str) -> String {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-b", "main"]);
    fs::write(dir.join(file), "v1\n").unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-m", "init"]);
    git(dir, &["rev-parse", "HEAD"])
}

fn worktree_count(repo: &Path) -> usize {
    git(repo, &["worktree", "list", "--porcelain"])
        .lines()
        .filter(|l| l.starts_with("worktree "))
        .count()
}

async fn new_test_stage(base: &Path) -> Stage {
    let (core_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(core_side);
        let mut reader = Reader::new(read);
        let hello = reader.read_line().await.unwrap().unwrap();
        let request: Value = serde_json::from_slice(&hello).unwrap();
        let reply = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": request["id"],
            "result": {
                "generation": 1,
                "version": "fake-core 0.0",
                "framed": true,
                "core": {"id": "core-fake-1", "name": "fake-core"},
                "methods": [],
                "features": [],
            }
        }))
        .unwrap();
        use tokio::io::AsyncWriteExt;
        write.write_all(&reply).await.unwrap();
        write.write_all(b"\n").await.unwrap();
        while let Ok(Some(_)) = reader.read_frame().await {}
    });
    let (read, write) = tokio::io::split(client_side);
    let client = Client::open(Box::pin(read), Box::pin(write), None)
        .await
        .unwrap();
    let mut stage = Stage::for_test(client);
    stage.base = base.to_path_buf();
    stage
}

#[test]
fn hollywood_card_propose_show_and_apply_builds_and_rolls_back() {
    let (scratch, mut env) = scratch();
    env.vars.remove("BACKLOT_STUDIO");
    let cast = fixture(&scratch, "cast.toml", FAKE_CAST);
    let brief = fixture(&scratch, "brief.md", "# Build shop\nMake it work.\n");

    let web = scratch.files.join("web");
    let web_head = init_repo(&web, "web.txt");
    let web_short = git(&web, &["rev-parse", "--short=7", &web_head]);

    let origin = scratch.files.join("api-origin.git");
    fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "--bare", "-b", "main"]);
    let api_seed = scratch.files.join("api-seed");
    init_repo(&api_seed, "api.txt");
    git(
        &api_seed,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&api_seed, &["push", "origin", "main"]);
    let api = scratch.files.join("api");
    git(
        &scratch.files,
        &["clone", origin.to_str().unwrap(), api.to_str().unwrap()],
    );
    git(&api_seed, &["checkout", "-b", "dev"]);
    let api_dev = commit_in(&api_seed, "api-dev");
    git(&api_seed, &["push", "origin", "dev"]);

    ok(
        &env,
        &format!(
            "hollywood propose studio-new --studio acme-shop --title Shop --member {} --member {}#origin/dev --new-repo proto --cast {cast} --brief {brief} --why initial-workspace --as hollywood",
            web.display(),
            api.display(),
        ),
    );

    let shown = ok(&env, "card show 1");
    let expected_ws = store::studio_dir(&scratch.dir, "acme-shop").join("workspace");
    assert!(
        shown.contains(&format!("repo: {}", expected_ws.display())),
        "{shown}"
    );
    let (web_real, api_real) = (
        crate::test_support::real_path(&web),
        crate::test_support::real_path(&api),
    );
    assert!(
        shown.contains(&format!(
            "web ← {} @ HEAD ({web_short})",
            web_real.display()
        )),
        "{shown}"
    );
    assert!(
        shown.contains(&format!(
            "api ← {} @ origin/dev (will fetch)",
            api_real.display()
        )),
        "{shown}"
    );
    assert!(shown.contains("proto ← new repo (main)"), "{shown}");

    let hdir = store::hollywood_dir(&scratch.dir);
    let user_by = backlot_model::EventBy {
        role: "user".into(),
        session: None,
        via: None,
    };
    store::append_hollywood(&hdir, |_, _| {
        Ok::<_, std::convert::Infallible>(store::HPending {
            event: backlot_model::hollywood::NewHollywoodEvent::new(
                user_by,
                HollywoodKind::CardApplied { card: 1 },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let stage = rt.block_on(new_test_stage(&scratch.dir));
    stage.hcards(&hdir).unwrap();

    let sdir = store::studio_dir(&scratch.dir, "acme-shop");
    let state = store::load_state(&sdir).unwrap();
    assert_eq!(state.studio.as_ref().unwrap().members.len(), 3);
    assert_eq!(
        git(&expected_ws.join("api"), &["rev-parse", "HEAD"]),
        api_dev
    );
    assert!(expected_ws.join("proto/.git").is_dir());

    // Now test late failure rollback on `card apply`: second member refers to a
    // configured remote branch that does not exist on origin when apply fetches it.
    ok(
        &env,
        &format!(
            "hollywood propose studio-new --studio fail-shop --title Fail --member {} --member {}#origin/nope --cast {cast} --brief {brief} --why bad-remote-ref --as hollywood",
            web.display(),
            api.display(),
        ),
    );
    let hstate = store::load_hstate(&hdir).unwrap();
    let seq2 = *hstate.cards.keys().max().unwrap();
    store::append_hollywood(&hdir, |_, _| {
        Ok::<_, std::convert::Infallible>(store::HPending {
            event: backlot_model::hollywood::NewHollywoodEvent::new(
                backlot_model::EventBy {
                    role: "user".into(),
                    session: None,
                    via: None,
                },
                HollywoodKind::CardApplied { card: seq2 },
            ),
            files: Vec::new(),
        })
    })
    .unwrap();
    stage.hcards(&hdir).unwrap();

    let hstate = store::load_hstate(&hdir).unwrap();
    let card2 = &hstate.cards[&seq2];
    assert_eq!(card2.state, backlot_model::hollywood::CardState::Failed);
    assert!(card2.detail.contains("api"), "{}", card2.detail);
    assert!(!store::studio_dir(&scratch.dir, "fail-shop").exists());
    // `web` worktree from the failed card apply was rolled back and pruned!
    assert_eq!(worktree_count(&web), 2);
}

#[test]
fn delete_removes_clean_keeps_dirty_and_preserves_new_repo_across_restore() {
    let (scratch, env) = scratch();
    let cast = fixture(&scratch, "cast.toml", FAKE_CAST);

    let web = scratch.files.join("web");
    let worker = scratch.files.join("worker");
    init_repo(&web, "web.txt");
    init_repo(&worker, "worker.txt");

    ok(
        &env,
        &format!(
            "studio new --studio acme-shop --title Shop --member {} --member {} --new-repo proto --cast {cast} --as user",
            web.display(),
            worker.display(),
        ),
    );
    ok(
        &env,
        "studio finish --studio acme-shop --reason done --force --as user",
    );

    let ws = store::studio_dir(&scratch.dir, "acme-shop").join("workspace");
    let dirty_file = ws.join("web/untracked.txt");
    fs::write(&dirty_file, "uncommitted\n").unwrap();

    // Dirty member blocks delete and names `kept worktree workspace/web — uncommitted changes`.
    let blocked = refused(&env, "studio delete acme-shop --json --as user");
    let v: Value = serde_json::from_str(&blocked).unwrap();
    assert_eq!(v["archived"], false, "{blocked}");
    assert!(
        blocked.contains("kept worktree workspace/web — uncommitted changes"),
        "{blocked}"
    );
    assert!(ws.join("web").exists());

    // Once cleaned up, delete removes both member worktrees, prunes source repos,
    // keeps `workspace/proto`, and archives cleanly.
    fs::remove_file(&dirty_file).unwrap();
    let deleted = ok(&env, "studio delete acme-shop --json --as user");
    let dv: Value = serde_json::from_str(&deleted).unwrap();
    assert_eq!(dv["archived"], true, "{deleted}");
    assert_eq!(worktree_count(&web), 1);
    assert_eq!(worktree_count(&worker), 1);

    let archives = store::archived_studios(&scratch.dir).unwrap();
    assert_eq!(archives.len(), 1);
    assert!(archives[0].1.join("workspace/proto/.git").is_dir());
    assert!(!archives[0].1.join("workspace/web").exists());

    // Restore brings `--new-repo proto` back and a subsequent delete works cleanly.
    let archived_name = &archives[0].0;
    ok(&env, &format!("studio restore {archived_name} --as user"));
    let restored_ws = store::studio_dir(&scratch.dir, "acme-shop").join("workspace");
    assert!(restored_ws.join("proto/.git").is_dir());

    // Archive stamp uses whole seconds; sleep 1.1s so the second delete gets a distinct stamp.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let redeleted = ok(&env, "studio delete acme-shop --json --as user");
    let rv: Value = serde_json::from_str(&redeleted).unwrap();
    assert_eq!(rv["archived"], true, "{redeleted}");
}

#[test]
fn delete_force_removes_dirty_materialized_worktree_and_archives() {
    let (scratch, env) = scratch();
    let cast = fixture(&scratch, "cast.toml", FAKE_CAST);
    let web = scratch.files.join("web");
    init_repo(&web, "web.txt");

    ok(
        &env,
        &format!(
            "studio new --studio acme-shop --title Shop --member {} --cast {cast} --as user",
            web.display(),
        ),
    );
    ok(
        &env,
        "studio finish --studio acme-shop --reason done --force --as user",
    );
    fs::write(
        store::studio_dir(&scratch.dir, "acme-shop").join("workspace/web/dirty.txt"),
        "keep not\n",
    )
    .unwrap();

    let out = ok(&env, "studio delete acme-shop --force --json --as user");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["archived"], true, "{out}");
    assert_eq!(worktree_count(&web), 1);
}

#[test]
fn remote_server_studio_new_with_members_and_new_repo() {
    let (scratch, env) = scratch();
    let mut server = Server::start(&env);
    let web = scratch.files.join("web");
    let head = init_repo(&web, "web.txt");
    let short = git(&web, &["rev-parse", "--short=7", &head]);

    let dry: StudioNewResult = server.typed(
        &ReqAction::StudioNew {
            id: "acme-shop".into(),
            title: "Shop".into(),
            repo: String::new(),
            cast: FAKE_CAST.into(),
            mode: None,
            studio_kind: None,
            init: false,
            no_git: false,
            members: vec![MemberSpec {
                name: "web".into(),
                path: web.to_string_lossy().into_owned(),
                git_ref: None,
            }],
            new_repos: vec![NewRepoSpec {
                name: "proto".into(),
                branch: "main".into(),
            }],
            ask: None,
            dry_run: true,
        },
        None,
    );
    assert!(dry.dry_run);
    let web_real = crate::test_support::real_path(&web);
    assert!(
        dry.members_plan
            .iter()
            .any(|l| l.contains(&format!("web ← {} @ HEAD ({short})", web_real.display()))),
        "{:?}",
        dry.members_plan
    );
    assert!(
        dry.members_plan
            .iter()
            .any(|l| l == "proto ← new repo (main)"),
        "{:?}",
        dry.members_plan
    );

    let created: StudioNewResult = server.typed(
        &ReqAction::StudioNew {
            id: "acme-shop".into(),
            title: "Shop".into(),
            repo: String::new(),
            cast: FAKE_CAST.into(),
            mode: None,
            studio_kind: None,
            init: false,
            no_git: false,
            members: vec![MemberSpec {
                name: "web".into(),
                path: web.to_string_lossy().into_owned(),
                git_ref: None,
            }],
            new_repos: vec![NewRepoSpec {
                name: "proto".into(),
                branch: "main".into(),
            }],
            ask: None,
            dry_run: false,
        },
        None,
    );
    assert_eq!(created.seq, Some(1));
    let sdir = store::studio_dir(&base_of(&env), "acme-shop");
    assert!(sdir.join("workspace/web").is_dir());
    assert!(sdir.join("workspace/proto/.git").is_dir());
}

fn init_repo_with_submodule(files: &Path, name: &str) -> std::path::PathBuf {
    let sub_bare = files.join("sub.git");
    if !sub_bare.exists() {
        fs::create_dir_all(&sub_bare).unwrap();
        git(&sub_bare, &["init", "--bare", "-b", "main"]);
        let sub_seed = files.join("sub-seed");
        fs::create_dir_all(&sub_seed).unwrap();
        git(&sub_seed, &["init", "-b", "main"]);
        fs::write(sub_seed.join("lib.txt"), "sub\n").unwrap();
        git(&sub_seed, &["add", "."]);
        git(&sub_seed, &["commit", "-m", "sub init"]);
        git(
            &sub_seed,
            &["remote", "add", "origin", sub_bare.to_str().unwrap()],
        );
        git(&sub_seed, &["push", "origin", "main"]);
    }
    let sub_sha = git(&sub_bare, &["rev-parse", "HEAD"]);

    let dir = files.join(name);
    fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-b", "main"]);
    fs::write(dir.join("web.txt"), "v1\n").unwrap();
    let modules = format!(
        "[submodule \"vendor/sub\"]\n\tpath = vendor/sub\n\turl = {}\n",
        sub_bare.display()
    );
    fs::write(dir.join(".gitmodules"), modules).unwrap();
    fs::create_dir_all(dir.join("vendor/sub")).unwrap();
    git(&dir, &["add", "web.txt", ".gitmodules"]);
    git(
        &dir,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{sub_sha},vendor/sub"),
        ],
    );
    git(&dir, &["commit", "-m", "init with submodule"]);
    dir
}

fn setup_submodule_member_studio(
    scratch: &crate::cli_testkit::Scratch,
    env: &crate::cli::Env,
    init_submodule: bool,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let cast = fixture(scratch, "cast.toml", FAKE_CAST);
    let web = init_repo_with_submodule(&scratch.files, "web");
    ok(
        env,
        &format!(
            "studio new --studio acme-shop --title Shop --member {} --cast {cast} --as user",
            web.display(),
        ),
    );
    let ws = store::studio_dir(&scratch.dir, "acme-shop").join("workspace");
    if init_submodule {
        git(
            &ws.join("web"),
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "update",
                "--init",
            ],
        );
    }
    (web, ws)
}

#[test]
fn delete_removes_clean_member_worktree_with_uninitialized_submodule() {
    let (scratch, env) = scratch();
    let (web, ws) = setup_submodule_member_studio(&scratch, &env, false);
    ok(
        &env,
        "studio finish --studio acme-shop --reason done --force --as user",
    );
    assert!(ws.join("web/vendor/sub").is_dir());

    let out = ok(&env, "studio delete acme-shop --json --as user");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["archived"], true, "{out}");
    assert_eq!(v["removed_worktrees"], json!(["workspace/web"]), "{out}");
    assert!(v["kept"].as_array().unwrap().is_empty(), "{out}");
    assert_eq!(worktree_count(&web), 1);
}

#[test]
fn delete_removes_clean_member_worktree_with_initialized_submodule() {
    let (scratch, env) = scratch();
    let (web, ws) = setup_submodule_member_studio(&scratch, &env, true);
    ok(
        &env,
        "studio finish --studio acme-shop --reason done --force --as user",
    );

    let dry = ok(&env, "studio delete acme-shop --dry-run --json --as user");
    let dry_v: Value = serde_json::from_str(&dry).unwrap();
    assert_eq!(dry_v["archived"], false, "{dry}");
    assert_eq!(
        dry_v["removed_worktrees"],
        json!(["workspace/web"]),
        "{dry}"
    );
    assert!(ws.join("web").exists());

    let out = ok(&env, "studio delete acme-shop --json --as user");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["archived"], true, "{out}");
    assert_eq!(v["removed_worktrees"], json!(["workspace/web"]), "{out}");
    assert!(v["kept"].as_array().unwrap().is_empty(), "{out}");
    assert_eq!(worktree_count(&web), 1);
}

#[test]
fn delete_keeps_dirty_member_worktree_in_submodule_repo_until_force() {
    let (scratch, env) = scratch();
    let (web, ws) = setup_submodule_member_studio(&scratch, &env, true);
    fs::write(ws.join("web/vendor/sub/dirty.txt"), "wip\n").unwrap();
    ok(
        &env,
        "studio finish --studio acme-shop --reason done --force --as user",
    );

    let blocked = refused(&env, "studio delete acme-shop --json --as user");
    let bv: Value = serde_json::from_str(&blocked).unwrap();
    assert_eq!(bv["archived"], false, "{blocked}");
    assert!(
        blocked.contains("kept worktree workspace/web — uncommitted changes"),
        "{blocked}"
    );
    assert!(ws.join("web").exists());

    let out = ok(&env, "studio delete acme-shop --force --json --as user");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["archived"], true, "{out}");
    assert_eq!(worktree_count(&web), 1);
}
