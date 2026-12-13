//! Codex: the runner assigns the session id — the stage finds it in
//! `~/.codex/sessions/**/rollout-*.jsonl` after launch and records
//! `role.session`. The `projects` inline table marks this launch's
//! working directory trusted for the process only, keeping the trust
//! answer out of the user's config; the dotted form does not work.

use std::collections::BTreeMap;

use backlot_model::ActorIdentity;

use super::profile::Profile;
use super::{Launch, LaunchCtx, PlanError, Session};

/// The models `codex -m` is offered: the slugs the CLI's own
/// `models_cache.json` — what the `/model` picker shows — carried
/// on the measured account, minus `codex-auto-review`, which
/// serves the review feature rather than a session. A slug the
/// list does not name still goes in as free text.
pub const MODELS: &[&str] = &[
    "gpt-6.1-sol",
    "gpt-6-astra",
    "gpt-6.1-terra",
    "gpt-6-sol",
    "gpt-reserve",
    "gpt-6-luna",
    "gpt-5.6-sol",
    "gpt-5.6-terra",
    "gpt-5.6-luna",
];

pub fn plan(identity: &ActorIdentity, ctx: &LaunchCtx) -> Result<Launch, PlanError> {
    // `worktree` keeps `-a on-request`: under `workspace-write` an
    // actor's `backlot deliver`/`progress` writes to the studio state
    // directory and the stage socket outside the sandbox, and
    // `-a never` would have nothing escalate them. A `-a never` auto
    // mode needs an explicit writable studio root and is not verified,
    // so `worktree` stays identical to `standard`; `readonly` keeps the
    // same sandbox and relies on the guard, `deliver` and codex's own
    // prompt for the rest. The parse is still the shared one: an
    // unknown profile is a plan refusal, not a silent fallback.
    Profile::parse(&identity.permission_profile)?;
    let sandbox = "workspace-write";
    let mut argv = vec!["codex".to_string()];
    if let Some(id) = ctx.resume {
        argv.extend(["resume".into(), id.to_string()]);
    }
    let compact_tokens = super::compact_tokens_for(ctx);
    argv.extend([
        "-m".into(),
        identity.model.clone(),
        "-c".into(),
        format!(
            "model_reasoning_effort={}",
            identity.effort.as_deref().unwrap_or_default()
        ),
        "-c".into(),
        format!("model_auto_compact_token_limit={compact_tokens}"),
        "-c".into(),
        format!("projects={{\"{}\"={{trust_level=\"trusted\"}}}}", ctx.cwd),
        "-s".into(),
        sandbox.into(),
        "-a".into(),
        "on-request".into(),
    ]);
    if let Some(p) = ctx.prompt {
        argv.push(p.into());
    }
    Ok(Launch {
        argv,
        env: BTreeMap::new(),
        session: Session::PostLaunch,
        hooks: None,
        prep: None,
    })
}
