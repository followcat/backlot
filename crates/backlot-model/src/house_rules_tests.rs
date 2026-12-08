use super::house_rules::*;
use crate::event::StudioKind;

fn rule(
    id: &str,
    roles: &[&str],
    kinds: Option<&[StudioKind]>,
    enabled: bool,
    rev: u64,
    text: &str,
) -> HouseRuleRecord {
    HouseRuleRecord {
        id: id.into(),
        roles: roles.iter().map(|r| (*r).to_string()).collect(),
        kinds: kinds.map(|ks| ks.to_vec()),
        enabled,
        revision: rev,
        approved_at_ms: 1000,
        text: text.into(),
        why: "person requested".into(),
        card_seq: None,
    }
}

#[test]
fn role_and_kind_validation_rejects_bad_inputs() {
    assert!(validate_roles(&[]).is_err());
    assert!(validate_roles(&["unknown".into()]).is_err());
    assert!(validate_roles(&["producer".into(), "producer".into()]).is_err());
    assert!(validate_roles(&["producer".into(), "hollywood".into()]).is_ok());

    assert!(validate_kinds(Some(&[])).is_err());
    assert!(validate_kinds(Some(&[StudioKind::Fix, StudioKind::Fix])).is_err());
    assert!(validate_kinds(Some(&[StudioKind::Fix, StudioKind::Review])).is_ok());
    assert!(validate_kinds(None).is_ok());
}

#[test]
fn unsafe_text_and_length_cap_refused() {
    assert!(check_text_safe("").is_err());
    assert!(check_text_safe("   \n\t ").is_err());
    assert!(check_text_safe("use https://alice:secret@host.invalid/repo").is_err());
    assert!(check_text_safe("token ghp_abcdefghijklmnopqrstuvwxyz1234").is_err());
    assert!(check_text_safe("<!-- inject -->").is_err());
    assert!(check_text_safe("# Heading line\nrule").is_err());
    assert!(check_text_safe(&"a".repeat(MAX_RULE_CHARS + 1)).is_err());
    assert!(check_text_safe(&"a".repeat(MAX_RULE_CHARS)).is_ok());
    assert!(check_text_safe("以后都要先跑测试").is_ok());
}

#[test]
fn store_caps_refuse_too_many_rules_or_oversized_role_prompt() {
    let mut rules = Vec::new();
    for i in 0..MAX_ENABLED_RULES {
        rules.push(rule(
            &format!("r{i}"),
            &["producer"],
            None,
            true,
            i as u64 + 1,
            "Short rule.",
        ));
    }
    assert!(check_store_caps(&rules, 20).is_ok());

    rules.push(rule("r20", &["producer"], None, true, 21, "One too many."));
    let err = check_store_caps(&rules, 21).unwrap_err();
    assert!(err.contains("20"), "unexpected cap message: {err}");

    // Fewer than 20 rules, but > 4096 bytes for one role's rendered section.
    let big_text = "x".repeat(550);
    let mut big_rules = Vec::new();
    for i in 0..10 {
        big_rules.push(rule(
            &format!("big-{i}"),
            &["director"],
            None,
            true,
            i as u64 + 1,
            &big_text,
        ));
    }
    let err = check_store_caps(&big_rules, 10).unwrap_err();
    assert!(
        err.contains("director"),
        "unexpected prompt cap message: {err}"
    );
}

#[test]
fn matching_prompt_section_and_effective_revision_stay_scoped() {
    let rules = vec![
        rule(
            "a-rule",
            &["director"],
            Some(&[StudioKind::Fix]),
            true,
            1,
            "Check fix diffs.",
        ),
        rule("b-rule", &["writer"], None, true, 2, "Cite acceptance."),
        rule(
            "c-disabled",
            &["director"],
            None,
            false,
            3,
            "Disabled rule.",
        ),
        rule("d-actor", &["actor"], None, true, 4, "No mocking."),
        rule(
            "e-hollywood",
            &["hollywood"],
            None,
            true,
            5,
            "Escalate early.",
        ),
    ];
    let meta = HouseRuleStoreMeta {
        revision: 5,
        changes: vec![
            HouseRuleChange {
                revision: 1,
                id: "a-rule".into(),
                kind: ChangeKind::Added,
                prev_scope: None,
                new_scope: Some(RuleScope {
                    roles: vec!["director".into()],
                    kinds: Some(vec![StudioKind::Fix]),
                }),
                prev_text: None,
                text: Some("Check fix diffs.".into()),
                card_seq: Some(10),
            },
            HouseRuleChange {
                revision: 2,
                id: "b-rule".into(),
                kind: ChangeKind::Added,
                prev_scope: None,
                new_scope: Some(RuleScope {
                    roles: vec!["writer".into()],
                    kinds: None,
                }),
                prev_text: None,
                text: Some("Cite acceptance.".into()),
                card_seq: Some(11),
            },
        ],
    };

    let fix_dir = matching_rules(&rules, "director", Some(StudioKind::Fix));
    assert_eq!(fix_dir.len(), 1);
    assert_eq!(fix_dir[0].id, "a-rule");

    // Disabled rule is excluded; wrong studio kind is excluded.
    assert!(matching_rules(&rules, "director", Some(StudioKind::Feature)).is_empty());
    assert!(matching_rules(&rules, "director", None).is_empty());

    // Actor ledger keys (`actor-t1-c1`) map to `"actor"` scope.
    assert_eq!(role_scope_for("actor-t1-c1"), "actor");
    assert_eq!(
        matching_rules(&rules, "actor-t1-c1", Some(StudioKind::Fix)).len(),
        1
    );

    // Hollywood gets rules without kinds.
    let hw = matching_rules(&rules, "hollywood", None);
    assert_eq!(hw.len(), 1);
    assert_eq!(hw[0].id, "e-hollywood");

    // Effective revision stays at 1 for director(Fix) even though store reached revision 5!
    assert_eq!(
        effective_revision(&meta, &rules, "director", Some(StudioKind::Fix)),
        1
    );
    assert_eq!(
        effective_revision(&meta, &rules, "writer", Some(StudioKind::Feature)),
        2
    );

    let sec = format_prompt_section(&fix_dir, 1);
    assert!(
        sec.starts_with("## House rules (revision 1)\n"),
        "got: {sec}"
    );
    assert!(sec.contains("a-rule"));
    assert!(sec.contains("Check fix diffs."));
    assert!(format_prompt_section(&[], 5).is_empty());
}

#[test]
fn live_role_diff_tracks_incremental_and_ignores_unrelated() {
    let rules = vec![
        rule("r1", &["director"], None, true, 2, "New director text."),
        rule("r2", &["writer"], None, true, 3, "Writer rule."),
    ];
    let meta = HouseRuleStoreMeta {
        revision: 4,
        changes: vec![
            HouseRuleChange {
                revision: 1,
                id: "r1".into(),
                kind: ChangeKind::Added,
                prev_scope: None,
                new_scope: Some(RuleScope {
                    roles: vec!["director".into()],
                    kinds: None,
                }),
                prev_text: None,
                text: Some("Old director text.".into()),
                card_seq: None,
            },
            HouseRuleChange {
                revision: 2,
                id: "r1".into(),
                kind: ChangeKind::Updated,
                prev_scope: Some(RuleScope {
                    roles: vec!["director".into()],
                    kinds: None,
                }),
                new_scope: Some(RuleScope {
                    roles: vec!["director".into()],
                    kinds: None,
                }),
                prev_text: Some("Old director text.".into()),
                text: Some("New director text.".into()),
                card_seq: None,
            },
            HouseRuleChange {
                revision: 3,
                id: "r2".into(),
                kind: ChangeKind::Added,
                prev_scope: None,
                new_scope: Some(RuleScope {
                    roles: vec!["writer".into()],
                    kinds: None,
                }),
                prev_text: None,
                text: Some("Writer rule.".into()),
                card_seq: None,
            },
            HouseRuleChange {
                revision: 4,
                id: "r3".into(),
                kind: ChangeKind::Retired,
                prev_scope: Some(RuleScope {
                    roles: vec!["director".into()],
                    kinds: None,
                }),
                new_scope: None,
                prev_text: Some("Gone.".into()),
                text: None,
                card_seq: None,
            },
        ],
    };

    // Director was notified at rev 1 -> sees r1 update + r3 retired, not r2.
    let diff = live_role_diff(&meta, &rules, "director", Some(StudioKind::Fix), 1).unwrap();
    assert_eq!(diff.revision, 4);
    assert_eq!(
        diff.changed,
        vec![("r1".into(), "New director text.".into())]
    );
    assert_eq!(diff.retired, vec!["r3".to_string()]);
    let notice = format_live_notice(&diff);
    assert!(notice.starts_with("House rules changed (revision 4):"));
    assert!(notice.contains("New director text."));
    assert!(notice.contains("r3"));

    // Producer was not touched by any change -> None!
    assert!(live_role_diff(&meta, &rules, "producer", Some(StudioKind::Fix), 0).is_none());
    // Director already at rev 4 -> None!
    assert!(live_role_diff(&meta, &rules, "director", Some(StudioKind::Fix), 4).is_none());
}

#[test]
fn only_stage_may_queue_house_rules_message() {
    use crate::event::EventKind;
    use crate::testkit::{base_state, new_ev};
    use crate::validate::validate;

    let state = base_state();
    let msg = EventKind::MessageQueued {
        to: "director".into(),
        file: Some("messages/house-rules-rev2-director.md".into()),
        purpose: Some("house_rules".into()),
        source_seq: None,
        about: None,
        for_role: None,
        prompt: None,
    };
    assert_eq!(validate(&state, &new_ev("stage", msg.clone())), Ok(()));
    assert!(validate(&state, &new_ev("director", msg)).is_err());

    // Refuse a house_rules message carrying source_seq.
    let with_source_seq = EventKind::MessageQueued {
        to: "director".into(),
        file: Some("messages/house-rules-rev2-director.md".into()),
        purpose: Some("house_rules".into()),
        source_seq: Some(2),
        about: None,
        for_role: None,
        prompt: None,
    };
    assert!(validate(&state, &new_ev("stage", with_source_seq)).is_err());

    let bad_target = EventKind::MessageQueued {
        to: "user".into(),
        file: Some("messages/house-rules-rev2-director.md".into()),
        purpose: Some("house_rules".into()),
        source_seq: None,
        about: None,
        for_role: None,
        prompt: None,
    };
    assert!(validate(&state, &new_ev("stage", bad_target)).is_err());
}
