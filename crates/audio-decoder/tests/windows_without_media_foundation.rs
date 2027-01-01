//! M4A on a Windows without Media Foundation, as on an N or KN edition before
//! the Media Feature Pack is installed (#867).
//!
//! No GitHub runner is an N edition, so this test is `#[ignore]`d and run by
//! hand, on a throwaway Windows machine, after `mfplat.dll` and
//! `mfreadwrite.dll` are renamed out of `System32` (the steps are in "M4A
//! without Media Foundation" in `docs/agents/formats.md`). It fails on a
//! Windows that still has them, so it cannot pass without testing anything.
//!
//! What it holds: the M4A answer is `OsDecoderUnavailable` with the Media
//! Feature Pack text, not a crash or a program that will not start, and the
//! formats decoded in the app (FLAC here) still decode.

#![cfg(target_os = "windows")]

use audio_decoder::{decode_file, DecodeError};

mod support;
use support::fixture;

#[test]
#[ignore = "needs a Windows with mfplat.dll and mfreadwrite.dll removed; see the module docs"]
fn without_media_foundation_m4a_asks_for_the_media_feature_pack() {
    let system32 = std::path::PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot"))
        .join("System32");
    for dll in ["mfplat.dll", "mfreadwrite.dll"] {
        assert!(
            !system32.join(dll).exists(),
            "{dll} is still in {}: this test only means something without it",
            system32.display()
        );
    }

    let err = decode_file(&fixture("tone_440_mono_44100.m4a"))
        .expect_err("M4A cannot decode without Media Foundation");
    match err {
        DecodeError::OsDecoderUnavailable(text) => assert!(
            text.contains("Media Feature Pack"),
            "the answer must name the Media Feature Pack: {text}"
        ),
        other => panic!("expected OsDecoderUnavailable, got {other:?}"),
    }

    let flac = decode_file(&fixture("tone_440_mono_44100.flac")).expect("FLAC decodes in the app");
    assert_eq!((flac.sample_rate, flac.channels), (44_100, 1));
}
