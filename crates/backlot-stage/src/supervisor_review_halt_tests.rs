//! A halted studio defers the supervision audit instead of failing the pass.
//! Neutral fixture names only: `acme-shop`, `alice`, `host-a`.

use backlot_model::state::TaskStatus;

use crate::cli_testkit::*;
use crate::store;
use crate::supervisor_review_tests::{SUPERVISED_CAST, setup_studio_with_repo};

#[test]
fn halt_defers_supervision_audit_spawn_until_resumed() {
    let (scratch, env) = scratch();
    setup_studio_with_repo(&scratch, &env, SUPERVISED_CAST);
    let sdir = store::studio_dir(&scratch.dir, "acme-shop");

    // Accept a delivery into pending supervision, but do not run the pass yet.
    let acc1 = fixture(&scratch, "acc1.md", "# T1 Acceptance\n- Implement foo().\n");
    ok(
        &env,
        &format!("task new --title BuildFoo --kind feature --acceptance-file {acc1} --as director"),
    );
    ok(&env, "cast --task t1 --actor actor-a --as director");
    let w1 = shared_area(&scratch, "t1");
    let c1 = commit_in(&w1, "feat1");
    let rep1 = fixture(&scratch, "rep1.md", "Implemented foo()\n");
    ok(
        &env,
        &format!("deliver --commits {c1}^..{c1} --report {rep1} --as actor-t1-c1 --task t1"),
    );
    ok(
        &env,
        "review --task t1 --delivery 1 --verdict accepted --conclusion good --as director",
    );
    let st = store::load_state(&sdir).unwrap();
    assert_eq!(st.tasks["t1"].status, TaskStatus::PendingSupervision);

    // A halt refuses `task.cast`. The audit spawn hit that refusal, and the
    // error aborted the studio's whole pass every tick: no deliveries, no
    // machine role requests, no attention upkeep until the halt lifted.
    ok(&env, "halt --reason containment --as producer");

    // The pass must defer the spawn, not error: `Ok(false)`, no audit task.
    let changed = crate::supervisor_review::pass(&sdir, 30_000).unwrap();
    assert!(!changed, "a halted studio must defer the audit spawn");
    let st = store::load_state(&sdir).unwrap();
    assert!(
        !st.tasks.contains_key("t2"),
        "no audit task may spawn while the studio is halted"
    );
    assert_eq!(st.tasks["t1"].status, TaskStatus::PendingSupervision);

    // Once the halt lifts, the same pass spawns the audit.
    ok(&env, "resume --note settled --as producer");
    let changed = crate::supervisor_review::pass(&sdir, 40_000).unwrap();
    assert!(changed, "a resumed studio must let the audit spawn");
    let st = store::load_state(&sdir).unwrap();
    assert!(st.tasks.contains_key("t2"), "expected audit task t2");
    assert_eq!(st.tasks["t2"].task_kind, "audit");
}
