//! Card actions and the input line through the injected runner:
//! exact argv for Apply / Cancel / Show me / `tell hollywood`, the
//! "Show me" read-only view, studio focus for other cards and the
//! failure notice.
use super::*;

#[tokio::test]
async fn apply_and_cancel_run_the_exact_argv() {
    let mut app = app_with_hollywood();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    app.area = (120, 24);
    alt_y(&mut app);
    app.hollywood_select(Target::Card("c3".into()));
    key(&mut app, hc_vt::Key::Char('a'));
    key(&mut app, hc_vt::Key::Char('x'));
    assert!(app.studio_dialog.is_some(), "the cancel reason dialog");
    key(&mut app, hc_vt::Key::Enter);
    let argv = recorded.lock().unwrap().clone();
    assert_eq!(
        argv,
        vec![
            vec!["card", "apply", "c3", "--as", "user"],
            vec![
                "card",
                "cancel",
                "c3",
                "--reason",
                "cancelled from the call sheet",
                "--as",
                "user"
            ],
        ]
    );
}

#[tokio::test]
async fn enter_on_a_studio_new_card_runs_card_show_and_opens_the_view() {
    let mut app = app_with_hollywood();
    let (recorded, _) = recorder();
    let sink = recorded.clone();
    app.set_hollywood_runner(std::sync::Arc::new(move |argv| {
        sink.lock().unwrap().push(argv);
        Box::pin(async { Ok("cast: alice\nbrief: build the shop".to_string()) })
    }));
    app.area = (120, 24);
    alt_y(&mut app);
    app.hollywood_select(Target::Card("c4".into()));
    key(&mut app, hc_vt::Key::Enter);
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[vec!["card", "show", "c4", "--as", "user"]]
    );
    // The runner's reply lands as the read-only view.
    let result = app.action_rx.recv().await.expect("the action's reply");
    app.on_action_reply(result);
    let view = app.hollywood.view.as_ref().expect("the Show me view");
    assert_eq!(view.title, "c4");
    assert!(view.lines.iter().any(|l| l.contains("brief")));
    // The view owns keys until it closes; Esc leaves it.
    key(&mut app, hc_vt::Key::Char('j'));
    assert_eq!(app.hollywood.view.as_ref().unwrap().scroll, 1);
    key(&mut app, hc_vt::Key::Escape);
    assert!(app.hollywood.view.is_none());
}

#[tokio::test]
async fn the_view_applies_and_cancels_the_card_it_shows() {
    // S1 §4: inside the view `a` applies and `x` cancels the card —
    // the same argv and feedback as on the row; `x` is no longer a
    // close.
    let mut app = app_with_hollywood();
    let (recorded, _) = recorder();
    let sink = recorded.clone();
    app.set_hollywood_runner(std::sync::Arc::new(move |argv| {
        sink.lock().unwrap().push(argv);
        Box::pin(async { Ok("cast: alice".to_string()) })
    }));
    app.area = (120, 24);
    alt_y(&mut app);
    app.hollywood_select(Target::Card("c3".into()));
    key(&mut app, hc_vt::Key::Enter);
    let result = app.action_rx.recv().await.expect("the view");
    app.on_action_reply(result);
    assert!(app.hollywood.view.is_some());
    key(&mut app, hc_vt::Key::Char('a'));
    // While `card apply` is pending, `x` is locked (`a/x locked`).
    key(&mut app, hc_vt::Key::Char('x'));
    assert!(
        app.studio_dialog.is_none(),
        "cancel stays locked while card apply is pending"
    );
    let apply_res = app.action_rx.recv().await.expect("the apply reply");
    app.on_action_reply((apply_res.0, Err("needs cancel".into())));
    key(&mut app, hc_vt::Key::Char('x'));
    assert!(app.studio_dialog.is_some(), "the cancel reason dialog");
    key(&mut app, hc_vt::Key::Enter);
    let argv = recorded.lock().unwrap().clone();
    assert_eq!(
        argv,
        vec![
            vec!["card", "show", "c3", "--as", "user"],
            vec!["card", "apply", "c3", "--as", "user"],
            vec![
                "card",
                "cancel",
                "c3",
                "--reason",
                "cancelled from the call sheet",
                "--as",
                "user"
            ],
        ]
    );
    // The view is still open — it owns keys until Esc/Enter/outside.
    assert!(app.hollywood.view.is_some());
}

#[tokio::test]
async fn a_card_answer_from_the_view_closes_it_on_success() {
    let mut app = app_with_hollywood();
    let (recorded, _) = recorder();
    let sink = recorded.clone();
    app.set_hollywood_runner(std::sync::Arc::new(move |argv| {
        sink.lock().unwrap().push(argv);
        Box::pin(async { Ok(String::new()) })
    }));
    app.area = (120, 24);
    app.hollywood.view = Some(crate::hollywood::CardView {
        card: Some("c3".into()),
        title: "c3".into(),
        lines: vec!["cast: alice".into()],
        scroll: 0,
        ..crate::hollywood::CardView::default()
    });
    app.hollywood.mode = LayerMode::Expanded;
    key(&mut app, hc_vt::Key::Char('a'));
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[vec!["card", "apply", "c3", "--as", "user"]]
    );
    let result = app.action_rx.recv().await.expect("the result");
    app.on_action_reply(result);
    assert!(
        app.hollywood.view.is_none(),
        "a resolved card's read retires with the row"
    );
}

#[tokio::test]
async fn a_failed_card_answer_keeps_the_view_and_notices() {
    let mut app = app_with_hollywood();
    app.area = (120, 24);
    app.hollywood.view = Some(crate::hollywood::CardView {
        card: Some("c3".into()),
        title: "c3".into(),
        lines: vec!["cast: alice".into()],
        scroll: 0,
        ..crate::hollywood::CardView::default()
    });
    app.hollywood.mode = LayerMode::Expanded;
    app.on_hollywood_action(("card apply c3".into(), Err("no card 'c3'".into()), false));
    assert!(app.hollywood.view.is_some(), "the read stays on a failure");
    assert!(app.action_toast.is_some());
    // `Enter` is a no-op on actionable cards; `Esc` closes it cleanly.
    key(&mut app, hc_vt::Key::Enter);
    assert!(app.hollywood.view.is_some());
    key(&mut app, hc_vt::Key::Escape);
    assert!(app.hollywood.view.is_none());
}

#[tokio::test]
async fn enter_runs_card_show_on_any_card() {
    // `⏎` reads any card's detail — `s` is stage-start only now
    // (R3-M11), so a card's show rides the row's Enter.
    let mut app = app_with_hollywood();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    app.area = (120, 24);
    alt_y(&mut app);
    app.hollywood_select(Target::Card("c3".into()));
    key(&mut app, hc_vt::Key::Enter);
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[vec!["card", "show", "c3", "--as", "user"]]
    );
}

#[tokio::test]
async fn enter_on_the_title_focuses_bl_hollywood() {
    let mut app = app_with_hollywood();
    app.area = (120, 24);
    alt_y(&mut app);
    app.hollywood_select(Target::Title);
    key(&mut app, hc_vt::Key::Enter);
    assert_eq!(app.focused.as_deref(), Some("t10"));
    assert_eq!(app.hollywood.mode, LayerMode::Collapsed);
}

#[tokio::test]
async fn enter_on_a_studio_row_focuses_its_producer() {
    let mut app = app_with_hollywood();
    app.area = (120, 24);
    alt_y(&mut app);
    app.hollywood_select(Target::Studio("acme-shop".into()));
    key(&mut app, hc_vt::Key::Enter);
    assert_eq!(app.focused.as_deref(), Some("t1"));
    assert_eq!(app.hollywood.mode, LayerMode::Collapsed);
}

#[tokio::test]
async fn the_input_line_sends_tell_hollywood_and_empty_sends_nothing() {
    let mut app = app_with_hollywood();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    app.area = (120, 24);
    alt_y(&mut app);
    // Empty input: Enter sends nothing and still leaves Compose.
    key(&mut app, hc_vt::Key::Enter);
    assert!(recorded.lock().unwrap().is_empty());
    assert!(!app.hollywood.editing);
    key(&mut app, hc_vt::Key::Char('i'));
    key(&mut app, hc_vt::Key::Char('h'));
    key(&mut app, hc_vt::Key::Char('i'));
    key(&mut app, hc_vt::Key::Enter);
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[vec!["tell", "hollywood", "hi", "--as", "user"]]
    );
    assert_eq!(app.hollywood.input.as_str(), "");
    // R3-2: the send keeps `Compose` for the next tell — the first
    // Esc rests the line, the second collapses the sheet.
    assert!(app.hollywood.editing);
    key(&mut app, hc_vt::Key::Escape);
    assert!(!app.hollywood.editing);
    assert_eq!(app.hollywood.mode, LayerMode::Expanded);
    key(&mut app, hc_vt::Key::Escape);
    assert_eq!(app.hollywood.mode, LayerMode::Collapsed);
}

/// A `tell hollywood` opened from a studio-scoped row carries that
/// studio: the line goes out as `--about <studio>` so Hollywood reads
/// it as `[<studio>] …` and never as a general instruction. A line
/// composed from a general Hollywood row stays unprefixed.
#[tokio::test]
async fn a_tell_opened_from_a_studio_row_carries_its_studio() {
    let mut app = app_with_hollywood();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    app.area = (120, 24);
    alt_y(&mut app);

    // `i` on the producer's role/prompt context scopes the line to acme-shop.
    app.hollywood_select(Target::Prompt("acme-shop".into(), "producer".into()));
    key(&mut app, hc_vt::Key::Char('i'));
    for ch in "change all roles".chars() {
        key(&mut app, hc_vt::Key::Char(ch));
    }
    key(&mut app, hc_vt::Key::Enter);
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[vec![
            "tell",
            "hollywood",
            "--about",
            "acme-shop",
            "change all roles",
            "--as",
            "user"
        ]]
    );

    // A general Hollywood row (the title) stays unprefixed.
    app.hollywood_select(Target::Title);
    key(&mut app, hc_vt::Key::Char('i'));
    for ch in "status".chars() {
        key(&mut app, hc_vt::Key::Char(ch));
    }
    key(&mut app, hc_vt::Key::Enter);
    assert_eq!(
        recorded.lock().unwrap().as_slice()[1],
        vec!["tell", "hollywood", "status", "--as", "user"]
    );
}

/// The doc with a user-owned prompt on the producer — the fixture's
/// card stays a card; this is the prompt-peek round's own state.
fn app_with_prompt() -> App {
    let mut app = app_with_doc();
    let mut value = summary_json();
    value["studios"][0]["roles"][0]["attention_user"] = true.into();
    value["studios"][0]["roles"][0]["attention_seq"] = 7.into();
    value["studios"][0]["roles"][0]["attention_detail"] = "may I run the tests?".into();
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    app
}

#[tokio::test]
async fn a_prompt_peek_answers_y_and_d() {
    // D5/§4: the peek `p` opens for a prompt carries it — `y`/`d`
    // run the same `approve` argv the row does, then close; the
    // shared peek's keys are unchanged.
    let mut app = app_with_prompt();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    app.area = (120, 24);
    alt_y(&mut app);
    app.hollywood_select(Target::Prompt("acme-shop".into(), "producer".into()));
    key(&mut app, hc_vt::Key::Char('p'));
    assert!(app.peek.is_some(), "the peek opened on the producer");
    // The prompt footer advertises the answers.
    let text = screen_lines(&draw_to(&mut app, 120, 40)).join("\n");
    assert!(
        text.contains("y allow") && text.contains("d deny"),
        "the prompt peek's footer: {text}"
    );
    key(&mut app, hc_vt::Key::Char('y'));
    key(&mut app, hc_vt::Key::Enter);
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[vec![
            "approve",
            "--person",
            "producer",
            "--decision",
            "allow",
            "--studio",
            "acme-shop",
            "--as",
            "user"
        ]]
    );
    assert!(app.peek.is_none(), "the answer closes the peek");
}

/// The doc with one unanswered `user ›` line and a permission prompt
/// on Hollywood's own screen.
fn app_with_hollywood_prompt() -> App {
    let mut app = app_with_hollywood();
    let mut value = summary_json();
    value["hollywood"]["exchange"] =
        serde_json::json!([{ "seq": 8, "who": "user", "text": "recast the producer" }]);
    value["hollywood"]["work"] = "blocked".into();
    value["hollywood"]["attention_user"] = true.into();
    value["hollywood"]["attention_detail"] = "backlot --help".into();
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    app
}

#[tokio::test]
async fn y_on_the_hollywood_prompt_row_sends_the_one_time_allow() {
    // The same `approve --decision allow` a role's prompt row sends,
    // on Hollywood's own ledger: the stage turns it into the runner's
    // run-once key, never "don't ask again".
    let mut app = app_with_hollywood_prompt();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    app.area = (120, 24);
    alt_y(&mut app);
    app.hollywood_select(Target::Hollywood);
    key(&mut app, hc_vt::Key::Char('y'));
    key(&mut app, hc_vt::Key::Enter);
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[vec![
            "approve",
            "--person",
            "hollywood",
            "--decision",
            "allow",
            "--as",
            "user"
        ]]
    );
}

/// A prompt on a runner that cannot answer (opencode, cline, agy):
/// the row keeps its needs-you entry but `y` and `d` record no
/// decision — the person answers in the terminal instead.
#[tokio::test]
async fn a_prompt_the_runner_cannot_answer_sends_nothing() {
    let mut app = app_with_prompt();
    let mut value = summary_json();
    value["studios"][0]["roles"][0]["attention_user"] = true.into();
    value["studios"][0]["roles"][0]["attention_seq"] = 7.into();
    value["studios"][0]["roles"][0]["attention_detail"] = "may I run the tests?".into();
    value["studios"][0]["roles"][0]["can_answer_prompt"] = false.into();
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    app.area = (120, 24);
    alt_y(&mut app);
    // The row is still in the needs-you list.
    let targets = app.hollywood_targets();
    assert!(
        targets
            .iter()
            .any(|t| matches!(t, Target::Prompt(_, role) if role == "producer")),
        "the needs-you entry stays: {targets:?}"
    );
    app.hollywood_select(Target::Prompt("acme-shop".into(), "producer".into()));
    key(&mut app, hc_vt::Key::Char('y'));
    key(&mut app, hc_vt::Key::Char('d'));
    assert!(
        recorded.lock().unwrap().is_empty(),
        "y and d send nothing: {:?}",
        recorded.lock().unwrap()
    );
    assert!(app.studio_dialog.is_none(), "no override dialog either");
}

#[tokio::test]
async fn a_frame_peek_opens_the_on_set_role_without_a_phantom_prompt() {
    // The footer's `p peek` is live on studio frames too: it opens the
    // role the frame calls on set (the producer here — actor-alice is
    // blocked, not working), and since that seat owns no user prompt
    // the peek carries none — `y` is just eaten, never an answer into
    // thin air.
    let mut app = app_with_hollywood();
    app.area = (120, 24);
    alt_y(&mut app);
    app.hollywood_select(Target::Studio("acme-shop".into()));
    key(&mut app, hc_vt::Key::Char('p'));
    let Some(peek) = app.peek.as_ref() else {
        panic!("p on a studio frame peeks the on-set role");
    };
    assert!(peek.prompt.is_none(), "no prompt on an unprompted seat");
    key(&mut app, hc_vt::Key::Char('y'));
    assert!(app.peek.is_some(), "`y` stays eaten in a plain peek");
}

#[tokio::test]
async fn a_plain_peek_keeps_its_parity_keys() {
    // A peek that did not come from the Call Sheet knows no prompt:
    // `y` is eaten like every other key, Enter keeps, Esc closes.
    let mut app = app_with_doc();
    app.area = (120, 24);
    app.open_peek("t1".into());
    assert!(app.peek.is_some());
    assert!(app.peek.as_ref().unwrap().prompt.is_none());
    key(&mut app, hc_vt::Key::Char('y'));
    assert!(app.peek.is_some(), "`y` stays eaten in a plain peek");
    key(&mut app, hc_vt::Key::Escape);
    assert!(app.peek.is_none());
}

#[tokio::test]
async fn a_failed_action_shows_a_notice_with_the_stderr_line() {
    let mut app = app_with_hollywood();
    app.area = (120, 24);
    app.on_hollywood_action(("card apply c3".into(), Err("no card 'c3'".into()), false));
    assert!(app.action_toast.is_some());
    let text = screen_lines(&draw_to(&mut app, 120, 40)).join("\n");
    assert!(text.contains("no card 'c3'"), "{text}");
}

#[tokio::test]
async fn enter_on_talk_and_headline_opens_read_only_card_view_and_esc_preserves_selection() {
    let mut app = app_with_hollywood();
    let mut value = summary_json();
    value["hollywood"]["headline_seq"] = serde_json::json!(9);
    // The newest reply is not the headline — otherwise R3-M1's dedup
    // drops the headline row and `Target::Headline` never selects.
    value["hollywood"]["exchange"] = serde_json::json!([
        { "seq": 8, "who": "user", "text": "how are the studios?" },
        { "seq": 10, "who": "hollywood", "text": "beta-tools back on track", "has_body": true }
    ]);
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value,
            ..Document::default()
        }
        .into(),
    );
    let (recorded, _) = recorder();
    let sink = recorded.clone();
    app.set_hollywood_runner(std::sync::Arc::new(move |argv| {
        sink.lock().unwrap().push(argv);
        Box::pin(async {
            Ok(
                "acme-shop needs a look\n\n## Report\n- actor-alice blocked on t1\n- card c3 open"
                    .to_string(),
            )
        })
    }));
    app.area = (120, 30);
    alt_y(&mut app);

    // Enter on `Target::Talk(8)` runs `hollywood show 8` instead of focusing `bl-hollywood`.
    let focused_before = app.focused.clone();
    app.hollywood_select(Target::Talk(8));
    key(&mut app, hc_vt::Key::Enter);
    assert_eq!(app.focused, focused_before, "raw terminal not focused");
    assert_eq!(app.hollywood.mode, LayerMode::Expanded);
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[vec!["hollywood", "show", "8", "--as", "user"]]
    );
    let reply = app.action_rx.recv().await.expect("show reply");
    app.on_action_reply(reply);
    let view = app.hollywood.view.as_ref().expect("read-only CardView");
    assert_eq!(view.card, None);
    assert_eq!(view.title, "hollywood #8");

    // `a` and `x` are inert on a read-only view; `j` scrolls; `Esc` peels back to Call Sheet.
    key(&mut app, hc_vt::Key::Char('a'));
    key(&mut app, hc_vt::Key::Char('x'));
    assert_eq!(recorded.lock().unwrap().len(), 1, "a/x inert on card: None");
    assert!(app.studio_dialog.is_none(), "x opens no cancel dialog");
    key(&mut app, hc_vt::Key::Char('j'));
    assert_eq!(app.hollywood.view.as_ref().unwrap().scroll, 1);

    key(&mut app, hc_vt::Key::Escape);
    assert!(app.hollywood.view.is_none());
    assert_eq!(app.hollywood.mode, LayerMode::Expanded);
    assert_eq!(
        app.hollywood.selected,
        Some(Target::Talk(8)),
        "Esc preserves the selected Talk row"
    );

    // Enter on `Target::Headline` resolves `headline_seq` (9) and opens `hollywood show 9`.
    app.hollywood_select(Target::Headline);
    key(&mut app, hc_vt::Key::Enter);
    assert_eq!(
        recorded.lock().unwrap().last().unwrap().as_slice(),
        &["hollywood", "show", "9", "--as", "user"]
    );
    let reply = app.action_rx.recv().await.expect("headline show reply");
    app.on_action_reply(reply);
    let view = app.hollywood.view.as_ref().expect("headline CardView");
    assert_eq!(view.card, None);
    assert_eq!(view.title, "hollywood #9");
    key(&mut app, hc_vt::Key::Escape);
    assert!(app.hollywood.view.is_none());
    assert_eq!(app.hollywood.selected, Some(Target::Headline));
}

#[tokio::test]
async fn records_action_opens_read_only_card_view_without_stuffing_card_id() {
    let mut app = app_with_hollywood();
    let (recorded, _) = recorder();
    let sink = recorded.clone();
    app.set_hollywood_runner(std::sync::Arc::new(move |argv| {
        sink.lock().unwrap().push(argv);
        Box::pin(async { Ok("runner-a · 3 accepted".to_string()) })
    }));
    app.area = (120, 30);
    assert_eq!(app.hollywood.mode, LayerMode::Collapsed);

    app.run_action(crate::studio_cmds::records(
        &crate::studio::StudioKey::local("acme-shop"),
    ));
    let reply = app.action_rx.recv().await.expect("records reply");
    app.on_action_reply(reply);

    let view = app.hollywood.view.as_ref().expect("records CardView");
    assert_eq!(view.card, None);
    assert_eq!(view.title, "records acme-shop");
    let text = screen_lines(&draw_to(&mut app, 120, 30)).join("\n");
    assert!(text.contains("■ RECORDS · acme-shop"), "{text}");
    assert!(text.contains(" y copy ") && text.contains("esc"), "{text}");
    assert!(!text.contains("a apply"), "{text}");

    // `a`/`x` do nothing; `Esc` closes the read-only CardView cleanly.
    key(&mut app, hc_vt::Key::Char('a'));
    key(&mut app, hc_vt::Key::Char('x'));
    assert_eq!(recorded.lock().unwrap().len(), 1);
    key(&mut app, hc_vt::Key::Escape);
    assert!(app.hollywood.view.is_none());
}

#[tokio::test]
async fn enter_on_hollywood_ask_runs_allow_by_default_and_open_when_moved_right() {
    let mut app = app_with_hollywood_prompt();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    app.area = (120, 30);
    alt_y(&mut app);
    app.hollywood_select(Target::Hollywood);

    // Default highlighted chip is `[allow y]`: Enter opens the choice
    // dialog, whose default `Allow once` is submitted by a second Enter.
    key(&mut app, hc_vt::Key::Enter);
    key(&mut app, hc_vt::Key::Enter);
    assert_eq!(app.hollywood.mode, LayerMode::Expanded);
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[vec![
            "approve",
            "--person",
            "hollywood",
            "--decision",
            "allow",
            "--as",
            "user"
        ]]
    );

    // Moving right 3 times focuses `[open ↵]`: Enter focuses `bl-hollywood`.
    for _ in 0..3 {
        key(&mut app, hc_vt::Key::ArrowRight);
    }
    key(&mut app, hc_vt::Key::Enter);
    assert_eq!(app.focused.as_deref(), Some("t10"));
    assert_eq!(app.hollywood.mode, LayerMode::Collapsed);
}

#[tokio::test]
async fn stepping_walks_hollywood_exchange_and_open_cards_syncing_selection() {
    let mut app = app_with_hollywood();
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value: serde_json::json!({
                "schema": "backlot/1",
                "updated_ms": 1,
                "studios": [{
                    "id": "acme-shop",
                    "title": "Acme",
                    "state": "live",
                    "requirement_version": 1,
                    "mode": "standard",
                    "open_reviews": 0,
                    "waiting": 0,
                    "roles": []
                }],
                "hollywood": {
                    "state": "live",
                    "work": "waiting",
                    "runner": "agy",
                    "model": "pro",
                    "headline": "report #9",
                    "headline_seq": 9,
                    "cards": [
                        { "id": "c3", "studio": "acme-shop", "action": "pause t1", "why": "looping", "ts_ms": 1000 },
                        { "id": "c4", "studio": "acme-shop", "action": "resume t2", "why": "unblocked", "ts_ms": 2000 }
                    ],
                    "exchange": [
                        { "seq": 8, "who": "user", "to": "hollywood", "kind": "tell", "text": "check acme", "has_body": true },
                        { "seq": 9, "who": "hollywood", "to": "user", "kind": "report", "text": "report #9", "has_body": true }
                    ]
                }
            }),
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    let recorded = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
    let sink = recorded.clone();
    app.set_hollywood_runner(std::sync::Arc::new(move |argv| {
        sink.lock().unwrap().push(argv.clone());
        let joined = argv.join(" ");
        let body = if joined.contains("hollywood show 8") {
            "hollywood body #8"
        } else if joined.contains("hollywood show 9") {
            "hollywood body #9"
        } else if joined.contains("card show c3") {
            "card body c3"
        } else {
            "card body c4"
        };
        Box::pin(async move { Ok(body.to_owned()) })
    }));
    app.area = (120, 36);
    alt_y(&mut app);

    async fn next_reply(app: &mut App) -> (u64, Result<String, String>) {
        tokio::time::timeout(std::time::Duration::from_millis(100), app.action_rx.recv())
            .await
            .expect("step action dispatched")
            .unwrap()
    }

    // 1. Hollywood exchange stepping: #8 -> #9 -> #8.
    app.hollywood_select(Target::Talk(8));
    key(&mut app, hc_vt::Key::Enter);
    let r1 = next_reply(&mut app).await;
    app.on_action_reply(r1);
    let t8 = screen_lines(&draw_to(&mut app, 120, 36)).join("\n");
    assert!(t8.contains("■ TELL #8 · hollywood"), "{t8}");
    assert!(t8.contains("◀ 1/2 ▶"), "{t8}");

    key(&mut app, hc_vt::Key::ArrowRight);
    let r2 = next_reply(&mut app).await;
    app.on_action_reply(r2);
    let t9 = screen_lines(&draw_to(&mut app, 120, 36)).join("\n");
    assert!(t9.contains("■ REPORT #9 · hollywood"), "{t9}");
    assert!(t9.contains("◀ 2/2 ▶"), "{t9}");
    assert!(
        matches!(
            app.hollywood.selected,
            Some(Target::Talk(9) | Target::Headline)
        ),
        "expected selected on #9 or Headline, got {:?}",
        app.hollywood.selected
    );

    key(&mut app, hc_vt::Key::Char('['));
    let r3 = next_reply(&mut app).await;
    app.on_action_reply(r3);
    assert_eq!(app.hollywood.selected, Some(Target::Talk(8)));
    key(&mut app, hc_vt::Key::Escape);

    // 2. Open cards stepping: c3 -> c4 -> c3.
    app.hollywood_select(Target::Card("c3".into()));
    key(&mut app, hc_vt::Key::Enter);
    let rc3 = next_reply(&mut app).await;
    app.on_action_reply(rc3);
    let tc3 = screen_lines(&draw_to(&mut app, 120, 36)).join("\n");
    assert!(tc3.contains("■ CARD c3 · acme-shop · open"), "{tc3}");
    assert!(tc3.contains("◀ 1/2 ▶"), "{tc3}");

    key(&mut app, hc_vt::Key::Char(']'));
    assert_eq!(app.hollywood.selected, Some(Target::Card("c4".into())));
    let rc4 = next_reply(&mut app).await;
    app.on_action_reply(rc4);
    let tc4 = screen_lines(&draw_to(&mut app, 120, 36)).join("\n");
    assert!(tc4.contains("■ CARD c4 · acme-shop · open"), "{tc4}");
    assert!(tc4.contains("◀ 2/2 ▶"), "{tc4}");
    assert!(tc4.contains("card body c4"), "{tc4}");

    key(&mut app, hc_vt::Key::ArrowLeft);
    assert_eq!(app.hollywood.selected, Some(Target::Card("c3".into())));
}

/// Enter on the fold row opens the newest folded entry in the Reader,
/// and its stepping still reaches the earlier lines the band folded.
#[tokio::test]
async fn enter_on_the_fold_reads_the_newest_folded_entry() {
    let mut app = app_with_hollywood();
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value: serde_json::json!({
                "schema": "backlot/1",
                "updated_ms": 1,
                "studios": [{
                    "id": "acme-shop", "title": "Acme", "state": "live",
                    "requirement_version": 1, "mode": "standard",
                    "open_reviews": 0, "waiting": 0, "roles": []
                }],
                "hollywood": {
                    "state": "live", "work": "waiting", "runner": "agy", "model": "pro",
                    "cards": [],
                    "exchange": [
                        { "seq": 1, "who": "user", "text": "first ask" },
                        { "seq": 2, "who": "hollywood", "text": "first answer" },
                        { "seq": 3, "who": "user", "text": "second ask" },
                        { "seq": 4, "who": "hollywood", "text": "second answer" },
                        { "seq": 5, "who": "user", "text": "third ask" },
                        { "seq": 6, "who": "hollywood", "text": "third answer" }
                    ]
                }
            }),
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    let recorded = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
    let sink = recorded.clone();
    app.set_hollywood_runner(std::sync::Arc::new(move |argv| {
        let body = argv.join(" ");
        sink.lock().unwrap().push(argv.clone());
        Box::pin(async move { Ok(format!("body of {body}")) })
    }));
    app.area = (120, 30);
    alt_y(&mut app);

    // The band folded #1 and #2 into one row that targets #2.
    let band = app.hollywood_band();
    let fold_target = band
        .iter()
        .find(|t| matches!(t, Target::Talk(2)))
        .cloned()
        .expect("the fold row targets the newest folded entry");
    app.hollywood_select(fold_target);
    key(&mut app, hc_vt::Key::Enter);
    let reply = tokio::time::timeout(std::time::Duration::from_millis(100), app.action_rx.recv())
        .await
        .expect("fold read dispatched")
        .unwrap();
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[vec!["hollywood", "show", "2", "--as", "user"]],
        "Enter on the fold reads the newest folded entry"
    );
    app.on_action_reply(reply);
    // Stepping back reaches the earlier folded line (#1).
    key(&mut app, hc_vt::Key::Char('['));
    let back = tokio::time::timeout(std::time::Duration::from_millis(100), app.action_rx.recv())
        .await
        .expect("step dispatched")
        .unwrap();
    app.on_action_reply(back);
    assert_eq!(
        recorded.lock().unwrap().last().unwrap().as_slice(),
        &["hollywood", "show", "1", "--as", "user"],
        "stepping reaches the earlier folded entry"
    );
}

/// Enter on a card talk line reads that card (`card show c<seq>`), not
/// `hollywood show` — the card is a card, not a report.
#[tokio::test]
async fn enter_on_a_card_line_runs_card_show() {
    let mut app = app_with_hollywood();
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value: serde_json::json!({
                "schema": "backlot/1",
                "updated_ms": 1,
                "studios": [{
                    "id": "acme-shop", "title": "Acme", "state": "live",
                    "requirement_version": 1, "mode": "standard",
                    "open_reviews": 0, "waiting": 0, "roles": []
                }],
                "hollywood": {
                    "state": "live", "work": "waiting", "runner": "agy", "model": "pro",
                    "cards": [
                        { "id": "c3", "studio": "acme-shop", "action": "pause t1", "why": "looping" }
                    ],
                    "exchange": [
                        { "seq": 8, "who": "user", "text": "recast it" },
                        { "seq": 9, "who": "hollywood", "kind": "card",
                          "text": "proposed card c3 · acme-shop · pause t1" }
                    ]
                }
            }),
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    let recorded = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
    let sink = recorded.clone();
    app.set_hollywood_runner(std::sync::Arc::new(move |argv| {
        sink.lock().unwrap().push(argv.clone());
        Box::pin(async { Ok("card body".to_owned()) })
    }));
    app.area = (120, 30);
    alt_y(&mut app);
    app.hollywood_select(Target::Talk(9));
    key(&mut app, hc_vt::Key::Enter);
    let reply = tokio::time::timeout(std::time::Duration::from_millis(100), app.action_rx.recv())
        .await
        .expect("card read dispatched")
        .unwrap();
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[vec!["card", "show", "c9", "--as", "user"]],
        "the card line opens the card, not a hollywood report"
    );
    app.on_action_reply(reply);
    let view = app.hollywood.view.as_ref().expect("the card view");
    assert_eq!(view.card.as_deref(), Some("c9"));
}

#[tokio::test]
async fn enter_closes_read_only_reader_and_noops_on_actionable_card() {
    let mut app = app_with_hollywood();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    app.area = (120, 30);
    alt_y(&mut app);

    // Actionable card: `Enter` is a strict no-op (prevents accidental apply/dismissal).
    app.hollywood.view = Some(crate::hollywood::CardView {
        card: Some("c3".into()),
        title: "c3".into(),
        lines: vec!["Action: pause t1".into()],
        scroll: 0,
        meta: crate::hollywood::ReaderMeta {
            kind: crate::hollywood::ReaderKind::Card,
            studio: Some("acme-shop".into()),
            origin: crate::hollywood::ReaderOrigin::Card("c3".into()),
            ..crate::hollywood::ReaderMeta::default()
        },
        ..crate::hollywood::CardView::default()
    });
    key(&mut app, hc_vt::Key::Enter);
    assert!(
        app.hollywood.view.is_some(),
        "Enter must be a no-op on actionable card views"
    );
    assert!(recorded.lock().unwrap().is_empty());
    key(&mut app, hc_vt::Key::Escape);
    assert!(app.hollywood.view.is_none());

    // Read-only view: `Enter` closes the Reader cleanly.
    app.hollywood.view = Some(crate::hollywood::CardView {
        card: None,
        title: "hollywood #8".into(),
        lines: vec!["digest".into()],
        scroll: 0,
        ..crate::hollywood::CardView::default()
    });
    key(&mut app, hc_vt::Key::Enter);
    assert!(app.hollywood.view.is_none());
}

#[tokio::test]
async fn enter_on_halted_studio_row_opens_show_view_with_who_and_reason() {
    let mut app = app_with_hollywood();
    app.area = (120, 30);
    alt_y(&mut app);
    let doc_k = crate::panel::data::key();
    let mut doc = app.view.documents.get(&doc_k).unwrap().value.clone();
    doc["studios"][0]["halted"] = serde_json::json!({
        "by": "producer",
        "reason": "wrong base branch",
        "since": 1_000,
    });
    doc["hollywood"]["cards"] = serde_json::json!([]);
    app.view.documents_mut().insert(
        doc_k,
        hc_proto::watch::Document {
            value: doc,
            ..hc_proto::watch::Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();

    app.hollywood_select(Target::Halted(crate::studio::StudioKey::local("acme-shop")));
    key(&mut app, hc_vt::Key::Enter);
    let view = app
        .hollywood
        .view
        .as_ref()
        .expect("Enter on HALTED row must open CardView");
    assert!(view.card.is_none());
    assert!(view.raw_body.contains("producer"), "{}", view.raw_body);
    assert!(
        view.raw_body.contains("wrong base branch"),
        "{}",
        view.raw_body
    );
    key(&mut app, hc_vt::Key::Escape);
    assert!(app.hollywood.view.is_none());
}

#[tokio::test]
async fn hollywood_question_wait_opens_report_i_t_address_hollywood_and_reply_clears() {
    let mut app = app_with_hollywood();
    let doc_value = |open: bool| {
        let mut h = serde_json::json!({
            "state": "live",
            "work": "waiting",
            "runner": "agy",
            "model": "pro",
            "headline": "Pause t1? Second sentence.",
            "headline_seq": 1708,
            "cards": [
                { "id": "c3", "studio": "acme-shop", "action": "pause t1", "why": "looping" }
            ],
            "exchange": [
                {
                    "seq": 1708,
                    "who": "hollywood",
                    "to": "user",
                    "kind": "report",
                    "ask": true,
                    "ts_ms": 1_700_000_000_000u64,
                    "text": "Pause t1? Second sentence."
                }
            ]
        });
        if open {
            h["question"] = serde_json::json!({
                "seq": 1708,
                "headline": "Pause t1? Second sentence.",
                "ts_ms": 1_700_000_000_000u64,
            });
        }
        serde_json::json!({
            "schema": "backlot/1",
            "updated_ms": 2,
            "studios": [{
                "id": "acme-shop",
                "title": "Acme",
                "state": "live",
                "requirement_version": 1,
                "mode": "standard",
                "open_reviews": 0,
                "waiting": 0,
                "roles": []
            }],
            "hollywood": h
        })
    };
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value: doc_value(true),
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();

    let recorded = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
    let sink = recorded.clone();
    app.set_hollywood_runner(std::sync::Arc::new(move |argv| {
        sink.lock().unwrap().push(argv.clone());
        let body = if argv.iter().any(|a| a == "show") {
            "Pause t1? Second sentence.\n\nActor looped 3 times."
        } else {
            "event 1709: message.sent → hollywood"
        };
        Box::pin(async move { Ok(body.to_owned()) })
    }));
    app.area = (120, 36);
    alt_y(&mut app);

    let sheet_screen = screen_lines(&draw_to(&mut app, 120, 36)).join("\n");
    assert!(sheet_screen.contains("? ASKS hollywood"), "{sheet_screen}");
    let q_target = {
        let machines = app.panel_summaries();
        let status = crate::hollywood::status_of(&app.view);
        let waits = crate::hollywood::waiting_items(&machines, &status);
        waits[0].target()
    };

    // Enter opens the report, and Reader header shows QUESTION (not REPORT).
    app.hollywood_select(q_target.clone());
    key(&mut app, hc_vt::Key::Enter);
    let res = tokio::time::timeout(std::time::Duration::from_millis(100), app.action_rx.recv())
        .await
        .expect("hollywood show dispatched")
        .unwrap();
    app.on_action_reply(res);
    let reader_screen = screen_lines(&draw_to(&mut app, 120, 36)).join("\n");
    assert!(
        reader_screen.contains("QUESTION #1708 · hollywood"),
        "{reader_screen}"
    );
    assert!(!reader_screen.contains("REPORT #1708"), "{reader_screen}");
    key(&mut app, hc_vt::Key::Escape);

    // `i` and `t` on the question row both open the tell line addressed to Hollywood.
    for trigger in [hc_vt::Key::Char('i'), hc_vt::Key::Char('t')] {
        app.hollywood_select(q_target.clone());
        app.hollywood.compose_target =
            crate::hollywood::ComposeTarget::Studio(crate::studio::StudioKey::local("acme-shop"));
        key(&mut app, trigger);
        assert!(app.hollywood.editing);
        assert_eq!(app.hollywood.selected, Some(Target::Input));
        assert_eq!(
            app.hollywood.compose_target,
            crate::hollywood::ComposeTarget::Hollywood
        );
        key(&mut app, hc_vt::Key::Escape);
    }

    // Typing and submitting sends tell hollywood and cleared doc removes waiting row.
    app.hollywood_select(q_target);
    key(&mut app, hc_vt::Key::Char('t'));
    for ch in "yes pause".chars() {
        key(&mut app, hc_vt::Key::Char(ch));
    }
    key(&mut app, hc_vt::Key::Enter);
    let sent = recorded.lock().unwrap().last().cloned().unwrap();
    assert_eq!(sent, vec!["tell", "hollywood", "yes pause", "--as", "user"]);

    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value: doc_value(false),
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    let after = screen_lines(&draw_to(&mut app, 120, 36)).join("\n");
    assert!(!after.contains("ASKS hollywood"), "{after}");
}

/// Pressing `x` on a non-question NEEDS YOU role row opens the
/// `ClearAttention` confirm dialog and confirming runs `attention clear <seq>`.
#[tokio::test]
async fn pressing_x_on_needs_you_role_confirms_and_clears_attention() {
    let mut app = app_with_hollywood();
    let mut value = summary_json();
    value["studios"][0]["roles"][0]["attention"] = "launch refused".into();
    value["studios"][0]["roles"][0]["attention_class"] = "needs_you".into();
    value["studios"][0]["roles"][0]["attention_seq"] = 19.into();
    value["studios"][0]["roles"][0]["attention_detail"] = "terminal.run: spawn_failed".into();
    value["studios"][0]["roles"][0]["attention_user"] = false.into();
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    let recorded = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
    let sink = recorded.clone();
    app.set_panel_runner(std::sync::Arc::new(move |argv| {
        sink.lock().unwrap().push(argv);
        Box::pin(async { Ok(()) })
    }));
    let sink = recorded.clone();
    app.set_hollywood_runner(std::sync::Arc::new(move |argv| {
        sink.lock().unwrap().push(argv.clone());
        Box::pin(async { Ok(String::new()) })
    }));
    app.area = (120, 36);
    alt_y(&mut app);
    app.hollywood_select(Target::Role("acme-shop".into(), "producer".into()));

    key(&mut app, hc_vt::Key::Char('x'));
    let Some(crate::studio_dialog::StudioDialog::Confirm(d)) = &app.studio_dialog else {
        panic!("expected the ClearAttention confirm dialog");
    };
    assert!(
        matches!(
            &d.for_,
            crate::studio_dialog::ConfirmFor::ClearAttention { seq: 19, .. }
        ),
        "{:?}",
        d.body
    );
    assert!(d.body.contains("launch refused"), "{}", d.body);

    key(&mut app, hc_vt::Key::Char('y'));
    let want: Vec<String> = [
        "attention",
        "clear",
        "19",
        "--studio",
        "acme-shop",
        "--as",
        "user",
    ]
    .map(String::from)
    .to_vec();
    assert!(
        recorded.lock().unwrap().contains(&want),
        "{:?}",
        recorded.lock().unwrap()
    );
}

/// H-26: when a prompt disappears before `y`/`d` is pressed (e.g. from an open
/// Peek window or stale target), or when the role holds a non-prompt attention,
/// `hollywood_prompt_decision` shows `"Prompt already cleared"` instead of
/// falling through into `StudioDialog::DirOverride`.
#[tokio::test]
async fn hollywood_prompt_decision_shows_notice_instead_of_dir_override_when_prompt_gone() {
    let mut app = app_with_prompt();
    let (recorded, runner) = recorder();
    app.set_hollywood_runner(runner);
    app.area = (120, 24);
    alt_y(&mut app);
    app.hollywood_select(Target::Prompt("acme-shop".into(), "producer".into()));
    key(&mut app, hc_vt::Key::Char('p'));
    assert!(app.peek.is_some(), "peek opened while prompt was live");

    // Prompt clears elsewhere before user presses `y` in the peek window.
    let cleared = summary_json();
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value: cleared,
            version: 2,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();

    key(&mut app, hc_vt::Key::Char('y'));
    assert!(app.peek.is_none(), "peek closes after y");
    assert!(
        app.studio_dialog.is_none(),
        "cleared prompt must never open DirOverride"
    );
    assert!(recorded.lock().unwrap().is_empty());
    assert_eq!(
        app.notice.as_ref().map(|n| n.title.as_str()),
        Some("Prompt already cleared")
    );

    // Missing role (`found == None`) also shows "Prompt already cleared".
    app.notice = None;
    app.hollywood_prompt_decision(&StudioKey::local("acme-shop"), "no-such-role", true);
    assert!(app.studio_dialog.is_none());
    assert_eq!(
        app.notice.as_ref().map(|n| n.title.as_str()),
        Some("Prompt already cleared")
    );

    // Non-prompt attention (`launch refused`) also shows "Prompt already cleared".
    let mut non_prompt = summary_json();
    non_prompt["studios"][0]["roles"][0]["attention"] = "launch refused".into();
    non_prompt["studios"][0]["roles"][0]["attention_class"] = "needs_you".into();
    non_prompt["studios"][0]["roles"][0]["attention_seq"] = 19.into();
    non_prompt["studios"][0]["roles"][0]["attention_user"] = false.into();
    app.view.documents_mut().insert(
        doc_key(),
        Document {
            value: non_prompt,
            version: 3,
            ..Document::default()
        }
        .into(),
    );
    app.reconcile_published_view();
    app.notice = None;
    app.hollywood_prompt_decision(&StudioKey::local("acme-shop"), "producer", false);
    assert!(app.studio_dialog.is_none());
    assert_eq!(
        app.notice.as_ref().map(|n| n.title.as_str()),
        Some("Prompt already cleared")
    );
}
