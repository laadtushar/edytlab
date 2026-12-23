//! A WAV whose valid bits are narrower than their container (24 in 4 bytes)
//! plays as the audio it holds (#1379): loaded where it is and rendered
//! through the reader, the mix is the same audio as the file's full-width
//! copy, not near-silence.

use std::path::Path;

#[path = "support/harness.rs"]
mod harness;
use harness::Session;

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../audio-decoder/tests/fixtures")
        .join(name)
}

#[test]
fn a_24_bit_file_in_4_byte_samples_renders_as_its_audio() {
    let mut s = Session::empty();
    let src = s.dir.path().join("take-24-in-32.wav");
    std::fs::copy(fixture("wav_24_in_32_ffmpeg.wav"), &src).unwrap();
    s.load(&src);
    // Loaded where it is: the renderer reads the file itself.
    assert_eq!(s.state().tracks[0].clips[0].source_path, src);

    let want = audio_decoder::decode_file(&fixture("wav_24_in_32_ffmpeg_ref.wav")).unwrap();
    assert!(want.samples.iter().any(|x| x.abs() > 0.4));

    // A whole render of one untouched clip copies the file's bytes, so it
    // was right before #1379 too. A range, or any change to the track, goes
    // through the reader.
    let range = audio_engine::TimeRange {
        start_frame: 1_000,
        end_frame: 4_000,
    };
    let c = usize::from(want.channels);
    within_a_step(
        &render(&s, Some(range)),
        &want.samples[1_000 * c..4_000 * c],
        "a range",
    );
    let mut state = s.state();
    let copy = state.tracks[0].clips[0].clone();
    state.tracks[0].clips.push(copy);
    state.tracks[0].clips[1].start_in_track = 10_000;
    s.append_state("a second copy, later", state);
    let mix = render(&s, None);
    within_a_step(&mix[..want.samples.len()], &want.samples, "two clips");
}

fn render(s: &Session, range: Option<audio_engine::TimeRange>) -> Vec<f32> {
    let out = s.dir.path().join("mix.wav");
    audio_engine::render_state_to_wav(&s.state(), &out, range).expect("render");
    audio_decoder::decode_file(&out).unwrap().samples
}

/// The mix is written at 16 bits: within one step of the audio, everywhere.
fn within_a_step(got: &[f32], want: &[f32], what: &str) {
    assert_eq!(got.len(), want.len(), "{what}");
    let worst = got
        .iter()
        .zip(want)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(
        worst <= 1.0 / 32_768.0,
        "{what}: {worst} away from the file's audio"
    );
}
