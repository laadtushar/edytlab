//! One decode test per importable format (#764).
//!
//! The fixtures in `tests/fixtures/` are a half second of synthetic tone
//! each (CC0, made with the commands in `tests/fixtures/README.md`), so
//! every test knows what it should hear: the frequency of each channel,
//! the rate, the channel count and, within a stated tolerance, the length.
//!
//! Tolerances:
//! - **Lossless (AIFF, FLAC):** the length is exact and each sample is
//!   within 1.5 LSB of the synthesised sine (16-bit) or 1e-4 (24-bit).
//! - **Lossy (Ogg Vorbis, MP3):** the length may be padded by a codec
//!   block at the ends (`LOSSY_LENGTH_SLACK_SECS`), the frequency is
//!   found to within `FREQ_TOLERANCE_HZ`, and the level to within
//!   `LOSSY_LEVEL_TOLERANCE` of the 0.5 amplitude.

use audio_decoder::{decode_file, probe_sample_rate, DecodedAudio};

mod support;
use support::{channel, fixture, peak};

/// A pure tone's estimated frequency must be this close to the encoded one.
const FREQ_TOLERANCE_HZ: f32 = 2.0;
/// A lossy file may be longer or shorter than what was encoded by this much
/// (priming and the padding of the last block).
const LOSSY_LENGTH_SLACK_SECS: f32 = 0.06;
/// The fixtures' sine has an amplitude of 0.5; a lossy codec may be off by this.
const LOSSY_LEVEL_TOLERANCE: f32 = 0.1;
const DURATION_SECS: f32 = 0.5;

/// [`support::peak_hz`], having checked there is enough signal to analyse.
fn peak_hz(x: &[f32], rate: u32) -> f32 {
    assert!(
        x.len() >= 16_384 + 2_000,
        "too short to analyse: {}",
        x.len()
    );
    support::peak_hz(x, rate)
}

/// What `tests/fixtures/README.md` encoded: one tone per channel.
struct Expect {
    rate: u32,
    tones_hz: &'static [f32],
}

fn assert_tones(d: &DecodedAudio, e: &Expect) {
    assert_eq!(d.sample_rate, e.rate, "sample rate");
    assert_eq!(d.channels as usize, e.tones_hz.len(), "channel count");
    for (c, &hz) in e.tones_hz.iter().enumerate() {
        let got = peak_hz(&channel(d, c), d.sample_rate);
        assert!(
            (got - hz).abs() <= FREQ_TOLERANCE_HZ,
            "channel {c}: found {got:.2} Hz, encoded {hz} Hz (tolerance {FREQ_TOLERANCE_HZ} Hz)"
        );
    }
}

fn assert_lossy_length_and_level(d: &DecodedAudio) {
    let secs = (d.samples.len() / d.channels as usize) as f32 / d.sample_rate as f32;
    assert!(
        (secs - DURATION_SECS).abs() <= LOSSY_LENGTH_SLACK_SECS,
        "length {secs:.4} s, encoded {DURATION_SECS} s (slack {LOSSY_LENGTH_SLACK_SECS} s)"
    );
    for c in 0..d.channels as usize {
        let p = peak(&channel(d, c));
        assert!(
            (p - 0.5).abs() <= LOSSY_LEVEL_TOLERANCE,
            "channel {c}: peak {p:.3}, encoded 0.5 (tolerance {LOSSY_LEVEL_TOLERANCE})"
        );
    }
}

/// The synthesised sine of the fixture at frame `i`.
fn sine(hz: f32, rate: u32, i: usize) -> f32 {
    0.5 * (2.0 * std::f64::consts::PI * hz as f64 * i as f64 / rate as f64).sin() as f32
}

fn assert_exact_length(d: &DecodedAudio) {
    let frames = d.samples.len() / d.channels as usize;
    assert_eq!(frames, (d.sample_rate as f32 * DURATION_SECS) as usize);
}

fn assert_samples_match(d: &DecodedAudio, tones: &[f32], tolerance: f32) {
    let ch = d.channels as usize;
    let mut worst = 0.0f32;
    for i in 0..d.samples.len() / ch {
        for (c, &hz) in tones.iter().enumerate() {
            worst = worst.max((d.samples[i * ch + c] - sine(hz, d.sample_rate, i)).abs());
        }
    }
    assert!(
        worst <= tolerance,
        "worst sample error {worst}, tolerance {tolerance}"
    );
}

// --- Ogg Vorbis -----------------------------------------------------------

#[test]
fn ogg_vorbis_mono_decodes_to_the_encoded_tone() {
    let path = fixture("tone_440_mono_44100.ogg");
    let d = decode_file(&path).expect("decode ogg");
    assert_tones(
        &d,
        &Expect {
            rate: 44_100,
            tones_hz: &[440.0],
        },
    );
    assert_lossy_length_and_level(&d);
    assert_eq!(probe_sample_rate(&path).unwrap(), 44_100);
}

#[test]
fn ogg_vorbis_stereo_keeps_each_channel_and_its_rate() {
    let path = fixture("tones_440_880_stereo_48000.ogg");
    let d = decode_file(&path).expect("decode ogg");
    assert_tones(
        &d,
        &Expect {
            rate: 48_000,
            tones_hz: &[440.0, 880.0],
        },
    );
    assert_lossy_length_and_level(&d);
    assert_eq!(probe_sample_rate(&path).unwrap(), 48_000);
}

// --- AIFF -----------------------------------------------------------------

#[test]
fn aiff_16_bit_mono_decodes_sample_for_sample() {
    let path = fixture("tone_440_mono_44100_s16.aiff");
    let d = decode_file(&path).expect("decode aiff");
    assert_tones(
        &d,
        &Expect {
            rate: 44_100,
            tones_hz: &[440.0],
        },
    );
    assert_exact_length(&d);
    // 16-bit: one LSB is 1/32768; allow 1.5 for the converter's rounding.
    assert_samples_match(&d, &[440.0], 1.5 / 32_768.0);
    assert_eq!(probe_sample_rate(&path).unwrap(), 44_100);
}

#[test]
fn aiff_24_bit_stereo_decodes_sample_for_sample_in_channel_order() {
    let path = fixture("tones_440_880_stereo_48000_s24.aiff");
    let d = decode_file(&path).expect("decode aiff");
    assert_tones(
        &d,
        &Expect {
            rate: 48_000,
            tones_hz: &[440.0, 880.0],
        },
    );
    assert_exact_length(&d);
    assert_samples_match(&d, &[440.0, 880.0], 1e-4);
    assert_eq!(probe_sample_rate(&path).unwrap(), 48_000);
}

// --- Formats that already decoded: kept honest next to the new ones --------

#[test]
fn flac_decodes_to_the_encoded_tone() {
    let d = decode_file(&fixture("tone_440_mono_44100.flac")).expect("decode flac");
    assert_tones(
        &d,
        &Expect {
            rate: 44_100,
            tones_hz: &[440.0],
        },
    );
    assert_exact_length(&d);
    assert_samples_match(&d, &[440.0], 1.5 / 32_768.0);
}

// --- M4A/AAC-LC through the operating system's decoder ----------------------
//
// AudioToolbox on macOS and Media Foundation on Windows (#764). Linux has no
// system decoder and refuses the files (`tests/unsupported.rs`). The level and
// frequency tolerances are the lossy ones; the length is exact (see
// `assert_aac_length_and_level`).

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod os_aac {
    use super::*;
    use audio_decoder::decode_bytes;

    /// The edit list of both fixtures (`ffprobe`: media time 1,024 = the
    /// encoder's priming, duration = the encoded length) makes the audio
    /// exactly `rate * 0.5` frames, and both system decoders are held to it:
    /// the priming at the start and the last packet's padding at the end are
    /// trimmed. (Measured in CI before this was asserted: macOS gave exactly
    /// these; Windows gave the whole 23 or 25 packets, 23,552 and 25,600.)
    fn assert_aac_length_and_level(d: &DecodedAudio, expected_frames: usize) {
        let frames = d.samples.len() / d.channels as usize;
        assert_eq!(frames, expected_frames, "frame count");
        for c in 0..d.channels as usize {
            let p = peak(&channel(d, c));
            assert!(
                (p - 0.5).abs() <= LOSSY_LEVEL_TOLERANCE,
                "channel {c}: peak {p:.3}, encoded 0.5 (tolerance {LOSSY_LEVEL_TOLERANCE})"
            );
        }
        assert!(
            d.samples.iter().all(|s| s.is_finite() && s.abs() <= 1.5),
            "decoded samples must be finite and near full scale"
        );
    }

    #[test]
    fn m4a_aac_lc_mono_decodes_to_the_encoded_tone() {
        let path = fixture("tone_440_mono_44100.m4a");
        let d = decode_file(&path).expect("decode m4a");
        assert_tones(
            &d,
            &Expect {
                rate: 44_100,
                tones_hz: &[440.0],
            },
        );
        assert_aac_length_and_level(&d, 22_050);
        assert_eq!(probe_sample_rate(&path).unwrap(), 44_100);
    }

    #[test]
    fn m4a_aac_lc_stereo_keeps_each_channel_and_its_rate() {
        let path = fixture("tones_440_880_stereo_48000.m4a");
        let d = decode_file(&path).expect("decode m4a");
        assert_tones(
            &d,
            &Expect {
                rate: 48_000,
                tones_hz: &[440.0, 880.0],
            },
        );
        assert_aac_length_and_level(&d, 24_000);
        assert_eq!(probe_sample_rate(&path).unwrap(), 48_000);
    }

    /// An edit list that starts the audio 0.25 s into the track (media time
    /// 13,024 = 1,024 of priming + 12,000, duration 0.75 s): the skipped
    /// frames are cut too, though they are more than a few packets (#867).
    #[test]
    fn m4a_edit_list_that_skips_audio_is_cut_to_its_duration() {
        let path = fixture("tones_440_880_stereo_48000_long_edit.m4a");
        let d = decode_file(&path).expect("decode m4a");
        assert_eq!((d.sample_rate, d.channels), (48_000, 2));
        assert_aac_length_and_level(&d, 36_000);
    }

    /// A voice memo renamed `.wav`, and bytes handed over with no name, are
    /// still found to be M4A from their first bytes.
    #[test]
    fn m4a_is_recognised_by_its_bytes_not_its_extension() {
        let bytes = std::fs::read(fixture("tone_440_mono_44100.m4a")).unwrap();
        let d = decode_bytes(&bytes).expect("decode m4a bytes");
        assert_eq!((d.sample_rate, d.channels), (44_100, 1));
        assert_aac_length_and_level(&d, 22_050);

        let renamed = std::env::temp_dir().join(format!("renamed-m4a-{}.wav", std::process::id()));
        std::fs::write(&renamed, &bytes).unwrap();
        let got = decode_file(&renamed);
        let _ = std::fs::remove_file(&renamed);
        let d = got.expect("decode a renamed m4a");
        assert_eq!((d.sample_rate, d.channels), (44_100, 1));
    }

    /// An HE-AAC file of 1.5 s of tone (440 Hz, then 880 Hz on a second
    /// channel, amplitude 0.5) decodes at the full rate, not SBR's core rate
    /// (the tone an octave low), with its channels, length, pitch and level.
    pub(super) fn assert_he_aac(path: &std::path::Path, tag: &str, rate: u32, channels: u16) {
        let d = decode_file(path).expect("decode HE-AAC");
        let frames = d.samples.len() / d.channels as usize;
        eprintln!(
            "HE_AAC {tag}: rate {} channels {} frames {frames}",
            d.sample_rate, d.channels
        );
        assert_eq!(d.sample_rate, rate, "{tag}: full rate, not the core rate");
        // Media Foundation decodes mono HE-AAC to two channels, because its
        // AAC decoder reports the channels after parametric stereo, which a
        // mono SBR stream may carry (learn.microsoft.com, "AAC Decoder",
        // MFAudioFormat_AAC). The two must be the same signal; whether the
        // app folds them back to mono is #1477.
        if cfg!(target_os = "windows") && channels == 1 && d.channels == 2 {
            let (l, r) = (channel(&d, 0), channel(&d, 1));
            let diff = l
                .iter()
                .zip(&r)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(
                diff <= 1e-4,
                "{tag}: Media Foundation's two channels differ by {diff}"
            );
        } else {
            assert_eq!(d.channels, channels, "{tag}: channels");
        }
        let secs = frames as f32 / rate as f32;
        assert!((secs - 1.5).abs() <= 0.15, "{tag}: length {secs:.3} s");
        for c in 0..channels as usize {
            let hz = 440.0 * (c as f32 + 1.0);
            let got = peak_hz(&channel(&d, c), rate);
            assert!(
                (got - hz).abs() <= FREQ_TOLERANCE_HZ,
                "{tag}: channel {c} found {got:.2} Hz, encoded {hz} Hz"
            );
            let p = peak(&channel(&d, c));
            assert!(
                (p - 0.5).abs() <= 0.15,
                "{tag}: channel {c} peak {p:.3}, encoded 0.5"
            );
        }
        assert_eq!(probe_sample_rate(path).unwrap(), rate, "{tag}: probe");
    }

    // HE-AAC fixtures made with macOS's `afconvert` (commands and macOS
    // version in tests/fixtures/README.md), so Windows, which has no stock
    // HE-AAC encoder, decodes the same files macOS makes (#867).

    #[test]
    fn he_aac_v1_stereo_44100_fixture_decodes_at_full_rate() {
        let path = fixture("he_aac_v1_stereo_44100.m4a");
        assert_he_aac(&path, "fixture v1-stereo-44100", 44_100, 2);
    }

    #[test]
    fn he_aac_v1_mono_48000_fixture_decodes_at_full_rate() {
        let path = fixture("he_aac_v1_mono_48000.m4a");
        assert_he_aac(&path, "fixture v1-mono-48000", 48_000, 1);
    }

    #[test]
    fn he_aac_v2_stereo_44100_fixture_decodes_at_full_rate() {
        let path = fixture("he_aac_v2_stereo_44100.m4a");
        assert_he_aac(&path, "fixture v2-stereo-44100", 44_100, 2);
    }

    /// Bytes that start like an M4A and stop short are an error, not a hang or
    /// a panic. The system decoder's answer is mapped, whichever it is.
    #[test]
    fn a_truncated_m4a_is_an_error_not_a_crash() {
        let bytes = std::fs::read(fixture("tone_440_mono_44100.m4a")).unwrap();
        let err = decode_bytes(&bytes[..64]).expect_err("64 bytes are not a file");
        assert!(
            matches!(
                err,
                audio_decoder::DecodeError::Corrupt
                    | audio_decoder::DecodeError::UnsupportedCodec
                    | audio_decoder::DecodeError::NoAudioTrack
                    | audio_decoder::DecodeError::OsDecoderUnavailable(_)
            ),
            "{err:?}"
        );
    }
}

// --- HE-AAC made on the test's own Mac --------------------------------------
//
// ffmpeg has no HE-AAC encoder, but macOS ships `afconvert`, so besides the
// committed fixtures (above, which Windows decodes too) these files are made
// when the test runs, with the Mac's current encoder, from a generated WAV,
// and skipped (loudly) if `afconvert` is not there. HE-AAC doubles the rate with spectral band
// replication: the file may declare the core rate, and a client format that
// took it would hand back a half-rate signal (the tone an octave low).

#[cfg(target_os = "macos")]
mod he_aac_macos {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    /// Write `secs` of a tone per channel (440 Hz, then 880 Hz) as a 16-bit WAV.
    fn write_wav(path: &Path, rate: u32, channels: u16, secs: f32) {
        let mut w = hound::WavWriter::create(
            path,
            hound::WavSpec {
                channels,
                sample_rate: rate,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for i in 0..(rate as f32 * secs) as usize {
            for c in 0..channels {
                let hz = 440.0 * (c as f32 + 1.0);
                let x = 0.5 * (2.0 * std::f32::consts::PI * hz * i as f32 / rate as f32).sin();
                w.write_sample((x * 32_767.0) as i16).unwrap();
            }
        }
        w.finalize().unwrap();
    }

    /// Make an HE-AAC file with `afconvert`; `None` (skip) if it is not installed.
    fn make(tag: &str, codec: &str, bps: u32, rate: u32, channels: u16) -> Option<PathBuf> {
        let dir = std::env::temp_dir().join(format!("he-aac-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("in.wav");
        let m4a = dir.join("out.m4a");
        write_wav(&wav, rate, channels, 1.5);
        let out = match Command::new("afconvert")
            .args(["-f", "m4af", "-d", codec, "-b", &bps.to_string()])
            .arg(&wav)
            .arg(&m4a)
            .output()
        {
            Ok(o) => o,
            Err(e) => {
                // A developer's Mac always has it; on CI a missing tool would
                // make these tests pass without testing anything.
                assert!(
                    std::env::var_os("CI").is_none(),
                    "{tag}: afconvert cannot be run on CI: {e}"
                );
                eprintln!("SKIPPED {tag}: afconvert cannot be run: {e}");
                return None;
            }
        };
        assert!(
            out.status.success(),
            "afconvert {codec} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Some(m4a)
    }

    fn check(tag: &str, codec: &str, bps: u32, rate: u32, channels: u16) {
        let Some(path) = make(tag, codec, bps, rate, channels) else {
            return;
        };
        super::os_aac::assert_he_aac(&path, tag, rate, channels);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn he_aac_v1_stereo_44100_decodes_at_full_rate() {
        check("v1-stereo-44100", "aach", 64_000, 44_100, 2);
    }

    #[test]
    fn he_aac_v1_mono_48000_decodes_at_full_rate() {
        check("v1-mono-48000", "aach", 32_000, 48_000, 1);
    }

    #[test]
    fn he_aac_v2_stereo_44100_decodes_at_full_rate() {
        check("v2-stereo-44100", "aacp", 32_000, 44_100, 2);
    }
}

/// A decode with a limit stops there: a compressed file that decodes past it
/// is refused, and one under it decodes to the same samples as without one.
#[test]
fn a_limited_decode_refuses_audio_past_its_limit() {
    let path = fixture("tone_440_mono_44100.flac");
    let whole = decode_file(&path).expect("decodes");
    let n = whole.samples.len();
    match audio_decoder::decode_file_within(&path, n - 1) {
        Err(audio_decoder::DecodeError::TooLong { limit }) => assert_eq!(limit, n - 1),
        other => panic!("expected TooLong, got {other:?}"),
    }
    let within = audio_decoder::decode_file_within(&path, n).expect("at the limit");
    assert_eq!(within.samples, whole.samples);
}

/// A decode with a deadline stops once it passes: one already past is
/// refused as too slow, and one with time to spare decodes the same samples
/// as without one (#1250).
#[test]
fn a_decode_past_its_deadline_is_refused_as_too_slow() {
    let path = fixture("tone_440_mono_44100.flac");
    let whole = decode_file(&path).expect("decodes");
    let n = whole.samples.len();
    match audio_decoder::decode_file_until(&path, n, std::time::Instant::now()) {
        Err(audio_decoder::DecodeError::TooSlow) => {}
        other => panic!("expected TooSlow, got {other:?}"),
    }
    let later = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let in_time = audio_decoder::decode_file_until(&path, n, later).expect("in time");
    assert_eq!(in_time.samples, whole.samples);
}

/// The header says the rate and, for a FLAC, the channels, without a decode.
#[test]
fn a_layout_is_read_from_the_header() {
    let path = fixture("tone_440_mono_44100.flac");
    let layout = audio_decoder::probe_layout(&path).expect("probes");
    assert_eq!(layout.sample_rate, 44_100);
    assert_eq!(layout.channels, Some(1));
}
