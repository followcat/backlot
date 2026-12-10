//! S7-4b prompt/skill assertions: compact `status`, file-backed
//! `check-run`, the delivery report template, and no unshipped Slice 5
//! `--follow-ups` text. Command parsing itself stays in `prompts_tests`.

use crate::prompts::template;
use crate::reconcile::RoleKind as Kind;

#[test]
fn prompts_and_skill_teach_the_compact_outputs() {
    for kind in [
        Kind::Producer,
        Kind::Director,
        Kind::Writer,
        Kind::Actor,
        Kind::Supervisor,
    ] {
        let text = template(kind);
        assert!(
            text.contains("## Studio delta"),
            "{:?} prompt omits the delta block",
            kind
        );
        assert!(
            text.contains("backlot status --full"),
            "{:?} prompt omits --full",
            kind
        );
        assert!(
            !text.contains("--follow-ups"),
            "{:?} prompt mentions an unshipped flag",
            kind
        );
    }
    let skill = crate::skill::SKILL;
    assert!(
        skill.contains("## Studio delta"),
        "skill omits the delta block"
    );
    assert!(
        skill.contains("backlot status --full"),
        "skill omits --full"
    );
    assert!(
        !skill.contains("--follow-ups"),
        "skill mentions an unshipped flag"
    );
}

#[test]
fn actor_director_and_skill_teach_check_run_and_the_report_cap() {
    for (name, text) in [
        ("actor.md", template(Kind::Actor)),
        ("director.md", template(Kind::Director)),
        ("SKILL.md", crate::skill::SKILL),
    ] {
        assert!(text.contains("--verbose"), "{name} omits --verbose");
        assert!(
            text.contains("`PASS`") || text.contains("`FAIL`"),
            "{name} omits the file-backed summary"
        );
    }
    for (name, text) in [
        ("actor.md", template(Kind::Actor)),
        ("SKILL.md", crate::skill::SKILL),
    ] {
        assert!(
            text.contains("1. Changes & commit range")
                && text.contains("2. Checks & targeted tests run")
                && text.contains("3. Risks / edge cases"),
            "{name} omits the delivery report template"
        );
        assert!(
            text.contains("`25` lines / `1,500` bytes"),
            "{name} omits the audit brief report cap"
        );
    }
}
