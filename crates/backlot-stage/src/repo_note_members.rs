//! Workspace member-to-source lookup for repo notes. Notes belong to the
//! real source checkouts, never to the materialized linked worktrees.

use std::collections::BTreeMap;
use std::path::Path;

use backlot_model::state::StudioState;

use crate::args_studio::canonical_repo;
use crate::cli::Fail;

fn leaf(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

/// Canonical source checkout by member leaf. Materialized members fall back
/// to their workspace path (right for `--new-repo`); conversion facts,
/// member-add facts and the manifest then replace that fallback with the
/// real checkout the member was bound from.
pub(crate) fn member_sources(state: &StudioState, sdir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(cfg) = state.studio.as_ref() else {
        return out;
    };
    for member in &cfg.members {
        out.insert(leaf(member), canonical_repo(member));
    }
    if let Ok(Some(manifest)) = crate::members_ops::read_manifest(sdir) {
        for member in manifest.members {
            if let Some(source) = member.source_path {
                out.insert(member.name, canonical_repo(&source));
            }
        }
    }
    if let Some(converted) = &state.converted_from {
        out.insert(converted.name.clone(), canonical_repo(&converted.source));
    }
    for added in &state.member_additions {
        if let Some(source) = &added.source {
            out.insert(added.name.clone(), canonical_repo(source));
        }
    }
    out
}

/// One real source repository per workspace member, in `cfg.members` order;
/// a single-repository studio contributes its bound repo. Duplicates collapse
/// after canonicalization.
pub(crate) fn snapshot_repos(state: &StudioState, sdir: &Path, fallback: &str) -> Vec<String> {
    let Some(cfg) = state.studio.as_ref() else {
        return vec![canonical_repo(fallback)];
    };
    let sources = member_sources(state, sdir);
    let mut out: Vec<String> = Vec::new();
    if cfg.members.is_empty() {
        out.push(canonical_repo(&cfg.repo));
    } else {
        for member in &cfg.members {
            let key = leaf(member);
            let repo = sources
                .get(&key)
                .cloned()
                .unwrap_or_else(|| canonical_repo(member));
            if !out.contains(&repo) {
                out.push(repo);
            }
        }
    }
    out
}

/// Resolve a named member to its real source checkout.
pub(crate) fn resolve_member(
    state: &StudioState,
    sdir: &Path,
    member: &str,
) -> Result<String, Fail> {
    member_sources(state, sdir)
        .remove(member)
        .ok_or_else(|| Fail::refused(format!("unknown workspace member '{member}' for repo-note")))
}
