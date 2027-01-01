//! Audio of a file is either decoded or said to be missing: chained Ogg
//! files and damaged packets.

use audio_decoder::{decode_bytes, DecodedAudio};

mod support;
use support::fixture;

const VORBIS: &str = "tones_440_880_stereo_48000.ogg";
const OPUS: &str = "tones_440_880_stereo_48000.opus";

fn bytes(name: &str) -> Vec<u8> {
    std::fs::read(fixture(name)).unwrap()
}

/// Ogg files joined end to end are one chained file.
fn chained(first: &str, second: &str) -> DecodedAudio {
    let mut joined = bytes(first);
    joined.extend(bytes(second));
    decode_bytes(&joined).unwrap()
}

#[test]
fn every_link_of_a_chained_file_is_decoded() {
    for name in [VORBIS, OPUS] {
        let one = decode_bytes(&bytes(name)).unwrap();
        let two = chained(name, name);
        assert!(two.warnings.is_empty(), "{name}: {:?}", two.warnings);
        assert_eq!(two.samples.len(), 2 * one.samples.len(), "{name}");
        assert_eq!(two.samples[one.samples.len()..], one.samples[..], "{name}");
    }
}

#[test]
fn a_link_of_another_layout_is_left_out_and_said_to_be() {
    let one = decode_bytes(&bytes(VORBIS)).unwrap();
    let two = chained(VORBIS, "tone_440_mono_44100.ogg");
    assert_eq!(two.samples, one.samples);
    assert_eq!(two.warnings.len(), 1);
    assert!(two.warnings[0].contains("Number 2"), "{:?}", two.warnings);
}

#[test]
fn a_damaged_packet_is_left_out_and_said_to_be() {
    let mut mp3 = bytes("tone_440_mono_44100.mp3");
    let whole = decode_bytes(&mp3).unwrap();
    assert!(whole.warnings.is_empty(), "{:?}", whole.warnings);
    // The tenth frame header, and its side information made nonsense.
    let header = mp3
        .windows(2)
        .enumerate()
        .filter(|(_, w)| w[0] == 0xFF && w[1] == 0xFB)
        .map(|(at, _)| at)
        .nth(10)
        .unwrap();
    mp3[header + 4..header + 21].fill(0xFF);
    let damaged = decode_bytes(&mp3).unwrap();
    assert!(damaged.samples.len() < whole.samples.len());
    assert_eq!(damaged.warnings.len(), 1);
    assert!(damaged.warnings[0].contains("damaged"), "{damaged:?}");
}
