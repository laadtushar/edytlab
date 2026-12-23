//! A metered render is charged the time it works and stopped partway once it
//! has run through the time that was left (#1376); without a meter nothing
//! is charged or stopped.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use audio_engine::meter::{scoped, RenderMeter};
use audio_engine::{
    render_state_range_to_wav_cancellable, render_state_to_wav, Error, RenderOutcome, TimeRange,
};
use session::SessionState;
use tempfile::TempDir;

mod support;
use support::{effect, pcm_trunc, plain_track, session_of, sine_at, unity_clip, write_wav_i16};

const RATE: u32 = 48_000;

/// A user's allowance as the server keeps it: `left` seconds, and what it
/// was charged.
struct Allowance {
    left: Option<f64>,
    recorded: Mutex<Vec<f64>>,
}

impl Allowance {
    fn new(left: Option<f64>) -> Arc<Self> {
        Arc::new(Self {
            left,
            recorded: Mutex::new(Vec::new()),
        })
    }

    fn charged(&self) -> Vec<f64> {
        self.recorded.lock().unwrap().clone()
    }
}

impl RenderMeter for Allowance {
    fn check(&self) -> Result<(), String> {
        match self.left() {
            Some(left) if left <= 0.0 => Err("render limit reached for today: all used".into()),
            _ => Ok(()),
        }
    }
    fn left(&self) -> Option<f64> {
        Some((self.left? - self.charged().iter().sum::<f64>()).max(0.0))
    }
    fn record(&self, secs: f64) {
        self.recorded.lock().unwrap().push(secs);
    }
    fn stopped(&self, left: f64) -> String {
        format!("render limit reached for today: stopped partway after {left} s")
    }
}

fn metered<R>(allowance: &Arc<Allowance>, f: impl FnOnce() -> R) -> R {
    let meter: Arc<dyn RenderMeter> = allowance.clone();
    scoped(Some(&meter), f)
}

/// A project costly to render for its length, in the shape of the security
/// review's worst case (#1376): stacked clips and long chains on every
/// track, sent to buses with chains of their own.
fn heavy(dir: &Path, secs: u64) -> SessionState {
    let frames = (u64::from(RATE) * secs) as usize;
    let source = write_wav_i16(dir, "voice.wav", RATE, 1, frames, |n| {
        pcm_trunc(sine_at(n, 220.0, 0.5, RATE))
    });
    let limiters = |n: usize| -> Vec<_> {
        (0..n)
            .map(|_| effect("limiter", serde_json::json!({"ceiling_db": -20.0})))
            .collect()
    };
    let buses: Vec<session::Bus> = (0..2)
        .map(|n| session::Bus {
            id: uuid::Uuid::from_u128(n + 1),
            name: format!("bus {n}"),
            effects: limiters(4),
        })
        .collect();
    let tracks = (0..8)
        .map(|n| {
            let clips = (0..4)
                .map(|_| unity_clip(&source, 0, 0, frames as u64))
                .collect();
            let mut track = plain_track(&format!("track {n}"), clips);
            track.gain_db = -20.0;
            track.effects = limiters(8);
            track.sends = buses
                .iter()
                .map(|b| session::Send {
                    bus_id: b.id,
                    level_db: -6.0,
                })
                .collect();
            track
        })
        .collect();
    let mut state = session_of(tracks, RATE, frames as u64);
    state.bus_routing.buses = buses;
    state.master_chain = limiters(4);
    state
}

fn light(dir: &Path) -> SessionState {
    let frames = (RATE * 2) as usize;
    let source = write_wav_i16(dir, "light.wav", RATE, 1, frames, |n| {
        pcm_trunc(sine_at(n, 440.0, 0.4, RATE))
    });
    let mut track = plain_track("Voice", vec![unity_clip(&source, 0, 0, frames as u64)]);
    track.effects = vec![effect("gain", serde_json::json!({"gain_db": -3.0}))];
    session_of(vec![track], RATE, frames as u64)
}

/// The time one block of `state` takes here, for the bound on how far past
/// the allowance a stopped render may run: the renderer checks between
/// blocks, so one in progress, and the setup, finish.
fn one_block(state: &SessionState, dir: &Path) -> f64 {
    let out = dir.join("block.wav");
    let span = TimeRange {
        start_frame: 0,
        end_frame: u64::from(RATE),
    };
    let t = Instant::now();
    render_state_range_to_wav_cancellable(state, &out, span, &|| false).unwrap();
    t.elapsed().as_secs_f64()
}

#[test]
fn a_render_is_charged_the_time_it_worked() {
    let dir = TempDir::new().unwrap();
    let state = light(dir.path());
    let out = dir.path().join("out.wav");
    let allowance = Allowance::new(Some(600.0));
    let t = Instant::now();
    metered(&allowance, || render_state_to_wav(&state, &out, None)).unwrap();
    let wall = t.elapsed().as_secs_f64();
    let charged: f64 = allowance.charged().iter().sum();
    assert!(
        charged > 0.0 && charged <= wall,
        "charged {charged} s for a render that took {wall} s"
    );
    // Two seconds of audio rendered in well under two seconds: the length
    // is no longer what is charged.
    assert!(charged < 2.0, "{charged}");
}

#[test]
fn with_no_time_left_a_render_is_refused_and_writes_nothing() {
    let dir = TempDir::new().unwrap();
    let state = light(dir.path());
    let out = dir.path().join("out.wav");
    let allowance = Allowance::new(Some(0.0));
    let refused = metered(&allowance, || render_state_to_wav(&state, &out, None));
    assert!(
        matches!(&refused, Err(Error::OverBudget(t)) if t.contains("all used")),
        "{refused:?}"
    );
    assert!(!out.exists());
    assert!(allowance.charged().is_empty(), "a refusal costs nothing");
}

#[test]
fn a_render_that_runs_out_partway_stops_near_the_moment_it_does() {
    let dir = TempDir::new().unwrap();
    let state = heavy(dir.path(), 60);
    let block = one_block(&state, dir.path());
    let left = 3.0 * block;
    let out = dir.path().join("out.wav");
    let allowance = Allowance::new(Some(left));

    let t = Instant::now();
    let stopped = metered(&allowance, || render_state_to_wav(&state, &out, None));
    let wall = t.elapsed().as_secs_f64();

    assert!(
        matches!(&stopped, Err(Error::OverBudget(t)) if t.contains("stopped partway")),
        "{stopped:?}"
    );
    // At most one block (and its setup, which `block` includes) past what
    // was left, with room for a busy test machine.
    assert!(
        wall < left + 3.0 * block,
        "stopped {wall:.2} s in, with {left:.2} s left and {block:.2} s a block"
    );
    let charged: f64 = allowance.charged().iter().sum();
    assert!(charged >= left, "charged {charged} s, the time it ran");
}

#[test]
fn a_range_render_the_meter_stops_fails_and_a_users_cancel_does_not() {
    let dir = TempDir::new().unwrap();
    let state = heavy(dir.path(), 30);
    let block = one_block(&state, dir.path());
    let span = TimeRange {
        start_frame: 0,
        end_frame: state.length_samples,
    };
    let out = dir.path().join("out.wav");

    let allowance = Allowance::new(Some(2.0 * block));
    let stopped = metered(&allowance, || {
        render_state_range_to_wav_cancellable(&state, &out, span, &|| false)
    });
    assert!(
        matches!(&stopped, Err(Error::OverBudget(t)) if t.contains("stopped partway")),
        "{stopped:?}"
    );

    let roomy = Allowance::new(Some(600.0));
    let blocks = std::cell::Cell::new(0);
    let cancelled = metered(&roomy, || {
        render_state_range_to_wav_cancellable(&state, &out, span, &|| {
            blocks.set(blocks.get() + 1);
            blocks.get() > 3
        })
    });
    assert!(
        matches!(cancelled, Ok(RenderOutcome::Cancelled)),
        "{cancelled:?}"
    );
    assert_eq!(
        roomy.charged().len(),
        1,
        "a cancelled render pays what it ran"
    );
}

#[test]
fn without_a_meter_a_render_is_never_stopped() {
    let dir = TempDir::new().unwrap();
    let state = heavy(dir.path(), 3);
    let out = dir.path().join("out.wav");
    let report = render_state_to_wav(&state, &out, None).unwrap();
    assert_eq!(report.frames_written, u64::from(RATE) * 3);
}
