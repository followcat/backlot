//! Direction C: the atomic `low`-priority `<task>-fu<n>` task spawned when a
//! final `TaskStatus::Accepted` lands with recorded follow-ups.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use backlot_model::EventBy;
use backlot_model::event::{EventKind, NewEvent, Priority};
use backlot_model::follow_up::{FollowUpCategory, FollowUpSpec, normalize_location_file};
use backlot_model::state::{StudioState, Task};

use crate::cli::Fail;
use crate::store::{Pending, PendingFile};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);

/// A unique temporary markdown file removed on drop, held outside
/// `store::append_many` so its copy source survives until the append returns.
pub(crate) struct TempPlanFile {
    path: PathBuf,
}

impl TempPlanFile {
    fn write(body: &str) -> Result<Self, Fail> {
        let pid = std::process::id();
        let dir = std::env::temp_dir();
        for _ in 0..64 {
            let n = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!("backlot-fu-{pid}-{n}.md"));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut f) => {
                    f.write_all(body.as_bytes()).map_err(|e| {
                        let _ = fs::remove_file(&path);
                        Fail::refused(format!("write follow-up plan: {e}"))
                    })?;
                    return Ok(Self { path });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(Fail::refused(format!("create follow-up plan: {e}"))),
            }
        }
        Err(Fail::refused(
            "could not allocate a temporary follow-up plan",
        ))
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempPlanFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// The director's items recorded on exactly `review_seq` — never an earlier
/// superseded delivery.
pub(crate) fn director_items(task: &Task, review_seq: u64) -> &[FollowUpSpec] {
    task.reviews
        .iter()
        .find(|r| r.seq == review_seq)
        .map_or(&[], |r| r.follow_ups.as_slice())
}

/// Director items first, then audit items, deduplicated by normalized file and
/// trimmed lowercase title. Both lists passed their own caps, so the union may
/// legitimately exceed them.
pub(crate) fn merge(director: &[FollowUpSpec], audit: &[FollowUpSpec]) -> Vec<FollowUpSpec> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for item in director.iter().chain(audit) {
        let key = (
            normalize_location_file(&item.location).trim().to_string(),
            item.title.trim().to_ascii_lowercase(),
        );
        if seen.insert(key) {
            out.push(item.clone());
        }
    }
    out
}

fn category(category: FollowUpCategory) -> &'static str {
    match category {
        FollowUpCategory::Style => "style",
        FollowUpCategory::Docs => "docs",
        FollowUpCategory::Cleanup => "cleanup",
        FollowUpCategory::TestPolish => "test_polish",
        FollowUpCategory::EdgeCase => "edge_case",
        FollowUpCategory::Unknown => "unknown",
    }
}

fn task_title(task: &Task, items: &[FollowUpSpec]) -> String {
    match items {
        [one] => one.title.trim().to_string(),
        many => format!("Follow-ups for {} ({} items)", task.id, many.len()),
    }
}

fn markdown(task: &Task, items: &[FollowUpSpec]) -> String {
    let mut out = format!(
        "# Follow-ups for `{}`\n\n\
         Accepted delivery carries {} low-severity follow-up(s). They do not block \
         acceptance; this task is priority `low`.\n",
        task.id,
        items.len()
    );
    for (i, item) in items.iter().enumerate() {
        out.push_str(&format!(
            "\n## {}. {}\n\n\
             - Location: `{}`\n\
             - Category: `{}`\n\
             - Criterion: {}\n",
            i + 1,
            item.title.trim(),
            item.location.trim(),
            category(item.category),
            item.criterion.trim(),
        ));
    }
    out
}

/// Append the `TaskCreated` + `TaskPriority` pair for `create_seq`, or
/// nothing when `items` is empty. `keep` holds the plan temp file alive
/// until the caller's `store::append_many` returns.
pub(crate) fn spawn(
    keep: &mut Option<TempPlanFile>,
    out: &mut Vec<Pending>,
    state: &StudioState,
    task: &Task,
    items: &[FollowUpSpec],
    create_seq: u64,
) -> Result<(), Fail> {
    if items.is_empty() {
        return Ok(());
    }
    let mut n = 1;
    let id = loop {
        let candidate = format!("{}-fu{n}", task.id);
        if !state.tasks.contains_key(&candidate) {
            break candidate;
        }
        n += 1;
    };
    let dest = format!("plan/{create_seq}-{}-followup.md", task.id);
    let temp = TempPlanFile::write(&markdown(task, items))?;
    let pf = PendingFile {
        src: temp.path().to_path_buf(),
        dest: dest.clone(),
        append: None,
    };
    out.push(Pending {
        event: NewEvent::new(
            EventBy::role("stage"),
            EventKind::TaskCreated {
                task: id.clone(),
                title: task_title(task, items),
                task_kind: task.task_kind.clone(),
                requirement_version: task.requirement_version,
                acceptance: dest,
                dependencies: Vec::new(),
                follow_up_for: Some(task.id.clone()),
            },
        ),
        files: vec![pf],
    });
    out.push(Pending {
        event: NewEvent::new(
            EventBy::role("stage"),
            EventKind::TaskPriority {
                task: id,
                priority: Priority::Low,
            },
        ),
        files: Vec::new(),
    });
    *keep = Some(temp);
    Ok(())
}
