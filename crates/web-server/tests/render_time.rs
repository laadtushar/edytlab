//! Render time on the server (#1376): a render is charged the time it
//! works, and one that runs through what was left of the day is stopped
//! partway and answered 429 with a sentence that says so and when the day
//! resets, leaving no export and nothing in the preview cache. With nothing
//! left, a render is refused before it starts.

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use axum::http::StatusCode;
use serde_json::json;
use web_server::policy::UPLOADED;
use web_server::registry::{Limits, WorkspaceRegistry};
use web_server::routes::router;
use web_server::usage::{Budgets, Meter, UsageLedger};
use web_server::AppState;

const RATE: u32 = 48_000;
const SECS: u64 = 120;

/// Puts a node on `project` that is costly to render for its length, in
/// the shape of the security review's worst case (#1376): stacked clips and
/// long limiter chains on every track, sent to a bus. Answers its id.
fn heavy_head(project: &Path) -> String {
    let store_dir = project.join(UPLOADED);
    std::fs::create_dir_all(&store_dir).unwrap();
    let source = store_dir.join("voice.wav");
    let frames = u64::from(RATE) * SECS;
    let samples: Vec<f32> = (0..frames).map(|i| (i as f32 * 0.03).sin() * 0.5).collect();
    audio_engine::write_wav(&samples, RATE, 1, &source).unwrap();
    let limiters = |n: usize| -> Vec<session::EffectInstance> {
        (0..n)
            .map(|_| session::EffectInstance {
                kind: "limiter".into(),
                params: json!({"ceiling_db": -20.0}),
                bypassed: false,
            })
            .collect()
    };
    let bus = session::Bus {
        id: uuid::Uuid::from_u128(1),
        name: "bus".into(),
        effects: limiters(4),
    };
    let tracks = (0..8)
        .map(|n| session::Track {
            id: session::TrackId::new(),
            name: format!("track {n}"),
            clips: (0..4)
                .map(|_| session::Clip {
                    source_path: source.clone(),
                    start_in_track: 0,
                    source_offset: 0,
                    length: frames,
                    content_hash: None,
                    time_stretch_factor: None,
                    pitch_shift_semitones: None,
                    beat_grid: None,
                    volume_envelope: Vec::new(),
                    volume_envelope_frames: session::EnvelopeFrames::default(),
                })
                .collect(),
            gain_db: -20.0,
            pan: 0.0,
            muted: false,
            soloed: false,
            effects: limiters(8),
            sends: vec![session::Send {
                bus_id: bus.id,
                level_db: -6.0,
            }],
        })
        .collect();
    let mut store = session::Store::open(project).unwrap();
    let parent = store.head();
    // The store names the node by its state.
    let node = session::SessionNode {
        id: session::NodeId([0u8; 32]),
        parent,
        created_at: chrono::Utc::now(),
        label: Some("heavy".into()),
        reasoning: None,
        state: session::SessionState {
            tracks,
            bus_routing: session::BusGraph { buses: vec![bus] },
            master_chain: limiters(4),
            tempo_map: session::TempoMap::default(),
            key_map: None,
            transcript: None,
            sample_rate: RATE,
            length_samples: frames,
            annotations: Vec::new(),
            sync_lock: false,
        },
        op: None,
    };
    store.append(node).unwrap().to_string()
}

/// Every WAV and staging file under `dir` but the uploaded source.
fn written(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().and_then(|n| n.to_str()) != Some("voice.wav")
                && path
                    .extension()
                    .is_some_and(|e| e == "wav" || e == "partial")
            {
                out.push(path);
            }
        }
    }
    out
}

fn server(project: &Path, ledger: &Arc<UsageLedger>) -> AppState {
    let registry = WorkspaceRegistry::new(Limits::default(), None).with_usage(Arc::clone(ledger));
    let mut state = AppState::new(Arc::new(registry));
    state.dev_user = Some(support::OWNER.into());
    state.usage = Arc::clone(ledger);
    support::open(&state, support::OWNER, project);
    state
}

#[tokio::test]
async fn a_render_that_runs_out_partway_is_stopped_and_leaves_nothing() {
    let project = support::project();
    let node = heavy_head(project.path());
    // A minute a day, all but half a second of it used.
    let ledger = Arc::new(UsageLedger::new(
        Budgets {
            render: Some(60.0),
            ..Budgets::default()
        },
        None,
    ));
    ledger.record(support::OWNER, Meter::Render, 59.5);
    let state = server(project.path(), &ledger);
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;

    let t = Instant::now();
    let (status, body) = support::invoke(
        &app,
        &cookie,
        "render_range",
        json!({ "nodeId": node, "startSec": 0.0, "endSec": SECS as f64, "outPath": "exports/mix.wav" }),
    )
    .await;
    let took = t.elapsed().as_secs_f64();
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["limit"], "render", "{body}");
    assert!(body["resetsAt"].is_string(), "{body}");
    assert_eq!(
        body["error"],
        "render limit reached for today: this render was stopped partway, when it had used \
         the last 1 second of your 1 minute of render time; it resets at midnight UTC",
    );
    let used = ledger.used(support::OWNER, Meter::Render);
    assert!(used >= 60.0, "the time it ran is charged: {used}");
    assert!(
        took < 30.0,
        "stopped {took:.1} s in, with half a second left"
    );
    assert_eq!(
        written(project.path()),
        Vec::<PathBuf>::new(),
        "no export, no partial"
    );

    // With the day used, the next render is refused before it starts.
    let (status, body) =
        support::invoke(&app, &cookie, "render_preview", json!({ "node": node })).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(
        body["error"],
        "render limit reached for today: the 1 minute is used; it resets at midnight UTC"
    );
    assert_eq!(
        written(project.path()),
        Vec::<PathBuf>::new(),
        "nothing cached"
    );
}

#[tokio::test]
async fn a_preview_stopped_partway_leaves_the_cache_empty_and_a_render_with_time_is_charged_its_time(
) {
    let project = support::project();
    let node = heavy_head(project.path());
    let ledger = Arc::new(UsageLedger::new(
        Budgets {
            render: Some(60.0),
            ..Budgets::default()
        },
        None,
    ));
    ledger.record(support::OWNER, Meter::Render, 59.5);
    let state = server(project.path(), &ledger);
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;
    let (status, body) =
        support::invoke(&app, &cookie, "render_preview", json!({ "node": node })).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("stopped partway"),
        "{body}"
    );
    assert_eq!(
        written(project.path()),
        Vec::<PathBuf>::new(),
        "nothing cached"
    );

    // A short export of the same project with the day's time ahead is
    // charged the time it took, not the two seconds it holds.
    let roomy = support::project();
    let node = heavy_head(roomy.path());
    let ledger = Arc::new(UsageLedger::new(Budgets::default(), None));
    let state = server(roomy.path(), &ledger);
    let app = router(state.clone());
    let cookie = support::sign_in(&app).await;
    let t = Instant::now();
    let (status, body) = support::invoke(
        &app,
        &cookie,
        "render_range",
        json!({ "nodeId": node, "startSec": 0.0, "endSec": 2.0, "outPath": "exports/short.wav" }),
    )
    .await;
    let took = t.elapsed().as_secs_f64();
    assert_eq!(status, StatusCode::OK, "{body}");
    let used = ledger.used(support::OWNER, Meter::Render);
    assert!(
        used > 0.0 && used <= took,
        "charged {used} s of a {took} s call"
    );
    assert!(roomy.path().join("exports").join("short.wav").is_file());
}
