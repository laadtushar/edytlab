//! On the desktop nothing about drawing a lane changed with #1356 and
//! #1369: with no server slots, drawing takes no slot, no edit meter in
//! scope is asked or charged, and a lane copy made under a render meter is
//! charged as #1284 made it. Its own test binary, because a server's slots,
//! once set, are set for the whole process.

use std::sync::{Arc, Mutex};

use app_core::commands::tracks::get_lane_peaks;
use app_core::host::{Host, HostDirs, HostError};
use app_core::open_project::open_project_with;
use app_core::state::Workspace;
use tools::edit_slot::{EditMeter, EditSlot};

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

/// Render seconds charged.
#[derive(Default)]
struct Renders(Mutex<f64>);

impl audio_engine::meter::RenderMeter for Renders {
    fn check(&self) -> Result<(), String> {
        Ok(())
    }
    fn left(&self) -> Option<f64> {
        None
    }
    fn record(&self, secs: f64) {
        *self.0.lock().unwrap() += secs;
    }
    fn stopped(&self, _left: f64) -> String {
        String::new()
    }
}

const OUT: &str = "editing limit reached for today: 0 of 30 minutes left; \
                   it resets at midnight UTC";

/// A day's editing seconds, `budget` and a drawing grace of ten minutes.
struct Minutes {
    budget: f64,
    used: Mutex<f64>,
    asked: Mutex<usize>,
}

impl Minutes {
    fn new(budget: f64, used: f64) -> Arc<Self> {
        Arc::new(Self {
            budget,
            used: Mutex::new(used),
            asked: Mutex::new(0),
        })
    }
    fn used(&self) -> f64 {
        *self.used.lock().unwrap()
    }
}

impl EditMeter for Minutes {
    fn check(&self) -> Result<(), String> {
        *self.asked.lock().unwrap() += 1;
        if self.used() < self.budget {
            Ok(())
        } else {
            Err(OUT.into())
        }
    }
    fn check_drawing(&self) -> Result<(), String> {
        *self.asked.lock().unwrap() += 1;
        if self.used() < self.budget + 600.0 {
            Ok(())
        } else {
            Err(OUT.into())
        }
    }
    fn record(&self, secs: f64) {
        *self.used.lock().unwrap() += secs;
    }
}

/// `ws` metered as the server meters a user's workspace.
fn metered(ws: &Workspace, minutes: &Arc<Minutes>) -> Arc<Renders> {
    let renders = Arc::new(Renders::default());
    ws.set_render_meter(renders.clone());
    let edit: Arc<dyn EditMeter> = minutes.clone();
    ws.dispatcher.lock().unwrap().set_edit_meter(edit);
    renders
}

/// Drawing track 0 as a command does, in the workspace's command scope.
fn draw(ws: &Workspace) -> Result<tools::LaneWindow, app_core::error::CommandError> {
    ws.in_command_scope(|| get_lane_peaks(ws, &NoHost, 0, 100, 0.0, 1e9))
}

#[test]
fn on_the_desktop_drawing_takes_no_slot_and_charges_as_before() {
    assert!(tools::edit_slot::server().is_none());
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace_with_a_cut_track(dir.path());
    // Even a user out of editing minutes, were a meter in scope.
    let minutes = Minutes::new(60.0, 10_000.0);
    let renders = metered(&ws, &minutes);

    let drawn = draw(&ws).unwrap();
    assert_eq!(drawn.duration_sec, 1.25);
    assert_eq!(*minutes.asked.lock().unwrap(), 0, "no meter is asked");
    assert_eq!(minutes.used(), 10_000.0, "nor charged");
    assert!(
        *renders.0.lock().unwrap() > 0.0,
        "the copy charged its render time as #1284 did"
    );

    let edit: Arc<dyn EditMeter> = minutes.clone();
    tools::edit_slot::scoped_meter(Some(&edit), || {
        let slot = EditSlot::for_command("draw").unwrap();
        assert!(!slot.holds());
        assert!(!tools::edit_slot::paid_by_editing_time());
    });
}
