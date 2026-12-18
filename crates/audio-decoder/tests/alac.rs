//! ALAC (Apple Lossless) in M4A, decoded in the app on every platform (#867).
//!
//! ALAC is lossless, so each file must decode to exactly the PCM it was
//! encoded from: `alac_source_*.wav` is that PCM, `alac_*.m4a` the same made
//! with `ffmpeg -c:a alac` (commands in `tests/fixtures/README.md`). AAC in
//! the same container keeps its own route (the operating system, `os_aac`);
//! `tests/unsupported.rs` and `tests/formats.rs` cover it.

use audio_decoder::{decode_bytes, decode_file, probe_sample_rate};

mod support;
use support::fixture;

fn assert_bit_exact(name: &str, rate: u32, channels: u16) {
    let source = decode_file(&fixture(&format!("alac_source_{name}.wav"))).expect("decode wav");
    let alac_path = fixture(&format!("alac_{name}.m4a"));
    let alac = decode_file(&alac_path).expect("decode alac m4a");
    assert_eq!((alac.sample_rate, alac.channels), (rate, channels));
    assert_eq!(source.samples.len(), alac.samples.len(), "frame count");
    assert_eq!(
        source.samples.len(),
        (rate as usize / 2) * channels as usize
    );
    // Same bits, not "close": lossless means identical samples.
    assert!(
        source
            .samples
            .iter()
            .zip(&alac.samples)
            .all(|(a, b)| a.to_bits() == b.to_bits()),
        "{name}: ALAC samples differ from the source PCM"
    );
    // Recognised by bytes, and probed without a decode.
    let bytes = std::fs::read(&alac_path).unwrap();
    assert_eq!(decode_bytes(&bytes).unwrap().samples, alac.samples);
    assert_eq!(probe_sample_rate(&alac_path).unwrap(), rate);
}

#[test]
fn alac_16_bit_mono_is_bit_exact() {
    assert_bit_exact("16_mono_44100", 44_100, 1);
}

#[test]
fn alac_16_bit_stereo_is_bit_exact() {
    assert_bit_exact("16_stereo_48000", 48_000, 2);
}

#[test]
fn alac_24_bit_mono_is_bit_exact() {
    assert_bit_exact("24_mono_44100", 44_100, 1);
}

#[test]
fn alac_24_bit_stereo_is_bit_exact() {
    assert_bit_exact("24_stereo_48000", 48_000, 2);
}

#[test]
fn alac_is_found_by_its_bytes_not_its_extension() {
    let bytes = std::fs::read(fixture("alac_16_mono_44100.m4a")).unwrap();
    let renamed = std::env::temp_dir().join(format!("renamed-alac-{}.wav", std::process::id()));
    std::fs::write(&renamed, &bytes).unwrap();
    let got = decode_file(&renamed);
    let _ = std::fs::remove_file(&renamed);
    assert_eq!(got.expect("decode renamed alac").channels, 1);
}

#[test]
fn a_truncated_alac_is_an_error_or_a_short_decode_not_a_crash() {
    let bytes = std::fs::read(fixture("alac_16_stereo_48000.m4a")).unwrap();
    for cut in [0, 20, 200, bytes.len() / 2, bytes.len() - 1] {
        let _ = decode_bytes(&bytes[..cut]);
    }
}
