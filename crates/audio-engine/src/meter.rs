//! An optional per-thread meter on every render (ADR 0013 §7, #1215).
//!
//! The hosted server counts each user's render time against a daily
//! allowance. Renders start from many places (the window's commands,
//! compare, the agent's tools), and all of them come through this crate's
//! two public render entry points, so the count is taken here rather than
//! at each caller. A caller that renders for a user runs inside [`scoped`]
//! with that user's [`RenderMeter`]; a render with no meter in scope (the
//! desktop, the CLI, tests) is not counted, never refused and never
//! stopped.
//!
//! A render is charged the wall time it works, from the moment it is let
//! start to the moment it ends, however it ends: finished, failed,
//! cancelled or panicked. Rendered audio was charged before, by its
//! length, and that let one costly project hold the server's one render
//! line for hours on an allowance of minutes (#1376): what a render costs
//! depends on its tracks, effects and stacked clips, not on its length.
//! Time is what holds the line, so time is what is counted.
//!
//! A render starts only while some time is left
//! ([`crate::Error::OverBudget`] with the meter's sentence otherwise), and
//! one that works past what was left when it started is stopped at the
//! renderer's next stop check: before setup, before each block of at most
//! one second of project audio, and after the last block. So the most it
//! can run past the allowance is the setup and one block. A stopped render
//! fails with [`crate::Error::OverBudget`] and the meter's sentence for a
//! render stopped partway; it is never reported as a user's cancel, which
//! shows nothing.
//!
//! Waiting for the render line happens before a render reaches here, so
//! time spent queued behind someone else is never charged, and a render
//! that is answered from a cache never reaches here at all, so it costs
//! nothing.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::Instant;

thread_local! {
    static METER: RefCell<Option<Arc<dyn RenderMeter>>> = const { RefCell::new(None) };
}

/// Counts one user's render time.
pub trait RenderMeter: Send + Sync {
    /// Refuses with the sentence a render is refused with when no render
    /// time is left today.
    fn check(&self) -> Result<(), String>;
    /// The seconds of render time left today, read live: what every piece
    /// of the user's work has recorded so far, finished or still running.
    /// `None` without a limit.
    fn left(&self) -> Option<f64>;
    /// Charges `secs` of render time already spent, past the allowance if
    /// need be: the work is done.
    fn record(&self, secs: f64);
    /// The sentence for a render stopped partway because it ran through
    /// the `left` seconds there were when it started.
    fn stopped(&self, left: f64) -> String;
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

/// How much work time a running piece of work may hold unrecorded: it
/// records what it has spent each time this much has gone by, so the
/// user's live total counts work still running and two renders of one user
/// at once do not each spend the whole of what was left (#1376). A record
/// writes the user's usage file, so it is not done at every block.
const RECORD_EVERY_SECS: f64 = 0.25;

/// Work timed against the meter in scope: charged the wall time from
/// [`Timed::start`] to its drop, recorded as it goes.
///
/// The renderer's two entry points take one per render; other audio work
/// the meter pays for (a track copy written for a lane or a model tool,
/// #1284) takes one too, so all of a user's render work draws on the same
/// time.
pub struct Timed {
    meter: Option<Running>,
}

struct Running {
    meter: Arc<dyn RenderMeter>,
    /// What was left when the work started, for the sentence.
    left_at_start: f64,
    started: Instant,
    /// Seconds of this work already recorded.
    recorded: Cell<f64>,
}

impl Running {
    /// Records what this work has spent since the last record, if `at
    /// least` that much has gone by; answers what is still unrecorded.
    fn record_due(&self, at_least: f64) -> f64 {
        let spent = self.started.elapsed().as_secs_f64() - self.recorded.get();
        if spent >= at_least && spent > 0.0 {
            self.meter.record(spent);
            self.recorded.set(self.recorded.get() + spent);
            return 0.0;
        }
        spent.max(0.0)
    }
}

impl Timed {
    /// Starts timing against the meter in scope, if any, or refuses with
    /// its sentence when no time is left.
    pub fn start() -> Result<Self, String> {
        let meter = match current() {
            Some(meter) => {
                meter.check()?;
                let left_at_start = meter.left().unwrap_or(f64::INFINITY);
                Some(Running {
                    meter,
                    left_at_start,
                    started: Instant::now(),
                    recorded: Cell::new(0.0),
                })
            }
            None => None,
        };
        Ok(Self { meter })
    }

    /// Whether the user's render time has run out while this work ran:
    /// what is left today, read live, less what this work has spent and not
    /// yet recorded. Never without a meter or a limit.
    pub fn over(&self) -> bool {
        let Some(r) = &self.meter else {
            return false;
        };
        let unrecorded = r.record_due(RECORD_EVERY_SECS);
        r.meter.left().is_some_and(|left| left - unrecorded <= 0.0)
    }

    /// The sentence for work [`Self::over`] stopped.
    pub fn stopped(&self) -> String {
        match &self.meter {
            Some(r) => r.meter.stopped(r.left_at_start),
            None => String::new(),
        }
    }
}

impl Drop for Timed {
    fn drop(&mut self) {
        if let Some(r) = self.meter.take() {
            r.record_due(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use super::*;

    /// A meter with `budget` seconds that records what it was charged.
    struct Budget {
        budget: Option<f64>,
        recorded: Mutex<Vec<f64>>,
    }

    impl Budget {
        fn new(budget: Option<f64>) -> Arc<Self> {
            Arc::new(Self {
                budget,
                recorded: Mutex::new(Vec::new()),
            })
        }
        fn total(&self) -> f64 {
            self.recorded.lock().unwrap().iter().sum()
        }
    }

    impl RenderMeter for Budget {
        fn check(&self) -> Result<(), String> {
            match self.left() {
                Some(left) if left <= 0.0 => Err("none left".to_owned()),
                _ => Ok(()),
            }
        }
        fn left(&self) -> Option<f64> {
            Some((self.budget? - self.total()).max(0.0))
        }
        fn record(&self, secs: f64) {
            self.recorded.lock().unwrap().push(secs);
        }
        fn stopped(&self, left: f64) -> String {
            format!("stopped after {left} s")
        }
    }

    fn scope<R>(budget: &Arc<Budget>, f: impl FnOnce() -> R) -> R {
        let meter: Arc<dyn RenderMeter> = budget.clone();
        scoped(Some(&meter), f)
    }

    #[test]
    fn without_a_meter_nothing_is_charged_refused_or_stopped() {
        assert!(current().is_none());
        let timed = Timed::start().unwrap();
        std::thread::sleep(Duration::from_millis(5));
        assert!(!timed.over());
    }

    #[test]
    fn work_is_charged_the_time_it_took_however_it_ends() {
        let budget = Budget::new(Some(60.0));
        scope(&budget, || {
            let timed = Timed::start().unwrap();
            std::thread::sleep(Duration::from_millis(30));
            drop(timed);
            let _ = std::panic::catch_unwind(|| {
                let _timed = Timed::start().unwrap();
                std::thread::sleep(Duration::from_millis(20));
                panic!("boom");
            });
        });
        let recorded = budget.recorded.lock().unwrap().clone();
        assert_eq!(recorded.len(), 2, "{recorded:?}");
        assert!((0.03..0.5).contains(&recorded[0]), "{recorded:?}");
        assert!((0.02..0.5).contains(&recorded[1]), "a panic is charged too");
    }

    #[test]
    fn no_time_left_refuses_before_any_work() {
        let budget = Budget::new(Some(0.0));
        scope(&budget, || {
            assert_eq!(Timed::start().err().as_deref(), Some("none left"));
        });
        assert!(
            budget.recorded.lock().unwrap().is_empty(),
            "nothing charged"
        );
    }

    #[test]
    fn work_is_over_once_it_has_run_through_what_was_left() {
        let budget = Budget::new(Some(0.05));
        scope(&budget, || {
            let timed = Timed::start().unwrap();
            assert!(!timed.over());
            std::thread::sleep(Duration::from_millis(80));
            assert!(timed.over());
            assert_eq!(timed.stopped(), "stopped after 0.05 s");
        });
        let unlimited = Budget::new(None);
        scope(&unlimited, || {
            let timed = Timed::start().unwrap();
            std::thread::sleep(Duration::from_millis(5));
            assert!(!timed.over(), "no limit never stops");
        });
    }

    /// Two pieces of one user's work at once (a chat render beside an
    /// export) share what is left: each records as it goes, so the other
    /// sees it, and the two together spend about what was left, not twice
    /// it.
    #[test]
    fn two_works_at_once_share_what_is_left() {
        let budget = Budget::new(Some(0.6));
        let meter: Arc<dyn RenderMeter> = budget.clone();
        let started = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..2 {
                let meter = Arc::clone(&meter);
                s.spawn(move || {
                    scoped(Some(&meter), || {
                        let timed = Timed::start().unwrap();
                        while !timed.over() {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                    })
                });
            }
        });
        let total = budget.total();
        // Each alone would run 0.6 s, 1.2 s together; each may hold one
        // record's worth unseen by the other.
        assert!(total < 0.6 + RECORD_EVERY_SECS + 0.1, "charged {total} s");
        assert!(
            started.elapsed().as_secs_f64() < 0.6,
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_scope_restores_the_one_before_also_on_a_panic() {
        let outer: Arc<dyn RenderMeter> = Budget::new(Some(1.0));
        let inner: Arc<dyn RenderMeter> = Budget::new(Some(2.0));
        scoped(Some(&outer), || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                scoped(Some(&inner), || panic!("boom"))
            }));
            assert!(Arc::ptr_eq(&current().unwrap(), &outer));
            scoped(None, || assert!(Arc::ptr_eq(&current().unwrap(), &outer)));
        });
    }
}
