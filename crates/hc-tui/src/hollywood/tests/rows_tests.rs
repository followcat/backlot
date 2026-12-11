//! The bar's model: the frames and the band rows — all pure reads
//! of the document.
use super::*;
use crate::hollywood::rows::{Frame, Live, Row, Target, band_rows, frames, hollywood_live, on_set};
use crate::hollywood::sheet::{Conn, Status, Wait};
use crate::studio::glyphs::Person;
use backlot_model::summary::Summary;

/// Every machine online, every stage running.
fn all_live(_: Option<&str>) -> (Conn, bool) {
    (Conn::Online, true)
}

/// Every machine online, every stage down.
fn stage_down(_: Option<&str>) -> (Conn, bool) {
    (Conn::Online, false)
}

#[test]
fn the_frames_are_the_studios_then_the_new_studio_entry() {
    let summary = summary();
    let list = machines(Some(&summary));
    let all = frames(&list);
    assert_eq!(all.len(), 5);
    assert_eq!(
        all.iter().map(|f| f.target()).collect::<Vec<_>>(),
        vec![
            Target::HollywoodFrame,
            Target::Studio("acme-shop".into()),
            Target::Studio("beta-tools".into()),
            Target::Studio("gamma-site".into()),
            Target::NewStudio,
        ]
    );
    // The last frame is always the entry.
    assert!(matches!(all.last(), Some(Frame::New)));
}

#[test]
fn a_missing_document_still_offers_the_entry() {
    let all = frames(&[]);
    assert_eq!(all.len(), 2);
    assert!(matches!(all[0], Frame::Hollywood));
    assert!(matches!(all[1], Frame::New));
}

#[test]
fn the_band_is_the_waits_the_headline_and_the_input() {
    let summary = summary();
    let list = machines(Some(&summary));
    let (waits, rows) = band_rows(&list, &all_live, true);
    // The fixture carries two open cards and no prompts — waits render
    // before HOLLYWOOD (`Headline`, `Talk`, `Live`, `Input`).
    assert_eq!(waits.len(), 2);
    let targets: Vec<Target> = rows.iter().map(|r| r.target(&waits)).collect();
    assert_eq!(
        targets,
        vec![
            Target::Card("c3".into()),
            Target::Card("c4".into()),
            Target::Headline,
            Target::Input,
        ]
    );
}

#[test]
fn a_dead_stage_leads_the_waits_when_it_has_live_studios() {
    let summary = summary();
    let list = machines(Some(&summary));
    let down: &Status<'_> = &stage_down;
    let (waits, _) = band_rows(&list, down, true);
    assert_eq!(waits[0].target(), Target::Stage(None, false));
}

#[test]
fn without_an_agent_the_band_is_the_setup_line() {
    let summary = summary();
    let list = machines(Some(&summary));
    let (waits, rows) = band_rows(&list, &all_live, false);
    // Cards stay listed without an agent — they are still the
    // user's; only the input line becomes the setup line.
    assert_eq!(rows.len(), 3);
    assert!(matches!(rows.last(), Some(Row::Setup)));
    assert!(!waits.is_empty());
    assert_eq!(frames(&list).len(), 5);
}

#[test]
fn a_calm_band_still_ends_in_the_input_line() {
    let mut value = summary_json();
    value["hollywood"]["cards"] = serde_json::json!([]);
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (waits, rows) = band_rows(&list, &all_live, true);
    assert!(waits.is_empty());
    assert_eq!(rows.len(), 2); // headline, input (WAITING omitted when calm)
    assert!(matches!(rows[0], Row::Headline(_)));
    assert!(matches!(rows[1], Row::Input));
}

/// A blocked Hollywood is on the needs-you list — the bar is never
/// calm while it waits on a person.
#[test]
fn a_blocked_hollywood_is_not_calm() {
    let mut value = summary_json();
    value["hollywood"]["cards"] = serde_json::json!([]);
    value["hollywood"]["work"] = serde_json::json!("blocked");
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (waits, rows) = band_rows(&list, &all_live, true);
    let hollywood = waits
        .iter()
        .find(|w| matches!(w, Wait::Hollywood(_)))
        .expect("Hollywood is listed");
    assert_eq!(
        crate::hollywood::items::wait_head(hollywood, "Local", false).0,
        "HOLLYWOOD blocked"
    );
    assert!(rows.iter().any(|r| matches!(r, Row::Wait(_))));
}

/// A Hollywood permission prompt is the asks row: the same `y` allow
/// once / `d` deny / `p` peek / Enter the #109 live row takes, on the
/// same target.
#[test]
fn a_hollywood_prompt_is_an_asks_row() {
    let mut value = summary_json();
    value["hollywood"]["cards"] = serde_json::json!([]);
    value["hollywood"]["work"] = serde_json::json!("blocked");
    value["hollywood"]["attention_user"] = serde_json::json!(true);
    value["hollywood"]["attention"] = serde_json::json!("permission prompt");
    value["hollywood"]["attention_detail"] = serde_json::json!("may I run cargo?");
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (waits, _) = band_rows(&list, &all_live, true);
    let hollywood = waits
        .iter()
        .find(|w| matches!(w, Wait::Hollywood(_)))
        .expect("Hollywood is listed");
    assert_eq!(
        crate::hollywood::items::wait_head(hollywood, "Local", false),
        ("HOLLYWOOD asks: may I run cargo?".into(), "⚠")
    );
    assert_eq!(hollywood.target(), Target::Hollywood);
    let keys: Vec<&str> = crate::hollywood::items::chips_of(hollywood)
        .iter()
        .map(|c| c.key)
        .collect();
    assert_eq!(keys, ["y", "d", "p", "↵"]);
}

/// A prompt on a runner that cannot answer offers only peek and
/// Enter — no `allow y`, no `deny d` — and its detail says where to
/// answer.
#[test]
fn a_prompt_the_runner_cannot_answer_names_no_y_or_d() {
    let mut value = summary_json();
    value["hollywood"]["cards"] = serde_json::json!([]);
    let mut summary: Summary = serde_json::from_value(value).unwrap();
    let role = summary.studios[0]
        .roles
        .iter_mut()
        .find(|r| r.role == "actor-alice")
        .expect("alice");
    role.attention_user = true;
    role.attention_seq = Some(7);
    role.attention_detail = Some("may I run the tests?".into());
    role.can_answer_prompt = false;
    let list = machines(Some(&summary));
    let (waits, _) = band_rows(&list, &all_live, true);
    let prompt = waits
        .iter()
        .find(|w| matches!(w, Wait::Prompt(_)))
        .expect("the prompt row");
    assert!(!prompt.can_answer());
    let keys: Vec<&str> = crate::hollywood::items::chips_of(prompt)
        .iter()
        .map(|c| c.key)
        .collect();
    assert_eq!(keys, ["p", "↵"]);
    assert_eq!(
        crate::hollywood::items::detail_text(prompt).as_deref(),
        Some("may I run the tests? · answer in its terminal (Enter)")
    );
}

/// A stage-bookkeeping attention alone leaves the bar calm: the
/// person can do nothing about it.
#[test]
fn an_info_attention_alone_stays_calm() {
    let mut value = summary_json();
    value["hollywood"]["cards"] = serde_json::json!([]);
    value["studios"][0]["roles"][1]["attention"] = serde_json::json!("session id not found");
    value["studios"][0]["roles"][1]["attention_class"] = serde_json::json!("info");
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (waits, rows) = band_rows(&list, &all_live, true);
    assert!(
        waits.is_empty(),
        "{:?}",
        waits.iter().map(|w| w.target()).collect::<Vec<_>>()
    );
    assert!(matches!(rows.as_slice(), [Row::Headline(_), Row::Input]));
}

/// A studio with no requirement is listed with its next step.
#[test]
fn a_studio_with_no_requirement_is_listed_with_its_next_step() {
    let mut value = summary_json();
    value["hollywood"]["cards"] = serde_json::json!([]);
    value["studios"][0]["requirement_version"] = serde_json::json!(0);
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (waits, _) = band_rows(&list, &all_live, true);
    let found = waits
        .iter()
        .find(|w| matches!(w, Wait::NoRequirement(_)))
        .expect("the new studio lists");
    assert_eq!(
        found.target(),
        Target::Tell(crate::studio::StudioKey::local("acme-shop"))
    );
    assert_eq!(
        crate::hollywood::items::detail_text(found).as_deref(),
        Some("next: tell the producer what to build")
    );
    let Wait::NoRequirement(item) = found else {
        unreachable!()
    };
    assert_eq!(item.studio.id, "acme-shop");
}

#[test]
fn the_role_on_set_is_the_first_working_one_else_the_producer() {
    let summary = summary();
    let acme = &summary.studios[0];
    let who = on_set(acme).expect("a role on set");
    assert_eq!(who.name, "producer");
    // A studio with only idle roles still names the producer.
    let beta = &summary.studios[1];
    assert_eq!(on_set(beta).map(|r| r.name.as_str()), Some("producer"));
    // No roles at all: nothing on set.
    assert!(on_set(&summary.studios[2]).is_none());
}

#[test]
fn cast_marks_follow_the_role_state() {
    let summary = summary();
    let marks: Vec<Person> = summary.studios[0].roles.iter().map(Person::of).collect();
    assert_eq!(
        marks,
        vec![
            Person::Working, // producer, working
            Person::Stuck,   // alice, a stalled screen
            Person::Lost,    // bob, lost
            Person::Ready,   // carol, live and nothing assigned
        ]
    );
}

/// R3-M1: the headline row never doubles the newest Hollywood
/// exchange reply — the same seq or the same text means the band
/// shows the report once.
#[test]
fn the_headline_never_repeats_the_newest_reply() {
    // Baseline: the fixture has a headline and no exchange — the
    // headline row lists after any waits.
    let summary = summary();
    let list = machines(Some(&summary));
    let (_, rows) = band_rows(&list, &all_live, true);
    assert!(
        rows.iter()
            .any(|r| matches!(r, Row::Headline("acme-shop needs a look")))
    );

    // The newest reply already carries the headline's text — no
    // second copy above the waits.
    let mut value = summary_json();
    value["hollywood"]["exchange"] = serde_json::json!([
        { "who": "user", "seq": 8, "text": "how is the shop?" },
        { "who": "hollywood", "seq": 9, "text": "acme-shop needs a look" },
    ]);
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (_, rows) = band_rows(&list, &all_live, true);
    assert!(
        rows.iter().all(|r| !matches!(r, Row::Headline(_))),
        "the headline must dedup"
    );
    assert_eq!(rows.iter().filter(|r| matches!(r, Row::Talk(_))).count(), 2);

    // The seq tie counts even when the texts differ — `headline_seq`
    // names the reply it repeats.
    let mut value = summary_json();
    value["hollywood"]["headline_seq"] = serde_json::json!(9);
    value["hollywood"]["exchange"] = serde_json::json!([
        { "who": "hollywood", "seq": 9, "text": "a longer report follows" },
    ]);
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (_, rows) = band_rows(&list, &all_live, true);
    assert!(
        rows.iter().all(|r| !matches!(r, Row::Headline(_))),
        "the headline must dedup"
    );

    // A headline that is not the newest reply still lists — older
    // replies are not it.
    let mut value = summary_json();
    value["hollywood"]["headline_seq"] = serde_json::json!(7);
    value["hollywood"]["exchange"] = serde_json::json!([
        { "who": "hollywood", "seq": 9, "text": "something else entirely" },
    ]);
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (_, rows) = band_rows(&list, &all_live, true);
    assert!(
        rows.iter()
            .any(|r| matches!(r, Row::Headline("acme-shop needs a look")))
    );
}

/// A document with one unanswered `user ›` line, its Hollywood state
/// set to `patch`.
fn with_live(patch: serde_json::Value) -> Summary {
    let mut value = summary_json();
    value["hollywood"]["exchange"] =
        serde_json::json!([{ "seq": 8, "who": "user", "text": "recast the producer" }]);
    for (key, setting) in patch.as_object().unwrap() {
        value["hollywood"][key] = setting.clone();
    }
    serde_json::from_value(value).unwrap()
}

/// The live row sits under the newest user line — pending first, then
/// working (with the terminal's `doing`), then a user-owned prompt —
/// and no row at all once a reply follows.
#[test]
fn the_live_row_follows_the_newest_user_line_until_a_reply() {
    // Pending: the line is still behind the send gate.
    let summary = with_live(serde_json::json!({ "pending": true }));
    let list = machines(Some(&summary));
    let (waits, rows) = band_rows(&list, &all_live, true);
    let live = rows
        .iter()
        .position(|r| matches!(r, Row::Live(_)))
        .expect("the live row");
    assert!(matches!(rows[live], Row::Live(Live::Pending)));
    assert!(
        matches!(rows[live - 1], Row::Talk(line) if line.who == "user"),
        "the live row follows the newest user line"
    );
    assert_eq!(rows[live].target(&waits), Target::HollywoodLive);

    // Working: the terminal's doing, else the bare word.
    let summary = with_live(serde_json::json!({
        "work": "working",
        "doing": "reading the ledgers",
    }));
    let list = machines(Some(&summary));
    let (_, rows) = band_rows(&list, &all_live, true);
    assert!(
        rows.iter()
            .any(|r| matches!(r, Row::Live(Live::Working(Some("reading the ledgers")))))
    );
    let summary = with_live(serde_json::json!({ "work": "working" }));
    let list = machines(Some(&summary));
    let (_, rows) = band_rows(&list, &all_live, true);
    assert!(
        rows.iter()
            .any(|r| matches!(r, Row::Live(Live::Working(None))))
    );

    // A user-owned prompt wins over both.
    let summary = with_live(serde_json::json!({
        "pending": true,
        "work": "blocked",
        "attention_user": true,
        "attention_detail": "backlot --help",
    }));
    let list = machines(Some(&summary));
    let (_, rows) = band_rows(&list, &all_live, true);
    assert!(
        rows.iter()
            .any(|r| matches!(r, Row::Live(Live::Prompt("backlot --help"))))
    );

    // A reply after the user line ends the row.
    let mut value = summary_json();
    value["hollywood"]["exchange"] = serde_json::json!([
        { "seq": 8, "who": "user", "text": "recast the producer" },
        { "seq": 9, "who": "hollywood", "text": "done" },
    ]);
    value["hollywood"]["work"] = "working".into();
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (_, rows) = band_rows(&list, &all_live, true);
    assert!(!rows.iter().any(|r| matches!(r, Row::Live(_))));
    assert!(hollywood_live(&list).is_none());
}

/// A card Hollywood proposed after the person's line reads as a talk
/// line under it — the same `who: hollywood` side a report takes —
/// and ends the live row, so the person sees the answer where they
/// spoke.
#[test]
fn a_card_after_the_user_line_is_a_talk_line_and_ends_the_live_row() {
    let mut value = summary_json();
    value["hollywood"]["exchange"] = serde_json::json!([
        { "seq": 8, "who": "user", "text": "recast the producer" },
        { "seq": 9, "who": "hollywood", "kind": "card",
          "text": "proposed card c3 · acme-shop · pause t1" },
    ]);
    value["hollywood"]["work"] = "working".into();
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (waits, rows) = band_rows(&list, &all_live, true);
    let talk: Vec<(&str, Option<&str>)> = rows
        .iter()
        .filter_map(|r| match r {
            Row::Talk(line) => Some((line.who.as_str(), line.kind.as_deref())),
            _ => None,
        })
        .collect();
    assert_eq!(
        talk,
        [("user", None), ("hollywood", Some("card"))],
        "the card is Hollywood's line"
    );
    assert!(
        !rows.iter().any(|r| matches!(r, Row::Live(_))),
        "a card ends the live row like a report"
    );
    assert!(hollywood_live(&list).is_none());
    // Enter on the card line opens its entry, keyed by the ledger seq.
    let card = rows
        .iter()
        .find_map(|r| match r {
            Row::Talk(line) if line.kind.as_deref() == Some("card") => Some(*line),
            _ => None,
        })
        .expect("the card line");
    assert_eq!(
        Row::Talk(card).target(&waits),
        Target::Talk(9),
        "the card line keeps the ledger's identity"
    );
}

/// An idle Hollywood with an unanswered `user ›` line shows the live
/// row's idle word — a reply that never came, not silence.
#[test]
fn an_idle_hollywood_says_it_has_not_answered() {
    let summary = with_live(serde_json::json!({ "work": "waiting" }));
    let list = machines(Some(&summary));
    let (_, rows) = band_rows(&list, &all_live, true);
    assert!(
        rows.iter().any(|r| matches!(r, Row::Live(Live::Idle))),
        "the idle live row: {:?}",
        rows.iter()
            .filter_map(|r| match r {
                Row::Live(live) => Some(*live),
                _ => None,
            })
            .collect::<Vec<_>>()
    );
    assert_eq!(
        crate::hollywood::items::live_head(&Live::Idle),
        (
            "hollywood is idle and has not answered · open ↵".into(),
            "○"
        )
    );
}

/// Talk keeps up to 8 newest entries; older lines fold into `Row::Fold`.
/// Enter on the fold opens the newest folded entry.
#[test]
fn older_turns_fold_into_one_row() {
    let mut value = summary_json();
    value["hollywood"]["exchange"] = serde_json::json!(
        (1..=10)
            .map(|i| serde_json::json!({
                "seq": i,
                "who": if i % 2 == 1 { "user" } else { "hollywood" },
                "text": format!("msg {i}")
            }))
            .collect::<Vec<_>>()
    );
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (waits, rows) = band_rows(&list, &all_live, true);
    // Newest 8 (#3..=#10) stay; #1..=#2 fold.
    let fold = rows
        .iter()
        .position(|r| matches!(r, Row::Fold { .. }))
        .expect("a fold row");
    assert!(
        matches!(
            rows[fold],
            Row::Fold {
                count: 2,
                newest: 2
            }
        ),
        "{:?}",
        rows.iter().map(|r| r.target(&waits)).collect::<Vec<_>>()
    );
    let talk: Vec<u64> = rows
        .iter()
        .filter_map(|r| match r {
            Row::Talk(line) => Some(line.seq),
            _ => None,
        })
        .collect();
    assert_eq!(talk, [3, 4, 5, 6, 7, 8, 9, 10]);
    assert_eq!(rows[fold].target(&waits), Target::Talk(2));
}

/// Without user lines, the newest 8 Hollywood lines show and older ones fold.
#[test]
fn without_a_user_line_the_newest_eight_lines_show() {
    let mut value = summary_json();
    value["hollywood"]["exchange"] = serde_json::json!(
        (1..=9)
            .map(|i| serde_json::json!({
                "seq": i,
                "who": "hollywood",
                "text": format!("line {i}")
            }))
            .collect::<Vec<_>>()
    );
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (waits, rows) = band_rows(&list, &all_live, true);
    let fold = rows
        .iter()
        .position(|r| matches!(r, Row::Fold { .. }))
        .expect("a fold row");
    assert!(matches!(
        rows[fold],
        Row::Fold {
            count: 1,
            newest: 1
        }
    ));
    let talk: Vec<u64> = rows
        .iter()
        .filter_map(|r| match r {
            Row::Talk(line) => Some(line.seq),
            _ => None,
        })
        .collect();
    assert_eq!(talk, [2, 3, 4, 5, 6, 7, 8, 9]);
    assert_eq!(rows[fold].target(&waits), Target::Talk(1));
}

#[test]
fn hollywood_asking_tracks_the_user_owned_prompt() {
    let list = machines(Some(&with_live(serde_json::json!({
        "work": "working",
        "doing": "reading the ledgers",
    }))));
    assert!(!crate::hollywood::hollywood_asking(&list));
    let list = machines(Some(&with_live(serde_json::json!({
        "work": "blocked",
        "attention_user": true,
        "attention_detail": "backlot --help",
    }))));
    assert!(crate::hollywood::hollywood_asking(&list));
}

/// Every actionable item on a studio gets its own waiting row —
/// asks and cards are never folded into `+N`.
#[test]
fn each_actionable_item_on_a_studio_gets_its_own_row() {
    let mut value = summary_json();
    value["studios"][0]["roles"][0]["asks"] =
        serde_json::json!("What should we build? Start small.");
    value["studios"][0]["exchange"] = serde_json::json!([
        { "seq": 10, "who": "producer", "to": "user", "kind": "tell", "ask": true,
          "ts_ms": 1, "text": "What should we build? Start small." }
    ]);
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (waits, rows) = band_rows(&list, &all_live, true);
    assert_eq!(waits.len(), 3, "ask plus both cards are listed");
    let wait_rows: Vec<_> = rows
        .iter()
        .filter_map(|r| match r {
            Row::Wait(i) => Some(waits[*i].target()),
            _ => None,
        })
        .collect();
    assert_eq!(
        wait_rows,
        vec![
            Target::Role(
                crate::studio::StudioKey::local("acme-shop"),
                "producer".into()
            ),
            Target::Card("c3".into()),
            Target::Card("c4".into())
        ]
    );
}

/// READY never absorbs a studio's asks, prompts, decisions, or cards:
/// actionable items come before READY in urgency order.
#[test]
fn ready_never_absorbs_actionable_items_and_sorts_after_them() {
    let mut value = summary_json();
    value["studios"][0]["ready_to_finish"] = serde_json::json!(true);
    value["studios"][0]["roles"][0]["asks"] = serde_json::json!("Ship it?");
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (waits, rows) = band_rows(&list, &all_live, true);
    let wait_rows: Vec<_> = rows
        .iter()
        .filter_map(|r| match r {
            Row::Wait(i) => Some(waits[*i].target()),
            _ => None,
        })
        .collect();
    assert_eq!(
        wait_rows,
        vec![
            Target::Role(
                crate::studio::StudioKey::local("acme-shop"),
                "producer".into()
            ),
            Target::Card("c3".into()),
            Target::Card("c4".into()),
            Target::Ready(crate::studio::StudioKey::local("acme-shop")),
        ]
    );
}

/// Six studios with two READY and three recast cards on one of them:
/// all five items list in order (cards before READY), matching `waits.len()`.
#[test]
fn six_studios_ready_with_recast_cards_lists_every_card_and_ready_row() {
    let summary = six_studios_ready_recast_summary();
    let list = machines(Some(&summary));
    let (waits, rows) = band_rows(&list, &all_live, true);
    assert_eq!(waits.len(), 5);
    let wait_rows: Vec<_> = rows
        .iter()
        .filter_map(|r| match r {
            Row::Wait(i) => Some(waits[*i].target()),
            _ => None,
        })
        .collect();
    assert_eq!(
        wait_rows,
        vec![
            Target::Card("c1372".into()),
            Target::Card("c1373".into()),
            Target::Card("c1374".into()),
            Target::Ready(crate::studio::StudioKey::local("acme-shop")),
            Target::Ready(crate::studio::StudioKey::local("beta-api")),
        ]
    );
}

/// A Prompt and a Decision on a READY studio each keep their own row
/// ahead of its READY row, preserving global urgency order.
#[test]
fn prompt_and_decision_on_ready_studio_keep_their_own_rows_before_ready() {
    let mut value = summary_json();
    value["hollywood"]["cards"] = serde_json::json!([]);
    value["studios"][0]["ready_to_finish"] = serde_json::json!(true);
    value["studios"][0]["roles"][1]["attention_user"] = serde_json::json!(true);
    value["studios"][0]["roles"][1]["attention_seq"] = serde_json::json!(7);
    value["studios"][0]["roles"][1]["attention"] = serde_json::json!("permission prompt");
    value["studios"][0]["roles"][1]["attention_detail"] = serde_json::json!("cargo test");
    value["studios"][0]["design"] = serde_json::json!({
        "version": 1,
        "round": 1,
        "phase": "waiting_user",
        "waiting_user": true,
        "suggest_skip": false,
        "doc_file": "design/v1.md",
        "summary": "Pick store backend",
        "questions": []
    });
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (waits, rows) = band_rows(&list, &all_live, true);
    let wait_rows: Vec<_> = rows
        .iter()
        .filter_map(|r| match r {
            Row::Wait(i) => Some(waits[*i].target()),
            _ => None,
        })
        .collect();
    assert_eq!(
        wait_rows,
        vec![
            Target::Prompt(
                crate::studio::StudioKey::local("acme-shop"),
                "actor-alice".into()
            ),
            Target::Decision(crate::studio::StudioKey::local("acme-shop")),
            Target::Ready(crate::studio::StudioKey::local("acme-shop")),
        ]
    );
}

#[test]
fn a_studio_needing_upgrade_emits_a_single_line_wait_in_call_sheet() {
    let mut value = summary_json();
    value["studios"][0]["needs_upgrade"] = serde_json::json!(true);
    value["studios"][0]["unknown_kinds"] = serde_json::json!(["design.opened"]);
    value["studios"][0]["ready_to_finish"] = serde_json::json!(true);
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (waits, rows) = band_rows(&list, &all_live, true);
    let upgrade_waits: Vec<_> = waits
        .iter()
        .filter(|w| {
            crate::hollywood::rows::wait_studio_key(w).is_some_and(|(_, id)| id == "acme-shop")
                && !w.detailable()
                && matches!(w, Wait::Upgrade(_))
        })
        .collect();
    assert_eq!(upgrade_waits.len(), 1, "waits count = {}", waits.len());
    assert_eq!(
        crate::hollywood::WaitBucket::of(upgrade_waits[0]),
        crate::hollywood::WaitBucket::Blocking,
        "Wait::Upgrade must count in the Blocking (!N) pill bucket"
    );
    assert!(
        !waits
            .iter()
            .any(|w| matches!(w, Wait::Ready(r) if r.studio.id == "acme-shop")),
        "ready_to_finish must not emit Wait::Ready while studio needs upgrade"
    );
    let wait_rows: Vec<_> = rows
        .iter()
        .filter(|r| matches!(r, Row::Wait(i) if waits[*i].target() == upgrade_waits[0].target()))
        .collect();
    assert_eq!(wait_rows.len(), 1);
}

#[test]
fn paused_machine_role_uses_slot_style_on_call_sheet() {
    let mut value = summary_json();
    value["studios"][0]["roles"][0]["state"] = serde_json::json!("paused");
    value["studios"][0]["roles"][0]["work"] = serde_json::json!("blocked");
    value["studios"][0]["roles"][0]["doing"] = serde_json::json!("line to host-b down since 2m");
    let summary: Summary = serde_json::from_value(value).unwrap();

    let paused_role = &summary.studios[0].roles[0];
    assert_eq!(Person::of(paused_role), Person::Slot);
    let list = machines(Some(&summary));
    let (waits, _) = band_rows(&list, &all_live, true);
    assert!(
        !waits
            .iter()
            .any(|w| matches!(w, Wait::Role(r) if r.role.role == paused_role.role)),
        "paused machine role must not be promoted to active Wait::Role"
    );
}

/// Linked prompt advice rides on the PROMPT row: the row carries the
/// adviser's badge, decision and first sentence, and no ASKS row appears.
#[test]
fn prompt_advice_draws_on_the_prompt_row_without_an_asks_row() {
    let mut summary = summary();
    {
        let role = summary.studios[0]
            .roles
            .iter_mut()
            .find(|r| r.role == "actor-alice")
            .expect("alice");
        role.attention_user = true;
        role.attention_seq = Some(9);
        role.attention_detail = Some("git push origin main".into());
        role.can_answer_prompt = true;
        role.prompt_advice = Some(backlot_model::summary::PromptAdviceSummary {
            advisor: "director".into(),
            advise: backlot_model::event::ApprovalDecision::Allow,
            why: "It stays inside the task worktree. The rest of the reason is behind peek.".into(),
            seq: 12,
        });
    }
    let list = machines(Some(&summary));
    let (waits, _) = band_rows(&list, &all_live, true);
    let prompt = waits
        .iter()
        .find(|w| matches!(w, Wait::Prompt(_)))
        .expect("one prompt row");
    assert_eq!(
        crate::hollywood::items::detail_text(prompt).as_deref(),
        Some("Ⓓ advises allow — It stays inside the task worktree.")
    );
    assert!(
        !waits
            .iter()
            .any(|w| matches!(w, Wait::Role(item) if item.asks)),
        "linked advice must not draw an ASKS row"
    );
    let keys: Vec<(&str, &str)> = crate::hollywood::items::chips_of(prompt)
        .iter()
        .map(|c| (c.key, c.label))
        .collect();
    assert_eq!(
        keys,
        [("y", "allow"), ("d", "deny"), ("p", "peek"), ("↵", "open")]
    );

    // After the approval the projected prompt and its advice are both
    // gone; no replacement ASKS row appears either.
    {
        let role = summary.studios[0]
            .roles
            .iter_mut()
            .find(|r| r.role == "actor-alice")
            .expect("alice");
        role.attention_user = false;
        role.attention_seq = None;
        role.prompt_advice = None;
    }
    let list = machines(Some(&summary));
    let (waits, _) = band_rows(&list, &all_live, true);
    assert!(!waits.iter().any(|w| matches!(w, Wait::Prompt(_))));
    assert!(
        !waits
            .iter()
            .any(|w| matches!(w, Wait::Role(item) if item.asks))
    );
}

/// A free-form question keeps its own row and names the answer keys on
/// its selected chips: reply, mark read, then read the question itself.
#[test]
fn a_freeform_ask_names_reply_mark_read_and_read_it() {
    let mut value = summary_json();
    value["studios"][0]["roles"][0]["asks"] = serde_json::json!("What should we build?");
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (waits, _) = band_rows(&list, &all_live, true);
    let ask = waits
        .iter()
        .find(|w| matches!(w, Wait::Role(item) if item.asks))
        .expect("free-form ask row");
    let keys: Vec<(&str, &str)> = crate::hollywood::items::chips_of(ask)
        .iter()
        .map(|c| (c.key, c.label))
        .collect();
    assert_eq!(
        keys,
        [
            ("r", "reply"),
            ("x", "mark read"),
            ("p", "peek"),
            ("↵", "read it")
        ]
    );
}

/// A non-question NEEDS YOU role with an open attention seq advertises `clear x`
/// alongside `open` and `peek`.
#[test]
fn a_needs_you_role_with_seq_names_open_peek_and_clear() {
    let mut value = summary_json();
    value["studios"][0]["roles"][0]["attention"] = serde_json::json!("launch refused");
    value["studios"][0]["roles"][0]["attention_class"] = serde_json::json!("needs_you");
    value["studios"][0]["roles"][0]["attention_seq"] = serde_json::json!(7);
    value["studios"][0]["roles"][0]["attention_detail"] =
        serde_json::json!("terminal.run: spawn_failed");
    value["studios"][0]["roles"][0]["attention_user"] = serde_json::json!(false);
    let summary: Summary = serde_json::from_value(value).unwrap();
    let list = machines(Some(&summary));
    let (waits, _) = band_rows(&list, &all_live, true);
    let needs_you = waits
        .iter()
        .find(|w| matches!(w, Wait::Role(item) if !item.asks))
        .expect("needs-you role wait row");
    let keys: Vec<(&str, &str)> = crate::hollywood::items::chips_of(needs_you)
        .iter()
        .map(|c| (c.key, c.label))
        .collect();
    assert_eq!(keys, [("↵", "open"), ("p", "peek"), ("x", "clear")]);
}
