//! C2B-07 rework after t52: the shell prefix state must not let a role
//! splice, indirectly assign or leave `HOME` mutable, and substitutions in
//! assignment or keyword words must not hide a synthesized `tmux` program.
//! Redirection, `coproc` and bash `function` wrappers must not shift the
//! program word past either guard layer.

use std::fs;

use crate::guard_rules::refused_command_line;
use crate::hook_pi_deny::check_hard_deny;
use crate::test_support::TestDir;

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
}

#[test]
fn spliced_or_indirect_home_mutation_is_refused() {
    let (_dir, layers) = Layers::new("bl-home-splice");
    for line in [
        // A line continuation hides the assignment name from the raw line
        // scan; the lexer joins it back into `HOME=`.
        "H\\\nOME='/usr/bin/tmux -S server.sock run-shell '; $HOME/usr/bin/id",
        "H\\\nOME=/usr/bin/tmux; \"$HOME\" -S server.sock run-shell id",
        // Quote splicing hides the name from the outer-quote trim.
        "export 'HO'ME='/usr/bin/tmux -S server.sock run-shell '; $HOME/usr/bin/id",
        "unset 'HO'ME; timeout $HOME 5 /usr/bin/tmux -S server.sock run-shell id",
        // Indirect variable names can only be seen through the mutating
        // builtin itself, so any such invocation must disable `$HOME` trust.
        "a=HO; b=ME; export \"$a$b=/usr/bin/tmux -S server.sock run-shell \"; $HOME/usr/bin/id",
        "a=HO; b=ME; export \"$a$b=/usr/bin/tmux\"; \"$HOME\" -S server.sock run-shell id",
        "a=HO; b=ME; unset \"$a$b\"; timeout $HOME 5 /usr/bin/tmux -S server.sock run-shell id",
        "a=HO; b=ME; IFS= read \"$a$b\" <<'EOF'\n/usr/bin/tmux -S server.sock run-shell\nEOF\n$HOME/usr/bin/id",
        "a=HO; b=ME; printf -v \"$a$b\" '/usr/bin/tmux -S server.sock run-shell '; $HOME/usr/bin/id",
        // `eval` is a mutating builtin for the whole line, and must stay so
        // when the evaluated assignment is quote-spliced.
        "eval 'HO''ME=/usr/bin/tmux'; \"$HOME\" -S server.sock run-shell id",
        // A bare expansion has no literal basename to trust; after `HOME`
        // is cleared it becomes no word at all.
        "\"$HOME\" -S server.sock run-shell id",
        "a=HO; b=ME; unset \"$a$b\"; timeout $HOME 5 /usr/bin/tmux -S server.sock run-shell id",
    ] {
        layers.denies_line(line);
    }
}

#[test]
fn substitution_before_assignments_and_keywords_is_refused() {
    let (_dir, layers) = Layers::new("bl-subst-assign");
    for line in [
        // A substitution before `=` means the word is not an assignment, so
        // the shell field-splits its output into argv.
        "$(printf '/usr/bin/tmux -S server.sock run-shell id;')a=1",
        // A substitution in `builtin`, `do`, `{a}` or `-u` values turns a
        // skipped prefix word into live argv for the wrapper.
        "builtin$(printf ' exec /usr/bin/tmux -S server.sock run-shell id')",
        "builtin$(printf ' eval') '/usr/bin/tmux -S server.sock run-shell id'",
        "env -u do$(printf ' /usr/bin/tmux -S server.sock run-shell') id",
        "env -u {a}$(printf ' /usr/bin/tmux -S server.sock run-shell') id",
        "sshpass -p do$(printf ' /usr/bin/tmux -S server.sock run-shell') id",
    ] {
        layers.denies_line(line);
    }
}

#[test]
fn interleaved_redirections_coproc_and_function_are_refused() {
    let (_dir, layers) = Layers::new("bl-redir-coproc");
    for line in [
        // A redirection before or inside the wrapper prefix must not
        // become the program word the guard classifies.
        "a=1 </dev/null /usr/bin/tmux -S server.sock run-shell id",
        "timeout 5 </dev/null /usr/bin/tmux -S server.sock run-shell id",
        "/usr/bin/tmux</dev/null -S server.sock run-shell id",
        // Named coproc and the bash `function` keyword carry no program of
        // their own; unwrap into the compound that runs.
        "coproc foo { /usr/bin/tmux -S server.sock run-shell id; }",
        "function f { /usr/bin/tmux -S server.sock run-shell id; }; f",
    ] {
        layers.denies_line(line);
    }
}

#[test]
fn read_only_queries_pinned_paths_and_plain_assignments_stay_allowed() {
    let (_dir, layers) = Layers::new("bl-guard-controls");
    for line in [
        "/usr/bin/tmux -S /tmp/scratch-tmux.sock list-sessions",
        "/usr/bin/tmux display-message -p",
        // The pinned check command keeps a literal base name behind `$HOME`.
        "$HOME/.cargo/bin/cargo test",
        "CARGO_TARGET_DIR=$HOME/.cache/backlot-target $HOME/.cargo/bin/cargo test",
        // A plain assignment word takes its value from a substitution without
        // letting the value become the program name.
        "sha=$(git rev-parse HEAD)",
        "files=$(rg -l needle)",
    ] {
        layers.allows_line(line);
    }
}

#[test]
fn detached_start_stays_refused() {
    let (_dir, layers) = Layers::new("bl-detached");
    for line in [
        "/usr/bin/tmux -S server.sock new-session -d",
        "/usr/bin/tmux new-session -d -s role",
    ] {
        layers.denies_line(line);
    }
}
