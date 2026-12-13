//! C2B-07: the shell-session utility is a read-only query surface for a
//! guarded role. Both guard layers — the `agy` rules and the `pi` hard-deny
//! hook — must refuse the control, exec and mutating subcommand families,
//! including socket-flag, separator and value-flag variants, and must keep
//! the display query family.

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

    /// Refused by the `agy` guard rules and by the `pi` hard-deny hook.
    fn denies(&self, line: &str) {
        let args = argv(line);
        assert!(
            refused_command("tmux", &args).is_some(),
            "agy rules must refuse `tmux {line}`"
        );
        let pi_line = format!("tmux {line}");
        assert!(
            refused_command_line(&pi_line).is_some(),
            "agy shell-line guard must refuse `{pi_line}`"
        );
        let pi = check_hard_deny(&pi_line, "actor-t1-c1", Some(&self.work), Some(&self.state));
        assert!(pi.is_err(), "pi hook must deny `{pi_line}`, got {pi:?}");
    }

    /// Allowed by both guard layers.
    fn allows(&self, line: &str) {
        let args = argv(line);
        assert_eq!(
            refused_command("tmux", &args),
            None,
            "agy rules must allow `tmux {line}`"
        );
        let pi_line = format!("tmux {line}");
        assert_eq!(
            refused_command_line(&pi_line),
            None,
            "agy shell-line guard must allow `{pi_line}`"
        );
        let pi = check_hard_deny(&pi_line, "actor-t1-c1", Some(&self.work), Some(&self.state));
        assert!(pi.is_ok(), "pi hook must allow `{pi_line}`, got {pi:?}");
    }
}

#[test]
fn both_layers_refuse_the_seven_control_and_exec_families() {
    let (_dir, layers) = Layers::new("bl-tmux-family");
    for line in [
        // Shell execution: a pane or a bare shell command outside the role tree.
        "run-shell 'backlot card apply c1'",
        "run 'backlot card apply c1'",
        "if-shell true 'backlot card apply c1'",
        "if true 'backlot card apply c1'",
        // Synthetic key injection into the person's client.
        "send-keys -t 1 Enter",
        "send -t 1 Enter",
        "send-prefix -t 1",
        // Sourcing a file runs its tmux commands.
        "source-file /home/alice/.tmux.conf",
        "source /home/alice/.tmux.conf",
        // Pane/window respawn runs a fresh shell command.
        "respawn-pane -k 'sh -c id'",
        "respawnp -k 'sh -c id'",
        "respawn-window -k 'sh -c id'",
        "respawnw -k 'sh -c id'",
        // Pane output piping hands the pane's output to a command.
        "pipe-pane 'sh -c id'",
        "pipe 'sh -c id'",
        // Option mutation changes how the person's client behaves.
        "set-option -g status-left '#(id)'",
        "set -g status-left '#(id)'",
        "set-window-option -g mode-keys vi",
        "setw -g mode-keys vi",
        "set-environment -g X id",
        "setenv -g X id",
        "set-hook -g session-created 'run-shell id'",
        "set-buffer id",
        // Key bindings turn the person's keystrokes into commands.
        "bind-key a run-shell id",
        "bind a run-shell id",
        "unbind-key a",
        "unbind a",
        // Attaching, creating windows and killing state are mutating control.
        "new -d 'sh -c id'",
        "new-session -d -- 'sh -c id'",
        "new-window 'sh -c id'",
        "neww 'sh -c id'",
        "split-window 'sh -c id'",
        "splitw 'sh -c id'",
        "attach",
        "attach-session",
        "switch-client -t 1",
        "detach-client",
        "kill-server",
        "kill-session -t 1",
        "start-server",
        "command-prompt -p x",
        "confirm-before -p x 'sh -c id'",
        "display-popup 'sh -c id'",
        "display-panes",
        "wait-for channel",
        "wait channel",
        "rename-session x",
        "move-window -t 2",
        "swap-pane",
        "refresh-client",
        "lock-server",
        // Content-bearing queries stay out: the person's screen is not ours.
        "capture-pane -p",
        "capturep -p",
        "show-buffer",
        "showb",
        "list-buffers",
        "lsb",
        "show-environment",
        "showenv",
        "save-buffer /tmp/backlot-buffer.txt",
        "load-buffer /tmp/backlot-buffer.txt",
        "paste-buffer",
    ] {
        layers.denies(line);
    }
}

#[test]
fn both_layers_keep_the_read_only_query_family() {
    let (_dir, layers) = Layers::new("bl-tmux-query");
    for line in [
        "ls",
        "list-sessions",
        "ls -t 1",
        "list-windows",
        "lsw",
        "list-panes",
        "lsp",
        "list-clients",
        "lsc",
        "list-keys",
        "lsk",
        "list-commands",
        "lscm",
        "has-session",
        "has -t 1",
        "display-message -p",
        "display -p",
        "show-options -g",
        "show -g status-left",
        "show-window-options -g",
        "showw -g",
        "show-messages",
        "showmsgs",
        "show-hooks",
    ] {
        layers.allows(line);
    }
}

#[test]
fn recursive_format_expansion_is_refused_by_both_layers() {
    let (_dir, layers) = Layers::new("bl-tmux-format");
    for line in [
        // `#{E:...}` expands a second time, so `#{a:35}` can synthesize
        // `#(`, and the command runs as a child of the server. No literal
        // `#(` or separator is needed.
        "display-message -p '#{E:#{R:#{a:35}#{a:40}id#{a:41},10000}}'",
        "display -p '#{E:#{R:#{a:35}#{a:40}id#{a:41},10000}}'",
        "ls -F '#{E:#{R:#{a:35}#{a:40}id#{a:41},10000}}'",
        // Every role-controlled format string is out, including plain
        // variable reads.
        "display-message -p '#{session_name}'",
        "list-panes -F '#{session_name}'",
        "list-sessions -F '#{session_name}'",
    ] {
        layers.denies(line);
    }
}

#[test]
fn the_classifier_refuses_the_recursive_format_argv() {
    let args: Vec<String> = [
        "-S",
        "server.sock",
        "display-message",
        "-p",
        "#{E:#{R:#{a:35}#{a:40}id#{a:41},10000}}",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert!(
        refused_command("tmux", &args).is_some(),
        "the exact supervisor reproduction argv must be refused"
    );
}

#[test]
fn non_printing_display_is_refused_by_both_layers() {
    let (_dir, layers) = Layers::new("bl-tmux-display");
    for line in [
        // Without `-p`, display-message writes into the person's status
        // area instead of only printing a query result.
        "display-message",
        "display-message ok",
        "display-message -t 1 ok",
        "display-message ok -p",
        "display-message -t -p",
        "display-message -- -p",
        // Print mode alone does not allow a role-controlled format argument,
        // and `-a` dumps every format variable.
        "display-message -p ok",
        "display-message -p -- ok",
        "display-message -p -a",
        "display -p ok",
        "display",
        "display ok",
    ] {
        layers.denies(line);
    }
    for line in [
        "display-message -p",
        "display-message -t 1 -p",
        "display-message -p --",
        "display -p",
    ] {
        layers.allows(line);
    }
}

#[test]
fn socket_flag_separator_and_smuggling_variants_are_refused() {
    let (_dir, layers) = Layers::new("bl-tmux-variants");
    for line in [
        // Global socket flags do not launder a control subcommand.
        "-L sock run-shell 'backlot card apply c1'",
        "-S /tmp/backlot-test.sock run-shell 'backlot card apply c1'",
        "-L sock send-keys -t 1 Enter",
        "-L sock source-file /home/alice/.tmux.conf",
        "-S /tmp/backlot-test.sock set -g status-left id",
        "-L sock bind-key a send-keys -t 1 Enter",
        // End-of-flags `--` does not launder one either.
        "-- run-shell 'backlot card apply c1'",
        "-- send-keys -t 1 Enter",
        // tmux command separators chain a query with a control command.
        "ls \\; run-shell 'backlot card apply c1'",
        "display-message -p ok \\; send-keys -t 1 Enter",
        "list-sessions \\; set -g status-left id",
        // A format string can execute a shell command in every query.
        "display-message '#(id)'",
        "display -p '#(id)'",
        "ls -F '#(id)'",
        "list-panes -F '#(id)'",
        "list-windows -F '#(id)'",
        // `-I` forwards stdin into a pane instead of only printing.
        "display-message -I -t 1 Enter",
        // Value flags swallow the only token, leaving `tmux` to attach.
        "-L run-shell",
        "-S run-shell",
        "-c 'backlot card apply c1'",
        "-f /home/alice/.tmux.conf ls",
        "-C",
    ] {
        layers.denies(line);
    }

    for line in [
        "-L sock ls",
        "-S /tmp/backlot-test.sock list-sessions",
        "-L sock display-message -p",
        "-2 ls",
        "-N list-sessions",
        "-V",
    ] {
        layers.allows(line);
    }
}

#[test]
fn the_detached_start_denial_stays_in_force() {
    let (_dir, layers) = Layers::new("bl-tmux-detached");
    for line in [
        "new -d 'sh -c id'",
        "new-session -d -- 'sh -c id'",
        "-L backlot-test new -d sleep 60",
        "-S /tmp/backlot-test.sock new -d sleep 60",
        "new --detached 'sh -c id'",
    ] {
        layers.denies(line);
        assert!(
            refused_command_line(&format!("tmux {line}")).is_some(),
            "agy shell line must refuse `tmux {line}`"
        );
    }
}

#[test]
fn the_agy_shell_line_guard_refuses_control_subcommands() {
    for line in [
        "tmux run-shell 'backlot card apply c1'",
        "tmux send-keys -t 1 a",
        "tmux source-file /home/alice/.tmux.conf",
        "tmux respawn-pane -k",
        "tmux pipe-pane 'sh -c id'",
        "tmux set-option -g status-left id",
        "tmux bind-key a run-shell id",
        "tmux -L sock run-shell 'backlot card apply c1'",
        "tmux ls \\; run-shell 'backlot card apply c1'",
        "tmux new -d 'sh -c id'",
    ] {
        assert!(refused_command_line(line).is_some(), "must refuse `{line}`");
    }
    for line in ["tmux ls", "tmux list-sessions", "tmux display-message -p"] {
        assert_eq!(refused_command_line(line), None, "must allow `{line}`");
    }
}
