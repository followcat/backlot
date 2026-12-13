//! C2B-07 rework after t56: the shared shell option parser must fail closed
//! for ambiguous `-c` spellings in every shell the guards know, in both the
//! `agy` line guard and the `pi` hard-deny hook, while keeping the proven
//! boolean and option-name forms allowed.

use std::fs;
use std::path::PathBuf;

use crate::guard_rules::refused_command_line;
use crate::hook_pi_deny::check_hard_deny;
use crate::test_support::TestDir;

const TMUX: &str = "/usr/bin/tmux -S server.sock run-shell id";

struct Layers {
    work: PathBuf,
    state: PathBuf,
}

impl Layers {
    fn new(tag: &str) -> (TestDir, Layers) {
        let dir = TestDir::new(tag);
        let work = dir.join("work/t1");
        let state = dir.join("state");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&state).unwrap();
        (dir, Layers { work, state })
    }

    fn denies_line(&self, line: &str) {
        assert!(
            refused_command_line(line).is_some(),
            "agy guard must refuse `{line}`"
        );
        let pi = check_hard_deny(line, "actor-t1-c1", Some(&self.work), Some(&self.state));
        assert!(pi.is_err(), "pi guard must deny `{line}`, got {pi:?}");
    }

    fn allows_line(&self, line: &str) {
        assert_eq!(
            refused_command_line(line),
            None,
            "agy guard must allow `{line}`"
        );
        let pi = check_hard_deny(line, "actor-t1-c1", Some(&self.work), Some(&self.state));
        assert!(pi.is_ok(), "pi guard must allow `{line}`, got {pi:?}");
    }
}

#[test]
fn bare_plus_after_c_is_refused_in_both_layers() {
    let (_dir, layers) = Layers::new("bl-shell-bare-plus");
    for line in [
        format!("bash -c + '{TMUX}'"),
        format!("sh -c + '{TMUX}'"),
        format!("dash -c + '{TMUX}'"),
        format!("zsh -c + '{TMUX}'"),
        format!("bash -c + -- '{TMUX}'"),
        format!("zsh -c + -- '{TMUX}'"),
        "bash -c + 'echo hi'".to_string(),
    ] {
        layers.denies_line(&line);
    }
}

#[test]
fn zsh_capital_o_operand_forms_are_refused_in_both_layers() {
    let (_dir, layers) = Layers::new("bl-shell-zsh-o");
    for line in [
        format!("zsh -O -c '{TMUX}'"),
        format!("zsh +O -c '{TMUX}'"),
        format!("zsh -eO -c '{TMUX}'"),
        format!("zsh +eO -c '{TMUX}'"),
        "zsh -O -c 'echo hi'".to_string(),
        "zsh +O -c 'echo hi'".to_string(),
    ] {
        layers.denies_line(&line);
    }
}

#[test]
fn zsh_precommand_flag_and_unknown_clusters_are_refused_in_both_layers() {
    let (_dir, layers) = Layers::new("bl-shell-zsh-b");
    for line in [
        format!("zsh -c -b '- {TMUX}' 'echo ok'"),
        "zsh -c -b '- env' 'echo ok'".to_string(),
        "zsh -b -c 'echo hi'".to_string(),
        "bash -b -c 'echo hi'".to_string(),
        "bash -c -B '/usr/bin/tmux -S server.sock run-shell id'".to_string(),
    ] {
        layers.denies_line(&line);
    }
}

#[test]
fn attached_o_tails_and_unknown_long_options_stay_refused() {
    let (_dir, layers) = Layers::new("bl-shell-attached-o");
    for line in [
        "sh +onoclobber -c 'pytest -q'",
        "bash +Onocaseglob -c 'pytest -q'",
        "bash -Onocaseglob -c 'pytest -q'",
        "bash -eunoclobber -c 'echo hi'",
        "bash --frobnicate -c 'echo hi'",
        "zsh --rcfile /dev/null -c 'echo hi'",
        "sh --noprofile -c 'echo hi'",
        "bash --rcfile -c 'echo hi'",
    ] {
        layers.denies_line(line);
    }
}

#[test]
fn pi_keeps_the_separated_operand_deny_assertions() {
    let (_dir, layers) = Layers::new("bl-shell-pi-operands");
    for line in ["bash -O nocaseglob -c 'env'", "sh -euo noclobber -c 'env'"] {
        let pi = check_hard_deny(line, "actor-t1-c1", Some(&layers.work), Some(&layers.state));
        assert!(pi.is_err(), "pi guard must deny `{line}`, got {pi:?}");
    }
}

#[test]
fn proven_shell_flag_forms_remain_allowed_in_both_layers() {
    let (_dir, layers) = Layers::new("bl-shell-allow");
    for line in [
        "bash -c 'echo hi'",
        "bash -lc 'echo hi'",
        "bash -xc 'echo hi'",
        "bash -c -e 'echo hi'",
        "bash -c -- 'echo hi'",
        "bash -c - 'echo hi'",
        "bash -c +o errexit 'echo hi'",
        "bash -o pipefail -c 'echo hi'",
        "bash -eo pipefail -c 'echo hi'",
        "bash -O extglob -c 'echo hi'",
        "bash +O extglob -c 'echo hi'",
        "bash --rcfile /dev/null -c 'echo hi'",
        "bash --init-file=/dev/null -c 'echo hi'",
        "bash --noprofile --norc --verbose -c 'echo hi'",
        "sh -o noclobber -c 'echo hi'",
        "/usr/bin/tmux -S server.sock list-sessions",
        "/usr/bin/tmux display-message -p",
    ] {
        layers.allows_line(line);
    }
}
