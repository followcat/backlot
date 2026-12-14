//! Fail-first matrix for the read-only `backlot` CLI surface (W0-L2 / #421 item 1).
//!
//! Routine ledger and compiled-doc reads must pass the read-only classifier;
//! every mutating verb, target-redirecting flag, redirection and substitution
//! must still be refused, and the hard-deny guards must keep their old verdicts.

use std::fs;
use std::path::{Path, PathBuf};

use crate::hook_pi_deny::check_hard_deny_with_home;
use crate::readonly_cmd::check_command;
use crate::test_support::TestDir;

struct Fixture {
    _dir: TestDir,
    work: PathBuf,
    studio: PathBuf,
    outside: PathBuf,
    home: PathBuf,
    roots: Vec<PathBuf>,
}

/// One command line per element, mixed literals and `format!` values.
macro_rules! lines {
    ($($line:expr),+ $(,)?) => {
        vec![$($line.to_string()),+]
    };
}

fn fixture() -> Fixture {
    let dir = TestDir::new("bl-ro-backlot");
    let work = dir.join("work/t1");
    let studio = dir.join("studio");
    let outside = dir.join("outside");
    let home = dir.join("home");
    for d in [
        &work,
        &studio,
        &outside,
        &home,
        &studio.join("roles/actor-t1-c2/scratch"),
    ] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(work.join("main.rs"), "fn main() {}\n").unwrap();
    let roots = vec![work.clone(), studio.clone()];
    Fixture {
        _dir: dir,
        work,
        studio,
        outside,
        home,
        roots,
    }
}

impl Fixture {
    fn allow(&self, cmd: &str) -> bool {
        check_command(cmd, &self.work, &self.roots, Some(&self.home)).is_ok()
    }

    fn assert_allow(&self, cmd: &str) {
        assert!(self.allow(cmd), "expected read-only allow for `{cmd}`");
    }

    fn assert_refuse(&self, cmd: &str) {
        assert!(!self.allow(cmd), "expected read-only refusal for `{cmd}`");
    }

    fn studio_path(&self) -> &Path {
        &self.studio
    }

    fn hard_deny(&self, cmd: &str) -> bool {
        check_hard_deny_with_home(
            cmd,
            "actor-t1-c1",
            Some(&self.work),
            Some(&self.studio),
            Some(&self.home),
        )
        .is_err()
    }
}

#[test]
fn readonly_backlot_forms_are_allowed() {
    let f = fixture();
    let studio = f.studio_path().to_string_lossy().into_owned();
    let work = f.work.to_string_lossy().into_owned();
    for cmd in lines![
        "backlot guide",
        "backlot guide server",
        "backlot guide --grep permission",
        "backlot guide --grep=permission --full",
        "backlot status",
        "backlot status --json",
        "backlot status --all --json --full",
        "backlot records",
        "backlot records --all --json",
        "backlot records --kind fix",
        "backlot records --kind=fix --json",
        "backlot msg show 421",
        "backlot msg show '#421' --json",
        "backlot house-rule list",
        "backlot house-rule list --json",
        "backlot house-rule show AD-10",
        "backlot house-rule show --id AD-10 --json",
        "backlot house-rule show --id=AD-11",
        "backlot repo-note show",
        "backlot repo-note show --member api",
        "backlot repo-note show --member=api",
        format!("backlot repo-note show --repo {work}"),
        format!("backlot repo-note show --repo={work}"),
        format!("backlot repo-note show --repo {studio}"),
        "backlot repo-note show --repo .",
        "backlot repo-note list",
        "backlot --help",
        "backlot -h",
        "backlot --version",
        "backlot -V",
        "backlot guide --help",
        "backlot status -h",
        "backlot records --help",
        "backlot msg --help",
        "backlot msg show --help",
        "backlot house-rule --help",
        "backlot house-rule list --help",
        "backlot house-rule show --help",
        "backlot repo-note -h",
        "backlot repo-note show -h",
        format!("cd {studio} && backlot status"),
        format!("cd {studio} && backlot msg show 1"),
    ] {
        f.assert_allow(&cmd);
    }
}

#[test]
fn mutating_and_redirecting_backlot_forms_are_refused() {
    let f = fixture();
    let outside = f.outside.to_string_lossy().into_owned();
    for cmd in lines![
        "backlot tell producer hi",
        "backlot deliver --commits a..b --report reports/t1.md",
        "backlot review --task t1",
        "backlot verdict pass --report reports/t1.md",
        "backlot cast --actor actor-t1-c1 --reason fixture",
        "backlot task pause --task t1",
        "backlot report --node retro --file reports/r.md",
        "backlot progress doing",
        "backlot ask --file /home/user/question.md",
        "backlot reply 1",
        "backlot check-run fmt",
        "backlot house-rule add AD-1",
        "backlot house-rule disable AD-10",
        "backlot house-rule enable AD-10",
        "backlot house-rule remove AD-10",
        "backlot repo-note propose --id x --text t --why w",
        "backlot repo-note remove --id x",
        "backlot repo-note add x",
        "backlot msg send producer hi",
        "backlot status --studio other",
        "backlot status --remote host-a",
        "backlot status --session s",
        "backlot status --server host-a/s",
        "backlot status --as user",
        "backlot status --task t1",
        "backlot status --via x",
        "backlot status --output out",
        "backlot status --state-dir /tmp/x",
        "backlot status --bogus",
        "backlot status --json=true",
        "backlot status --full=1",
        "backlot guide --unknown",
        "backlot guide --grep",
        "backlot guide --grep --full",
        "backlot guide --grep=",
        "backlot guide one two",
        "backlot records --kind",
        "backlot records --kind=",
        "backlot msg show",
        "backlot msg show 1 2",
        "backlot msg show -1",
        "backlot msg show 1 --studio other",
        "backlot house-rule show",
        "backlot house-rule show --json",
        "backlot house-rule show --id",
        "backlot house-rule show --id=",
        "backlot repo-note show --repo",
        "backlot repo-note show --repo=",
        "backlot repo-note show --member=",
        "backlot repo-note show --repo --member api",
        format!("backlot repo-note show --repo {outside}"),
        format!("backlot repo-note show --repo={outside}"),
        "backlot repo-note show --repo /home/user/shop",
        "backlot repo-note show --repo ../outside",
        "backlot repo-note show --repo=../outside",
        "backlot repo-note show --repo $HOME",
        "backlot repo-note show --repo . --help",
        "backlot guide $HOME",
        "backlot guide ${HOME}",
        "backlot records --kind $X",
        "backlot house-rule show $X",
        "backlot repo-note show --member $X",
        "backlot guide {--studio,other}",
        "backlot guide *",
        "./backlot status",
        "/tmp/backlot status",
        format!("{outside}/backlot status"),
        "BACKLOT_STUDIO=other backlot status",
        "env backlot status",
        "backlot msg --help send producer hi",
        "backlot house-rule --help remove AD-10",
        "backlot status --help --studio other",
        "backlot status -h extra",
        "backlot guide server --help",
        "backlot guide --help --full",
        "backlot house-rule show --help AD-10",
        "backlot status --json --help",
        "backlot msg show 1 --help",
        "backlot house-rule list --json --help",
        "backlot house-rule show AD-10 --help",
        "backlot house-rule remove --help",
        "backlot house-rule disable -h",
        "backlot repo-note remove --help",
        "backlot msg send --help",
        "backlot repo-note --help show",
        "backlot",
        "backlot --help extra",
        "backlot --version extra",
        "",
    ] {
        f.assert_refuse(&cmd);
    }
    for cmd in lines![
        format!("backlot status > {outside}"),
        format!("backlot status >> {outside}"),
        "backlot status $(echo hi)".to_string(),
        "backlot guide `echo x`".to_string(),
        format!("cd {outside} && backlot status"),
        format!("cd {outside} && backlot guide"),
        format!("cd {outside}; backlot status"),
        format!("cd {outside} && backlot status > {outside}"),
        format!("cd {outside} && backlot tell producer hi"),
    ] {
        f.assert_refuse(&cmd);
    }
}

#[test]
fn hard_deny_guards_keep_refusing_control_and_secret_reaches() {
    let f = fixture();
    let other_scratch = f
        .studio
        .join("roles/actor-t1-c2/scratch/escape.txt")
        .to_string_lossy()
        .into_owned();
    for cmd in lines![
        "backlot card apply c1",
        "backlot card cancel c1",
        "backlot design sign",
        "backlot approve --person actor-t1-c1 --decision allow",
        "backlot studio member add alice",
        "echo x > .git/hooks/pre-commit",
        "git add pi-guard.js",
        "cat .env",
        "cat .config/backlot/secrets.toml",
        "cat /home/alice/.ssh/id_rsa",
        "printenv PATH",
        "env",
        format!("echo x > {other_scratch}"),
    ] {
        assert!(f.hard_deny(&cmd), "hard deny must refuse `{cmd}`");
    }
    // A plain read-only `backlot` line still clears the same deny layer.
    for cmd in ["backlot status", "backlot guide", "backlot msg show 1"] {
        assert!(!f.hard_deny(cmd), "hard deny must not block `{cmd}`");
    }
}
