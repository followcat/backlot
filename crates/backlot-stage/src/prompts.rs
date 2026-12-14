//! Role prompts (S5): one markdown file per role, compiled in and
//! rendered into `<studio dir>/prompts/<role>.md` on a fresh start.
//! The first prompt the runner gets is one line pointing at that
//! file — for `devin` the line itself goes to a file, as
//! `LaunchCtx.prompt` wants. A resume gets no first prompt.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use backlot_model::state::StudioState;

use crate::reconcile::{RoleKind, Start};
use crate::workareas;

const PRODUCER: &str = include_str!("../prompts/producer.md");
const DIRECTOR: &str = include_str!("../prompts/director.md");
const WRITER: &str = include_str!("../prompts/writer.md");
const SUPERVISOR: &str = include_str!("../prompts/supervisor.md");
const SUPERVISOR_AUDIT: &str = include_str!("../prompts/supervisor_audit.md");
const ACTOR: &str = include_str!("../prompts/actor.md");
/// The section a fixed role's first prompt gains when `role.recast`
/// replaced the agent that used to play it.
const RECAST: &str = include_str!("../prompts/recast.md");

/// Hollywood's own prompt — written to `<base>/hollywood/AGENTS.md`
/// on first launch (H3). `{core}` is the core's name.
pub(crate) const HOLLYWOOD: &str = include_str!("../prompts/hollywood.md");

/// The template a start's role renders.
pub fn template(kind: RoleKind) -> &'static str {
    match kind {
        RoleKind::Producer => PRODUCER,
        RoleKind::Director => DIRECTOR,
        RoleKind::Writer => WRITER,
        RoleKind::Supervisor => SUPERVISOR,
        RoleKind::Actor => ACTOR,
    }
}

/// Keep or strip `{#<tag>}...{/<tag>}` blocks before field
/// substitution so unused sections stay absent cleanly.
fn apply_block(template: &str, tag: &str, keep: bool) -> String {
    let open = format!("{{#{tag}}}");
    let close = format!("{{/{tag}}}");
    if !template.contains(&open) {
        return template.to_string();
    }
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find(&open) {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + open.len()..];
        let Some(end) = after_open.find(&close) else {
            out.push_str(&open);
            out.push_str(after_open);
            return out;
        };
        let body = &after_open[..end];
        let after_close = &after_open[end + close.len()..];
        if keep {
            out.push_str(body.strip_prefix('\n').unwrap_or(body));
        }
        rest = after_close.strip_prefix('\n').unwrap_or(after_close);
    }
    out.push_str(rest);
    out
}

/// Select the `{#tag}...{/tag}` blocks a role's fields keep, before field
/// substitution. Shared by the visible render and the canonical hash input so
/// both evaluate the same conditions.
fn apply_blocks(template: &str, fields: &BTreeMap<String, String>) -> String {
    let required = fields.get("design_gate").map(String::as_str) == Some("required");
    let readonly = fields.get("permission_profile").map(String::as_str) == Some("readonly");
    let mut out = apply_block(template, "design_gate", required);
    out = apply_block(&out, "readonly", readonly);
    out = apply_block(&out, "writable", !readonly);
    let has_supervisor = fields.get("supervisor").map(String::as_str) == Some("yes");
    out = apply_block(&out, "supervisor", has_supervisor);
    let has_checks = fields.get("has_checks").map(String::as_str) == Some("yes");
    out = apply_block(&out, "checks", has_checks);
    // A role with no playbook section gets no heading and no stray
    // blank line: the whole block drops out.
    let has_kind_playbook = fields
        .get("kind_playbook")
        .is_some_and(|v| !v.trim().is_empty());
    out = apply_block(&out, "kind_playbook", has_kind_playbook);
    out
}

/// `{name}` → the field's value. An unknown placeholder stays
/// literal so a template typo is visible, not silently dropped.
#[cfg(test)]
pub fn render(template: &str, fields: &BTreeMap<String, String>) -> String {
    substitute(&apply_blocks(template, fields), fields)
}

/// The rendered prompt fields that already carry their own stage notice, so
/// the prompt identity hash leaves them out while the role still reads them
/// (S1-a): member data (the `# repository added` notice) and the repo-notes
/// reference (the notes' own notice). Decisions/AD text is not a rendered
/// prompt input at all — it reaches roles as `purpose = decision` messages —
/// so it is excluded by construction, not by this list.
const EXCLUDED_FIELDS: [&str; 2] = ["members", "repo_notes"];

/// The requirement file's studio-relative path, or `None` before any
/// version exists.
fn req_rel(state: &StudioState) -> Option<String> {
    (state.requirement_version != 0).then(|| format!("req/v{}.md", state.requirement_version))
}

/// The design file's studio-relative path — `design/v<n>.md`, or the
/// `design/` dir before a version exists.
fn design_rel(state: &StudioState) -> String {
    if state.requirement_version == 0 {
        "design".to_string()
    } else {
        format!("design/v{}.md", state.requirement_version)
    }
}

/// A task's acceptance list studio-relative path, or `None` for a role
/// with no task.
fn task_acceptance_rel(state: &StudioState, start: &Start) -> Option<String> {
    let id = start.task.as_ref()?;
    state.tasks.get(id).map(|t| t.acceptance.clone())
}

/// The field map from explicit strings, so the same render serves a hub
/// role (paths under the hub studio dir) and a machine role (paths under
/// the machine's mirror and work base). `studio_dir` is the path the
/// prompt's `{studio_dir}` text takes; every other path is already the
/// spelling the role reads.
#[allow(clippy::too_many_arguments)]
fn fields_with_paths(
    studio: &str,
    studio_dir: String,
    start: &Start,
    state: &StudioState,
    work: String,
    req_rel: Option<String>,
    design_rel: String,
    acceptance_rel: Option<String>,
) -> BTreeMap<String, String> {
    let base = PathBuf::from(&studio_dir);
    let req = req_rel
        .map(|rel| base.join(rel).to_string_lossy().into_owned())
        .unwrap_or_default();
    let design_file = base.join(&design_rel).to_string_lossy().into_owned();
    let design_gate = match state.studio.as_ref().map(|s| s.design_gate) {
        Some(backlot_model::design::DesignGate::Required) => "required",
        _ => "off",
    };
    let (task, title, acceptance) = match &start.task {
        Some(id) => match state.tasks.get(id) {
            Some(t) => (
                id.clone(),
                t.title.clone(),
                acceptance_rel
                    .map(|rel| base.join(rel).to_string_lossy().into_owned())
                    .unwrap_or_default(),
            ),
            None => (id.clone(), String::new(), String::new()),
        },
        None => (String::new(), String::new(), String::new()),
    };
    let branch = match start.kind {
        _ if start.no_git => "(no git — the studio was bound without a repository)".into(),
        RoleKind::Director => format!("backlot/{studio}/integration"),
        RoleKind::Actor => format!("backlot/{studio}/{task}"),
        _ => String::new(),
    };
    // A workspace's `work/<task>` holds one worktree per member
    // repository — the prompt names them so the actor commits in the
    // member its change belongs to (D10).
    let work = match start.members.is_empty() {
        true => work,
        false => {
            let names: Vec<String> = start
                .members
                .iter()
                .filter_map(|m| std::path::Path::new(m).file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .collect();
            format!(
                "{} — one worktree per member repository inside: {}",
                work,
                names.join(", ")
            )
        }
    };
    let readonly = start.actor.permission_profile == "readonly"
        || start
            .task
            .as_deref()
            .and_then(|id| state.tasks.get(id))
            .is_some_and(|t| t.is_readonly_or_audit());
    let profile = if readonly {
        "readonly"
    } else {
        start.actor.permission_profile.as_str()
    };
    let declared = state
        .studio
        .as_ref()
        .map(|s| s.checks.as_slice())
        .unwrap_or(&[]);
    let checks = if readonly {
        concat!(
            "- `backlot deliver --report -` — send your findings report via stdin in\n",
            "  one shell call using a single-quoted heredoc (`<<'EOF'` … `EOF`), and\n",
            "  pass no `--commits` or `--check` flags.\n",
        )
        .to_string()
    } else if declared.is_empty() {
        concat!(
            "- `backlot deliver --commits <A..B> --report <file>` — the cast\n",
            "  declares no checks, so `deliver` takes no `--check` here.\n"
        )
        .to_string()
    } else {
        let mut block = String::from(
            "- The stage runs the cast's declared checks on your delivery itself\n\
             \x20 and records `task.checked` as the evidence:\n",
        );
        for c in declared {
            block.push_str(&format!("  - `{}`: `{}`\n", c.name, c.run));
        }
        block.push_str(concat!(
            "- `backlot deliver --commits <A..B> --report <file>`\n",
            "  (`--check <name>=pass` or `--check <name>=fail` is optional, not\n",
            "  required — `task.checked` is the stage's evidence).\n"
        ));
        block
    };
    let kind_playbook = match crate::playbook::body(state.kind, start.kind) {
        "" => String::new(),
        body => format!("{body}\n"),
    };
    BTreeMap::from([
        ("studio".into(), studio.into()),
        ("kind_playbook".into(), kind_playbook),
        ("studio_dir".into(), studio_dir),
        ("role".into(), start.kind.name().into()),
        ("task".into(), task),
        ("title".into(), title),
        ("acceptance".into(), acceptance),
        ("req_file".into(), req),
        ("req_version".into(), state.requirement_version.to_string()),
        ("design_gate".into(), design_gate.into()),
        ("design_file".into(), design_file),
        ("permission_profile".into(), profile.into()),
        (
            "supervisor".into(),
            if state
                .studio
                .as_ref()
                .is_some_and(|s| s.roles.supervisor.is_some())
            {
                "yes".into()
            } else {
                "no".into()
            },
        ),
        ("repo_notes".into(), String::new()),
        ("orientation".into(), String::new()),
        (
            "members".into(),
            state
                .studio
                .as_ref()
                .filter(|s| !s.members.is_empty())
                .map(|s| {
                    format!(
                        "This studio's member repositories are: {}. Treat the member list as the repository set; work in each member's matching worktree. For an outward push or PR, choose the member explicitly with `git -C <member> …` or `backlot ask --run --cwd <member> …`.\n",
                        s.members
                            .iter()
                            .map(|m| {
                                std::path::Path::new(m)
                                    .file_name()
                                    .map(|x| x.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| m.clone())
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })
                .unwrap_or_default(),
        ),
        (
            "person_only_actions".into(),
            crate::person_only::rendered_section(design_gate == "required"),
        ),
        ("work".into(), work),
        ("branch".into(), branch),
        ("checks".into(), checks),
        (
            "has_checks".into(),
            if !readonly && !declared.is_empty() {
                "yes"
            } else {
                "no"
            }
            .into(),
        ),
        (
            "consult_cap".into(),
            state
                .studio
                .as_ref()
                .and_then(|s| s.roles.supervisor.as_ref())
                .map_or_else(backlot_model::event::default_consult_cap, |s| s.consult_cap)
                .to_string(),
        ),
        (
            "actor_cap".into(),
            state
                .studio
                .as_ref()
                .map_or_else(backlot_model::event::default_max_actors, |s| s.max_actors)
                .to_string(),
        ),
    ])
}

/// R14: the appendix an experimental studio adds to each role's
/// prompt — research-level process guidance on top of the shared
/// one. A standard studio appends nothing, so its rendered prompts
/// stay byte-identical. A supervision audit runs under an actor key but
/// reviews rather than builds, so `audit` gives it the reviewer's
/// guidance instead of the builder's.
fn mode_guidance(kind: RoleKind, audit: bool, state: &StudioState) -> &'static str {
    use backlot_model::event::StudioMode;
    if state.studio.as_ref().map(|s| s.mode) != Some(StudioMode::Experimental) {
        return "";
    }
    if audit {
        return concat!(
            "\n## Experimental production\n",
            "\n",
            "This studio runs in `experimental` mode: you audit a\n",
            "research result, so the question is whether the evidence\n",
            "supports the conclusion. Look for multiple comparisons\n",
            "and cherry-picked runs, an evaluation window reused across\n",
            "variants, data leakage between train and evaluation, and\n",
            "survivorship bias. Check both directions: a conclusion\n",
            "stronger than its evidence, and a hypothesis declared\n",
            "failed without a run that shows the code path fired and\n",
            "the sample was large enough. Rerun what is cheap to rerun;\n",
            "for expensive runs compare the logs and artifact hashes.\n",
            "A finding without a location or a reproduction is advice\n",
            "for the report, not a blocking finding.\n",
        );
    }
    match kind {
        RoleKind::Producer => concat!(
            "\n## Experimental production\n",
            "\n",
            "This studio runs in `experimental` mode: the product is\n",
            "knowledge, not only a shipped change. Before the work\n",
            "starts, write the research questions and hypotheses down,\n",
            "the criteria that will judge them, and the conditions\n",
            "that kill or pivot the line. Prefer a comparison of\n",
            "competing approaches over a single guess when the\n",
            "question allows it. A delivery that disproves a\n",
            "hypothesis is a result: record it honestly in the\n",
            "requirement notes rather than forcing a ship.\n",
        ),
        RoleKind::Director => concat!(
            "\n## Experimental production\n",
            "\n",
            "This studio runs in `experimental` mode. Where the\n",
            "question allows it, split competing approaches into\n",
            "parallel tasks and cast them across candidates —\n",
            "`backlot cast --task <task> --suggest` shows each\n",
            "candidate's factual record for the task's kind first.\n",
            "Review each delivery against the hypothesis and its\n",
            "evidence: a well-documented negative finding that rules\n",
            "out an approach is a valid `accepted` outcome. In node\n",
            "reports, compare the variants and state which evidence\n",
            "decided — including hypotheses that did not hold.\n",
        ),
        RoleKind::Writer => concat!(
            "\n## Experimental production\n",
            "\n",
            "This studio runs in `experimental` mode. In plans and\n",
            "acceptance lists, state the hypothesis being tested, the\n",
            "competing designs or baselines it is compared against,\n",
            "the measurable criteria that decide between them, and\n",
            "the conditions that would falsify the hypothesis. Write\n",
            "criteria a delivery can actually be checked against —\n",
            "numbers, outputs, behaviors — not aspirations.\n",
        ),
        RoleKind::Supervisor => concat!(
            "\n## Experimental production\n",
            "\n",
            "This studio runs in `experimental` mode. When a role\n",
            "consults you on a research question, weigh the evidence\n",
            "rather than the framing: name the competing explanation\n",
            "the asker has not ruled out, and the cheapest run that\n",
            "would tell them apart.\n",
        ),
        RoleKind::Actor => concat!(
            "\n## Experimental production\n",
            "\n",
            "This studio runs in `experimental` mode. Treat the task\n",
            "as a controlled experiment: isolate the variant on your\n",
            "task branch, keep the baseline it is compared against\n",
            "untouched, and record the exact commands, measurements\n",
            "and caveats in your delivery report so the result\n",
            "reproduces. Never fabricate a metric or soften a failed\n",
            "hypothesis — a clean negative result is a deliverable.\n",
        ),
    }
}

/// Where a rendered prompt's paths point: the work folder the role
/// stands in, the studio dir its `{studio_dir}` text names, and the paths
/// its `{req_file}`, `{design_file}` and `{acceptance}` fields take. A hub
/// role's paths are all under the hub studio dir; a machine role's point
/// at the machine's mirror and work base (B4 slice 4). `hub_studio_dir`
/// is always the hub studio dir the mirror copies its files from.
pub(crate) struct PromptView {
    pub work: String,
    pub studio_dir: String,
    pub hub_studio_dir: PathBuf,
    pub req_rel: Option<String>,
    pub design_rel: String,
    pub acceptance_rel: Option<String>,
    /// The repo-notes snapshot text's path (a mirror path for a machine
    /// role), when one applies.
    pub repo_notes: Option<String>,
}

/// The hub view of a start's prompt — every path under the hub studio
/// `dir`.
pub(crate) fn hub_view(
    dir: &Path,
    start: &Start,
    state: &StudioState,
    repo_notes_snapshot: Option<&Path>,
) -> PromptView {
    PromptView {
        work: workareas::role_dir(dir, &start.repo, &start.role, start.no_git)
            .to_string_lossy()
            .into_owned(),
        studio_dir: dir.to_string_lossy().into_owned(),
        hub_studio_dir: dir.to_path_buf(),
        req_rel: req_rel(state),
        design_rel: design_rel(state),
        acceptance_rel: task_acceptance_rel(state, start),
        repo_notes: repo_notes_snapshot.map(|p| p.to_string_lossy().into_owned()),
    }
}

/// The machine view of a start's prompt: `{work}` is the machine work area
/// the role stands in, `{studio_dir}` and the req/design/acceptance paths
/// are under the `<base>/studio/` mirror, and the repo-notes snapshot is
/// its mirror path. `hub_studio_dir` stays the hub dir to copy from.
pub(crate) fn machine_view(
    hub_dir: &Path,
    machine_work: &str,
    mirror_root: &str,
    start: &Start,
    state: &StudioState,
    repo_notes: Option<String>,
) -> PromptView {
    PromptView {
        work: machine_work.to_string(),
        studio_dir: mirror_root.to_string(),
        hub_studio_dir: hub_dir.to_path_buf(),
        req_rel: req_rel(state),
        design_rel: design_rel(state),
        acceptance_rel: task_acceptance_rel(state, start),
        repo_notes,
    }
}

/// The pieces a role's prompt is assembled from, built once so the visible
/// render and the canonical hash input see the same template, fields and
/// sections.
struct PromptParts {
    raw_template: &'static str,
    active_template: String,
    fields: BTreeMap<String, String>,
    recast: bool,
    active_recast: String,
    mode: &'static str,
    house: Option<String>,
    /// `{work}` without the `start.members` worktree-list suffix, so adding a
    /// workspace member does not change the hash.
    canonical_work: String,
    /// The actor orientation section rendered without approved-note content,
    /// so note edits stay hash-neutral while checks and fixed guidance do not.
    orientation_hash_input: String,
    /// Compact continuation guidance when a writable build actor starts a fresh
    /// session after one or more prior deliveries (`rework context reset` or
    /// recast). `None` on an initial d1 start so d1 prompt hashes stay stable.
    rework_continuation: Option<String>,
}

/// Build a prompt's pieces from its `view`.
fn prompt_parts(
    studio: &str,
    start: &Start,
    state: &StudioState,
    view: &PromptView,
) -> PromptParts {
    let canonical_work = view.work.clone();
    let mut fields = fields_with_paths(
        studio,
        view.studio_dir.clone(),
        start,
        state,
        view.work.clone(),
        view.req_rel.clone(),
        view.design_rel.clone(),
        view.acceptance_rel.clone(),
    );
    if let Some(note) = &view.repo_notes {
        fields.insert(
            "repo_notes".into(),
            format!(
                "\n\nRepo notes approved by the person in earlier studios on this repo: read {note} before planning."
            ),
        );
    }
    let audit = start
        .task
        .as_deref()
        .and_then(|id| state.tasks.get(id))
        .is_some_and(|t| t.audit_for.is_some());
    let raw_template = if audit {
        SUPERVISOR_AUDIT
    } else {
        template(start.kind)
    };
    // Build actors get the compact studio orientation inline. Read-only roles
    // do not: its verification guidance is for a writable build task. Repo
    // notes are flattened into it, while their content stays out of the hash.
    let mut orientation_hash_input = String::new();
    let readonly = fields.get("permission_profile").map(String::as_str) == Some("readonly");
    if matches!(start.kind, RoleKind::Actor) && !audit && !readonly {
        let notes =
            crate::actor_orientation::load_approved_notes(&view.hub_studio_dir, state, &start.repo)
                .unwrap_or_default();
        let checks = state
            .studio
            .as_ref()
            .map(|s| s.checks.as_slice())
            .unwrap_or(&[]);
        let rendered = crate::actor_orientation::render_section(checks, &notes);
        orientation_hash_input = rendered.hash_input;
        fields.insert("orientation".into(), rendered.text);
    }
    // A role whose previous agent ran a different identity is taking the role
    // over: it must read the state it inherits before acting. An actor's
    // identity moved if its task's newest cast was rewritten by a `role.recast`
    // of the actor key.
    let recast = state.recasts.iter().any(|r| r.role == start.role)
        && state
            .roles
            .get(&start.role)
            .and_then(|r| r.actor.as_ref())
            .is_some_and(|old| !backlot_model::recast::same_identity(old, &start.actor));
    let active_template = apply_blocks(raw_template, &fields);
    let active_recast = if recast {
        apply_blocks(RECAST, &fields)
    } else {
        String::new()
    };
    let house = match crate::repo_note::state_dir_from_studio_dir(&view.hub_studio_dir) {
        Some(base) => match crate::house_rule::prompt_section(&base, start.kind.name(), state.kind)
        {
            Ok((section, _)) if !section.is_empty() => Some(section),
            _ => None,
        },
        None => None,
    };
    let rework_continuation = if matches!(start.kind, RoleKind::Actor)
        && !audit
        && !readonly
        && let Some(tid) = start.task.as_deref()
        && let Some(task) = state.tasks.get(tid)
        && !task.deliveries.is_empty()
    {
        let prior = task.deliveries.len();
        let next_d = prior + 1;
        let branch = fields.get("branch").map(String::as_str).unwrap_or("");
        Some(format!(
            "## Rework fresh session\n\n\
             This session started fresh for delivery {next_d} on branch `{branch}` — \
             your prior {prior} delivery commit(s) are already on disk (`git log -n 10 --oneline`).\n\
             Act on the incoming `[backlot]` rework/supervision notice, fix only the open findings \
             while keeping branch history linear (no `--amend` or rebase of delivered commits), \
             and verify concrete evidence for every finding before calling `backlot deliver`.\n"
        ))
    } else {
        None
    };
    PromptParts {
        raw_template,
        active_template,
        fields,
        recast,
        active_recast,
        mode: mode_guidance(start.kind, audit, state),
        house,
        canonical_work,
        orientation_hash_input,
        rework_continuation,
    }
}

impl PromptParts {
    /// The exact text a role reads.
    fn text(&self) -> String {
        let mut text = substitute(&self.active_template, &self.fields);
        if self.recast {
            text.push_str(&substitute(&self.active_recast, &self.fields));
        }
        if let Some(cont) = &self.rework_continuation {
            if !text.ends_with('\n') {
                text.push('\n');
            }
            text.push('\n');
            text.push_str(cont);
        }
        text.push_str(self.mode);
        if let Some(house) = &self.house {
            if !text.ends_with('\n') {
                text.push('\n');
            }
            text.push('\n');
            text.push_str(house);
        }
        text
    }

    /// The canonical hash input for `raw_template` as a domain-separated,
    /// length-prefixed byte buffer, so no template, repo, member or task text
    /// can be confused with its structure. It always carries the raw template
    /// (any edit, including moving an excluded placeholder, changes the hash)
    /// and the block-applied template (conditional sections), then the
    /// non-excluded fields that the role actually renders. `members` and
    /// `repo_notes` are skipped by value only; `work` is hashed without its
    /// member-list suffix. `orientation` is hashed in its note-free form, so
    /// approved-note content stays notice-backed while the fixed guidance and
    /// declared-check data it renders still move the hash.
    fn hash_with_template(&self, raw_template: &str) -> String {
        let active = apply_blocks(raw_template, self.fields_map());
        let active_recast = if self.recast {
            apply_blocks(RECAST, self.fields_map())
        } else {
            String::new()
        };
        let mut buf = Vec::new();
        buf.extend_from_slice(b"backlot.prompt_hash.v1\0");
        push_frame(&mut buf, "template", raw_template.as_bytes());
        push_frame(&mut buf, "active_template", active.as_bytes());
        if self.recast {
            push_frame(&mut buf, "recast_template", RECAST.as_bytes());
            push_frame(&mut buf, "active_recast", active_recast.as_bytes());
        }
        push_frame(&mut buf, "mode", self.mode.as_bytes());
        if let Some(cont) = &self.rework_continuation {
            push_frame(&mut buf, "rework_continuation", cont.as_bytes());
        }
        if let Some(house) = &self.house {
            push_frame(&mut buf, "house_rules", house.as_bytes());
        }
        for (key, value) in &self.fields {
            if EXCLUDED_FIELDS.contains(&key.as_str()) {
                continue;
            }
            let rendered = active.contains(&format!("{{{key}}}"))
                || active_recast.contains(&format!("{{{key}}}"));
            if !rendered {
                continue;
            }
            let value = if key == "work" {
                &self.canonical_work
            } else if key == "orientation" {
                &self.orientation_hash_input
            } else {
                value
            };
            push_frame(&mut buf, "field", key.as_bytes());
            push_frame(&mut buf, "value", value.as_bytes());
        }
        backlot_model::hollywood::sha256_hex(&buf)
    }

    fn fields_map(&self) -> &BTreeMap<String, String> {
        &self.fields
    }
}

/// `{name}` → the field's value in a block-applied template, keeping the
/// `render` substitution order (`BTreeMap`).
fn substitute(template: &str, fields: &BTreeMap<String, String>) -> String {
    let mut out = template.to_string();
    for (k, v) in fields {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

/// Append a `tag ':' u64-le-length bytes` frame to `buf`.
fn push_frame(buf: &mut Vec<u8>, tag: &str, bytes: &[u8]) {
    buf.extend_from_slice(tag.as_bytes());
    buf.push(b':');
    buf.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    buf.extend_from_slice(bytes);
}

/// Render the role's prompt text — no file written — from its `view`:
/// exactly what the role reads.
#[cfg(test)]
pub(crate) fn render_prompt(
    studio: &str,
    start: &Start,
    state: &StudioState,
    view: &PromptView,
) -> String {
    prompt_parts(studio, start, state, view).text()
}

/// Lowercase hex SHA-256 of the canonical prompt hash input. This is the
/// identity recorded as the `prompt_hash` string on `role.started` and
/// `role.resumed`; the event schema is unchanged. A change to member data or
/// the repo-notes reference leaves it equal; a byte change to the template,
/// role instructions, runner/cast/model data, task/brief content, house rules
/// or any other rendered input changes it. Decisions/AD text never reaches a
/// prompt, so it cannot change it.
#[cfg(test)]
pub(crate) fn prompt_hash(
    studio: &str,
    start: &Start,
    state: &StudioState,
    view: &PromptView,
) -> String {
    let parts = prompt_parts(studio, start, state, view);
    parts.hash_with_template(parts.raw_template)
}

/// The production hash function with a caller-supplied template, so tests can
/// prove a template edit (not just a field change) moves the hash (S1-a D1).
#[cfg(test)]
pub(crate) fn prompt_hash_for_template(
    raw_template: &str,
    studio: &str,
    start: &Start,
    state: &StudioState,
    view: &PromptView,
) -> String {
    prompt_parts(studio, start, state, view).hash_with_template(raw_template)
}

/// A rendered prompt on disk, the identity hash recorded for it, and
/// its byte length (the count launch telemetry records, AD-73).
pub(crate) struct PreparedPrompt {
    pub file: PathBuf,
    pub hash: String,
    pub bytes: u64,
}

/// Render the role's prompt to `<dir>/prompts/<role>.md`, write the text the
/// role reads, and return the file plus its prompt hash.
pub(crate) fn prepare_hashed(
    dir: &Path,
    studio: &str,
    start: &Start,
    state: &StudioState,
) -> io::Result<PreparedPrompt> {
    let prompts = dir.join("prompts");
    fs::create_dir_all(&prompts)?;
    let repo_notes_snapshot = if matches!(start.kind, RoleKind::Director | RoleKind::Writer) {
        crate::repo_note::sync_studio_snapshot(
            dir,
            &crate::repo_note_members::snapshot_repos(state, dir, &start.repo),
        )?
    } else {
        None
    };
    let view = hub_view(dir, start, state, repo_notes_snapshot.as_deref());
    let parts = prompt_parts(studio, start, state, &view);
    let text = parts.text();
    let hash = parts.hash_with_template(parts.raw_template);
    let file = prompts.join(format!("{}.md", start.role));
    fs::write(&file, &text)?;
    Ok(PreparedPrompt {
        file,
        hash,
        bytes: text.len() as u64,
    })
}

/// Render the role's prompt to `<dir>/prompts/<role>.md` and return
/// the path — the work folder is the area `ensure` made (or will).
#[cfg(test)]
pub fn prepare(
    dir: &Path,
    studio: &str,
    start: &Start,
    state: &StudioState,
) -> io::Result<PathBuf> {
    prepare_hashed(dir, studio, start, state).map(|p| p.file)
}

/// Render the role's prompt on the hub and write it to the **machine**
/// role dir through `driver`, then return the machine path the first
/// prompt line must name (B4 slice 4), the prompt hash, and its byte
/// length. The text is rendered exactly as a
/// hub prompt, but its `{work}`, `{req_file}`, `{design_file}`,
/// `{acceptance}`, `{studio_dir}` and repo-notes paths are `view`'s —
/// machine paths under the work base and studio mirror. Each studio file
/// the view names is copied to the mirror first.
pub(crate) fn prepare_machine(
    driver: &dyn crate::driver::MachineDriver,
    mirror: &crate::studio_mirror::StudioMirror<'_>,
    role_dir: &Path,
    studio: &str,
    start: &Start,
    state: &StudioState,
    view: &PromptView,
) -> io::Result<(String, String, u64)> {
    // Copy the studio files the prompt names to the mirror first, so the
    // role finds each where the prompt says.
    let mut rels: Vec<&str> = Vec::new();
    if let Some(req) = &view.req_rel {
        rels.push(req);
    }
    if state.requirement_version != 0 {
        rels.push(&view.design_rel);
    }
    if let Some(acc) = &view.acceptance_rel {
        rels.push(acc);
    }
    if let Some(notes) = &view.repo_notes
        && let Some(rel) = notes.rsplit_once("studio/").map(|(_, r)| r)
    {
        rels.push(rel);
    }
    for rel in rels {
        let hub = view.hub_studio_dir.join(rel);
        let _ = mirror.copy_if_present(&hub, rel)?;
    }
    let parts = prompt_parts(studio, start, state, view);
    let text = parts.text();
    let hash = parts.hash_with_template(parts.raw_template);
    driver.create_dir_all(role_dir)?;
    let path = role_dir.join("prompt.md");
    driver.write_file(&path, text.as_bytes())?;
    Ok((path.to_string_lossy().into_owned(), hash, text.len() as u64))
}

/// Lowercase hex SHA-256 of the rendered prompt file's bytes. This is not
/// the prompt identity hash (see [`prompt_hash`]): it covers the excluded
/// fields too and is kept for tests that hash a file literally.
#[cfg(test)]
pub(crate) fn file_sha256(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    Some(backlot_model::hollywood::sha256_hex(&bytes))
}

/// The one-line first prompt a fresh start gets.
pub fn first_line(file: &Path) -> String {
    format!("Read {} and follow it.", file.display())
}

/// `devin` takes the first prompt as a file (`--prompt-file`): the
/// line written to `<dir>/prompts/<role>.first.txt`.
pub fn first_file(dir: &Path, role: &str, line: &str) -> io::Result<PathBuf> {
    let prompts = dir.join("prompts");
    fs::create_dir_all(&prompts)?;
    let file = prompts.join(format!("{role}.first.txt"));
    fs::write(&file, format!("{line}\n"))?;
    Ok(file)
}

/// `devin`'s first-prompt file for a machine role: written through
/// `driver` to `role_dir/<role>.first.txt`, its machine line naming the
/// machine prompt file (B4 slice 4).
pub(crate) fn first_file_machine(
    driver: &dyn crate::driver::MachineDriver,
    role_dir: &Path,
    role: &str,
    line: &str,
) -> io::Result<String> {
    driver.create_dir_all(role_dir)?;
    let file = role_dir.join(format!("{role}.first.txt"));
    driver.write_file(&file, format!("{line}\n").as_bytes())?;
    Ok(file.to_string_lossy().into_owned())
}

#[cfg(test)]
#[path = "prompts_audit_tests.rs"]
mod prompts_audit_tests;
