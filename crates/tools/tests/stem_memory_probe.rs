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

use harness::Session;
use serde_json::json;
use std::time::Instant;

#[cfg(any(target_os = "macos", windows))]
const MIB: f64 = 1024.0 * 1024.0;

/// Current and peak resident memory of this process, MiB. Linux reads
/// `/proc/self/status` (`VmRSS`, `VmHWM`).
#[cfg(target_os = "linux")]
fn memory_mib() -> (f64, f64) {
    let status = std::fs::read_to_string("/proc/self/status").expect("Linux process status");
    let value = |key: &str| {
        status
            .lines()
            .find(|line| line.starts_with(key))
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|v| v.parse::<f64>().ok())
            .expect("RSS or high-water mark")
            / 1024.0
    };
    (value("VmRSS:"), value("VmHWM:"))
}

/// macOS: `task_info(MACH_TASK_BASIC_INFO)` gives `resident_size` and
/// `resident_size_max`, both in bytes. Declared here, from libSystem, so the
/// probe needs no crate.
#[cfg(target_os = "macos")]
fn memory_mib() -> (f64, f64) {
    use std::ffi::c_int;

    const MACH_TASK_BASIC_INFO: u32 = 20;

    #[repr(C)]
    struct TimeValue {
        seconds: c_int,
        microseconds: c_int,
    }

    #[repr(C)]
    struct MachTaskBasicInfo {
        virtual_size: u64,
        resident_size: u64,
        resident_size_max: u64,
        user_time: TimeValue,
        system_time: TimeValue,
        policy: c_int,
        suspend_count: c_int,
    }

    extern "C" {
        static mach_task_self_: u32;
        fn task_info(task: u32, flavor: u32, info: *mut c_int, count: *mut u32) -> c_int;
    }

    // SAFETY: `info` is a zeroed `mach_task_basic_info` and `count` is its
    // size in 32-bit words, as task_info(2) requires; the task port is this
    // process's own.
    unsafe {
        let mut info: MachTaskBasicInfo = std::mem::zeroed();
        let mut count = (std::mem::size_of::<MachTaskBasicInfo>() / 4) as u32;
        let status = task_info(
            mach_task_self_,
            MACH_TASK_BASIC_INFO,
            std::ptr::addr_of_mut!(info).cast(),
            &mut count,
        );
        assert_eq!(
            status, 0,
            "task_info(MACH_TASK_BASIC_INFO) failed: {status}"
        );
        (
            info.resident_size as f64 / MIB,
            info.resident_size_max as f64 / MIB,
        )
    }
}

/// Windows: `K32GetProcessMemoryInfo` (kernel32) gives `WorkingSetSize` and
/// `PeakWorkingSetSize`, in bytes.
#[cfg(windows)]
fn memory_mib() -> (f64, f64) {
    use std::ffi::c_void;

    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut c_void,
            counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }

    // SAFETY: the struct is zeroed with `cb` set to its size, as the API
    // requires, and the handle is the current-process pseudo handle.
    unsafe {
        let mut counters: ProcessMemoryCounters = std::mem::zeroed();
        counters.cb = std::mem::size_of::<ProcessMemoryCounters>() as u32;
        let ok = K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb);
        assert_ne!(ok, 0, "K32GetProcessMemoryInfo failed");
        (
            counters.working_set_size as f64 / MIB,
            counters.peak_working_set_size as f64 / MIB,
        )
    }
}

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
