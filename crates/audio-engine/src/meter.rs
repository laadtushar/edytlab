//! An optional per-thread meter on every render (ADR 0013 §7, #1215).
//!
//! The hosted server counts each user's rendered audio against a daily
//! budget. Renders start from many places (the window's commands, compare,
//! the agent's tools), and all of them come through this crate's two public
//! render entry points, so the count is taken here rather than at each
//! caller. A caller that renders for a user runs inside [`scoped`] with that
//! user's [`RenderMeter`]; a render with no meter in scope (the desktop, the
//! CLI, tests) is not counted and never refused.
//!
//! A render is charged its length before it starts (the requested range,
//! clamped to the session, or the whole session). One that fails or is
//! cancelled is refunded only the share it did not write: all of it when it
//! stopped before writing began, otherwise its charge times the frames left
//! unwritten over the frames asked. So a render cancelled after its last
//! block costs what a finished one does, and render-then-cancel is no way
//! round the budget.
//! A charge the meter refuses fails the render with
//! [`crate::Error::OverBudget`] before anything is written.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::SystemTime;

use session::SessionState;

use crate::TimeRange;

/// Counts rendered audio for one user.
pub trait RenderMeter: Send + Sync {
    /// Charges `secs` of audio about to be rendered, or refuses with the
    /// sentence the render fails with.
    fn charge(&self, secs: f64) -> Result<(), String>;
    /// Gives back `secs` of a charge made `charged_at`, for a render that
    /// did not finish.
    fn refund(&self, secs: f64, charged_at: SystemTime);
}

thread_local! {
    /// Frames the render on this thread has written and was asked for,
    /// reset by [`Charge::take`].
    static WRITTEN: Cell<(u64, u64)> = const { Cell::new((0, 0)) };

    static METER: RefCell<Option<Arc<dyn RenderMeter>>> = const { RefCell::new(None) };
}

/// Runs `f` with `meter` counting every render on this thread; the meter in
/// scope before is restored after, also on a panic. `None` runs `f` with
/// whatever is already in scope.
pub fn scoped<R>(meter: Option<&Arc<dyn RenderMeter>>, f: impl FnOnce() -> R) -> R {
    let Some(meter) = meter else {
        return f();
    };
    struct Restore(Option<Arc<dyn RenderMeter>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let before = self.0.take();
            METER.with(|m| *m.borrow_mut() = before);
        }
    }
    let before = METER.with(|m| m.borrow_mut().replace(Arc::clone(meter)));
    let _restore = Restore(before);
    f()
}

/// The meter in scope on this thread, for code that hands work to another
/// thread and must carry the meter across.
pub fn current() -> Option<Arc<dyn RenderMeter>> {
    METER.with(|m| m.borrow().clone())
}

/// Seconds a render of `state` over `range` produces.
pub fn render_secs(state: &SessionState, range: Option<TimeRange>) -> f64 {
    let rate = f64::from(state.sample_rate.max(1));
    let total = state.length_samples;
    let (start, end) = match range {
        None => (0, total),
        Some(r) => (r.start_frame.min(total), r.end_frame.min(total)),
    };
    end.saturating_sub(start) as f64 / rate
}

/// The render on this thread will write `frames` in all.
pub(crate) fn note_asked(frames: u64) {
    WRITTEN.with(|w| w.set((0, frames)));
}

/// The render on this thread wrote `frames` more.
pub(crate) fn note_written(frames: u64) {
    WRITTEN.with(|w| {
        let (done, asked) = w.get();
        w.set((done.saturating_add(frames), asked));
    });
}

/// A charge taken for one render; settled by [`Charge::settle`], or refunded
/// in full if dropped unsettled (a panic before writing).
pub(crate) struct Charge {
    meter: Option<(Arc<dyn RenderMeter>, f64, SystemTime)>,
}

impl Charge {
    /// Charges the meter in scope, if any, for a render of `state`.
    pub(crate) fn take(state: &SessionState, range: Option<TimeRange>) -> crate::Result<Self> {
        WRITTEN.with(|w| w.set((0, 0)));
        let meter = match current() {
            Some(meter) => {
                let secs = render_secs(state, range);
                meter.charge(secs).map_err(crate::Error::OverBudget)?;
                Some((meter, secs, SystemTime::now()))
            }
            None => None,
        };
        Ok(Self { meter })
    }

    /// The render ended: a finished one keeps its charge; any other is
    /// refunded the share it did not write.
    pub(crate) fn settle(mut self, finished: bool) {
        let Some((meter, secs, at)) = self.meter.take() else {
            return;
        };
        if finished {
            return;
        }
        let unrendered = secs * unwritten_share();
        if unrendered > 0.0 {
            meter.refund(unrendered, at);
        }
    }
}

/// The share of the render on this thread left unwritten: 1 when it never
/// began writing.
fn unwritten_share() -> f64 {
    let (done, asked) = WRITTEN.with(Cell::get);
    if asked == 0 {
        return 1.0;
    }
    (1.0 - done as f64 / asked as f64).clamp(0.0, 1.0)
}

impl Drop for Charge {
    fn drop(&mut self) {
        if let Some((meter, secs, at)) = self.meter.take() {
            meter.refund(secs, at);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// A meter with `left` seconds that records what it was asked.
    struct Budget(Mutex<f64>);

    impl RenderMeter for Budget {
        fn charge(&self, secs: f64) -> Result<(), String> {
            let mut left = self.0.lock().unwrap();
            if secs > *left {
                return Err(format!("only {left} s left"));
            }
            *left -= secs;
            Ok(())
        }
        fn refund(&self, secs: f64, _charged_at: SystemTime) {
            *self.0.lock().unwrap() += secs;
        }
    }

    fn state(seconds: u64) -> SessionState {
        SessionState {
            tracks: Vec::new(),
            bus_routing: session::BusGraph::default(),
            master_chain: Vec::new(),
            tempo_map: session::TempoMap::default(),
            key_map: None,
            transcript: None,
            sample_rate: 1_000,
            length_samples: seconds * 1_000,
            annotations: Vec::new(),
            sync_lock: false,
        }
    }

    #[test]
    fn a_range_is_clamped_to_the_session() {
        let s = state(10);
        assert_eq!(render_secs(&s, None), 10.0);
        let r = |a, b| {
            Some(TimeRange {
                start_frame: a,
                end_frame: b,
            })
        };
        assert_eq!(render_secs(&s, r(2_000, 5_000)), 3.0);
        assert_eq!(render_secs(&s, r(8_000, u64::MAX)), 2.0);
        assert_eq!(render_secs(&s, r(20_000, 30_000)), 0.0);
    }

    #[test]
    fn without_a_meter_nothing_is_charged_or_refused() {
        assert!(current().is_none());
        Charge::take(&state(10), None).unwrap().settle(true);
    }

    #[test]
    fn only_what_was_not_written_is_given_back() {
        let concrete = Arc::new(Budget(Mutex::new(30.0)));
        let meter: Arc<dyn RenderMeter> = concrete.clone();
        let left = || *concrete.0.lock().unwrap();
        scoped(Some(&meter), || {
            Charge::take(&state(10), None).unwrap().settle(true);
            assert_eq!(left(), 20.0, "a finished render keeps its charge");

            Charge::take(&state(10), None).unwrap().settle(false);
            assert_eq!(left(), 20.0, "stopped before writing: all back");

            let halfway = Charge::take(&state(10), None).unwrap();
            note_asked(1000);
            note_written(500);
            halfway.settle(false);
            assert_eq!(left(), 15.0, "half written, five seconds back");

            let at_the_end = Charge::take(&state(10), None).unwrap();
            note_asked(1000);
            note_written(1000);
            at_the_end.settle(false);
            assert_eq!(left(), 5.0, "cancelled after the last block: nothing back");

            let err = Charge::take(&state(10), None).err().expect("over");
            assert!(matches!(err, crate::Error::OverBudget(ref t) if t.contains("5 s left")));
        });
        assert!(current().is_none(), "the scope ends with the closure");
    }

    #[test]
    fn a_scope_restores_the_one_before_also_on_a_panic() {
        let outer: Arc<dyn RenderMeter> = Arc::new(Budget(Mutex::new(1.0)));
        let inner: Arc<dyn RenderMeter> = Arc::new(Budget(Mutex::new(2.0)));
        scoped(Some(&outer), || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                scoped(Some(&inner), || panic!("boom"))
            }));
            assert!(Arc::ptr_eq(&current().unwrap(), &outer));
            scoped(None, || assert!(Arc::ptr_eq(&current().unwrap(), &outer)));
        });
    }
}
