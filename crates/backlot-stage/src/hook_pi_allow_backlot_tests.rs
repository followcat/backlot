//! Fail-first matrix for read-only `backlot` auto-allow in `hook_pi_allow`
//! (W0-L2 / #421 item 1).
//!
//! Direct reads keep proceeding for every writable tier, and an actor may
//! `cd` into a read root only for a proven read-only `backlot` chain. Writes,
//! target redirections, mutating verbs and unsupported `cd` shapes still ask.

use std::fs;
use std::path::PathBuf;

use crate::test_support::TestDir;

use super::should_auto_allow_role_cmd;

struct Fixture {
    dir: TestDir,
    work: PathBuf,
    integration: PathBuf,
    ext: PathBuf,
    outside: PathBuf,
    home: PathBuf,
}

fn fixture() -> Fixture {
    let dir = TestDir::new("bl-pi-backlot");
    let work = dir.join("work/t1");
    let integration = dir.join("work/integration");
    let ext = dir.join("ext-ro");
    let outside = dir.join("outside");
    let home = dir.join("home");
    for d in [&work, &integration, &ext, &outside, &home] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(work.join("main.rs"), "fn main() {}\n").unwrap();
    fs::write(ext.join("baseline.rs"), "needle\n").unwrap();
    Fixture {
        dir,
        work,
        integration,
        ext,
        outside,
        home,
    }
}

impl Fixture {
    fn allow(&self, role: &str, cmd: &str) -> bool {
        let role_dir = self.dir.join("roles").join(role);
        for sub in ["scratch", "tmp"] {
            fs::create_dir_all(role_dir.join(sub)).unwrap();
        }
        let (cwd, work_area) = if role == "director" {
            (self.integration.clone(), self.integration.clone())
        } else {
            (self.work.clone(), self.work.clone())
        };
        let repo_root = Some(self.work.as_path());
        should_auto_allow_role_cmd(
            cmd,
            &cwd,
            &work_area,
            repo_root,
            role,
            Some(&role_dir),
            &[self.work.clone(), self.ext.clone()],
            Some(&self.home),
        )
    }

    fn assert_allow(&self, role: &str, cmd: &str) {
        assert!(
            self.allow(role, cmd),
            "expected auto-allow for {role}: `{cmd}`"
        );
    }

    fn assert_ask(&self, cmd: &str) {
        for role in ["actor-t1-c1", "producer", "writer", "director"] {
            assert!(!self.allow(role, cmd), "expected ask for {role}: `{cmd}`");
        }
    }

    fn outside(&self, name: &str) -> String {
        self.outside.join(name).to_string_lossy().into_owned()
    }

    fn ext(&self) -> String {
        self.ext.to_string_lossy().into_owned()
    }

    fn work(&self) -> String {
        self.work.to_string_lossy().into_owned()
    }
}

#[test]
fn readonly_backlot_forms_auto_allow_for_every_writable_tier() {
    let f = fixture();
    let ext = f.ext();
    for role in ["actor-t1-c1", "producer", "writer", "director"] {
        for cmd in [
            "backlot guide",
            "backlot guide --grep permission --full",
            "backlot status",
            "backlot status --all --json --full",
            "backlot records --kind fix --json",
            "backlot msg show 421 --json",
            "backlot house-rule list --json",
            "backlot house-rule show AD-10",
            "backlot repo-note show",
            "backlot repo-note list",
            "backlot repo-note show --repo .",
            "backlot msg --help",
            "backlot msg show --help",
            "backlot house-rule list --help",
            "backlot house-rule show --help",
            "backlot repo-note show -h",
            "backlot --help",
            "backlot --version",
        ] {
            f.assert_allow(role, cmd);
            f.assert_allow(role, &format!("backlot repo-note show --repo {ext}"));
        }
    }
}

#[test]
fn actor_cd_into_a_read_root_allows_only_a_readonly_backlot_chain() {
    let f = fixture();
    let ext = f.ext();
    let outside = f.outside.to_string_lossy().into_owned();
    f.assert_allow("actor-t1-c1", &format!("cd {ext} && backlot status"));
    f.assert_allow("actor-t1-c1", &format!("cd {ext} && backlot guide --full"));
    f.assert_allow(
        "actor-t1-c1",
        &format!("cd {ext} && backlot msg show 1 && backlot status"),
    );
    f.assert_allow(
        "actor-t1-c1",
        &format!("cd {ext} && backlot repo-note show --repo {ext}"),
    );
    f.assert_allow(
        "actor-t1-c1",
        &format!("cd {ext} && backlot repo-note show --repo ."),
    );
    // Fixed tiers already proved a read-root cwd and keep that allowance.
    for role in ["producer", "writer", "director"] {
        f.assert_allow(role, &format!("cd {ext} && backlot status"));
    }
    for cmd in [
        format!("cd {outside} && backlot status"),
        format!("cd {outside}; backlot status"),
        format!("cd {ext}; backlot status"),
        format!("cd {ext} && backlot tell producer hi"),
        format!("cd {ext} && backlot repo-note show --repo {outside}"),
        format!("cd {ext} && backlot repo-note show --repo ../outside"),
        format!("cd {ext} && backlot repo-note show --repo $HOME"),
        format!("cd {ext} && backlot status > {outside}"),
        format!("cd {ext} && backlot status$(printf ' --studio other')"),
        format!("cd {ext} && backlot status && touch {outside}/x"),
        format!("cd {ext} && backlot status | touch {outside}/x"),
        format!("cd {outside} && cargo test"),
    ] {
        f.assert_ask(&cmd);
    }
}

#[test]
fn mutating_and_smuggled_backlot_forms_ask_for_every_tier() {
    let f = fixture();
    let outside = f.outside("out.txt");
    let work = f.work();
    let ext = f.ext();
    for cmd in [
        "backlot tell producer hi".to_string(),
        "backlot deliver --commits a..b --report reports/t1.md".to_string(),
        "backlot review --task t1".to_string(),
        "backlot verdict pass --report reports/t1.md".to_string(),
        "backlot cast --actor actor-t1-c1 --reason fixture".to_string(),
        "backlot task pause --task t1".to_string(),
        "backlot report --node retro --file reports/r.md".to_string(),
        "backlot progress doing".to_string(),
        "backlot check-run fmt".to_string(),
        "backlot house-rule remove AD-10".to_string(),
        "backlot house-rule show --json".to_string(),
        "backlot repo-note remove --id x".to_string(),
        "backlot msg send producer hi".to_string(),
        "backlot msg --help send producer hi".to_string(),
        "backlot house-rule --help remove AD-10".to_string(),
        "backlot status --help --studio other".to_string(),
        "backlot guide server --help".to_string(),
        "backlot status --json --help".to_string(),
        "backlot msg show 1 --help".to_string(),
        "backlot house-rule list --json --help".to_string(),
        "backlot house-rule show AD-10 --help".to_string(),
        "backlot house-rule remove --help".to_string(),
        "backlot repo-note remove --help".to_string(),
        "backlot msg send --help".to_string(),
        "backlot repo-note show --repo".to_string(),
        format!("backlot repo-note show --repo {outside}"),
        "backlot repo-note show --repo ../outside".to_string(),
        "backlot repo-note show --repo $HOME".to_string(),
        "backlot repo-note show --repo \"$HOME\"".to_string(),
        // A substitution expands after the guard lexes the line, so the proved
        // words are not the argv the shell runs.
        "backlot $(printf 'tell producer ')status".to_string(),
        "backlot status$(printf ' --studio other')".to_string(),
        "backlot $(printf 'deliver --commits a..b --report ')guide".to_string(),
        "backlot msg show 1$(printf ' --studio other')".to_string(),
        "backlot `printf 'tell producer '`status".to_string(),
        // An unexpanded `$name` or `${name}` still word-splits at run time.
        "backlot guide $HOME".to_string(),
        "backlot guide ${HOME}".to_string(),
        "backlot records --kind $X".to_string(),
        "backlot house-rule show $X".to_string(),
        "backlot repo-note show --member $X".to_string(),
        "X=\"--studio other\" && backlot guide $X".to_string(),
        "X=/outside && backlot repo-note show --repo $X".to_string(),
        // A here-string or heredoc feeds the command after lexing, and a
        // substitution anywhere on the line can still rewrite its words.
        "backlot status <<< \"--studio other\"".to_string(),
        "backlot status <<EOF\n--studio other\nEOF".to_string(),
        "echo $(date) && backlot status".to_string(),
        // Brace and glob expansion can turn one proved word into flags.
        "backlot guide {--studio,other}".to_string(),
        "backlot guide *".to_string(),
        "./backlot status".to_string(),
        "/tmp/backlot status".to_string(),
        format!("{}/backlot status", f.outside.display()),
        "backlot status --studio other".to_string(),
        "backlot status --remote host-a".to_string(),
        "backlot status --bogus".to_string(),
        format!("backlot status > {outside}"),
        format!("BACKLOT_STATE_DIR={work} backlot status"),
        "BACKLOT_STUDIO=other backlot status".to_string(),
        "env backlot status".to_string(),
        "uv run backlot status".to_string(),
        "command backlot status".to_string(),
        "nice backlot status".to_string(),
        "echo $(backlot tell producer hi)".to_string(),
        format!("cd {ext} && cargo test"),
    ] {
        f.assert_ask(&cmd);
    }
}

#[test]
fn director_branch_push_and_merge_gates_still_ask() {
    let f = fixture();
    for cmd in [
        "git push origin main",
        "git reset --hard HEAD",
        "git clean -fd",
        "git merge backlot/fixture",
    ] {
        assert!(
            !f.allow("director", cmd),
            "expected director gate to ask: `{cmd}`"
        );
    }
}

#[test]
fn producer_writer_write_env_and_network_reaches_still_ask() {
    let f = fixture();
    let work = f.work();
    for role in ["producer", "writer"] {
        for cmd in [
            format!("touch {work}/new.txt"),
            format!("echo x > {work}/new.txt"),
            "echo \"$PATH\"".to_string(),
            "printenv".to_string(),
            "env".to_string(),
            "curl https://host-a/s".to_string(),
            "ssh host-a".to_string(),
            "git add pi-guard.js".to_string(),
            "git push origin main".to_string(),
            format!("echo x > {work}/.git/hooks/pre-commit"),
            format!("touch {}/roles/actor-t1-c2/scratch/x", f.dir.display()),
        ] {
            assert!(!f.allow(role, &cmd), "expected ask for {role}: `{cmd}`");
        }
    }
}
