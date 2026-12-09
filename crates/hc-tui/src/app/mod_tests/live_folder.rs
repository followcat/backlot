//! New tabs and workspaces open where the focused terminal works now, as
//! the reference's `focused_pane_cwd_in_workspace` and
//! `resolved_new_workspace_cwd_from_tab` do — not where its space started.
use super::*;

/// A focused shell hc-tui started in `/home/user/dotfiles`, now in
/// `live` when given.
fn moved_shell(live: Option<&str>) -> App {
    let mut shell = crate::sidebar::fixture::term("t1");
    shell.pid = Some(1);
    shell.cwd = "/home/user/dotfiles".into();
    shell.labels.insert("herdr.space".into(), "s1".into());
    shell.labels.insert("herdr.tab".into(), "tab1".into());
    shell.foreground = live.map(|cwd| hc_proto::terminal::Foreground {
        pid: 100,
        name: "zsh".into(),
        argv: vec!["-zsh".into()],
        cwd: cwd.into(),
    });
    let mut app = app_with_terms(vec![shell]);
    app.focused = Some("t1".into());
    app.refresh_projection();
    app
}

#[tokio::test]
async fn a_new_tab_opens_where_the_focused_terminal_works_now() {
    let app = moved_shell(Some("/home/user/jayrome-website"));
    let creation = app.creation(None, false).unwrap();
    assert_eq!(
        creation.params.cwd.as_deref(),
        Some("/home/user/jayrome-website")
    );
}

#[tokio::test]
async fn a_new_tab_opens_in_the_launch_folder_when_no_live_folder_is_known() {
    for live in [None, Some("")] {
        let app = moved_shell(live);
        let creation = app.creation(None, false).unwrap();
        assert_eq!(creation.params.cwd.as_deref(), Some("/home/user/dotfiles"));
    }
}

#[tokio::test]
async fn a_new_workspace_opens_and_is_named_where_the_focused_terminal_works_now() {
    let app = moved_shell(Some("/home/user/jayrome-website"));
    let (creation, suggested) = app.workspace_creation().unwrap();
    assert_eq!(
        creation.params.cwd.as_deref(),
        Some("/home/user/jayrome-website")
    );
    assert_eq!(suggested, "jayrome-website");
}

#[tokio::test]
async fn a_new_workspace_falls_back_to_the_focused_workspace_folder() {
    for live in [None, Some("")] {
        let app = moved_shell(live);
        let (creation, suggested) = app.workspace_creation().unwrap();
        assert_eq!(creation.params.cwd.as_deref(), Some("/home/user/dotfiles"));
        assert_eq!(suggested, "dotfiles");
    }
}

/// The stored tab of a still-live previous generation is stale: a split of
/// the re-formed folder space mints a fresh tab in the same stored space.
#[tokio::test]
async fn a_split_in_a_reformed_folder_space_avoids_the_live_previous_generations_tab() {
    use super::image_paste::{core_id, operations, settle};
    use crate::sidebar::fixture::agent;
    use crate::testcore;
    use serde_json::{Value, json};
    use std::collections::BTreeMap;

    let mut old = agent("t1", "working");
    old.labels.insert("herdr.space".into(), "agreed".into());
    old.labels.insert("herdr.tab".into(), "stored-tab".into());
    let parent = agent("t3", "working");
    let mut app = app_with_terms(vec![old, parent]);
    app.open_attach = Arc::new(|_| Box::pin(std::future::pending()));
    app.pane = pane::Pane::new(app.pane_tx.clone(), app.open_attach.clone());
    app.focused = Some("t3".into());

    let cwd = "/home/user/proj";
    let workspace_id = format!("cwd:{}:{cwd}", cwd.len());
    let tab_id = format!("{workspace_id}/tab:!default");
    let stored = json!({
        "schema": 1,
        "adoptions": {
            crate::project::layout_key(None, &workspace_id): crate::structure::Adoption {
                space: "agreed".into(),
                name: "proj".into(),
                tabs: BTreeMap::from([(
                    crate::project::layout_key(None, &tab_id),
                    "stored-tab".into(),
                )]),
                ..Default::default()
            }
        }
    });
    app.view.documents_mut().insert(
        hc_proto::watch::DocKey {
            machine: None,
            name: "hc-tui".into(),
        },
        Arc::new(hc_proto::watch::Document {
            value: stored.clone(),
            version: 1,
            ..Default::default()
        }),
    );
    app.refresh_projection();

    let mut rx = operations(&mut app);
    core_id(&mut app, "core-fake-1");
    let server = tokio::spawn(async move {
        let mut core = rx.recv().await.unwrap();
        core.read_hello().await;
        core.answer_hello(
            true,
            &[
                "terminal.get",
                "terminal.label",
                "doc.get",
                "doc.set",
                "terminal.keep",
                "terminal.run",
            ],
            &[],
        )
        .await;
        let mut doc = stored;
        let mut version = 1u64;
        let mut calls: Vec<(String, Value)> = Vec::new();
        while let Some(frame) = core.try_read_frame().await {
            if frame.channel != 0 || frame.kind != hc_proto::frame::Kind::Data {
                continue;
            }
            let req: Value = serde_json::from_slice(&frame.payload).unwrap();
            let method = req["method"].as_str().unwrap_or("").to_owned();
            let params = req["params"].clone();
            let result = match method.as_str() {
                "doc.get" => json!({"value": doc, "version": version}),
                "doc.set" => {
                    doc = params["value"].clone();
                    version += 1;
                    json!({"version": version})
                }
                "terminal.get" => {
                    let mut term = testcore::minimal_terminal();
                    term["address"] = json!("t3");
                    term
                }
                "terminal.run" => {
                    let mut term = testcore::minimal_terminal();
                    term["address"] = json!("t9");
                    term["labels"] = params["labels"].clone();
                    term
                }
                _ => json!({}),
            };
            core.reply(&req["id"], result).await;
            calls.push((method, params));
        }
        (calls, doc)
    });

    let creation = app
        .creation(Some(true), false)
        .expect("a split is possible");
    assert!(creation.promotion.is_some(), "the folder space is promoted");
    app.submit_action(crate::operations::Action::Create(Box::new(creation)));
    settle(&mut app).await;
    app.operations.take();
    let (calls, doc) = server.await.unwrap();

    let run = &calls
        .iter()
        .find(|(method, _)| method == "terminal.run")
        .expect("a terminal.run")
        .1;
    let parent_labels = &calls
        .iter()
        .find(|(method, p)| method == "terminal.label" && p["terminal"] == "t3")
        .expect("t3 terminal.label")
        .1["labels"];
    assert_eq!(parent_labels["herdr.space"], "agreed");
    assert_ne!(parent_labels["herdr.tab"], "stored-tab");
    assert!(
        parent_labels["herdr.tab"]
            .as_str()
            .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
    );
    assert_eq!(run["labels"]["herdr.space"], "agreed");
    assert_eq!(run["labels"]["herdr.tab"], parent_labels["herdr.tab"]);
    let adoption = doc["adoptions"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    assert_eq!(adoption["space"], "agreed");
    assert!(
        adoption["tabs"]
            .as_object()
            .unwrap()
            .values()
            .any(|tab| tab == &parent_labels["herdr.tab"])
    );
}
