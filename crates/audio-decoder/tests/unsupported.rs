//! Formats the decoder does not open (#764), and what it says about them.
//!
//! M4A/AAC is opened only by the operating system's own decoder (macOS and
//! Windows), because an AAC decoder built into the app would need a patent
//! licence; where there is none (Linux) it is refused. It used to come back as
//! "corrupt or unrecognised audio data" or a bare "unsupported codec", which
//! sends a person looking for a fault in a good file. It now names the format
//! and says what to do. (Opus is decoded since it got a codec of its own; the
//! layouts it refuses are in `opus.rs`.)

use audio_decoder::{decode_bytes, supported_extensions, DecodeError};

mod support;

// Linux has no system AAC decoder, so these refuse an AAC M4A, naming AAC and
// the platform (#1120: ALAC in the same container does open there, so "M4A is
// not supported" would be wrong). On macOS and Windows the same files decode
// (tests/formats.rs).
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod without_an_os_decoder {
    use audio_decoder::{decode_bytes, decode_file, DecodeError};

    use crate::support::fixture;

    fn message(e: DecodeError) -> String {
        assert!(
            matches!(e, DecodeError::OsDecoderUnavailable(_)),
            "expected OsDecoderUnavailable, got {e:?}"
        );
        e.to_string()
    }

    fn assert_names_aac_and_the_platform(m: &str) {
        assert!(m.contains("AAC"), "it should name AAC: {m}");
        #[cfg(target_os = "linux")]
        assert!(m.contains("Linux"), "it should name the platform: {m}");
        assert!(
            m.contains("Apple Lossless (ALAC)"),
            "it should say ALAC M4A opens: {m}"
        );
        assert!(m.contains("WAV"), "it should say what to convert to: {m}");
    }

    #[test]
    fn an_aac_m4a_file_is_refused_naming_aac_and_the_platform() {
        for name in ["tone_440_mono_44100.m4a", "tones_440_880_stereo_48000.m4a"] {
            let m = message(decode_file(&fixture(name)).unwrap_err());
            assert_names_aac_and_the_platform(&m);
        }
    }

    #[test]
    fn the_codec_is_found_from_the_bytes_not_the_extension() {
        // A phone voice memo renamed `.wav`, and bytes handed over with no name.
        let m4a = std::fs::read(fixture("tone_440_mono_44100.m4a")).unwrap();
        assert_names_aac_and_the_platform(&message(decode_bytes(&m4a).unwrap_err()));
        let renamed = std::env::temp_dir().join(format!("renamed-{}.wav", std::process::id()));
        std::fs::write(&renamed, &m4a).unwrap();
        let got = decode_file(&renamed);
        let _ = std::fs::remove_file(&renamed);
        assert_names_aac_and_the_platform(&message(got.unwrap_err()));
    }

    #[test]
    fn probing_the_rate_of_an_aac_m4a_says_the_same() {
        let m = message(
            audio_decoder::probe_sample_rate(&fixture("tone_440_mono_44100.m4a")).unwrap_err(),
        );
        assert_names_aac_and_the_platform(&m);
    }

    /// An M4A with no audio track symphonia knows is still named as M4A.
    #[test]
    fn an_m4a_that_is_neither_alac_nor_aac_is_still_named() {
        let mut bytes = std::fs::read(fixture("tone_440_mono_44100.m4a")).unwrap();
        // Rename the sample entry `mp4a` to a codec nothing decodes.
        let at = bytes
            .windows(4)
            .position(|w| w == b"mp4a")
            .expect("an mp4a sample entry");
        bytes[at..at + 4].copy_from_slice(b"zzzz");
        let e = decode_bytes(&bytes).unwrap_err();
        assert!(
            matches!(e, DecodeError::UnsupportedFormat(_)),
            "expected UnsupportedFormat, got {e:?}"
        );
        assert!(e.to_string().contains("M4A"), "{e}");
    }
}

#[test]
fn a_file_that_is_just_garbage_is_not_given_a_format_name() {
    // It was "unsupported codec" before and stays that: only bytes that
    // really are M4A/MP4 or Ogg Opus are named.
    let e = decode_bytes(b"this is not audio at all, just words").unwrap_err();
    assert!(
        matches!(e, DecodeError::UnsupportedCodec | DecodeError::Corrupt),
        "{e:?}"
    );
}

#[test]
fn the_supported_list_leaves_out_what_does_not_decode() {
    let listed = supported_extensions();
    // A bare `.aac` (raw ADTS) and `.mp4` are not routed to any decoder.
    for ext in ["aac", "mp4"] {
        assert!(
            !listed.contains(&ext),
            "{ext} does not decode, so it must not be listed"
        );
    }
    // M4A is listed everywhere (#1120): ALAC in it decodes on every platform,
    // and AAC in it is refused by name where the system has no decoder.
    assert!(listed.contains(&"m4a"), "m4a is listed on every platform");
}
