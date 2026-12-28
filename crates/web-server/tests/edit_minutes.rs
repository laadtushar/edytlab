//! Editing minutes on the server (#1340): a tool that works on audio holds
//! an edit slot and its seconds count against the user's day; once they
//! are used up the next is refused with a plain sentence that says when
//! the day resets, and nothing is changed. A user with no editing time
//! left can still open, draw, undo, play, export and delete, and load what
//! they just uploaded once (its import was charged, #1356); a load is
//! otherwise charged and refused like any edit. Its own test binary, because the
//! server's slots are set once per process, as `edytlab-server` sets them
//! at start.

mod support;

use std::path::Path;
use std::sync::Arc;

use axum::http::StatusCode;
use serde_json::json;
use tower::ServiceExt;
use web_server::policy::UPLOADED;
use web_server::registry::{Limits, WorkspaceRegistry};
use web_server::routes::router;
use web_server::usage::{Budgets, Meter, UsageLedger};
use web_server::AppState;

/// A one-second mono WAV at 48 kHz, as an upload would leave it.
fn wav(path: &Path) {
    let samples: Vec<f32> = (0..48_000).map(|i| (i as f32 * 0.01).sin() * 0.5).collect();
    audio_engine::write_wav(&samples, 48_000, 1, path).unwrap();
}

fn tracks(dir: &Path) -> usize {
    let store = session::Store::open(dir).unwrap();
    store
        .head()
        .map_or(0, |head| store.get(head).unwrap().state.tracks.len())
}

/// Runs `tool` with `args` through the workspace's own dispatcher, as a
/// chat turn's tool call runs, in the command scope that carries the
/// user's editing meter.
fn run_tool(state: &AppState, tool: &str, args: serde_json::Value) -> tools::ToolResult {
    let lease = state.registry.existing(support::OWNER).expect("open");
    let ws = lease.workspace();
    ws.in_command_scope(|| {
        let handle = ws.store_handle().expect("a project");
        let mut store = handle.lock().unwrap();
        let dispatcher = ws.dispatcher.lock().unwrap();
        let mut clipboard = None;
        let mut ctx = tools::ToolContext {
            store: &mut store,
            user_message: "",
            clipboard: &mut clipboard,
            allowed_tools: None,
        };
        dispatcher.invoke(tool, args, &mut ctx).expect("ran")
    })
}

#[tokio::test]
async fn editing_time_is_counted_and_a_user_out_of_it_can_still_open_play_undo_export_delete_and_load_an_upload_once(
) {
    assert!(tools::edit_slot::configure_server(
        tools::edit_slot::EditSlots::new(
            1,
            tools::edit_slot::DEFAULT_MAX_WAITING,
            tools::edit_slot::DEFAULT_MAX_WAIT,
        )
    ));
    let project = support::project();
    let store = project.path().join(UPLOADED);
    std::fs::create_dir_all(&store).unwrap();
    let one = store.join("0a1b2c3d4.wav");
    wav(&one);
    // The ledger is the registry's too, as `edytlab-server` wires it, so
    // each workspace it makes carries the user's editing meter.
    let ledger = Arc::new(UsageLedger::new(
        Budgets {
            edit: Some(60.0),
            download: None,
            ..Budgets::default()
        },
        None,
    ));
    let registry = WorkspaceRegistry::new(Limits::default(), None).with_usage(Arc::clone(&ledger));
    let mut state = AppState::new(Arc::new(registry));
    state.dev_user = Some(support::OWNER.into());
    state.uploads_dir = project.path().parent().unwrap().join(format!(
        "uploads-{}",
        project.path().file_name().unwrap().to_string_lossy()
    ));
    state.usage = ledger;
    support::open(&state, support::OWNER, project.path());
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;

    // A load decodes its file: it is charged like any edit.
    let (status, body) = support::invoke(
        &app,
        &cookie,
        "batch_load",
        json!({ "paths": [one.to_str().unwrap()] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["failures"], json!([]), "{body}");
    assert_eq!(tracks(project.path()), 1);
    let after_load = state.usage.used(support::OWNER, Meter::Edit);
    assert!(after_load > 0.0, "the load's time was not counted");
    let (_, head) = support::invoke(&app, &cookie, "get_session_head", json!({})).await;
    let loaded = head.as_str().expect("a head id").to_owned();

    // An edit on audio is charged the time it held its slot.
    let edited = run_tool(
        &state,
        "normalize",
        json!({"track": 0, "target_dbfs": -1.0}),
    );
    assert!(matches!(edited, tools::ToolResult::Ok(_)), "{edited:?}");
    let used = state.usage.used(support::OWNER, Meter::Edit);
    assert!(used > after_load, "the edit's time was not counted");

    // The day's time used up: the next edit is refused, with when it resets.
    state.usage.record(support::OWNER, Meter::Edit, 60.0);
    let refused = run_tool(
        &state,
        "normalize",
        json!({"track": 0, "target_dbfs": -3.0}),
    );
    let tools::ToolResult::Error(error) = refused else {
        panic!("an edit past the day's time ran: {refused:?}");
    };
    assert!(
        error.starts_with("editing limit reached for today")
            && error.contains("it resets at midnight UTC"),
        "{error}"
    );
    assert_eq!(state.usage.status(support::OWNER)["editing"]["left"], 0.0);

    // With none left: a file already in the project is not loaded again,
    // and the refusal says when the day resets.
    let (status, body) = support::invoke(
        &app,
        &cookie,
        "batch_load",
        json!({ "paths": [one.to_str().unwrap()] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let refusal = body["failures"][0].to_string();
    assert!(
        refusal.contains("editing limit reached for today")
            && refusal.contains("it resets at midnight UTC"),
        "{body}"
    );
    assert_eq!(tracks(project.path()), 1);

    // But what they just uploaded loads, once.
    let (status, uploaded) =
        support::upload(&app, &cookie, "take.wav", support::wav_bytes(1)).await;
    assert_eq!(status, StatusCode::CREATED, "{uploaded}");
    let two: serde_json::Value = serde_json::from_str(&uploaded).unwrap();
    let two = two["path"].as_str().expect("the upload's path").to_owned();
    let (status, body) =
        support::invoke(&app, &cookie, "batch_load", json!({ "paths": [two] })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["failures"], json!([]), "{body}");
    assert_eq!(tracks(project.path()), 2, "the upload was loaded");
    let (_, body) = support::invoke(&app, &cookie, "batch_load", json!({ "paths": [two] })).await;
    assert!(
        body["failures"][0]
            .to_string()
            .contains("it resets at midnight UTC"),
        "a second load of it is refused: {body}"
    );
    assert_eq!(tracks(project.path()), 2);

    // Listing and drawing, undo, export, playing the file and deleting a
    // track all still work.
    for (name, args) in [
        ("list_tracks", json!({})),
        (
            "get_lane_peaks",
            json!({"track": 0, "perSec": 25, "startSec": 0.0, "endSec": 60.0}),
        ),
        ("set_head_to", json!({"nodeId": loaded})),
        (
            "render_range",
            json!({"nodeId": loaded, "startSec": 0.0, "endSec": 1.0, "outPath": "exports/take.wav"}),
        ),
        ("remove_track", json!({"track": 0})),
    ] {
        let (status, body) = support::invoke(&app, &cookie, name, args).await;
        assert_eq!(status, StatusCode::OK, "{name} at zero minutes: {body}");
    }
    let res = app
        .clone()
        .oneshot(
            axum::http::Request::get(format!(
                "/api/file?p={}",
                one.to_string_lossy().replace('/', "%2F")
            ))
            .header(axum::http::header::COOKIE, &cookie)
            .body(axum::body::Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        res.status(),
        StatusCode::OK,
        "playing the file at zero minutes"
    );
    let line = tools::edit_slot::server().unwrap().state();
    assert_eq!(
        (line.running, line.waiting),
        (0, 0),
        "every slot was given back"
    );
}
