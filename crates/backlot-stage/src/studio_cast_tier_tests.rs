//! Candidate tiers in cast files: `studio new` parses them, `studio
//! cast show` writes them back, and untiered files gain no new bytes.

use crate::cli_testkit::*;
use crate::commands::read_cast;
use crate::studio_cast_tests::REAL_CAST;
use backlot_model::event::Tier;

fn tiered_cast() -> String {
    REAL_CAST.replace(
        "name = \"actor-a\"\nrunner = \"fake\"",
        "name = \"actor-a\"\ntier = \"lead\"\nrunner = \"fake\"",
    )
}

#[test]
fn studio_new_and_cast_show_round_trip_candidate_tiers() {
    let (scratch, env) = scratch();
    let cast = fixture(&scratch, "cast-tiered.toml", &tiered_cast());
    ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );

    let shown = ok(&env, "studio cast show");
    assert_eq!(shown.matches("tier = \"lead\"").count(), 1, "{shown}");
    assert!(!shown.contains("tier = \"support\""), "{shown}");
    let shown_path = fixture(&scratch, "shown-tiered.toml", &shown);
    let parsed = read_cast(std::path::Path::new(&shown_path)).expect("shown cast parses");
    assert_eq!(parsed.candidates[0].tier, Some(Tier::Lead));
    assert_eq!(parsed.candidates[1].tier, None);
}

#[test]
fn untiered_cast_output_gains_no_tier_lines() {
    let (scratch, env) = scratch();
    let cast = fixture(&scratch, "cast.toml", REAL_CAST);
    ok(
        &env,
        &format!("studio new --title Shop --repo /home/user/acme-shop --cast {cast}"),
    );
    let shown = ok(&env, "studio cast show");
    assert!(!shown.contains("tier ="), "{shown}");
    let shown_path = fixture(&scratch, "shown.toml", &shown);
    let parsed = read_cast(std::path::Path::new(&shown_path)).expect("shown cast parses");
    assert!(parsed.candidates.iter().all(|c| c.tier.is_none()));
}

#[test]
fn an_unknown_tier_is_rejected_by_the_shared_cast_file_parser() {
    let (scratch, _env) = scratch();
    let bad = fixture(
        &scratch,
        "cast-bad-tier.toml",
        &REAL_CAST.replace(
            "name = \"actor-a\"\nrunner = \"fake\"",
            "name = \"actor-a\"\ntier = \"cheap\"\nrunner = \"fake\"",
        ),
    );
    let err = format!("{:?}", read_cast(std::path::Path::new(&bad)).unwrap_err());
    assert!(err.contains("cheap"), "{err}");
    assert!(err.contains("lead") && err.contains("support"), "{err}");
}
