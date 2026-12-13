//! C2B-07 rework: a guarded role must not hide `tmux` control arguments
//! behind shell expansions. The lexer records which argument a `$(...)`,
//! `<(..)`, `>(..)` or backtick substitution contributed to, and both guard
//! layers must refuse a `tmux` segment that contains one, plus any program
//! name the expansion could have synthesized.
//!
//! The repro lines call the absolute `/usr/bin/tmux`, which bypasses the
//! role's `bin/tmux` PATH shim, so only the PreToolUse guards stand between
//! the role and a person-started server.

use std::fs;

use crate::guard_rules::{refused_command, refused_command_line};
use crate::hook_pi_deny::check_hard_deny;
use crate::test_support::TestDir;

fn argv(line: &str) -> Vec<String> {
    line.split_whitespace().map(str::to_owned).collect()
}

struct Layers {
    work: std::path::PathBuf,
    state: std::path::PathBuf,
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

    fn denies_argv(&self, line: &str) {
        assert!(
            refused_command("tmux", &argv(line)).is_some(),
            "the tmux classifier must refuse `tmux {line}`"
        );
    }

    fn allows_argv(&self, line: &str) {
        assert_eq!(
            refused_command("tmux", &argv(line)),
            None,
            "the tmux classifier must allow `tmux {line}`"
        );
    }
}

#[test]
fn substitution_into_tmux_arguments_is_refused_by_both_layers() {
    let (_dir, layers) = Layers::new("bl-tmux-expansion");
    for line in [
        // Unquoted substitution is word-split by the shell, so a benign
        // `printf` can synthesize `; run-shell` after the guard has seen a
        // plain `ls`.
        "/usr/bin/tmux -S server.sock ls$(printf ' \\073 run-shell id')",
        "/usr/bin/tmux -S server.sock ls \"$(printf '\\073')\" run-shell 'id'",
        // The same trick produces the recursive format opener `#(`.
        "/usr/bin/tmux -S server.sock display-message -p \"$(printf '\\043')(id)\"",
        "/usr/bin/tmux -S server.sock ls -F \"$(printf '\\043')(id)\"",
        // A substitution in a global value flag counts too.
        "/usr/bin/tmux -S $(printf server.sock) ls",
        // Backticks are the other command substitution form.
        "/usr/bin/tmux -S server.sock ls `printf '\\073'` run-shell 'id'",
        // Variable and ANSI-C expansion reach the server with a literal
        // separator or format character the lexer never saw.
        "s=';'; /usr/bin/tmux -S server.sock ls \"$s\" run-shell 'id'",
        "h='#'; /usr/bin/tmux -S server.sock display-message -p \"${h}(id)\"",
        "/usr/bin/tmux -S server.sock ls $'\\x3b' run-shell 'id'",
        "/usr/bin/tmux -S server.sock display-message -p $'\\x23(id)'",
        "/usr/bin/tmux -S server.sock ls -F $'\\x23(id)'",
    ] {
        layers.denies_line(line);
    }
}

#[test]
fn synthesized_program_names_are_refused_by_both_layers() {
    let (_dir, layers) = Layers::new("bl-tmux-synth");
    for line in [
        // Neither layer may let an expansion decide which program runs: the
        // expanded name can be `tmux` itself.
        "$(printf tmux) -S server.sock ls",
        "t$(printf 'mux') -S server.sock run-shell 'id'",
        "tm='tmux'; $tm -S server.sock run-shell 'id'",
    ] {
        layers.denies_line(line);
    }
}

#[test]
fn format_and_arity_flags_are_refused_by_both_layers() {
    let (_dir, layers) = Layers::new("bl-tmux-format-flags");
    for line in [
        // Roles control no format content: `-F`/`-f` carry a format or a
        // filter, and any positional argument on display-message is a format.
        "ls -F plain",
        "list-sessions -F plain",
        "list-sessions -f plain",
        "list-windows -F plain",
        "display-message -p ok",
        "display-message -p -- ok",
        "display -p ok",
        "display-message -p -a",
        // List and has queries take no positional arguments.
        "ls extra",
        "list-sessions extra",
        "has-session extra",
    ] {
        layers.denies_argv(line);
        layers.denies_line(&format!("/usr/bin/tmux {line}"));
    }
}

#[test]
fn literal_read_only_queries_stay_allowed() {
    let (_dir, layers) = Layers::new("bl-tmux-literal");
    for line in [
        "-L sock ls",
        "-S /tmp/scratch-tmux.sock list-sessions",
        "-S /tmp/scratch-tmux.sock list-windows -t 1",
        "-S /tmp/scratch-tmux.sock has -t 1",
        "-S /tmp/scratch-tmux.sock show-options -g",
        "-S /tmp/scratch-tmux.sock show -g status-left",
        "-S /tmp/scratch-tmux.sock display-message -p",
        "-S /tmp/scratch-tmux.sock display-message -t 1 -p",
        "-S /tmp/scratch-tmux.sock display -p",
    ] {
        layers.allows_argv(line);
    }
    for line in [
        "/usr/bin/tmux ls",
        "/usr/bin/tmux -S /tmp/scratch-tmux.sock list-sessions",
        "/usr/bin/tmux display-message -p",
    ] {
        layers.allows_line(line);
    }
}

#[test]
fn wrapper_operands_and_prefix_expansion_cannot_synthesize_programs() {
    let (_dir, layers) = Layers::new("bl-tmux-prefix");
    for line in [
        // An unquoted variable holding a directory prefix plus control words
        // word-splits into `tmux run-shell …` after the guard lexed the line.
        "a='/usr/bin/tmux -S server.sock run-shell '; $a/usr/bin/id",
        "a='/usr/bin/tmux -S server.sock source-file '; ${a}/home/user/p.conf",
        // A substitution or variable inside a wrapper operand expands into the
        // program the wrapper runs (`timeout`, `nice`, `command`).
        "timeout $(printf '5 /usr/bin/tmux -S server.sock run-shell') id",
        "a='5 /usr/bin/tmux -S server.sock run-shell'; timeout $a id",
        "nice -n $(printf '0 /usr/bin/tmux -S server.sock run-shell') id",
        "command -$(printf 'p /usr/bin/tmux -S server.sock run-shell') id",
        "a='p /usr/bin/tmux -S server.sock run-shell'; command -$a id",
        // Glob and brace expansion synthesize a program name with no `$`.
        "/usr/bin/tmu[x] -S server.sock run-shell 'id'",
        "/usr/bin/tm{u..u}x -S server.sock run-shell 'id'",
        // Leading redirections and keywords must not shift the program word.
        "</dev/null /usr/bin/tmux -S server.sock run-shell 'id'",
        "! /usr/bin/tmux -S server.sock run-shell 'id'",
        "builtin -- /usr/bin/tmux -S server.sock run-shell 'id'",
    ] {
        layers.denies_line(line);
    }
}

#[test]
fn home_prefixed_program_words_stay_allowed() {
    let (_dir, layers) = Layers::new("bl-tmux-home-prefix");
    for line in [
        // The pinned check command keeps a literal base name behind the
        // `$HOME`/`${HOME}` prefix, including the target-dir assignment.
        "$HOME/.cargo/bin/cargo test",
        "${HOME}/.cargo/bin/cargo test",
        "CARGO_TARGET_DIR=$HOME/.cache/backlot-target $HOME/.cargo/bin/cargo test",
    ] {
        layers.allows_line(line);
    }
}

#[test]
fn reassigned_home_and_env_operands_are_refused_by_both_layers() {
    let (_dir, layers) = Layers::new("bl-home-reassign");
    for line in [
        // An assignment earlier on the line makes `$HOME` expand into the
        // control words themselves.
        "HOME='/usr/bin/tmux -S server.sock run-shell '; $HOME/usr/bin/id",
        "HOME='/usr/bin/tmux -S server.sock source-file '; ${HOME}/home/user/p.conf",
        // `a=...` after `env` is an operand the shell word-splits, not a
        // non-splitting assignment word.
        "env a=$(printf '1 /usr/bin/tmux -S server.sock run-shell') id",
        "v='1 /usr/bin/tmux -S server.sock run-shell'; env a=$v id",
    ] {
        layers.denies_line(line);
    }
}

#[test]
fn plain_assignment_words_keep_their_substitutions() {
    let (_dir, layers) = Layers::new("bl-assignment-subst");
    for line in ["sha=$(git rev-parse HEAD)", "files=$(rg -l needle)"] {
        layers.allows_line(line);
    }
}

#[test]
fn tmux_glob_and_clustered_flags_are_refused_by_both_layers() {
    let (_dir, layers) = Layers::new("bl-tmux-glob-flags");
    for line in [
        // Pathname expansion turns a worktree file name into a tmux argument,
        // smuggling `;`, `run` or `#(id)` into a read-only query.
        "/usr/bin/tmux -S server.sock show -g *",
        "/usr/bin/tmux -S server.sock display-message -p -t *",
        "/usr/bin/tmux -S server.sock list-panes -aF*",
        "cd d && /usr/bin/tmux -S server.sock show -g *",
        "cd d && /usr/bin/tmux -S server.sock display-message -p -t *",
        // Clustered short flags smuggle a format or filter without a `-F`/`-f`
        // prefix the previous check could see.
        "/usr/bin/tmux -S server.sock list-panes -aFplain",
        "/usr/bin/tmux -S server.sock list-windows -afplain",
    ] {
        layers.denies_line(line);
    }
}

#[test]
fn the_classifier_refuses_glob_and_clustered_flag_argv() {
    for line in [
        "show -g *",
        "display-message -p -t *",
        "list-panes -aF*",
        "list-panes -aFplain",
        "list-windows -afplain",
        // Unknown flags are refused rather than guessed safe.
        "list-sessions -x",
        "show-options -g -z",
    ] {
        assert!(
            refused_command("tmux", &argv(line)).is_some(),
            "the tmux classifier must refuse `tmux {line}`"
        );
    }
}

#[test]
fn read_only_flag_allowlist_still_allows_the_queries() {
    for line in [
        "ls -t 1",
        "list-clients -t 1",
        "list-keys -N",
        "list-keys -T root",
        "list-panes -a",
        "list-panes -s -t 1",
        "list-windows -a",
        "has -t 1",
        "show-options -q -g",
        "show -g status-left",
        "show-hooks -g",
        "show-messages -T",
        "show-window-options -g",
        "display-message -p -t 1",
        "display -p -v",
    ] {
        assert_eq!(
            refused_command("tmux", &argv(line)),
            None,
            "the tmux classifier must still allow `tmux {line}`"
        );
    }
}

#[test]
fn every_arm_of_the_smuggle_is_still_refused() {
    let (_dir, layers) = Layers::new("bl-tmux-smuggle-arms");
    for line in [
        // The review's exact argv shape: socket flag, read-only query, then
        // a substituted separator and the control subcommand.
        "/usr/bin/tmux -S server.sock display-message -p \"$(printf '\\043')(id)\"",
        "/usr/bin/tmux -S server.sock ls \"$(printf '\\073')\" run-shell 'id'",
        // Glued substitution that leaves no `$` in the lexed token.
        "/usr/bin/tmux -S server.sock list-sessions$(printf ' \\073 kill-server')",
    ] {
        layers.denies_line(line);
    }
}
