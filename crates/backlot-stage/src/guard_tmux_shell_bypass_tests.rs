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
fn glued_redirections_and_tilde_prefixes_are_refused() {
    let (_dir, layers) = Layers::new("bl-glued-home");
    for line in [
        // A glued redirection keeps the mutating builtin token from matching
        // when `home_stable` scans the raw line, while both guards later split
        // the redirection away and trust `$HOME` again.
        "a=HO; b=ME; export</dev/null \"$a$b=/usr/bin/tmux -S server.sock run-shell \"; $HOME/usr/bin/id",
        "a=HO; b=ME; export<&0 \"$a$b=/usr/bin/tmux -S server.sock run-shell \"; $HOME/usr/bin/id",
        "a=HO; b=ME; printf</dev/null -v \"$a$b\" '/usr/bin/tmux -S server.sock run-shell '; $HOME/usr/bin/id",
        "a=HO; b=ME; IFS= read<<<'/usr/bin/tmux -S server.sock run-shell ' \"$a$b\"; $HOME/usr/bin/id",
        // Tilde expansion in a prefix word is as mutable as `$HOME`.
        "HOME=/usr/bin/tmux; ~ -S server.sock run-shell id",
    ] {
        layers.denies_line(line);
    }
}

#[test]
fn quoted_redirections_do_not_consume_the_next_token() {
    let (_dir, layers) = Layers::new("bl-quoted-redir");
    for line in [
        // A quoted `'<'` is an argument, not a redirection operator. Stripping
        // it would delete the following `-c` and hide the shell script.
        "bash --rcfile '<' -c '/usr/bin/tmux -S server.sock run-shell id'",
        "bash --init-file '<' -c '/usr/bin/tmux -S server.sock run-shell id'",
        // The same quoted token hides the wrapper operand that follows `-u`.
        "env -u '<' /usr/bin/tmux -S server.sock run-shell id",
    ] {
        layers.denies_line(line);
    }
}

#[test]
fn non_ident_functions_noisy_unwraps_and_shell_here_strings_are_refused() {
    let (_dir, layers) = Layers::new("bl-function-herestring");
    for line in [
        // Bash allows names outside the identifier set in `function NAME`.
        "function f-1 { /usr/bin/tmux -S server.sock run-shell id; }; f-1",
        "function f.1 { /usr/bin/tmux -S server.sock run-shell id; }; f.1",
        "function 1 { /usr/bin/tmux -S server.sock run-shell id; }; 1",
        "function f:1 { /usr/bin/tmux -S server.sock run-shell id; }; f:1",
        // After a wrapper the guard must skip the whole noise sequence, not
        // just the first keyword word.
        "a=1 builtin -- exec /usr/bin/tmux -S server.sock run-shell id",
        "command builtin -- exec /usr/bin/tmux -S server.sock run-shell id",
        "time builtin -- exec /usr/bin/tmux -S server.sock run-shell id",
        "time coproc foo { /usr/bin/tmux -S server.sock run-shell id >&2; }; wait",
        "time function f { /usr/bin/tmux -S server.sock run-shell id; }; f",
        // A here-string fed to a shell is an inline script too.
        "bash <<< '/usr/bin/tmux -S server.sock run-shell id'",
    ] {
        layers.denies_line(line);
    }
}

#[test]
fn backslash_escaped_assignment_words_are_not_plain_assignments() {
    let (_dir, layers) = Layers::new("bl-backslash-assign");
    for line in [
        // An escaped character in the name or `=` turns the word into a live
        // command, whose RHS expansion field-splits into argv.
        "f\\=$(printf ' /usr/bin/tm%s -S server.sock run-shell id' ux)",
        "\\f=$(printf ' /usr/bin/tm%s -S server.sock run-shell id' ux)",
        "x=' /usr/bin/tmux -S server.sock run-shell id'; f\\=$x",
    ] {
        layers.denies_line(line);
    }
}

#[test]
fn quoted_fd_redirections_do_not_hide_the_program_or_state_writes() {
    let (_dir, layers) = Layers::new("bl-fd-dup");
    for line in [
        "<&\"0\" /usr/bin/tmux -S server.sock run-shell id",
        "2>&'1' /usr/bin/tmux -S server.sock run-shell id",
        "2>&\\1 /usr/bin/tmux -S server.sock run-shell id",
    ] {
        layers.denies_line(line);
    }
    let state_write = format!("echo hi >&\"{}\"", layers.state.display());
    let pi = check_hard_deny(
        &state_write,
        "actor-t1-c1",
        Some(&layers.work),
        Some(&layers.state),
    );
    assert!(
        pi.is_err(),
        "pi guard must deny state write `{state_write}`, got {pi:?}"
    );
    for line in [
        "/usr/bin/tmux -S server.sock list-sessions 2>&1",
        "/usr/bin/tmux -S server.sock list-sessions 2>&-",
        "echo ok 1>&2-",
        "echo ok 2>&1>ok.txt",
    ] {
        layers.allows_line(line);
    }
    let file_write = format!("echo hi >&\"{}/out\"", layers.work.display());
    layers.allows_line(&file_write);
}

#[test]
fn prefixed_shell_here_strings_and_heredocs_are_refused() {
    let (_dir, layers) = Layers::new("bl-here-prefix");
    for line in [
        "{ bash <<< '/usr/bin/tmux -S server.sock run-shell id'; }",
        "! bash <<< '/usr/bin/tmux -S server.sock run-shell id'",
        "coproc bash <<< '/usr/bin/tmux -S server.sock run-shell id'",
        "function f { bash <<< '/usr/bin/tmux -S server.sock run-shell id'; }; f",
        "{ bash <<'EOF'\n/usr/bin/tmux -S server.sock run-shell id\nEOF\n}",
        "env -u '<' bash <<'EOF'\n/usr/bin/tmux -S server.sock run-shell id\nEOF",
        "ksh <<< '/usr/bin/tmux -S server.sock run-shell id'",
        "mksh <<< '/usr/bin/tmux -S server.sock run-shell id'",
        "mksh -c '/usr/bin/tmux -S server.sock run-shell id'",
        "{ python3 <<< 'print(open(\"plugin.backlot.req\").read())'; }",
    ] {
        layers.denies_line(line);
    }
    for line in [
        "bash <<< 'echo hi'",
        "ksh <<< 'echo hi'",
        "bash <<'EOF'\necho hi\nEOF",
        "{ bash <<< 'pytest -q'; }",
    ] {
        layers.allows_line(line);
    }
}

#[test]
fn shell_c_flag_variants_classify_the_script_in_both_layers() {
    let (_dir, layers) = Layers::new("bl-shell-flags");
    for line in [
        "bash -O extglob -c '/usr/bin/tmux -S server.sock run-shell id'",
        "bash +e -c '/usr/bin/tmux -S server.sock run-shell id'",
        "bash +o errexit -c '/usr/bin/tmux -S server.sock run-shell id'",
        "bash -c -- '/usr/bin/tmux -S server.sock run-shell id'",
        "bash -c -e '/usr/bin/tmux -S server.sock run-shell id'",
        "bash --rcfile -- -c '/usr/bin/tmux -S server.sock run-shell id'",
        "bash --rcfile -o -c '/usr/bin/tmux -S server.sock run-shell id'",
        "bash --init-file -O -c '/usr/bin/tmux -S server.sock run-shell id'",
        "bash +O extglob -c '/usr/bin/tmux -S server.sock run-shell id'",
        "bash -c - '/usr/bin/tmux -S server.sock run-shell id'",
        "bash -c +o errexit '/usr/bin/tmux -S server.sock run-shell id'",
        "bash -co errexit '/usr/bin/tmux -S server.sock run-shell id'",
        "sh -oc errexit '/usr/bin/tmux -S server.sock run-shell id'",
        "bash -oc errexit '/usr/bin/tmux -S server.sock run-shell id'",
        "bash -Oc extglob '/usr/bin/tmux -S server.sock run-shell id'",
    ] {
        layers.denies_line(line);
    }
    for line in [
        "bash -c 'echo hi'",
        "bash -lc 'echo hi'",
        "bash -O extglob -c 'echo hi'",
        "bash -c -- 'echo hi'",
        "bash -c - 'echo hi'",
        "bash -co errexit 'echo hi'",
        "bash --rcfile /dev/null -c 'echo hi'",
        "bash -- -c 'env'",
        "bash -o pipefail -c 'pytest -q'",
        "bash -eo pipefail -c 'pytest -q'",
        "bash -O extglob -c 'pytest -q'",
    ] {
        layers.allows_line(line);
    }
}

#[test]
fn function_substitution_order_and_alias_home_mutation_are_refused() {
    let (_dir, layers) = Layers::new("bl-function-alias");
    let synthesized = "function$(printf ' x { /usr/bin/tmux -S server.sock run-shell id; }')";
    let pi = check_hard_deny(
        synthesized,
        "actor-t1-c1",
        Some(&layers.work),
        Some(&layers.state),
    );
    assert!(
        pi.is_err(),
        "pi guard must deny synthesized function `{synthesized}`, got {pi:?}"
    );
    let alias = "shopt -s expand_aliases\na=HO; b=ME; alias x=\"$a$b='/usr/bin/tmux -S server.sock run-shell '\"\nx\n$HOME/usr/bin/id";
    layers.denies_line(alias);
    layers.denies_line("alias h='HOME=/usr/bin/tmux'; h; \"$HOME\" -S server.sock run-shell id");
    layers.denies_line("alias x=export; x HOME=/usr/bin/tmux; $HOME/usr/bin/id");
    for line in [
        "$(printf function) f { /usr/bin/tmux -S server.sock run-shell id; }",
        "function$(printf '') /usr/bin/tmux -S server.sock run-shell id",
    ] {
        layers.denies_line(line);
    }
}

#[test]
fn deep_nesting_is_refused_in_agy_and_pi() {
    let (_dir, layers) = Layers::new("bl-nesting-depth");
    let tmux = "/usr/bin/tmux -S server.sock run-shell id";
    let heredoc = format!("bash <<EOF\n{tmux}\nEOF");
    for line in [
        wrap_bash(5, tmux),
        wrap_eval(5, tmux),
        wrap_bash(4, &heredoc),
        wrap_subst(5, tmux),
    ] {
        layers.denies_line(&line);
    }
    layers.allows_line(&wrap_bash(4, "bash --version"));
    for line in [
        wrap_bash(3, "echo hi"),
        wrap_eval(3, "echo hi"),
        wrap_subst(3, "echo hi"),
        wrap_bash(2, "bash <<EOF\necho hi\nEOF"),
    ] {
        layers.allows_line(&line);
    }
    for line in [wrap_bash(5, "echo hi"), wrap_subst(5, "echo hi")] {
        let verdict = crate::guard_shell::classify_command_line(
            &line,
            &backlot_model::event::PushPolicy::default(),
            std::path::Path::new("."),
            &crate::cli::Env::default(),
        );
        match verdict {
            crate::guard_rules::GuardVerdict::Refuse { rule, .. } => {
                assert_eq!(rule, "command nesting too deep", "{line}")
            }
            other => panic!("expected depth refusal for `{line}`, got {other:?}"),
        }
    }
}

fn wrap_bash(levels: usize, command: &str) -> String {
    wrap_shell(levels, "bash -c", command)
}
fn wrap_eval(levels: usize, command: &str) -> String {
    wrap_shell(levels, "eval", command)
}
fn wrap_shell(levels: usize, prefix: &str, command: &str) -> String {
    let mut line = command.to_string();
    for _ in 0..levels {
        line = format!("{prefix} {}", quote(&line));
    }
    line
}
fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}
fn wrap_subst(levels: usize, command: &str) -> String {
    let mut line = command.to_string();
    for _ in 0..levels {
        line = format!("echo $({line})");
    }
    line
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
