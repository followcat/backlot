//! The one grant policy every runner renderer reads (E1-F1).
//!
//! [`RoleGrants`] says *what* a role may run. Each adapter keeps its own
//! rule dialect (`Bash(...)`, `Shell(...)`, `Exec(...)`, prefix globs,
//! bare strings) and renders the same semantic groups; none of them
//! decides the policy on its own.

use backlot_model::event::CheckDecl;
use backlot_model::state::actor_task;

use super::profile::Profile;

/// The semantic command groups a role's launch may pre-allow.
///
/// The groups are plain data on purpose: a renderer owns only the
/// translation to its runner's syntax (and the rules that syntax can
/// express), never the role policy itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoleGrants {
    /// `backlot` itself — every studio role may run it.
    pub backlot: bool,
    /// The shared read-only command prefixes.
    pub read_only: Vec<&'static str>,
    /// The actor's write half (`git add`, `git commit`).
    pub actor_writes: Vec<&'static str>,
    /// The director's merge command.
    pub director_merge: Option<&'static str>,
    /// The declared checks' `run` strings, exactly as the cast spells
    /// them.
    pub checks: Vec<String>,
    /// The worktree-only diagnostics. Renderers that support
    /// worktree-scoped rules decide when to emit them.
    pub worktree_diagnostics: &'static [&'static str],
    /// The Hollywood overseer's exact command set, when this launch is
    /// the overseer. When present the other command groups are empty:
    /// the overseer's allowlist is exclusive.
    pub hollywood: Option<&'static [&'static str]>,
    /// E1-F1: whether a readonly/audit seat may still receive declared
    /// checks. Always [`Self::CHECKS_FOR_READONLY`] today — a check's
    /// `run` (`cargo test`, `cargo clippy`) writes `target/` under the
    /// audited worktree, so that allow would be a write grant behind a
    /// read-only seat.
    pub checks_for_readonly: bool,
}

impl RoleGrants {
    /// E1-F1: whether a readonly/audit seat may still receive declared
    /// checks. Pinned to false — a check's `run` (`cargo test`,
    /// `cargo clippy`) writes `target/` under the audited worktree, so
    /// that allow would be a write grant behind a read-only seat.
    pub(crate) const CHECKS_FOR_READONLY: bool = false;

    /// The grants for `role` under one parsed profile.
    pub(crate) fn for_role(role: &str, checks: &[CheckDecl], profile: Profile) -> Self {
        if role == "hollywood" {
            return Self {
                backlot: false,
                read_only: Vec::new(),
                actor_writes: Vec::new(),
                director_merge: None,
                checks: Vec::new(),
                worktree_diagnostics: &[],
                hollywood: Some(super::claude::hollywood_commands()),
                checks_for_readonly: Self::CHECKS_FOR_READONLY,
            };
        }
        let readonly = profile.is_readonly();
        let is_actor = actor_task(role).is_some();
        let director = role == "director";
        let checks_for_readonly = Self::CHECKS_FOR_READONLY;
        let checks_allowed = (is_actor || director) && (!readonly || checks_for_readonly);
        Self {
            backlot: true,
            read_only: super::native_read_only().collect(),
            actor_writes: if is_actor && !readonly {
                vec!["git add", "git commit"]
            } else {
                Vec::new()
            },
            director_merge: (director && !readonly).then_some("git merge"),
            checks: if checks_allowed {
                checks.iter().map(|c| c.run.clone()).collect()
            } else {
                Vec::new()
            },
            worktree_diagnostics: super::WORKTREE_DIAGNOSTICS,
            hollywood: None,
            checks_for_readonly,
        }
    }
}

#[cfg(test)]
mod tests {
    use backlot_model::event::CheckDecl;

    use super::RoleGrants;
    use crate::runners::profile::Profile;

    fn check() -> CheckDecl {
        CheckDecl::new("unit", "cargo test --lib", 600)
    }

    #[test]
    fn grants_name_the_semantic_groups() {
        let grants = RoleGrants::for_role("actor-t1-c1", &[check()], Profile::Standard);
        assert!(grants.backlot);
        assert!(!grants.read_only.is_empty());
        assert_eq!(grants.actor_writes, vec!["git add", "git commit"]);
        assert_eq!(grants.director_merge, None);
        assert_eq!(grants.checks, vec![String::from("cargo test --lib")]);
        assert!(!grants.worktree_diagnostics.is_empty());
        assert_eq!(grants.hollywood, None);
    }

    #[test]
    fn readonly_gets_no_writes_and_no_checks() {
        let grants = RoleGrants::for_role("actor-t1-c1", &[check()], Profile::Readonly);
        assert!(grants.actor_writes.is_empty());
        assert!(grants.checks.is_empty());
        assert!(!grants.read_only.is_empty());
        assert!(!grants.checks_for_readonly);
    }

    #[test]
    fn a_director_gets_merge_and_checks() {
        let grants = RoleGrants::for_role("director", &[check()], Profile::Standard);
        assert_eq!(grants.director_merge, Some("git merge"));
        assert!(grants.actor_writes.is_empty());
        assert_eq!(grants.checks, vec![String::from("cargo test --lib")]);
    }

    #[test]
    fn a_readonly_director_gets_no_merge_or_checks() {
        let grants = RoleGrants::for_role("director", &[check()], Profile::Readonly);
        assert_eq!(grants.director_merge, None);
        assert!(grants.actor_writes.is_empty());
        assert!(grants.checks.is_empty());
        assert!(!grants.read_only.is_empty());
    }

    #[test]
    fn hollywood_is_exclusive() {
        let grants = RoleGrants::for_role("hollywood", &[check()], Profile::Standard);
        assert!(!grants.backlot);
        assert!(grants.read_only.is_empty());
        assert!(grants.actor_writes.is_empty());
        assert_eq!(grants.director_merge, None);
        assert!(grants.checks.is_empty());
        assert!(grants.worktree_diagnostics.is_empty());
        assert_eq!(
            grants.hollywood,
            Some(super::super::claude::hollywood_commands())
        );
    }
}
