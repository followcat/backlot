//! The fixed-role `read` builtin proof: only `-r` and lowercase target names
//! that cannot overwrite a sensitive environment or a zsh path alias.

const SENSITIVE: &[&str] = &[
    "all_proxy",
    "bash_env",
    "cargo_target_dir",
    "cdpath",
    "env",
    "fpath",
    "git_dir",
    "git_work_tree",
    "home",
    "http_proxy",
    "https_proxy",
    "ifs",
    "ld_library_path",
    "ld_preload",
    "mailpath",
    "manpath",
    "no_proxy",
    "node_options",
    "path",
    "perl5lib",
    "pythonhome",
    "pythonpath",
    "pythonstartup",
    "role_scratch_dir",
    "rubyopt",
    "rustup_toolchain",
    "shellopts",
    "ssh_auth_sock",
    "tmpdir",
    "xdg_config_home",
    "xdg_runtime_dir",
    "xdg_state_home",
];

pub(super) fn check_read_builtin(args: &[String]) -> bool {
    args.iter().all(|arg| {
        arg == "-r"
            || (crate::hook_pi_deny_cmds::is_shell_ident(arg)
                && !arg.chars().any(|c| c.is_ascii_uppercase())
                && !SENSITIVE.contains(&arg.to_ascii_lowercase().as_str()))
    })
}
