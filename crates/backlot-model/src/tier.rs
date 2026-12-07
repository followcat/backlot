//! Actor and task tiers (AD-4): the difficulty tier a candidate or
//! task carries. Tiers validate casting; they never select or route a
//! candidate by themselves.

use serde::{Deserialize, Serialize};

/// A task difficulty tier, or the tier of work a candidate is meant
/// to take. Serialized in snake case; every other value is rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Lead,
    Support,
}

impl Tier {
    /// The wire and display word.
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Lead => "lead",
            Tier::Support => "support",
        }
    }
}

impl std::fmt::Display for Tier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
