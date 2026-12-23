//! Every tool that sizes its result from an argument checks the size before
//! it allocates (`tools::output_size`): an absurd value is refused with a
//! message instead of aborting the process, the edge itself is allowed, and a
//! refusal leaves the history as it was.
//!
//! The edge tests lower the ceiling on this thread to 10 s
//! (`output_size::with_ceiling`) so they never allocate 24 hours of audio.

use serde_json::json;
use tools::output_size::with_ceiling;
use tools::ToolResult;

#[path = "support/harness.rs"]
mod harness;
use harness::Session;

const RATE: u32 = 44_100;
const CEILING: f64 = 10.0;
const EDGE_FRAMES: u64 = 441_000;

/// One second of a mono sine at 44.1 kHz.
fn one_second() -> Session {
    Session::with_sine(RATE, 1)
}

fn track_frames(s: &Session, track: usize) -> u64 {
    s.state().tracks[track]
        .clips
        .iter()
        .map(|c| c.start_in_track + c.length)
        .max()
        .unwrap_or(0)
}

/// `tool` with `args` is refused with a message naming the ceiling, and the
/// session gains no node.
fn refused(s: &mut Session, tool: &str, args: serde_json::Value) -> String {
    let (head, count) = (s.head(), s.node_count());
    let msg = s.err(tool, args);
    assert_eq!(s.head(), head, "{tool}: a refusal must not move the head");
    assert_eq!(
        s.node_count(),
        count,
        "{tool}: a refusal must append nothing"
    );
    msg
}

fn names_the_ceiling(msg: &str, ceiling: &str) {
    assert!(
        msg.contains(&format!("the longest this editor makes is {ceiling}"))
            || msg.contains(&format!("the longest track this editor makes is {ceiling}")),
        "{msg}"
    );
}

#[test]
fn insert_silence() {
    let mut s = one_second();
    let msg = refused(
        &mut s,
        "insert_silence",
        json!({"track":0,"at":0.0,"duration":1.0e6}),
    );
    names_the_ceiling(&msg, "24 h 0 min");
    assert!(msg.contains("11 days"), "{msg}");
    refused(
        &mut s,
        "insert_silence",
        json!({"track":0,"at":0.0,"duration":f64::MAX}),
    );
    with_ceiling(CEILING, || {
        refused(
            &mut s,
            "insert_silence",
            json!({"track":0,"at":0.5,"duration":9.0 + 2.0 / 44_100.0}),
        );
        s.ok("insert_silence", json!({"track":0,"at":0.5,"duration":9.0}));
    });
    assert_eq!(track_frames(&s, 0), EDGE_FRAMES);
}

#[test]
fn insert_silence_refuses_a_negative_duration_instead_of_writing_a_copy() {
    let mut s = one_second();
    let msg = refused(
        &mut s,
        "insert_silence",
        json!({"track":0,"at":0.0,"duration":-1.0}),
    );
    assert!(msg.contains("duration"), "{msg}");
}

#[test]
fn repeat_selection() {
    let mut s = one_second();
    let msg = refused(
        &mut s,
        "repeat_selection",
        json!({"track":0,"start_sec":0.0,"end_sec":1.0,"times":4_000_000_000u32}),
    );
    names_the_ceiling(&msg, "24 h 0 min");
    with_ceiling(CEILING, || {
        refused(
            &mut s,
            "repeat_selection",
            json!({"track":0,"start_sec":0.0,"end_sec":1.0,"times":10}),
        );
        s.ok(
            "repeat_selection",
            json!({"track":0,"start_sec":0.0,"end_sec":1.0,"times":9}),
        );
    });
    assert_eq!(track_frames(&s, 0), EDGE_FRAMES);
}

#[test]
fn change_speed() {
    let mut s = one_second();
    let msg = refused(&mut s, "change_speed", json!({"track":0,"factor":1.0e-6}));
    names_the_ceiling(&msg, "24 h 0 min");
    with_ceiling(CEILING, || {
        refused(&mut s, "change_speed", json!({"track":0,"factor":0.0999}));
        s.ok("change_speed", json!({"track":0,"factor":0.1}));
    });
    assert_eq!(track_frames(&s, 0), EDGE_FRAMES);
}

#[test]
fn time_stretch() {
    let mut s = one_second();
    let msg = refused(&mut s, "time_stretch", json!({"track":0,"factor":1.0e-6}));
    names_the_ceiling(&msg, "24 h 0 min");
    // A factor so large nothing is left would have written an empty track.
    let msg = refused(&mut s, "time_stretch", json!({"track":0,"factor":1.0e30}));
    assert!(msg.contains("less than one frame"), "{msg}");
    with_ceiling(CEILING, || {
        refused(&mut s, "time_stretch", json!({"track":0,"factor":0.0999}));
        s.ok("time_stretch", json!({"track":0,"factor":0.2}));
    });
    let frames = track_frames(&s, 0);
    assert!((220_000..=221_000).contains(&frames), "{frames}");
}

#[test]
fn resample_track() {
    let mut s = one_second();
    for rate in [4_000_000_000u32, 384_001] {
        let msg = refused(
            &mut s,
            "resample_track",
            json!({"track":0,"target_sample_rate":rate}),
        );
        assert!(msg.contains("between 1 and 384000 Hz"), "{msg}");
    }
    s.ok(
        "resample_track",
        json!({"track":0,"target_sample_rate":384_000}),
    );
    assert_eq!(track_frames(&s, 0), 384_000);
    // Seconds stay the same, so the ceiling counts a resample of a track
    // that is already at it as allowed.
    with_ceiling(1.0, || {
        s.ok(
            "resample_track",
            json!({"track":0,"target_sample_rate":48_000}),
        );
    });
}

#[test]
fn generate_tone_and_noise() {
    for tool in ["generate_tone", "generate_noise"] {
        let mut s = one_second();
        let args = |d: f64| json!({"frequency_hz":440.0,"duration_sec":d});
        let msg = refused(&mut s, tool, args(1.0e6));
        names_the_ceiling(&msg, "24 h 0 min");
        refused(&mut s, tool, args(f64::from(f32::MAX)));
        with_ceiling(CEILING, || {
            refused(&mut s, tool, args(10.001));
            s.ok(tool, args(10.0));
        });
        assert_eq!(track_frames(&s, 1), EDGE_FRAMES, "{tool}");
    }
}

#[test]
fn align_to_beat() {
    let mut s = one_second();
    let msg = refused(
        &mut s,
        "align_to_beat",
        json!({"track":0,"source_beats":[0.0,1.0],"beat_grid":[0.0,1.0e6]}),
    );
    names_the_ceiling(&msg, "24 h 0 min");
    with_ceiling(CEILING, || {
        refused(
            &mut s,
            "align_to_beat",
            json!({"track":0,"source_beats":[0.0,0.5],"beat_grid":[0.0,5.01]}),
        );
        s.ok(
            "align_to_beat",
            json!({"track":0,"source_beats":[0.0,0.5],"beat_grid":[0.0,5.0]}),
        );
    });
    // 0.5 s of grid to 5 s (ratio 10), and the 0.5 s tail at the same ratio:
    // exactly the 10 s edge.
    assert_eq!(track_frames(&s, 0), EDGE_FRAMES);
}

#[test]
fn paste_again_and_again_stops_at_the_ceiling() {
    let mut s = one_second();
    s.ok(
        "copy_region",
        json!({"track":0,"range":{"start_sec":0.0,"end_sec":1.0}}),
    );
    with_ceiling(CEILING, || {
        for _ in 0..9 {
            s.ok("paste_region", json!({"track":0,"at":0.0}));
        }
        let msg = refused(&mut s, "paste_region", json!({"track":0,"at":0.0}));
        names_the_ceiling(&msg, "10.0 s");
    });
    assert_eq!(track_frames(&s, 0), EDGE_FRAMES);
}

#[test]
fn mono_to_stereo_takes_only_a_mono_track() {
    let mut s = one_second();
    s.ok("mono_to_stereo", json!({"track":0}));
    let msg = refused(&mut s, "mono_to_stereo", json!({"track":0}));
    assert!(
        msg.contains("needs a mono track; this one has 2 channels"),
        "{msg}"
    );
    assert_eq!(track_frames(&s, 0), u64::from(RATE));
}

#[test]
fn move_clip_and_time_shift() {
    let mut s = one_second();
    let msg = refused(
        &mut s,
        "move_clip",
        json!({"track":0,"clip_index":0,"start_sec":1.0e9}),
    );
    names_the_ceiling(&msg, "24 h 0 min");
    for offset in [1.0e300, f64::MAX] {
        refused(&mut s, "time_shift", json!({"track":0,"offset_sec":offset}));
    }
    with_ceiling(CEILING, || {
        refused(
            &mut s,
            "move_clip",
            json!({"track":0,"clip_index":0,"start_sec":9.5}),
        );
        s.ok(
            "move_clip",
            json!({"track":0,"clip_index":0,"start_sec":9.0}),
        );
        assert_eq!(track_frames(&s, 0), EDGE_FRAMES);
        s.ok(
            "move_clip",
            json!({"track":0,"clip_index":0,"start_sec":0.0}),
        );
        refused(&mut s, "time_shift", json!({"track":0,"offset_sec":9.5}));
        s.ok("time_shift", json!({"track":0,"offset_sec":9.0}));
    });
    assert_eq!(track_frames(&s, 0), EDGE_FRAMES);
}

#[test]
fn align_end_to_end() {
    let tone = vec![0.1f32; RATE as usize];
    let mut s = Session::with_tracks(&[(RATE, tone.clone()), (RATE, tone)]);
    let msg = refused(
        &mut s,
        "align_end_to_end",
        json!({"tracks":[0,1],"gap_sec":1.0e12}),
    );
    names_the_ceiling(&msg, "24 h 0 min");
    with_ceiling(CEILING, || {
        refused(
            &mut s,
            "align_end_to_end",
            json!({"tracks":[0,1],"gap_sec":8.5}),
        );
        s.ok("align_end_to_end", json!({"tracks":[0,1],"gap_sec":8.0}));
    });
    assert_eq!(track_frames(&s, 1), EDGE_FRAMES);
}

/// An edit whose growth is bounded per call (an echo's tail) still stops at
/// the ceiling across calls: nothing past it is written.
#[test]
fn a_chain_of_bounded_edits_stops_at_the_ceiling() {
    let mut s = one_second();
    with_ceiling(1.5, || {
        let mut refused = false;
        for _ in 0..4 {
            let head = s.head();
            match s.call("echo", json!({"track":0,"delay_ms":250.0,"decay":0.5})) {
                ToolResult::Error(msg) => {
                    names_the_ceiling(&msg, "1.5 s");
                    assert_eq!(s.head(), head, "a refused echo writes nothing");
                    refused = true;
                    break;
                }
                ToolResult::Ok(_) => {
                    assert!(track_frames(&s, 0) as f64 <= 1.5 * f64::from(RATE));
                }
            }
        }
        assert!(
            refused,
            "the chain reached the ceiling and was refused there"
        );
        assert!(track_frames(&s, 0) as f64 <= 1.5 * f64::from(RATE));
    });
}

/// The desktop keeps mixing a track named twice (louder); the server refuses
/// it (`server_limits.rs`).
#[test]
fn mix_to_new_track_mixes_a_track_named_twice_on_the_desktop() {
    let mut s = one_second();
    assert!(!tools::output_size::on_server());
    s.ok("mix_to_new_track", json!({"track_indices": [0, 0]}));
}

/// A storage gate that has room for `room` bytes.
struct Room(u64);
impl tools::write_gate::WriteGate for Room {
    fn admit(&self, bytes: u64) -> Result<(), String> {
        if bytes <= self.0 {
            Ok(())
        } else {
            Err("storage full".into())
        }
    }
    fn written(&self) {}
}

fn files_under(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |entries| {
        entries
            .flatten()
            .map(|e| {
                let p = e.path();
                if p.is_dir() {
                    files_under(&p)
                } else {
                    1
                }
            })
            .sum()
    })
}

/// The gate is asked for the result's size on disk after the ceiling check
/// and before anything is allocated or written: a result it has no room for
/// is refused with its words, and no file or node appears.
#[test]
fn a_storage_gate_refuses_a_result_before_it_is_written() {
    let mut s = one_second();
    let files = files_under(s.dir.path());
    // Ten seconds of 16-bit mono at 44.1 kHz is 882,000 bytes on disk.
    let tight: std::sync::Arc<dyn tools::write_gate::WriteGate> =
        std::sync::Arc::new(Room(800_000));
    let msg = tools::write_gate::scoped(&tight, || {
        refused(
            &mut s,
            "insert_silence",
            json!({"track":0,"at":0.5,"duration":9.0}),
        )
    });
    assert_eq!(msg, "storage full");
    assert_eq!(files_under(s.dir.path()), files, "nothing was written");
    let roomy: std::sync::Arc<dyn tools::write_gate::WriteGate> =
        std::sync::Arc::new(Room(900_000));
    tools::write_gate::scoped(&roomy, || {
        s.ok("insert_silence", json!({"track":0,"at":0.5,"duration":9.0}));
    });
}
