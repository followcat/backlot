//! `detect` tests (U5): fake directory trees under a temporary
//! HOME, fake executables that print a version, a fake `$SHELL`
//! that exports a login PATH — no real agent is ever needed. The
//! `run` seam stays the real `run_timed`: a shell script is a real
//! child, so a failing or hanging `--version` is exercised for
//! real too.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::cli::Env;
use crate::runners::detect::{self, Scope, Source};
use crate::test_support::TestDir;

/// One scratch root per test.
fn dir(name: &str) -> TestDir {
    TestDir::new(&format!("backlot-detect-test-{name}"))
}

/// An executable shell script `<dir>/<name>` running `body`.
fn exe(dir: &Path, name: &str, body: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

/// A fake login shell: prints start-up noise, replaces PATH with
/// `login_bin` — like a profile rebuilding it from scratch — then
/// runs the `-lc` command with /bin/sh.
fn fake_shell(dir: &Path, login_bin: &Path) -> PathBuf {
    exe(
        dir,
        "fake-shell",
        &format!(
            "echo profile-noise\nexport PATH=\"{}\"\nshift\nexec /bin/sh -c \"$1\"",
            login_bin.display()
        ),
    )
}

/// The real seams over a hand-built environment: `env` is the only
/// map the search reads, `run_timed` is the real child runner.
fn scope(env: &Env) -> Scope<'_> {
    detect::scope(env)
}

fn env(vars: &[(&str, &str)]) -> Env {
    Env {
        vars: vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<BTreeMap<_, _>>(),
    }
}

/// A binary on the inherited PATH is found first — no PATH write
/// is ever needed for it.
#[test]
fn the_inherited_path_wins_first() {
    let root = dir("inherited");
    let bin = root.join("bin");
    let claude = exe(&bin, "claude", "echo 2.1.330");
    // A login shell and a known dir both carry it too — the
    // inherited PATH still wins.
    let login = root.join("login");
    exe(&login, "claude", "echo 9.9.9");
    let shell = fake_shell(&root, &login);
    let home = root.join("home");
    exe(&home.join(".local/bin"), "claude", "echo 8.8.8");
    let env = env(&[
        ("PATH", &bin.to_string_lossy()),
        ("SHELL", &shell.to_string_lossy()),
        ("HOME", &home.to_string_lossy()),
    ]);
    let found = detect::find("claude", &scope(&env)).unwrap();
    assert_eq!(found.path, claude);
    assert_eq!(found.version.as_deref(), Some("2.1.330"));
    assert_eq!(found.source, Source::Inherited);
    assert!(!found.needs_path());
}

/// A binary only the login shell's PATH reaches: `Source::Login`,
/// "needs PATH" — its directory must reach the runner env.
#[test]
fn the_login_shell_path_is_the_second_place() {
    let root = dir("login");
    let login = root.join("login-bin");
    let codex = exe(&login, "codex", "echo 0.55.0");
    let shell = fake_shell(&root, &login);
    let home = root.join("home");
    let env = env(&[
        ("PATH", "/nonexistent-dir"),
        ("SHELL", &shell.to_string_lossy()),
        ("HOME", &home.to_string_lossy()),
    ]);
    let found = detect::find("codex", &scope(&env)).unwrap();
    assert_eq!(found.path, codex);
    assert_eq!(found.version.as_deref(), Some("0.55.0"));
    assert_eq!(found.source, Source::Login);
    assert!(found.needs_path());
}

/// A spawn refused `ETXTBSY` is retried until the writer closes, and
/// any other spawn error comes straight back — the bounded retry
/// `run_timed` gives a script some forked child still holds open.
#[cfg(unix)]
#[test]
fn a_text_busy_spawn_is_retried() {
    let mut attempts = 0;
    let out = detect::spawn_retrying(|| {
        attempts += 1;
        if attempts < 3 {
            Err(std::io::Error::from_raw_os_error(libc::ETXTBSY))
        } else {
            Ok(42_u32)
        }
    });
    assert_eq!(out.unwrap(), 42);
    assert_eq!(attempts, 3);

    let mut attempts = 0;
    let denied = detect::spawn_retrying(|| {
        attempts += 1;
        Err::<u32, _>(std::io::Error::from_raw_os_error(libc::EACCES))
    });
    assert_eq!(denied.unwrap_err().raw_os_error(), Some(libc::EACCES));
    assert_eq!(attempts, 1);
}

/// Under `~/.nvm/versions/node/*/bin` the newest version's binary
/// wins, and `Source::Known` is "needs PATH" too.
#[test]
fn the_newest_nvm_version_wins() {
    let root = dir("nvm");
    let home = root.join("home");
    let node = home.join(".nvm/versions/node");
    exe(&node.join("v8.1.0/bin"), "claude", "echo 8.1.0");
    exe(&node.join("v24.19.0/bin"), "claude", "echo 24.19.0");
    // A name that parses no version sorts after every real one.
    exe(&node.join("lts/bin"), "claude", "echo 0.0.1");
    let env = env(&[
        ("PATH", "/nonexistent-dir"),
        ("HOME", &home.to_string_lossy()),
    ]);
    let found = detect::find("claude", &scope(&env)).unwrap();
    assert_eq!(
        found.path,
        node.join("v24.19.0/bin").join("claude"),
        "{}",
        found.path.display()
    );
    assert_eq!(found.version.as_deref(), Some("24.19.0"));
    assert_eq!(found.source, Source::Known);
    assert!(found.needs_path());
}

/// The first hit wins — even when its `--version` fails. A PATH
/// `claude` that cannot start is reported "not working" at its own
/// source, never skipped for a login-shell one behind it.
#[test]
fn a_binary_that_fails_version_is_not_working() {
    let root = dir("broken");
    let bin = root.join("bin");
    let claude = exe(&bin, "claude", "exit 1");
    let login = root.join("login");
    exe(&login, "claude", "echo 9.9.9");
    let shell = fake_shell(&root, &login);
    let env = env(&[
        ("PATH", &bin.to_string_lossy()),
        ("SHELL", &shell.to_string_lossy()),
        ("HOME", &root.join("home").to_string_lossy()),
    ]);
    let found = detect::find("claude", &scope(&env)).unwrap();
    assert_eq!(found.path, claude);
    assert_eq!(found.version, None);
    assert_eq!(found.source, Source::Inherited);
}

/// A `--version` that never answers is the same "not working": the
/// child is killed at the timeout, the hit still reported.
#[test]
fn a_hanging_version_probe_is_killed() {
    let root = dir("hanging");
    let bin = root.join("bin");
    let claude = exe(&bin, "claude", "sleep 10");
    let env = env(&[("PATH", &bin.to_string_lossy())]);
    let found = detect::find("claude", &scope(&env)).unwrap();
    assert_eq!(found.path, claude);
    assert_eq!(found.version, None);
}

/// Escape sequences and control characters are stripped from the
/// version line, and only its first line counts.
#[test]
fn the_version_line_is_cleaned() {
    let root = dir("clean");
    let bin = root.join("bin");
    exe(
        &bin,
        "devin",
        "printf '\\033[32m1.2.3\\033[0m\\r\\nsecond line\\n'",
    );
    let env = env(&[("PATH", &bin.to_string_lossy())]);
    let found = detect::find("devin", &scope(&env)).unwrap();
    assert_eq!(found.version.as_deref(), Some("1.2.3"));
}

/// A node CLI found under a fake nvm bin: its `#!/usr/bin/env node`
/// script can only answer `--version` when the binary's own
/// directory — where `node` sits — leads the child's PATH, exactly
/// like the `[runner_env]` write gives a role. The inherited PATH
/// lacks it, like a core started over ssh.
#[test]
fn a_node_cli_is_probed_with_its_own_bin_on_path() {
    let root = dir("node-cli");
    let home = root.join("home");
    let bin = home.join(".nvm/versions/node/v24.19.0/bin");
    // A fake `node`: run the script argument with /bin/sh — close
    // enough for a version line.
    exe(&bin, "node", "exec /bin/sh \"$@\"");
    // The agent is a node script, like cmd and cline under nvm:
    // `env` resolves `node` on the child's PATH or the shebang
    // fails.
    let cmd = bin.join("cmd");
    std::fs::write(&cmd, "#!/usr/bin/env node\necho cmd 1.2.3\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&cmd, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let env = env(&[
        ("PATH", "/nonexistent-dir"),
        ("HOME", &home.to_string_lossy()),
    ]);
    let found = detect::find("cmd", &scope(&env)).unwrap();
    assert_eq!(found.path, cmd);
    assert_eq!(found.version.as_deref(), Some("cmd 1.2.3"));
    assert_eq!(found.source, Source::Known);
    assert!(found.needs_path());
}

/// Nothing on PATH, no `$SHELL`, no known dir: the runner is
/// simply missing — `find` answers `None`.
#[test]
fn missing_everywhere_is_none() {
    let root = dir("missing");
    let env = env(&[
        ("PATH", "/nonexistent-dir"),
        ("HOME", &root.join("home").to_string_lossy()),
    ]);
    assert!(detect::find("cline", &scope(&env)).is_none());
}

/// An unset `$SHELL` skips the login-shell step quietly — the
/// known dirs still answer.
#[test]
fn no_shell_skips_the_login_step() {
    let root = dir("noshell");
    let home = root.join("home");
    let cline = exe(&home.join(".volta/bin"), "cline", "echo 1.0.0");
    let env = env(&[
        ("PATH", "/nonexistent-dir"),
        ("HOME", &home.to_string_lossy()),
    ]);
    let found = detect::find("cline", &scope(&env)).unwrap();
    assert_eq!(found.path, cline);
    assert_eq!(found.source, Source::Known);
}

/// `backlot runners` prints every runner with its verdict — the
/// binary's path `~`-shortened when it lives under HOME, its
/// version, "needs PATH" only for a login-shell or known-dir hit.
#[test]
fn the_runners_table_shows_each_verdict() {
    let root = dir("table");
    let home = root.join("home");
    let bin = root.join("bin");
    exe(&bin, "claude", "echo 2.1.330");
    let login = root.join("login");
    let codex = exe(&login, "codex", "echo 0.55.0");
    let shell = fake_shell(&root, &login);
    let cline = exe(&home.join(".volta/bin"), "cline", "echo 1.0.0");
    let env = env(&[
        ("PATH", &bin.to_string_lossy()),
        ("SHELL", &shell.to_string_lossy()),
        ("HOME", &home.to_string_lossy()),
    ]);
    let out = detect::report(&env).unwrap();
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines[0].split_whitespace().collect::<Vec<_>>(),
        ["runner", "status", "version", "path", "needs", "PATH"],
        "{out}"
    );
    let row = |runner: &str| {
        lines
            .iter()
            .find(|l| l.starts_with(&format!("{runner} ")))
            .copied()
            .unwrap_or_else(|| panic!("no row for {runner}:\n{out}"))
    };
    // claude on the inherited PATH: found, no PATH write.
    assert!(
        row("claude").contains("found") && row("claude").contains("2.1.330"),
        "{}",
        row("claude")
    );
    assert!(row("claude").contains(&bin.join("claude").to_string_lossy().to_string()));
    // codex only on the login shell's PATH: needs PATH yes.
    let codex_row = row("codex");
    assert!(codex_row.contains("yes"), "{codex_row}");
    assert!(codex_row.contains(&codex.to_string_lossy().to_string()));
    // cline under HOME displays `~`-shortened.
    let cline_row = row("cline");
    assert!(
        cline_row.contains("~/.volta/bin/cline"),
        "{cline_row} (real path {})",
        cline.display()
    );
    // Everyone else is missing — path and version are dashes.
    for runner in ["devin", "cursor", "opencode", "cmd", "agy"] {
        let r = row(runner);
        assert!(r.contains("missing"), "{r}");
        assert!(r.contains(" - "), "{r}");
    }
}

/// `backlot runners` parses, needs no core and no flags beyond the
/// common ones.
#[test]
fn the_command_needs_nothing_but_args() {
    let (_scratch, env) = crate::cli_testkit::scratch();
    let out = crate::cli_testkit::ok(&env, "runners");
    assert!(out.contains("runner"), "{out}");
    assert!(out.contains("claude"), "{out}");
    crate::cli_testkit::usage(&env, "runners --bogus");
}

/// `runners --json` (G4): the same verdicts as a document — every
/// runner's status, version, path and `needs_path`, plus the models
/// and effort levels the New Studio dialog's cast table cycles.
/// `fake` ships no binary: it gets a row only where its `tools/`
/// script exists — a dev build, as here.
#[test]
fn the_runners_json_lists_models_and_efforts() {
    let root = dir("json");
    let home = root.join("home");
    let bin = root.join("bin");
    exe(&bin, "claude", "echo 2.1.330");
    let env = env(&[
        ("PATH", &bin.to_string_lossy()),
        ("HOME", &home.to_string_lossy()),
    ]);
    let out = detect::report_json(&env).unwrap();
    let rows: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("bad json '{out}': {e}"));
    let rows = rows.as_array().unwrap();
    let row = |runner: &str| {
        rows.iter()
            .find(|r| r["runner"] == runner)
            .unwrap_or_else(|| panic!("no row for {runner}:\n{out}"))
    };
    // The detection rows match the table's verdicts.
    let claude = row("claude");
    assert_eq!(claude["status"], "found");
    assert_eq!(claude["version"], "2.1.330");
    assert_eq!(
        claude["path"],
        bin.join("claude").to_string_lossy().as_ref()
    );
    assert_eq!(claude["needs_path"], false);
    // The catalog, not the draft alone: the aliases `--model`
    // documents plus the full ids the guide casts.
    assert_eq!(
        claude["models"],
        serde_json::json!([
            "sonnet",
            "opus",
            "haiku",
            "fable",
            "claude-sonnet-5-5",
            "claude-haiku-5-5"
        ])
    );
    // `--effort`'s real list: low through max.
    assert_eq!(
        claude["efforts"],
        serde_json::json!(["low", "medium", "high", "xhigh", "max"])
    );
    // A missing runner reports `missing`, no path — and still
    // lists its catalog so the dialog's picker has options; the
    // draft `gpt-5.3-codex` is not in codex's own `/model` list,
    // so the merge keeps it on top.
    let codex = row("codex");
    assert_eq!(codex["status"], "missing");
    assert!(codex["path"].is_null());
    assert_eq!(codex["models"].as_array().unwrap()[0], "gpt-5.3-codex");
    assert!(
        codex["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m == "gpt-6.1-sol"),
        "codex's catalog names the CLI's own list: {:?}",
        codex["models"]
    );
    // `model_reasoning_effort`'s union across the CLI's own model
    // list — `ultra` is on most, per-model refusal is codex's own.
    assert_eq!(
        codex["efforts"],
        serde_json::json!(["low", "medium", "high", "xhigh", "max", "ultra"])
    );
    // `cursor`, `devin`, `cmd` and `opencode` carry no effort flag
    // (the cast rule); `agy` takes the whole documented list.
    for runner in ["cursor", "devin", "cmd", "opencode"] {
        assert_eq!(row(runner)["efforts"], serde_json::json!([]), "{runner}");
    }
    assert_eq!(
        row("agy")["efforts"],
        serde_json::json!(["low", "medium", "high", "xhigh", "max"])
    );
    assert_eq!(
        row("cline")["efforts"],
        serde_json::json!(["none", "low", "medium", "high", "xhigh"])
    );
    assert_eq!(
        row("pi")["efforts"],
        serde_json::json!(["none", "low", "medium", "high", "xhigh", "max"])
    );
    // `fake` on a dev build: its tools script, found, with efforts.
    let fake = row("fake");
    assert_eq!(fake["status"], "found");
    assert!(
        fake["path"]
            .as_str()
            .unwrap()
            .ends_with("tools/fake-runner.sh"),
        "{fake}"
    );
    assert_eq!(
        fake["efforts"],
        serde_json::json!(["low", "medium", "high"])
    );
}

/// Every runner's `models` is its real catalog: non-empty, no id
/// twice, the wizard's draft always present. Cursor's catalog goes
/// beyond `auto` — `grok` ids are among what `--list-models`
/// documented. Cline's are all `cline-pass/` ids — the only ones
/// `provider()` accepts.
#[test]
fn the_runners_json_lists_each_runners_catalog() {
    let root = dir("catalogs");
    let env = env(&[
        ("PATH", "/nonexistent-dir"),
        ("HOME", &root.join("home").to_string_lossy()),
    ]);
    let out = detect::report_json(&env).unwrap();
    let rows: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("bad json '{out}': {e}"));
    let rows = rows.as_array().unwrap();
    let row = |runner: &str| {
        rows.iter()
            .find(|r| r["runner"] == runner)
            .unwrap_or_else(|| panic!("no row for {runner}:\n{out}"))
    };
    for runner in [
        "claude", "codex", "cursor", "devin", "cline", "omp", "pi", "cmd", "opencode", "agy",
        "fake",
    ] {
        let models = row(runner)["models"].as_array().unwrap();
        assert!(!models.is_empty(), "{runner} lists no catalog");
        let mut seen = std::collections::BTreeSet::new();
        for m in models {
            let id = m.as_str().unwrap();
            assert!(seen.insert(id), "{runner} lists {id} twice");
        }
        let draft = match runner {
            "claude" => "sonnet",
            "codex" => "gpt-5.3-codex",
            "cursor" => "auto",
            "devin" => "swe-2-max",
            "cline" => "cline-pass/deepseek-v4.1-flash-1017",
            "omp" => "cline-pass/cline-pass/deepseek-v4.1-flash-1017",
            "pi" => "opendesign/deepseek-v4.1-flash-eco",
            "cmd" => "deepseek/deepseek-v4.1-flash",
            "opencode" => "anthropic/claude-sonnet-5-5",
            "agy" => "gemini-4-neon-high",
            _ => "m",
        };
        assert!(
            models.iter().any(|m| m == draft),
            "{runner}'s catalog dropped its draft {draft}: {models:?}"
        );
    }
    let cursor = row("cursor")["models"].as_array().unwrap();
    assert_eq!(cursor[0], "auto");
    assert!(
        cursor.len() > 2 && cursor.iter().any(|m| m.as_str().unwrap().contains("grok")),
        "cursor offers more than auto — grok among them: {cursor:?}"
    );
    let cline = row("cline")["models"].as_array().unwrap();
    assert!(
        cline
            .iter()
            .all(|m| m.as_str().unwrap().starts_with("cline-pass/")),
        "cline takes only cline-pass ids: {cline:?}"
    );
}
