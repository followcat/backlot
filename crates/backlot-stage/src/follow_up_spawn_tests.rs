//! Fail-first tests for Direction C: `--follow-ups` on review/verdict and
//! the atomic `<task>-fu<n>` spawn when final acceptance lands.
//! Neutral fixture names only: `acme-shop`, `alice`, `host-a`.
use crate::cli_testkit::{self, Scratch};
use crate::store::{self, Pending};
use backlot_model::EventBy;
use backlot_model::event::{EventKind, Priority, SupervisorConfig};
use backlot_model::state::{StudioState, TaskStatus};
use backlot_model::supervise::ReviewMode;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
pub(crate) fn append(dir: &Path, role: &str, kind: EventKind) {
    store::append(dir, move |_, _| {
        Ok::<_, std::convert::Infallible>(Pending {
            event: backlot_model::NewEvent::new(EventBy::role(role), kind),
            files: Vec::new(),
        })
    })
    .unwrap();
}

/// No-git studio, requirement v1, t1 cast and delivered; optionally
/// `[supervisor] review = "all"`.
pub(crate) fn seed(sdir: &Path, supervised: bool) {
    fs::create_dir_all(sdir).unwrap();
    let mut created = backlot_model::testkit::studio_kind();
    if let EventKind::StudioCreated { roles, .. } = &mut created
        && supervised
    {
        roles.supervisor = Some(SupervisorConfig {
            actor: backlot_model::testkit::actor("sup"),
            consult_cap: 2,
            review: ReviewMode::All,
        });
    }
    append(sdir, "user", created);
    append(
        sdir,
        "producer",
        EventKind::ReqVersion {
            version: 1,
            file: "req/v1.md".into(),
            summary: "first".into(),
        },
    );
    append(
        sdir,
        "director",
        backlot_model::testkit::task_created("t1", "feature", 1),
    );
    append(
        sdir,
        "director",
        backlot_model::testkit::cast("t1", "actor-a", "a"),
    );
    append(
        sdir,
        "actor-t1-c1",
        backlot_model::testkit::delivered("t1", 1, "a", 1),
    );
}
pub(crate) struct H {
    scratch: Scratch,
    env: crate::cli::Env,
    pub(crate) dir: std::path::PathBuf,
}

impl H {
    pub(crate) fn new(supervised: bool) -> Self {
        let (scratch, env) = cli_testkit::scratch();
        let dir = store::studio_dir(&scratch.dir, "acme-shop");
        seed(&dir, supervised);
        Self { scratch, env, dir }
    }
    pub(crate) fn file(&self, name: &str, items: &[Value]) -> String {
        cli_testkit::fixture(&self.scratch, name, &serde_json::to_string(items).unwrap())
    }
    pub(crate) fn review_with(&self, conclusion: &str, follow_ups: Option<&str>) -> String {
        let fu = follow_ups.map_or(String::new(), |f| format!(" --follow-ups {f}"));
        cli_testkit::ok(
            &self.env,
            &format!(
                "review --task t1 --delivery 1 --verdict accepted --conclusion {conclusion}{fu} --as director"
            ),
        )
    }
    pub(crate) fn pass(&self) {
        assert!(crate::supervisor_review::pass(&self.dir, 10_000).unwrap());
    }
    pub(crate) fn verdict(&self, follow_ups: Option<&str>) {
        let report = cli_testkit::fixture(
            &self.scratch,
            "report.md",
            "# verdict\n\nRead the delivery diff in the follow-up spawn path and its tests. \
             Inspected checks/model-tests.log and reran the focused guard test. \
             Verified the pass accepts the merged director and audit items.\n",
        );
        let fu = follow_ups.map_or(String::new(), |f| format!(" --follow-ups {f}"));
        cli_testkit::ok(
            &self.env,
            &format!("verdict --task t2 --verdict pass --report {report}{fu} --as actor-t2-c1"),
        );
    }
    pub(crate) fn tail(&self, skip: usize) -> Vec<backlot_model::Event> {
        let (mut all, _) = store::load_events(&self.dir).unwrap();
        all.split_off(skip)
    }
    pub(crate) fn len(&self) -> usize {
        store::load_events(&self.dir).unwrap().0.len()
    }
    pub(crate) fn state(&self) -> StudioState {
        store::load_state(&self.dir).unwrap()
    }
    pub(crate) fn plan(&self) -> Option<String> {
        let name = fs::read_dir(self.dir.join("plan"))
            .ok()?
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .find(|n| n.ends_with("-t1-followup.md"))?;
        fs::read_to_string(self.dir.join("plan").join(name)).ok()
    }
}

pub(crate) fn item(id: &str, title: &str, location: &str, category: &str, severity: &str) -> Value {
    json!({
        "id": id,
        "title": title,
        "location": location,
        "category": category,
        "severity": severity,
        "criterion": format!("criterion {id}"),
    })
}

pub(crate) fn low(id: &str, title: &str, location: &str) -> Value {
    item(id, title, location, "docs", "low")
}

#[test]
fn unsupervised_accept_spawns_low_priority_task_and_blocks_finish() {
    let h = H::new(false);
    let file = h.file(
        "fu.json",
        &[
            low("fu-a", "Polish docs", "crates/a.rs:10:2"),
            low("fu-b", "Tidy helper", "crates/b.rs"),
        ],
    );
    let before = h.len();
    let out = h.review_with("good", Some(&file));
    assert_eq!(out.lines().count(), 3, "{out}");
    let after = h.tail(before);
    assert!(
        matches!(&after[0].kind, EventKind::TaskReviewed { follow_ups, .. } if follow_ups.len() == 2)
    );
    assert!(matches!(
        &after[1].kind,
        EventKind::TaskCreated { task, follow_up_for: Some(parent), task_kind, .. }
            if task == "t1-fu1" && parent == "t1" && task_kind == "feature"
    ));
    assert!(matches!(
        &after[2].kind,
        EventKind::TaskPriority { task, priority: Priority::Low } if task == "t1-fu1"
    ));
    assert_eq!((after[1].seq + 1, after.len()), (after[2].seq, 3));
    let st = h.state();
    assert_eq!(st.tasks["t1"].status, TaskStatus::Accepted);
    assert_eq!(st.tasks["t1-fu1"].status, TaskStatus::Created);
    assert_eq!(st.tasks["t1-fu1"].priority, Priority::Low);
    assert_eq!(st.tasks["t1-fu1"].follow_up_for.as_deref(), Some("t1"));
    let body = h.plan().unwrap();
    assert!(
        body.contains("Polish docs") && body.contains("Tidy helper"),
        "{body}"
    );
    let refused = cli_testkit::refused(&h.env, "studio finish --reason done --as user");
    assert!(refused.contains("t1-fu1"), "{refused}");
}

#[test]
fn review_without_follow_ups_keeps_one_line_and_spawns_nothing() {
    let h = H::new(false);
    let before = h.len();
    let out = h.review_with("good", None);
    assert_eq!(out.lines().count(), 1, "{out}");
    let after = h.tail(before);
    assert_eq!(after.len(), 1);
    assert!(
        matches!(&after[0].kind, EventKind::TaskReviewed { follow_ups, .. } if follow_ups.is_empty())
    );
}

#[test]
fn supervised_accept_waits_and_hides_items_from_the_audit() {
    let h = H::new(true);
    let file = h.file(
        "fu.json",
        &[item(
            "fu-secret",
            "SECRET_TITLE",
            "crates/secret.rs:9",
            "docs",
            "low",
        )],
    );
    let before = h.len();
    let out = h.review_with("DIRECTOR_CONCLUSION", Some(&file));
    assert_eq!(out.lines().count(), 1, "{out}");
    assert_eq!(
        h.tail(before).len(),
        1,
        "pending supervision spawns nothing"
    );
    assert!(!h.plan().is_some());
    h.pass();
    let audit = h
        .state()
        .tasks
        .values()
        .find(|t| t.task_kind == "audit")
        .unwrap()
        .clone();
    let brief = fs::read_to_string(h.dir.join(&audit.acceptance)).unwrap();
    for hidden in [
        "fu-secret",
        "SECRET_TITLE",
        "crates/secret.rs",
        "DIRECTOR_CONCLUSION",
    ] {
        assert!(
            !brief.contains(hidden),
            "audit brief leaks {hidden}: {brief}"
        );
    }
}

#[test]
fn changes_requested_rejects_follow_ups_and_spawns_nothing() {
    let h = H::new(false);
    let file = h.file("fu.json", &[low("fu-a", "Polish docs", "crates/a.rs")]);
    let before = h.len();
    let refused = cli_testkit::refused(
        &h.env,
        &format!(
            "review --task t1 --delivery 1 --verdict changes-requested --conclusion rework --follow-ups {file} --as director"
        ),
    );
    assert!(
        refused.contains("follow-ups are only valid on an accepted verdict"),
        "{refused}"
    );
    assert_eq!((h.len(), h.plan().is_some()), (before, false));
}

#[test]
fn audit_changes_requested_rejects_items_and_spawns_nothing() {
    let h = H::new(true);
    let director = h.file("d.json", &[low("fu-d", "Director polish", "crates/a.rs")]);
    h.review_with("good", Some(&director));
    h.pass();
    let report = cli_testkit::fixture(&h.scratch, "report.md", "# verdict\nLooks close.\n");
    let findings = cli_testkit::fixture(
        &h.scratch,
        "findings.json",
        "[{\"id\":\"f1\",\"summary\":\"unmet\",\"severity\":\"medium\",\"cause\":\"delivery_defect\",\"evidence\":{\"acceptance\":\"x\",\"code\":\"y\"}}]",
    );
    let audit = h.file("a.json", &[low("fu-x", "Audit polish", "crates/x.rs")]);
    let before = h.len();
    let refused = cli_testkit::refused(
        &h.env,
        &format!(
            "verdict --task t2 --verdict changes-requested --report {report} --findings {findings} --follow-ups {audit} --as actor-t2-c1"
        ),
    );
    assert!(
        refused.contains("follow-ups are only valid on a passing (pass) audit verdict"),
        "{refused}"
    );
    assert_eq!((h.len(), h.plan().is_some()), (before, false));
}

#[test]
fn collision_picks_the_first_unused_fu_number() {
    let h = H::new(false);
    append(
        &h.dir,
        "director",
        backlot_model::testkit::task_created("t1-fu1", "feature", 1),
    );
    append(
        &h.dir,
        "director",
        backlot_model::testkit::task_created("t1-fu2", "feature", 1),
    );
    let file = h.file("fu.json", &[low("fu-a", "Polish docs", "crates/a.rs")]);
    let before = h.len();
    h.review_with("good", Some(&file));
    let after = h.tail(before);
    assert!(matches!(&after[1].kind, EventKind::TaskCreated { task, .. } if task == "t1-fu3"));
}

#[test]
fn empty_unknown_and_non_low_items_are_refused_with_zero_events() {
    let h = H::new(false);
    let before = h.len();
    let empty = cli_testkit::fixture(&h.scratch, "empty.json", "[]");
    let msg = cli_testkit::usage(
        &h.env,
        &format!(
            "review --task t1 --delivery 1 --verdict accepted --conclusion good --follow-ups {empty} --as director"
        ),
    );
    assert_eq!(
        msg,
        "--follow-ups: array is empty; provide 1 to 3 low-severity items or omit --follow-ups"
    );
    assert_eq!(h.len(), before);
    for (name, body) in [
        (
            "unknown.json",
            vec![item("fu-u", "Unknown", "crates/a.rs", "mystery", "low")],
        ),
        (
            "medium.json",
            vec![item("fu-m", "Medium", "crates/a.rs", "docs", "medium")],
        ),
    ] {
        let file = h.file(name, &body);
        let refused = cli_testkit::refused(
            &h.env,
            &format!(
                "review --task t1 --delivery 1 --verdict accepted --conclusion good --follow-ups {file} --as director"
            ),
        );
        assert!(refused.contains("follow-up"), "{refused}");
        assert_eq!((h.len(), h.plan().is_some()), (before, false));
    }
}
