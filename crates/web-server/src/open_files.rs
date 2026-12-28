//! The process's soft open-file limit, raised to what the system allows.
//!
//! Every user's requests share this one process, and so share its limit on
//! open files. The soft limit a service starts with is often 1,024, far
//! below the hard limit the system would allow, and nothing raises it for a
//! Rust program. One busy moment (many uploads, a render, file serving)
//! could then make every other user's requests fail to open files. Renders
//! hold a bounded number of files themselves (`audio_engine`'s
//! `open_sources`); this gives the whole process the headroom the system
//! allows. The deploy kit sets the hard limit.

/// The soft and hard limits on open files after raising the soft one as far
/// as the hard one allows, or why they could not be read. Raising is best
/// effort: a refusal leaves the soft limit where it was.
#[cfg(unix)]
// `rlim_t` is `u64` on Linux and macOS but not on every unix target.
#[allow(clippy::useless_conversion)]
pub fn raise() -> std::io::Result<(u64, u64)> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `getrlimit` writes the limit into the struct it is given.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let want = target(limit.rlim_max);
    if want > limit.rlim_cur {
        let raised = libc::rlimit {
            rlim_cur: want,
            rlim_max: limit.rlim_max,
        };
        // SAFETY: `setrlimit` only reads the struct it is given.
        if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raised) } == 0 {
            limit.rlim_cur = want;
        }
    }
    Ok((u64::from(limit.rlim_cur), u64::from(limit.rlim_max)))
}

/// macOS's `OPEN_MAX` (`<sys/syslimits.h>`), which the `libc` crate does
/// not export for Apple targets.
#[cfg(target_os = "macos")]
const MACOS_OPEN_MAX: libc::rlim_t = 10240;

/// The soft limit to ask for under hard limit `hard`. macOS refuses a soft
/// limit above `OPEN_MAX` even when the hard limit is unlimited
/// (`setrlimit(2)`: EINVAL for `RLIMIT_NOFILE` above `OPEN_MAX`).
#[cfg(unix)]
fn target(hard: libc::rlim_t) -> libc::rlim_t {
    #[cfg(target_os = "macos")]
    {
        hard.min(MACOS_OPEN_MAX)
    }
    #[cfg(not(target_os = "macos"))]
    {
        hard
    }
}

/// The startup line: how many files the process may hold open.
pub fn startup_line(limits: Option<(u64, u64)>) -> String {
    match limits {
        Some((soft, hard)) if soft >= hard => {
            format!("edytlab-server: may hold {soft} files open at once")
        }
        Some((soft, hard)) => format!(
            "edytlab-server: may hold {soft} files open at once \
             (the system allows {hard}, but raising to it was refused)"
        ),
        None => "edytlab-server: could not read the open-file limit".to_string(),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::useless_conversion)]
    fn the_soft_limit_is_raised_to_the_hard_one() {
        let (soft, hard) = raise().unwrap();
        assert_eq!(soft, u64::from(target(hard as libc::rlim_t)));
        assert_eq!(
            raise().unwrap(),
            (soft, hard),
            "raising again changes nothing"
        );
    }

    #[test]
    fn the_startup_line_names_the_limit() {
        assert_eq!(
            startup_line(Some((4096, 4096))),
            "edytlab-server: may hold 4096 files open at once"
        );
        assert!(startup_line(Some((1024, 4096))).contains("the system allows 4096"));
    }
}
