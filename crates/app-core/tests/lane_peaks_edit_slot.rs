//! On a server, drawing a lane whose clips need a new flattened copy is
//! work on audio, so it waits its turn for an edit slot like the agent's
//! tools (#1340): moving clips with a tool that skips the slot cannot set
//! off decodes that skip the line. A drawing already made takes none. Its
//! own test binary, because the server's slots are set once per process.

use std::time::Duration;

use app_core::commands::tracks::get_lane_peaks;
use app_core::host::{Host, HostDirs, HostError};
use app_core::open_project::open_project_with;
use app_core::state::Workspace;
use tools::edit_slot::{configure_server, EditSlot, EditSlots, BUSY};

/// A host that does nothing: drawing a lane asks it for nothing.
struct NoHost;

impl Host for NoHost {
    fn emit(&self, _event: &str, _payload: serde_json::Value) {}
    fn grant_read_dir(&self, _dir: &std::path::Path) {}
    fn grant_read_file(&self, _file: &std::path::Path) {}
    fn open_url(&self, _url: &str) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }
    fn dirs(&self) -> HostDirs {
        HostDirs::default()
    }
}

/// A one-second silent mono 8 kHz WAV.
fn write_wav(path: &std::path::Path) {
    let frames: u32 = 8_000;
    let data = frames * 2;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&8_000u32.to_le_bytes());
    b.extend_from_slice(&16_000u32.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    b.resize(44 + data as usize, 0);
    std::fs::write(path, b).unwrap();
}

fn clip(source: &std::path::Path, start_in_track: u64, source_offset: u64) -> session::Clip {
    session::Clip {
        source_path: source.to_path_buf(),
        start_in_track,
        source_offset,
        length: 4_000,
        content_hash: None,
        time_stretch_factor: None,
        pitch_shift_semitones: None,
        beat_grid: None,
        volume_envelope: Vec::new(),
        volume_envelope_frames: session::EnvelopeFrames::default(),
    }
}

/// A project whose one track is cut into two clips with a gap, so drawing
/// it needs a flattened copy.
fn workspace_with_a_cut_track(dir: &std::path::Path) -> Workspace {
    let ws = Workspace::new();
    open_project_with(&ws, dir.join("project"), |_, _| {}).expect("a new project opens");
    let source = dir.join("project").join("in.wav");
    write_wav(&source);
    let handle = ws.store_handle().unwrap();
    let mut store = handle.lock().unwrap();
    let mut state = session::SessionState {
        tracks: Vec::new(),
        bus_routing: session::BusGraph::default(),
        master_chain: Vec::new(),
        tempo_map: session::TempoMap::default(),
        key_map: None,
        transcript: None,
        sample_rate: 8_000,
        length_samples: 0,
        annotations: Vec::new(),
        sync_lock: false,
    };
    state.tracks.push(session::Track {
        id: session::TrackId::new(),
        name: "Voice".into(),
        clips: vec![clip(&source, 0, 0), clip(&source, 6_000, 4_000)],
        gain_db: 0.0,
        pan: 0.0,
        muted: false,
        soloed: false,
        sends: Vec::new(),
        effects: Vec::new(),
    });
    store
        .append(session::SessionNode {
            id: session::NodeId([0u8; 32]),
            parent: None,
            created_at: chrono::Utc::now(),
            label: Some("cut".into()),
            reasoning: None,
            state,
            op: None,
        })
        .unwrap();
    drop(store);
    ws
}

#[test]
fn a_new_lane_drawing_waits_for_a_slot_and_a_made_one_does_not() {
    assert!(configure_server(EditSlots::new(
        1,
        4,
        Duration::from_millis(300)
    )));
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace_with_a_cut_track(dir.path());

    // Every slot is held by someone else's edit for longer than a call may
    // wait: the drawing is refused as busy, and wrote no copy.
    let other = std::thread::spawn(|| {
        let slot = EditSlot::for_command("someone else's edit").unwrap();
        assert!(slot.holds());
        std::thread::sleep(Duration::from_millis(900));
        drop(slot);
    });
    std::thread::sleep(Duration::from_millis(100));
    let refused = get_lane_peaks(&ws, &NoHost, 0, 100, 0.0, 1e9).unwrap_err();
    assert!(refused.to_string().contains(BUSY), "{refused}");
    let project = dir.path().join("project");
    let source = project.join("in.wav");
    let copy = tools::flattened_track_path(
        &project,
        &[clip(&source, 0, 0), clip(&source, 6_000, 4_000)],
    );
    assert!(!copy.exists(), "a refused drawing writes no copy");
    other.join().unwrap();

    // With the slot free it is drawn, and the slot is given back.
    let first = get_lane_peaks(&ws, &NoHost, 0, 100, 0.0, 1e9).unwrap();
    // Half a second, a quarter-second gap, half a second: 1.25 s.
    assert_eq!(first.duration_sec, 1.25);
    assert!(copy.exists());
    assert_eq!(tools::edit_slot::server().unwrap().state().running, 0);

    // Drawn already: asked again while every slot is held, it is answered
    // at once from what was made.
    let held = EditSlot::for_command("someone else's edit").unwrap();
    let again = std::thread::scope(|s| {
        s.spawn(|| get_lane_peaks(&ws, &NoHost, 0, 100, 0.0, 1e9))
            .join()
            .unwrap()
    })
    .unwrap();
    assert_eq!(again.peaks, first.peaks);
    drop(held);
}
