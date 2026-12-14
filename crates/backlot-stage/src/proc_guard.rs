//! Process-tree guard for CLI approval/card/revocation gates and
//! self-approval prevention across runner hooks (push-perms Hole 3).

use std::collections::BTreeSet;
use std::sync::Arc;

use backlot_model::hollywood::is_hollywood_terminal_name;

use crate::args::Common;
use crate::cli::{Env, Fail};

const MAX_ANCESTOR_HOPS: usize = 64;

/// Role identity recovered from an ancestor process environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoleAncestor {
    pub pid: u32,
    pub role: Option<String>,
    pub terminal: Option<String>,
    pub studio: Option<String>,
}

impl RoleAncestor {
    pub(crate) fn effective_role(&self) -> Option<&str> {
        if let Some(r) = self.role.as_deref().filter(|s| !s.is_empty()) {
            return Some(r);
        }
        if self
            .terminal
            .as_deref()
            .is_some_and(is_hollywood_terminal_name)
        {
            return Some(backlot_model::hollywood::HOLLYWOOD);
        }
        if let (Some(term), Some(studio)) = (self.terminal.as_deref(), self.studio.as_deref()) {
            let prefix = format!("bl-{studio}-");
            if let Some(rest) = term.strip_prefix(&prefix)
                && !rest.is_empty()
            {
                return Some(rest);
            }
        }
        None
    }
}

/// CLI verb guarded against execution inside a role terminal process tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CliVerb<'a> {
    CardMutate,
    PermsRevoke,
    ServerControl,
    MachineInstall,
    HollywoodControl,
    DesignSign,
    StudioCheck,
    StudioMember,
    StudioCoach,
    RepoNoteAdmin,
    HouseRuleAdmin,
    Approve { person: &'a str },
}

/// Ancestor-process reader seam: `(ppid, env_pairs)` for a PID.
pub(crate) type AncestorRead<'a> =
    &'a (dyn Fn(u32) -> Option<(u32, Vec<(String, String)>)> + Send + Sync + 'a);

type AncestorReader = dyn Fn(u32) -> Option<(u32, Vec<(String, String)>)> + Send + Sync;

/// The process ancestry a CLI invocation checks. Production builds this from
/// the real process tree once per invocation; tests pass an explicit injected
/// chain instead, so no environment variable ever participates in the seam.
#[derive(Clone)]
pub(crate) struct ProcessAncestry {
    read: Arc<AncestorReader>,
    start_ppid: u32,
}

impl ProcessAncestry {
    /// The production reader: this process's real parent and `/proc`/`ps`.
    pub(crate) fn real() -> Self {
        ProcessAncestry {
            read: Arc::new(real_proc_entry),
            start_ppid: current_ppid(),
        }
    }

    /// A chain with no backlot role terminal in it.
    #[cfg(test)]
    pub(crate) fn no_role() -> Self {
        Self::injected(100, Default::default())
    }

    /// A chain whose first inspected process belongs to `role`'s terminal.
    #[cfg(test)]
    pub(crate) fn role_terminal(role: &str) -> Self {
        Self::injected(
            100,
            [(
                100,
                (
                    1,
                    vec![
                        ("BACKLOT_ROLE".into(), role.into()),
                        ("BACKLOT_STUDIO".into(), "acme-shop".into()),
                        ("BACKLOT_TERMINAL".into(), format!("bl-acme-shop-{role}")),
                    ],
                ),
            )]
            .into_iter()
            .collect(),
        )
    }

    /// A caller-supplied process table. `start_ppid` is the first PID read;
    /// each entry answers `(parent pid, BACKLOT_* pairs)` exactly like the
    /// real reader. `None` (including an absent PID) ends the chain.
    #[cfg(test)]
    pub(crate) fn injected(
        start_ppid: u32,
        entries: std::collections::BTreeMap<u32, (u32, Vec<(String, String)>)>,
    ) -> Self {
        ProcessAncestry {
            read: Arc::new(move |pid| entries.get(&pid).cloned()),
            start_ppid,
        }
    }

    pub(crate) fn check_cli_gate(
        &self,
        verb: CliVerb<'_>,
        common: &Common,
        env: &Env,
    ) -> Result<(), Fail> {
        check_cli_gate_with(verb, common, env, self.read.as_ref(), self.start_ppid)
    }

    /// Enforce a user-only gate (rejects `BACKLOT_ROLE`, any role terminal
    /// ancestor, and any non-user `--as <role>`).
    pub(crate) fn check_user_only(
        &self,
        headline: &str,
        common: &Common,
        env: &Env,
    ) -> Result<(), Fail> {
        let anc = find_role_ancestor(self.start_ppid, self.read.as_ref());
        let env_role = env.get("BACKLOT_ROLE").filter(|s| !s.is_empty());
        enforce_user_only_gate(env_role, anc.as_ref(), common, headline)
    }

    /// Reject `BACKLOT_ROLE` or any role terminal ancestor while allowing a
    /// user shell's explicit `--as <role>` to reach downstream role checks.
    pub(crate) fn check_role_gate(&self, headline: &str, env: &Env) -> Result<(), Fail> {
        let anc = find_role_ancestor(self.start_ppid, self.read.as_ref());
        let env_role = env.get("BACKLOT_ROLE").filter(|s| !s.is_empty());
        refuse_role_gate(env_role, anc.as_ref(), headline, "")
    }

    /// Enforce that only `user` or `hollywood` may hold/unhold/park/unpark a studio.
    pub(crate) fn check_hold_park(&self, common: &Common, env: &Env) -> Result<(), Fail> {
        let anc = find_role_ancestor(self.start_ppid, self.read.as_ref());
        let env_role = env.get("BACKLOT_ROLE").filter(|s| !s.is_empty());
        if let Some(a) = anc.as_ref() {
            let eff = a.effective_role();
            if eff != Some(backlot_model::hollywood::HOLLYWOOD) {
                return Err(Fail::refused(format!(
                    "the user or hollywood can hold or park a studio — role terminal ancestor (pid {}, BACKLOT_ROLE={})",
                    a.pid,
                    eff.unwrap_or("unknown")
                )));
            }
            if common.role.as_deref() == Some("user") {
                return Err(Fail::refused(
                    "hollywood terminal cannot spoof --as user; the user or hollywood can hold or park a studio",
                ));
            }
        }
        if let Some(r) = env_role
            && r != backlot_model::hollywood::HOLLYWOOD
        {
            return Err(Fail::refused(format!(
                "role '{r}' cannot do this; the user or hollywood can (BACKLOT_ROLE is set)"
            )));
        }
        if let Some(flag_role) = common.role.as_deref()
            && flag_role != "user"
            && flag_role != backlot_model::hollywood::HOLLYWOOD
        {
            if flag_role == "actor" {
                return Err(Fail::refused(
                    "bare '--as actor' is not a role — use actor-<task>-c<n> (only the user or hollywood can hold or park a studio)",
                ));
            }
            return Err(Fail::refused(format!(
                "role '{flag_role}' cannot do this; the user or hollywood can"
            )));
        }
        Ok(())
    }

    /// Prevent role terminals from stripping `BACKLOT_ROLE` or spoofing `--as`
    /// on `backlot halt`, and refuse `hollywood`/`supervisor`/`actor` ancestors.
    pub(crate) fn check_halt(&self, common: &Common, env: &Env) -> Result<(), Fail> {
        let anc = find_role_ancestor(self.start_ppid, self.read.as_ref());
        let env_role = env.get("BACKLOT_ROLE").filter(|s| !s.is_empty());
        if let Some(a) = anc.as_ref() {
            let eff = a.effective_role();
            if matches!(
                eff,
                None | Some(backlot_model::hollywood::HOLLYWOOD)
                    | Some("supervisor")
                    | Some("actor")
            ) {
                return Err(Fail::refused(format!(
                    "halting a studio is not allowed from role terminal ancestor (pid {}, BACKLOT_ROLE={})",
                    a.pid,
                    eff.unwrap_or("unknown")
                )));
            }
            if env_role.is_none() {
                return Err(Fail::refused(format!(
                    "role terminal ancestor (pid {}, BACKLOT_ROLE={}) cannot run halt with BACKLOT_ROLE unset",
                    a.pid,
                    eff.unwrap_or("unknown")
                )));
            }
            if let Some(flag_role) = common.role.as_deref()
                && Some(flag_role) != eff
            {
                return Err(Fail::refused(format!(
                    "role terminal ancestor (pid {}, BACKLOT_ROLE={}) cannot run halt --as '{flag_role}'",
                    a.pid,
                    eff.unwrap_or("unknown")
                )));
            }
        }
        Ok(())
    }

    /// Prevent unauthorized role terminals (or `BACKLOT_ROLE`-stripped children)
    /// from running `backlot resume` (only `user`, `producer`, `director` may resume).
    pub(crate) fn check_resume(&self, common: &Common, env: &Env) -> Result<(), Fail> {
        self.check_lead_role_ancestry("resuming a halted studio", "resume", common, env)
    }

    /// Prevent unauthorized role terminals (or `BACKLOT_ROLE`-stripped children)
    /// from running stage-caller commands (`studio migrate`: only `user`,
    /// `producer`, `director` may run it; working roles are rejected downstream
    /// with `"cannot do this"`).
    pub(crate) fn check_stage_caller_ancestry(
        &self,
        common: &Common,
        env: &Env,
    ) -> Result<(), Fail> {
        self.check_lead_role_ancestry("migrating a studio", "studio migrate", common, env)
    }

    fn check_lead_role_ancestry(
        &self,
        action_desc: &str,
        verb: &str,
        common: &Common,
        env: &Env,
    ) -> Result<(), Fail> {
        let anc = find_role_ancestor(self.start_ppid, self.read.as_ref());
        let env_role = env.get("BACKLOT_ROLE").filter(|s| !s.is_empty());
        if let Some(a) = anc.as_ref() {
            let eff = a.effective_role();
            if !matches!(eff, Some("producer" | "director")) {
                return Err(Fail::refused(format!(
                    "{action_desc} is the user, producer or director's call — role terminal ancestor (pid {}, BACKLOT_ROLE={})",
                    a.pid,
                    eff.unwrap_or("unknown")
                )));
            }
            if env_role.is_none() {
                return Err(Fail::refused(format!(
                    "role terminal ancestor (pid {}, BACKLOT_ROLE={}) cannot run {verb} with BACKLOT_ROLE unset",
                    a.pid,
                    eff.unwrap_or("unknown")
                )));
            }
            if let Some(flag_role) = common.role.as_deref()
                && Some(flag_role) != eff
            {
                return Err(Fail::refused(format!(
                    "role terminal ancestor (pid {}, BACKLOT_ROLE={}) cannot run {verb} --as '{flag_role}'",
                    a.pid,
                    eff.unwrap_or("unknown")
                )));
            }
        }
        Ok(())
    }
}

impl std::fmt::Debug for ProcessAncestry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessAncestry")
            .field("start_ppid", &self.start_ppid)
            .finish_non_exhaustive()
    }
}

#[cfg(target_os = "linux")]
fn parse_linux_ppid(stat: &str) -> Option<u32> {
    let rparen = stat.rfind(')')?;
    let after = stat.get(rparen + 1..)?.trim_start();
    let mut parts = after.split_whitespace();
    let _state = parts.next()?;
    parts.next()?.parse::<u32>().ok()
}

#[cfg(target_os = "linux")]
fn current_ppid() -> u32 {
    std::fs::read_to_string("/proc/self/stat")
        .ok()
        .and_then(|s| parse_linux_ppid(&s))
        .unwrap_or(0)
}

#[cfg(target_os = "macos")]
fn current_ppid() -> u32 {
    let me = std::process::id().to_string();
    std::process::Command::new("ps")
        .args(["-o", "ppid=", "-p", &me])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<u32>()
                .ok()
        })
        .unwrap_or(0)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn current_ppid() -> u32 {
    0
}

#[cfg(target_os = "linux")]
pub(crate) fn real_proc_entry(pid: u32) -> Option<(u32, Vec<(String, String)>)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let ppid = parse_linux_ppid(&stat)?;
    let mut vars = Vec::new();
    if let Ok(raw) = std::fs::read(format!("/proc/{pid}/environ")) {
        for chunk in raw.split(|b| *b == 0) {
            let s = String::from_utf8_lossy(chunk);
            if let Some((k, v)) = s.split_once('=')
                && k.starts_with("BACKLOT_")
            {
                vars.push((k.to_string(), v.to_string()));
            }
        }
    }
    Some((ppid, vars))
}

#[cfg(target_os = "macos")]
pub(crate) fn real_proc_entry(pid: u32) -> Option<(u32, Vec<(String, String)>)> {
    let pid_s = pid.to_string();
    let ppid_out = std::process::Command::new("ps")
        .args(["-o", "ppid=", "-p", &pid_s])
        .output()
        .ok()?;
    if !ppid_out.status.success() {
        return None;
    }
    let ppid = String::from_utf8_lossy(&ppid_out.stdout)
        .trim()
        .parse::<u32>()
        .ok()?;
    let mut vars = Vec::new();
    if let Ok(eww) = std::process::Command::new("ps")
        .args(["eww", "-o", "command=", "-p", &pid_s])
        .output()
        && eww.status.success()
    {
        let line = String::from_utf8_lossy(&eww.stdout);
        for tok in line.split_whitespace() {
            if let Some((k, v)) = tok.split_once('=')
                && k.starts_with("BACKLOT_")
            {
                vars.push((k.to_string(), v.to_string()));
            }
        }
    }
    Some((ppid, vars))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn real_proc_entry(_pid: u32) -> Option<(u32, Vec<(String, String)>)> {
    None
}

pub(crate) fn find_role_ancestor(start_ppid: u32, read: AncestorRead<'_>) -> Option<RoleAncestor> {
    let mut pid = start_ppid;
    let mut visited = BTreeSet::new();
    for _ in 0..MAX_ANCESTOR_HOPS {
        if pid <= 1 || !visited.insert(pid) {
            break;
        }
        let (ppid, vars) = read(pid)?;
        let mut role = None;
        let mut terminal = None;
        let mut studio = None;
        for (k, v) in vars {
            match k.as_str() {
                "BACKLOT_ROLE" if !v.is_empty() => role = Some(v),
                "BACKLOT_TERMINAL" if !v.is_empty() => terminal = Some(v),
                "BACKLOT_STUDIO" if !v.is_empty() => studio = Some(v),
                _ => {}
            }
        }
        let is_term = role.is_some()
            || terminal
                .as_deref()
                .is_some_and(|t| is_hollywood_terminal_name(t) || t.starts_with("bl-"));
        if is_term {
            return Some(RoleAncestor {
                pid,
                role,
                terminal,
                studio,
            });
        }
        if ppid == pid {
            break;
        }
        pid = ppid;
    }
    None
}

pub(crate) fn check_cli_gate_with(
    verb: CliVerb<'_>,
    common: &Common,
    env: &Env,
    read: AncestorRead<'_>,
    start_ppid: u32,
) -> Result<(), Fail> {
    let anc = find_role_ancestor(start_ppid, read);
    let env_role = env.get("BACKLOT_ROLE").filter(|s| !s.is_empty());
    match verb {
        CliVerb::CardMutate => refuse_role_gate(
            env_role,
            anc.as_ref(),
            "a card is applied or cancelled by the user",
            "",
        ),
        CliVerb::PermsRevoke => {
            if env_role.is_some() || anc.is_some() {
                return Err(Fail::refused(
                    "permission revocation is the user's — cannot run from a role terminal (BACKLOT_ROLE)",
                ));
            }
            Ok(())
        }
        CliVerb::ServerControl => refuse_role_gate(
            env_role,
            anc.as_ref(),
            "the server is started, stopped or adopted by the person",
            "",
        ),
        CliVerb::MachineInstall => enforce_user_only_gate(
            env_role,
            anc.as_ref(),
            common,
            "installing backlot on a machine is the user's call",
        ),
        CliVerb::HollywoodControl => refuse_role_gate(
            env_role,
            anc.as_ref(),
            "switching hollywood is the person's call",
            "; propose a setup card with 'backlot hollywood propose setup ...' instead",
        ),
        CliVerb::DesignSign => enforce_user_only_gate(
            env_role,
            anc.as_ref(),
            common,
            "signing off the opening design is the user's call",
        ),
        CliVerb::StudioCheck => enforce_user_only_gate(
            env_role,
            anc.as_ref(),
            common,
            "changing studio checks is the user's call",
        ),
        CliVerb::StudioMember => enforce_user_only_gate(
            env_role,
            anc.as_ref(),
            common,
            "adding a repository to a studio is the user's call",
        ),
        CliVerb::StudioCoach => enforce_user_only_gate(
            env_role,
            anc.as_ref(),
            common,
            "muting coaching is the user's call",
        ),
        CliVerb::RepoNoteAdmin => enforce_user_only_gate(
            env_role,
            anc.as_ref(),
            common,
            "reading or removing repo-notes is the user's call",
        ),
        CliVerb::HouseRuleAdmin => enforce_user_only_gate(
            env_role,
            anc.as_ref(),
            common,
            "modifying house rules is the user's call",
        ),
        // Answering any role's permission prompt is the person's alone
        // (C2B-05): the once-only and scoped approve paths share this
        // gate, so no role terminal, role env or non-user `--as` answers.
        CliVerb::Approve { person } => enforce_user_only_gate(
            env_role,
            anc.as_ref(),
            common,
            &format!("answering the permission prompt on '{person}' is the user's alone"),
        ),
    }
}

fn enforce_user_only_gate(
    env_role: Option<&str>,
    anc: Option<&RoleAncestor>,
    common: &Common,
    headline: &str,
) -> Result<(), Fail> {
    refuse_role_gate(env_role, anc, headline, "")?;
    if let Some(flag_role) = common.role.as_deref()
        && flag_role != "user"
    {
        return Err(Fail::refused(format!(
            "{headline} — cannot run --as '{flag_role}'"
        )));
    }
    Ok(())
}

fn refuse_role_gate(
    env_role: Option<&str>,
    anc: Option<&RoleAncestor>,
    headline: &str,
    suffix: &str,
) -> Result<(), Fail> {
    if env_role.is_some() {
        return Err(Fail::refused(format!(
            "{headline} — BACKLOT_ROLE is set{suffix}"
        )));
    }
    if let Some(a) = anc {
        return Err(Fail::refused(format!(
            "{headline} — role terminal ancestor (pid {}, BACKLOT_ROLE={}){suffix}",
            a.pid,
            a.effective_role().unwrap_or("unknown")
        )));
    }
    Ok(())
}

/// Inspect one already-split shell segment (program + args, before wrapper unwrapping)
/// for Hole 3 self-approval patterns: `BACKLOT_*`, `env -i`, `--ignore-environment`,
/// `backlot card apply|cancel`, `backlot perms revoke`, and any role's
/// `backlot approve`: answering a permission prompt is the person's alone.
pub(crate) fn check_segment_self_approval(words: &[String], role: Option<&str>) -> Option<String> {
    if words.iter().any(|w| w.contains("BACKLOT_")) {
        return Some("touching BACKLOT_* environment".into());
    }
    if words.iter().any(|w| w == "--ignore-environment") {
        return Some("environment clearing (--ignore-environment)".into());
    }
    let mut start = 0usize;
    while start < words.len() {
        start += crate::guard_synth::skip_prefix_noise(&words[start..], &[], &[]);
        if start >= words.len() {
            return None;
        }
        match crate::guard_shell::unwrap_command(&words[start..], true, true) {
            Err(reason) => return Some(reason),
            Ok(crate::guard_shell::Unwrapped::NonExecuting) => return None,
            Ok(crate::guard_shell::Unwrapped::Program(idx)) => {
                let abs = start + idx;
                let prog = words.get(abs)?;
                if crate::guard_shell::is_unwrap_noise_word(prog) {
                    start = abs
                        + crate::guard_synth::skip_prefix_noise(&words[abs..], &[], &[]).max(1);
                    continue;
                }
                if prog.rsplit('/').next().unwrap_or(prog.as_str()) == "backlot" {
                    return check_backlot_args(&words[abs + 1..], role);
                }
                return None;
            }
        }
    }
    None
}

fn check_backlot_args(args: &[String], role: Option<&str>) -> Option<String> {
    const VALUE_FLAGS: &[&str] = &[
        "--as",
        "--studio",
        "--task",
        "--session",
        "--remote",
        "--server",
        "--via",
        "--person",
        "--decision",
        "--reason",
        "-s",
    ];
    let mut positionals: Vec<&str> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            break;
        }
        if VALUE_FLAGS.contains(&a) {
            i += 2;
        } else if a.starts_with('-') {
            i += 1;
        } else {
            positionals.push(a);
            i += 1;
        }
    }
    match positionals.as_slice() {
        ["card", "apply" | "cancel", ..] => {
            Some("self-approval blocked (backlot card apply|cancel)".into())
        }
        ["perms", "revoke", ..] | ["permit", "revoke", ..] => {
            Some("self-approval blocked (backlot permit revoke)".into())
        }
        ["server", "run" | "start" | "stop" | "adopt" | "service", ..] => {
            Some("server control is the person's (backlot server)".into())
        }
        ["machine", "install", ..] => {
            Some("installing backlot on a machine is the person's (backlot machine install)".into())
        }
        ["hollywood", "switch" | "setup", ..] => {
            Some("switching hollywood is the person's (backlot hollywood switch|setup)".into())
        }
        ["design", "sign", ..] => Some("self-approval blocked (backlot design sign)".into()),
        ["studio", "member", ..] => {
            Some("adding a repository to a studio is the person's (backlot studio member)".into())
        }
        ["approve", ..] => role
            .is_some()
            .then(|| "answering permission prompts is the user's (backlot approve)".into()),
        _ => None,
    }
}
