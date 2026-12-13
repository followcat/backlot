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
