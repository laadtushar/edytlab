//! The hosted server's storage check inside one command (security pass,
//! 22 Dec 2026).
//!
//! The web server checks a user's quota and the data volume's high-water mark
//! when a command starts, and counts the user's folder again when it ends.
//! A chat turn is one command that runs many tools, and a tool such as
//! `apply_recipe` runs others in turn, so those checks alone would let one
//! turn write far past the quota. A [`WriteGate`] closes that: the
//! dispatcher asks it before every tool that writes ([`crate::Tool::mutates`])
//! and tells it after, so each next call sees what the last one wrote.
//!
//! The gate goes on the workspace's dispatcher
//! ([`crate::ToolDispatcher::set_write_gate`]). A dispatcher a tool builds for
//! itself has none and asks the one in scope, the same thread-local nesting
//! as the progress sink and the meters. A tool that knows the size of what
//! it will write can ask with that size first ([`admit`]); the check before
//! each tool asks for nothing more than the room already used, so one call
//! can overshoot by its own output, which the track ceiling bounds (about
//! 0.7 GB at 60 minutes). Work outside the turn's tools (a render, the lane
//! drawings' copies) can run beside it, so the user's total overshoot is
//! estimated at about 2 to 3 GB, once: after the next recount every write is
//! refused. The estimate rests on an unmeasured render size; the owner
//! accepted it (#1341), which also records the stricter option.
//!
//! The desktop, the CLI and `edytlab-mcp` set no gate: nothing is checked.

use std::cell::RefCell;
use std::sync::Arc;

/// What decides whether a tool may write, for one user.
pub trait WriteGate: Send + Sync {
    /// `Ok` when `bytes` more fit; `Err` with the sentence the user is shown
    /// when the storage is full or the disk is past its mark. `0` asks only
    /// whether there is room at all.
    fn admit(&self, bytes: u64) -> Result<(), String>;

    /// A tool that may have written has finished: count again.
    fn written(&self);
}

thread_local! {
    static GATE: RefCell<Option<Arc<dyn WriteGate>>> = const { RefCell::new(None) };
}

/// Runs `f` with `gate` as the one in scope on this thread. Nests, and
/// restores the scope before it afterwards, also on a panic.
pub fn scoped<R>(gate: &Arc<dyn WriteGate>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Arc<dyn WriteGate>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous = self.0.take();
            GATE.with(|g| *g.borrow_mut() = previous);
        }
    }
    let previous = GATE.with(|g| g.borrow_mut().replace(Arc::clone(gate)));
    let _restore = Restore(previous);
    f()
}

/// The gate in scope on this thread, if any.
pub fn current() -> Option<Arc<dyn WriteGate>> {
    GATE.with(|g| g.borrow().clone())
}

/// For a tool that knows how many bytes it is about to write: refused when
/// they do not fit the gate in scope. `Ok` with no gate.
pub fn admit(bytes: u64) -> Result<(), String> {
    match current() {
        Some(gate) => gate.admit(bytes),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Room(AtomicU64);
    impl WriteGate for Room {
        fn admit(&self, bytes: u64) -> Result<(), String> {
            if bytes <= self.0.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err("full".into())
            }
        }
        fn written(&self) {}
    }

    #[test]
    fn no_gate_admits_anything() {
        assert_eq!(admit(u64::MAX), Ok(()));
    }

    #[test]
    fn the_scoped_gate_decides_and_scopes_nest_and_restore() {
        let outer: Arc<dyn WriteGate> = Arc::new(Room(AtomicU64::new(10)));
        let inner: Arc<dyn WriteGate> = Arc::new(Room(AtomicU64::new(0)));
        scoped(&outer, || {
            assert_eq!(admit(10), Ok(()));
            scoped(&inner, || assert!(admit(1).is_err()));
            assert_eq!(admit(10), Ok(()), "the outer gate is back");
        });
        assert!(current().is_none());
    }
}
