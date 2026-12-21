//! Opt-in RSS probe for the real stem-separation tool (#868).
//!
//! Reports the process's current and peak resident memory around a real
//! `separate_stems` run on Linux, macOS and Windows, whose allocators differ.
//! Linux/glibc also times a second `malloc_trim(0)` after the tool's own; the
//! other platforms have no equivalent call and report only the tool's result.
//!
//! Run in a fresh process with `ORT_DYLIB_PATH` and `DEMUCS_MODEL_PATH` set:
//! `cargo test -p tools --release --test stem_memory_probe -- --ignored --nocapture`

#[path = "support/harness.rs"]
mod harness;
#[path = "support/memory.rs"]
mod memory;

use harness::Session;
use memory::memory_mib;
use serde_json::json;
use std::time::Instant;

/// A second, diagnostic `malloc_trim(0)`; `Some(return value)` where there is
/// one (Linux/glibc), `None` elsewhere.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn second_trim() -> Option<i32> {
    extern "C" {
        fn malloc_trim(pad: usize) -> std::ffi::c_int;
    }
    // SAFETY: glibc's malloc_trim accepts any padding value, has no borrowed
    // pointers, and only asks the allocator to return unused pages.
    Some(unsafe { malloc_trim(0) })
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn second_trim() -> Option<i32> {
    None
}

#[test]
#[ignore = "requires the pinned ONNX Runtime and htdemucs model; measures real RSS"]
fn real_tool_rss_after_separation_and_second_trim() {
    const STEM_PROBE_SECONDS: &str = "STEM_PROBE_SECONDS";
    for key in ["ORT_DYLIB_PATH", "DEMUCS_MODEL_PATH"] {
        assert!(std::env::var_os(key).is_some(), "{key} is required");
    }
    let seconds: usize = std::env::var(STEM_PROBE_SECONDS)
        .unwrap_or_else(|_| "102".to_string())
        .parse()
        .expect("STEM_PROBE_SECONDS must be a positive integer");
    assert!(seconds > 0, "STEM_PROBE_SECONDS must be positive");
    let mut project = Session::with_sine(44_100, seconds);
    let before = memory_mib();
    let start = Instant::now();
    let result = project.ok("separate_stems", json!({"track": 0}));
    let elapsed = start.elapsed();
    assert_eq!(result["cached"].as_bool(), Some(false));
    // On Linux/glibc the real tool already trimmed before returning, so this is
    // not an untrimmed baseline; the following call is a second, diagnostic
    // trim. On macOS and Windows the tool does nothing of the kind: this is
    // what the allocator keeps after the run, and the second figure repeats it.
    let after_tool_trim = memory_mib();
    let trim_started = Instant::now();
    let returned = second_trim();
    let trim_elapsed = trim_started.elapsed();
    let after_second_trim = memory_mib();
    eprintln!(
        "stem RSS MiB ({}): before={:.1}, peak={:.1}, after_tool_trim={:.1}, after_second_trim={:.1}; audio_s={seconds}; second_trim_return={returned:?}; elapsed={:.2}s; second_trim_ms={:.2}",
        std::env::consts::OS,
        before.0,
        after_tool_trim.1,
        after_tool_trim.0,
        after_second_trim.0,
        elapsed.as_secs_f64(),
        trim_elapsed.as_secs_f64() * 1000.0
    );
    if let Some(limit) = std::env::var_os("STEM_MAX_POST_MIB") {
        let limit: f64 = limit
            .to_string_lossy()
            .parse()
            .expect("STEM_MAX_POST_MIB must be a number");
        assert!(
            after_tool_trim.0 <= limit,
            "post-run RSS {:.1} MiB exceeded the local measurement limit {limit:.1} MiB",
            after_tool_trim.0
        );
    }
}
