//! Launch telemetry counts read at launch time (req v8 item 4, AD-73).
//! Every value is a count — a rendered prompt's byte length, the
//! effective compaction threshold, the resumed conversation database's
//! size — never a path or prompt text. This is the only filesystem read
//! on the launch path, so `backlot-model` stays pure and clock-free.

use std::path::Path;

/// The count-only telemetry a launch records on `role.started` or
/// `role.resumed` (AD-73). `None` means the value is unknown for this
/// launch, and the event omits it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LaunchTelemetry {
    /// The rendered role prompt's byte length.
    pub prompt_bytes: Option<u64>,
    /// The effective compaction threshold applied to the launch.
    pub compact_tokens: Option<u32>,
    /// The resumed runner conversation database's byte length; a
    /// resume-only value.
    pub conversation_db_bytes: Option<u64>,
}

/// The resumed agy conversation database's byte length under `home`:
/// `<home>/.gemini/antigravity-cli/conversations/<id>.db`, the location
/// `discover` reads. `None` for another runner, a missing home or
/// session id, or a database that is absent, not a regular file, or
/// unreadable — a count never blocks a launch and never spawns a runner.
pub(crate) fn conversation_db_bytes(
    runner: &str,
    home: Option<&Path>,
    session: Option<&str>,
) -> Option<u64> {
    if runner != "agy" {
        return None;
    }
    let (Some(home), Some(session)) = (home, session) else {
        return None;
    };
    if !is_plain_stem(session) {
        return None;
    }
    let db = home
        .join(".gemini/antigravity-cli/conversations")
        .join(format!("{session}.db"));
    let meta = std::fs::metadata(db).ok()?;
    meta.is_file().then_some(meta.len())
}

/// A session id names `conversations/<id>.db`, so a separator or a `..`
/// segment is no id at all — the same rule agy's own discovery applies.
fn is_plain_stem(session: &str) -> bool {
    !session.is_empty() && !session.contains(['/', '\\']) && !session.contains("..")
}
