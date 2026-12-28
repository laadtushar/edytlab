//! Stacked clips of a WAV the streaming reader can read only from its start
//! (one cut short of what its data chunk claims). The render's open-file budget parks
//! only sources it can seek in (`audio_engine::open_sources`): reopening one
//! of these would read it from the start again at every chunk, a cost that
//! grows with the square of its length. So they stay open and are never
//! reopened, and the render gives the same output as one of a packed copy.

use std::path::Path;
use std::time::{Duration, Instant};

use audio_engine::open_sources::reopens;

mod support;
use support::{plain_track, session_of, unity_clip};

const RATE: u32 = 48_000;
const SECONDS: u64 = 5;
const CLIPS: usize = 100;

fn sample(n: u64) -> i32 {
    ((n as f64 * 0.01).sin() * 3_000_000.0) as i32
}

/// The audio as 24-bit samples, and one sample more than the clips use.
fn write(path: &Path) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: RATE,
        bits_per_sample: 24,
        sample_format: hound::SampleFormat::Int,
    };
    let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut w = hound::WavWriter::new(file, spec).unwrap();
    for n in 0..=RATE as u64 * SECONDS {
        w.write_sample(sample(n)).unwrap();
    }
    w.finalize().unwrap();
}

/// The same file cut one sample short of what its data chunk claims, as a
/// copy cut short is: the reader reads what is there, but cannot seek in it.
fn cut_short(packed: &Path, path: &Path) {
    let bytes = std::fs::read(packed).unwrap();
    std::fs::write(path, &bytes[..bytes.len() - 3]).unwrap();
}

fn render(source: &Path, out: &Path) -> Duration {
    let frames = RATE as u64 * SECONDS;
    let clips = (0..CLIPS)
        .map(|_| unity_clip(source, 0, 0, frames))
        .collect();
    let state = session_of(vec![plain_track("t", clips)], RATE, frames);
    let started = Instant::now();
    audio_engine::render_state_to_wav(&state, out, None).unwrap();
    started.elapsed()
}

#[test]
fn many_stacked_clips_of_a_file_read_only_from_its_start_render_as_fast_and_the_same() {
    let dir = tempfile::TempDir::new().unwrap();
    let unseekable = dir.path().join("cut-short.wav");
    let packed = dir.path().join("packed.wav");
    write(&packed);
    cut_short(&packed, &unseekable);
    assert!(audio_decoder::WavStreamReader::open_seekable(&unseekable).is_none());
    assert!(audio_decoder::WavStreamReader::open_seekable(&packed).is_some());

    let (a, b) = (dir.path().join("a.wav"), dir.path().join("b.wav"));
    let before = reopens();
    let slow = render(&unseekable, &a);
    let unseekable_reopens = reopens() - before;
    let before = reopens();
    let fast = render(&packed, &b);
    let packed_reopens = reopens() - before;
    eprintln!("{CLIPS} clips of {SECONDS} s: {slow:?} from the cut-short file, {fast:?} packed");

    assert!(
        std::fs::read(&a).unwrap() == std::fs::read(&b).unwrap(),
        "the two renders differ"
    );
    assert_eq!(
        unseekable_reopens, 0,
        "clips of a file read only from its start were reopened"
    );
    // The control: past the budget, clips of a file it can seek in are.
    assert!(packed_reopens > 0);
}
