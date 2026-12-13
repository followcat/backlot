//! The `permission_profile` every runner adapter shares (E1-F6).
//!
//! A cast names one of three profiles. The parse and its refusal are
//! identical across adapters; only each runner's mapping of the parsed
//! value — permission mode, sandbox, yolo mode — stays private to that
//! adapter.

use super::PlanError;

/// The three `permission_profile` values a cast may name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Profile {
    /// The runner's normal working mode.
    Standard,
    /// Auto-approve file edits confined to the role's own worktree.
    Worktree,
    /// Read-only/audit seats: no edit auto-approval and no write grants.
    Readonly,
}

impl Profile {
    /// Parse a cast's `permission_profile`; anything else is the same
    /// plan refusal every adapter raises.
    pub(crate) fn parse(raw: &str) -> Result<Self, PlanError> {
        match raw {
            "standard" => Ok(Self::Standard),
            "worktree" => Ok(Self::Worktree),
            "readonly" => Ok(Self::Readonly),
            other => Err(PlanError::profile(other)),
        }
    }

    /// Whether this profile's role is a read-only/audit seat.
    pub(crate) fn is_readonly(self) -> bool {
        matches!(self, Self::Readonly)
    }

    /// Whether this profile auto-approves edits inside its own worktree.
    pub(crate) fn is_worktree(self) -> bool {
        matches!(self, Self::Worktree)
    }
}

#[cfg(test)]
mod tests {
    use super::Profile;

    /// The parse truth table: the three accepted spellings and the
    /// shared refusal for everything else.
    #[test]
    fn parse_is_a_three_value_truth_table() {
        for (raw, expected) in [
            ("standard", Profile::Standard),
            ("worktree", Profile::Worktree),
            ("readonly", Profile::Readonly),
        ] {
            assert_eq!(Profile::parse(raw).unwrap(), expected, "{raw}");
        }
        for raw in ["", "Standard", "readonly ", "audit", "sandbox", "nowhere"] {
            let err = Profile::parse(raw).unwrap_err();
            assert_eq!(err.reason, super::super::PROFILE_NOT_SUPPORTED, "{raw}");
            assert!(err.detail.contains(raw), "{err:?}");
        }
    }

    #[test]
    fn helpers_name_the_profile() {
        assert!(!Profile::Standard.is_readonly());
        assert!(!Profile::Standard.is_worktree());
        assert!(!Profile::Worktree.is_readonly());
        assert!(Profile::Worktree.is_worktree());
        assert!(Profile::Readonly.is_readonly());
        assert!(!Profile::Readonly.is_worktree());
    }
}
