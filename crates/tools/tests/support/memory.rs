//! The process's current and peak resident memory, for the probes that
//! measure a real model run (`stem_memory_probe`, `transcribe_cost_probe`,
//! `diarize_cost_probe`). Each probe is its own test binary, so the peak is
//! that one run's. The platform calls are declared here, so no crate is needed.

#[cfg(any(target_os = "macos", windows))]
const MIB: f64 = 1024.0 * 1024.0;

/// Current and peak resident memory of this process, MiB. Linux reads
/// `/proc/self/status` (`VmRSS`, `VmHWM`).
#[cfg(target_os = "linux")]
pub fn memory_mib() -> (f64, f64) {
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
pub fn memory_mib() -> (f64, f64) {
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
pub fn memory_mib() -> (f64, f64) {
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
