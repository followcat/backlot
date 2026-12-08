//! Coach model tests: studio validation, mute reduction, Hollywood ledger
//! mirror validation, and `wanted_roles` pinning.

use crate::event::{EventKind, Verdict};
use crate::hollywood::{self, HRefusal, HollywoodKind, HollywoodState};
use crate::state::{StudioState, replay};
use crate::testkit::*;
use crate::validate::{Refusal, validate};
use crate::wanted::wanted_roles;

fn coach_queued(to: &str, about: Option<u64>) -> EventKind {
    EventKind::MessageQueued {
        to: to.into(),
        file: Some("messages/9-coach.md".into()),
        purpose: Some("coach".into()),
        source_seq: about,
        about: None,
        for_role: None,
        prompt: None,
    }
}

fn studio_coach(muted: bool) -> EventKind {
    EventKind::StudioCoach {
        muted,
        reason: None,
    }
}

#[test]
fn only_hollywood_may_queue_coach_messages() {
    let state = running_state();
    assert_eq!(
        validate(
            &state,
            &new_ev("hollywood", coach_queued("producer", Some(1)))
        ),
        Ok(())
    );
    for role in [
        "user",
        "producer",
        "director",
        "writer",
        "supervisor",
        "actor-t1-c1",
        "stage",
    ] {
        let err = validate(&state, &new_ev(role, coach_queued("producer", Some(1)))).unwrap_err();
        assert_eq!(
            err,
            Refusal::RoleBound {
                role: role.into(),
                who: "hollywood",
            },
            "{role}"
        );
    }
}

#[test]
fn coach_recipients_accept_fixed_non_supervisor_and_refuse_others() {
    let state = running_state();
    for ok in ["producer", "director", "writer"] {
        assert_eq!(
            validate(&state, &new_ev("hollywood", coach_queued(ok, Some(1)))),
            Ok(()),
            "recipient '{ok}' should be accepted"
        );
    }
    for bad in ["actor-t1-c1", "supervisor", "user", "hollywood", "nobody"] {
        let err = validate(&state, &new_ev("hollywood", coach_queued(bad, Some(1)))).unwrap_err();
        assert!(
            matches!(err, Refusal::InvalidCoach(_)),
            "recipient '{bad}' should refuse InvalidCoach, got {err:?}"
        );
    }
}

#[test]
fn closed_target_refused_with_line_pointing_to_producer() {
    let closed_dir = state_with(
        &base_events(),
        vec![
            ("stage", role_started("director")),
            (
                "stage",
                EventKind::RoleClosed {
                    role: "director".into(),
                    reason: Some("released".into()),
                },
            ),
        ],
    );
    let err = validate(
        &closed_dir,
        &new_ev("hollywood", coach_queued("director", Some(1))),
    )
    .unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("closed"), "{msg}");
    assert!(msg.contains("coach the producer"), "{msg}");

    let closed_writer = state_with(
        &base_events(),
        vec![
            ("stage", role_started("writer")),
            (
                "stage",
                EventKind::RoleClosed {
                    role: "writer".into(),
                    reason: Some("released".into()),
                },
            ),
        ],
    );
    let err_w = validate(
        &closed_writer,
        &new_ev("hollywood", coach_queued("writer", Some(1))),
    )
    .unwrap_err();
    assert!(err_w.to_string().contains("coach the producer"), "{err_w}");

    // Coaching producer itself still succeeds while producer is open.
    assert_eq!(
        validate(
            &closed_dir,
            &new_ev("hollywood", coach_queued("producer", Some(1)))
        ),
        Ok(())
    );
}

#[test]
fn coach_requires_existing_about_seq() {
    let state = running_state();
    let missing =
        validate(&state, &new_ev("hollywood", coach_queued("producer", None))).unwrap_err();
    assert!(matches!(missing, Refusal::InvalidCoach(_)), "{missing:?}");

    let unknown = validate(
        &state,
        &new_ev("hollywood", coach_queued("producer", Some(999))),
    )
    .unwrap_err();
    assert!(matches!(unknown, Refusal::InvalidCoach(_)), "{unknown:?}");
    assert!(unknown.to_string().contains("#999"), "{unknown}");
}

#[test]
fn coach_dedups_per_recipient_and_source_seq() {
    let state = state_with(
        &base_events(),
        vec![("hollywood", coach_queued("director", Some(3)))],
    );
    // Same (director, 3) refused.
    let dup = validate(
        &state,
        &new_ev("hollywood", coach_queued("director", Some(3))),
    )
    .unwrap_err();
    assert!(matches!(dup, Refusal::InvalidCoach(_)), "{dup:?}");
    assert!(dup.to_string().contains("already coached"), "{dup}");

    // Different recipient for same seq is allowed; same recipient for different seq is allowed.
    assert_eq!(
        validate(
            &state,
            &new_ev("hollywood", coach_queued("producer", Some(3)))
        ),
        Ok(())
    );
    assert_eq!(
        validate(
            &state,
            &new_ev("hollywood", coach_queued("director", Some(2)))
        ),
        Ok(())
    );

    // Dropped coach message still counts for dedup.
    let dropped_state = state_with(
        &base_events(),
        vec![
            ("hollywood", coach_queued("director", Some(3))),
            (
                "stage",
                EventKind::MessageDropped {
                    target: 4,
                    reason: "stale".into(),
                },
            ),
        ],
    );
    assert!(matches!(
        validate(
            &dropped_state,
            &new_ev("hollywood", coach_queued("director", Some(3)))
        ),
        Err(Refusal::InvalidCoach(_))
    ));
}

#[test]
fn muted_and_finished_studios_refuse_coaching() {
    let unmuted = base_state();
    assert!(!unmuted.coach_muted);

    let muted = state_with(&base_events(), vec![("user", studio_coach(true))]);
    assert!(muted.coach_muted);
    assert_eq!(
        validate(
            &muted,
            &new_ev("hollywood", coach_queued("producer", Some(1)))
        ),
        Err(Refusal::CoachMuted)
    );

    // Unmuting restores coaching.
    let unmuted_again = state_with(
        &base_events(),
        vec![("user", studio_coach(true)), ("user", studio_coach(false))],
    );
    assert!(!unmuted_again.coach_muted);
    assert_eq!(
        validate(
            &unmuted_again,
            &new_ev("hollywood", coach_queued("producer", Some(1)))
        ),
        Ok(())
    );

    // Finished studio refuses coaching even when unmuted.
    let finished = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)),
            ("director", reviewed("t1", 1, Verdict::Accepted, vec![])),
            (
                "user",
                EventKind::StudioFinished {
                    reason: "done".into(),
                },
            ),
        ],
    );
    assert_eq!(
        validate(
            &finished,
            &new_ev("hollywood", coach_queued("producer", Some(1)))
        ),
        Err(Refusal::AlreadyFinished)
    );
}

#[test]
fn only_the_person_can_write_studio_coach() {
    let state = base_state();
    assert_eq!(
        validate(&state, &new_ev("user", studio_coach(true))),
        Ok(())
    );
    assert_eq!(
        validate(&StudioState::default(), &new_ev("user", studio_coach(true))),
        Err(Refusal::NoStudio)
    );
    for role in ["hollywood", "producer", "director", "writer", "stage"] {
        let err = validate(&state, &new_ev(role, studio_coach(true))).unwrap_err();
        assert!(
            matches!(err, Refusal::RoleBound { ref role, .. } if !role.is_empty()),
            "{role}: {err:?}"
        );
        if role != "hollywood" {
            assert_eq!(
                err,
                Refusal::RoleBound {
                    role: role.into(),
                    who: "the user",
                },
                "{role}"
            );
        }
    }

    // Roundtrip wire shape & replay.
    let ev_mute = ev(4, "user", studio_coach(true));
    let json = serde_json::to_value(&ev_mute).unwrap();
    assert_eq!(json["kind"], "studio.coach");
    assert_eq!(json["muted"], true);
    let back: crate::Event = serde_json::from_value(json).unwrap();
    assert_eq!(back, ev_mute);
    let replayed = replay(&[ev(1, "user", studio_kind()), ev_mute]);
    assert!(replayed.coach_muted);
}

#[test]
fn hollywood_ledger_validates_coach_mirror() {
    let state = HollywoodState::default();
    let coach_msg =
        |role: &str, to: &str, studio: Option<&str>, seq: Option<u64>, sig: Option<&str>| {
            hollywood::validate(
                &state,
                &nhw(
                    role,
                    HollywoodKind::MessageSent {
                        to: to.into(),
                        studio: studio.map(str::to_string),
                        text: None,
                        file: Some("messages/1-coach.md".into()),
                        source_seq: seq,
                        about: None,
                        purpose: Some("coach".into()),
                        signal: sig.map(str::to_string),
                    },
                ),
            )
        };

    for to in ["producer", "director", "writer"] {
        assert!(
            coach_msg(
                "hollywood",
                to,
                Some("acme-shop"),
                Some(5),
                Some("rework_spiral")
            )
            .is_ok()
        );
    }
    for sig in [
        "unverified_delivery",
        "rework_spiral",
        "open_producer_ask",
        "other",
    ] {
        assert!(
            coach_msg(
                "hollywood",
                "director",
                Some("acme-shop"),
                Some(5),
                Some(sig)
            )
            .is_ok()
        );
    }

    // Stage coach notice with valid signal validates; bad caller, target, missing fields, or invalid signal are refused.
    assert!(matches!(
        hollywood::validate(
            &state,
            &nhw(
                "stage",
                HollywoodKind::MessageSent {
                    to: "hollywood".into(),
                    studio: Some("acme".into()),
                    text: None,
                    file: Some("messages/1-coach.md".into()),
                    source_seq: Some(5),
                    about: None,
                    purpose: None,
                    signal: Some("unverified_delivery".into()),
                },
            ),
        ),
        Ok(())
    ));
    assert!(matches!(
        coach_msg(
            "user",
            "producer",
            Some("acme-shop"),
            Some(5),
            Some("other")
        ),
        Err(HRefusal::BadMessage(_))
    ));
    assert!(matches!(
        coach_msg(
            "hollywood",
            "actor-t1-c1",
            Some("acme-shop"),
            Some(5),
            Some("other")
        ),
        Err(HRefusal::BadMessage(_))
    ));
    assert!(matches!(
        coach_msg(
            "hollywood",
            "supervisor",
            Some("acme-shop"),
            Some(5),
            Some("other")
        ),
        Err(HRefusal::BadMessage(_))
    ));
    assert!(matches!(
        coach_msg("hollywood", "producer", None, Some(5), Some("other")),
        Err(HRefusal::BadMessage(_))
    ));
    assert!(matches!(
        coach_msg(
            "hollywood",
            "producer",
            Some("acme-shop"),
            None,
            Some("other")
        ),
        Err(HRefusal::BadMessage(_))
    ));
    assert!(matches!(
        coach_msg(
            "hollywood",
            "producer",
            Some("acme-shop"),
            Some(5),
            Some("bogus")
        ),
        Err(HRefusal::BadMessage(_))
    ));

    // Plain MessageSent to director without purpose="coach" remains refused.
    assert!(matches!(
        hollywood::validate(
            &state,
            &nhw(
                "hollywood",
                HollywoodKind::MessageSent {
                    to: "director".into(),
                    studio: Some("acme-shop".into()),
                    text: None,
                    file: Some("messages/1.md".into()),
                    source_seq: None,
                    about: None,
                    purpose: None,
                    signal: None,
                },
            ),
        ),
        Err(HRefusal::BadMessage(_))
    ));
}

#[test]
fn wanted_never_wakes_closed_seat_for_coach_message() {
    // Closed writer with a queued coach message stays unwanted (unlike plain tell).
    let closed_writer_with_coach = state_with(
        &base_events(),
        vec![
            ("stage", role_started("writer")),
            (
                "stage",
                EventKind::RoleClosed {
                    role: "writer".into(),
                    reason: Some("released".into()),
                },
            ),
            ("hollywood", coach_queued("writer", Some(1))),
        ],
    );
    let roles: Vec<String> = wanted_roles(&closed_writer_with_coach)
        .into_iter()
        .map(|w| w.role)
        .collect();
    assert!(!roles.contains(&"writer".to_string()), "{roles:?}");

    // Finished studio with a coach message in the log wakes nobody.
    let finished_with_coach = state_with(
        &base_events(),
        vec![
            ("director", cast("t1", "actor-a", "a")),
            ("actor-t1-c1", delivered("t1", 1, "a", 1)),
            ("director", reviewed("t1", 1, Verdict::Accepted, vec![])),
            ("hollywood", coach_queued("director", Some(5))),
            (
                "user",
                EventKind::StudioFinished {
                    reason: "done".into(),
                },
            ),
        ],
    );
    assert!(wanted_roles(&finished_with_coach).is_empty());
}
