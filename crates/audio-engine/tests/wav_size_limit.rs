//! A render too long for a WAV's `u32` sizes is refused before anything is
//! written.

use std::cell::Cell;

use audio_engine::{render_state_range_to_wav_cancellable, Error, TimeRange};
use session::{BusGraph, Clip, SessionState, TempoMap, Track, TrackId};

#[test]
fn a_render_past_4_gib_is_refused_before_it_writes() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src.wav");
    audio_engine::write_wav(&[0.25; 64], 48_000, 1, &src).unwrap();
    // Three billion frames of 16-bit mono is 6 GB.
    let start = 3_000_000_000_u64;
    let state = SessionState {
        tracks: vec![Track {
            id: TrackId::new(),
            name: "late".into(),
            clips: vec![Clip {
                source_path: src,
                start_in_track: start,
                source_offset: 0,
                length: 64,
                content_hash: None,
                time_stretch_factor: None,
                pitch_shift_semitones: None,
                beat_grid: None,
                volume_envelope: Vec::new(),
                volume_envelope_frames: session::EnvelopeFrames::default(),
            }],
            gain_db: 0.0,
            pan: 0.0,
            muted: false,
            soloed: false,
            effects: Vec::new(),
            sends: Vec::new(),
        }],
        bus_routing: BusGraph::default(),
        master_chain: Vec::new(),
        tempo_map: TempoMap::default(),
        key_map: None,
        transcript: None,
        sample_rate: 48_000,
        length_samples: start + 64,
        annotations: Vec::new(),
        sync_lock: false,
    };
    let out = dir.path().join("out.wav");
    // Stops a render that was let start long before it fills the disk.
    let asked = Cell::new(0);
    let result = render_state_range_to_wav_cancellable(
        &state,
        &out,
        TimeRange {
            start_frame: 0,
            end_frame: start + 64,
        },
        &|| {
            asked.set(asked.get() + 1);
            asked.get() > 20
        },
    );
    assert!(matches!(result, Err(Error::WavTooLarge)), "{result:?}");
    assert!(!out.exists());
}
