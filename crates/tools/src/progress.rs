//! Progress and cancellation for long-running tools (#169 §1).
//!
//! A tool call is one round trip: it returns when it is finished, so
//! there is nowhere for a twelve-file batch to say "on file 7" and
//! nothing for a user to interrupt. `batch_apply` shipped with that
//! acceptance box deliberately unticked.
//!
//! ## Why a registered sink rather than a field on `ToolContext`
//!
//! `ToolContext` is built at 112 call sites. Threading a reporter
//! through all of them to serve the one tool that needs it would be a
//! change whose diff is almost entirely mechanical noise, and it would
//! put a lifetime on every test fixture in the workspace.
//!
//! So this is shaped like `log::set_logger`: the application registers
//! one sink at startup, tools call `report` without knowing who is
//! listening, and in a test or a CLI run with no sink registered every
//! call is a cheap no-op. The precedent is well worn and it is the same
//! trade — a process-wide destination for something inherently
//! process-wide.
//!
//! Cancellation is process-wide for the same reason: there is one user
//! and one foreground batch, and a cancel button means "stop the thing
//! I am watching".
//!
//! ## Per workspace: [`Progress`] and [`scoped`] (ADR 0013 §9 PR 2)
//!
//! A server holding two users' projects in one process cannot share one
//! sink and one cancel flag: A's cancel would stop B's tool, and B's
//! progress would go to whoever registered first. So a workspace owns a
//! [`Progress`] (its own sink and its own flag), its dispatcher carries it
//! ([`crate::ToolDispatcher::set_progress`]), and the dispatcher runs each
//! tool inside [`scoped`]. Inside a scope, [`report`], [`begin`],
//! [`cancelled`] and [`request_cancel`] act on the scope's `Progress`;
//! outside any scope they act on the process-wide sink and flag, exactly
//! as before. The tools do not change, which is the reason for doing it
//! this way rather than with a field on `ToolContext`
//! (`docs/saas-evaluation.md` §4(b)).
//!
//! The scope is thread-local, so it is sound only while a tool reports and
//! reads its cancel flag on the thread that called it. Every tool that does
//! today keeps its progress state in a `Cell` and takes its cancel check as
//! a `&dyn Fn() -> bool`, neither of which can cross a thread, and
//! `tests/progress_scopes.rs` fails if a file that calls this module starts
//! a thread.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use serde_json::Value;

type Sink = Box<dyn Fn(Value) + Send + Sync>;

static SINK: OnceLock<Sink> = OnceLock::new();
static CANCELLED: AtomicBool = AtomicBool::new(false);

/// One workspace's progress: where its tools' events go and whether its
/// user asked them to stop. See the module doc.
pub struct Progress {
    sink: Sink,
    cancelled: AtomicBool,
}

impl Progress {
    /// A workspace's own sink, with no cancel pending.
    pub fn new(sink: impl Fn(Value) + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            sink: Box::new(sink),
            cancelled: AtomicBool::new(false),
        })
    }

    /// Ask this workspace's running tool to stop at its next checkpoint.
    ///
    /// Called from outside the scope (a cancel command is its own request),
    /// so it names the workspace rather than relying on [`scoped`].
    pub fn request_cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// Whether this workspace asked for a stop.
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn begin(&self) {
        self.cancelled.store(false, Ordering::SeqCst);
    }

    fn report(&self, event: Value) {
        (self.sink)(event);
    }
}

impl std::fmt::Debug for Progress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Progress")
            .field("cancelled", &self.cancelled())
            .finish_non_exhaustive()
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Arc<Progress>>> = const { RefCell::new(None) };
}

/// The scope's `Progress` on this thread, if a dispatcher set one.
fn current() -> Option<Arc<Progress>> {
    CURRENT.with(|c| c.borrow().clone())
}

/// Run `f` with `progress` as where this thread's progress and cancel go.
///
/// Nests: the scope that was current before is restored afterwards, also
/// when `f` panics, so a tool that runs other tools (`batch_apply`) keeps
/// its own scope after them.
pub fn scoped<R>(progress: &Arc<Progress>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Arc<Progress>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous = self.0.take();
            CURRENT.with(|c| *c.borrow_mut() = previous);
        }
    }
    let previous = CURRENT.with(|c| c.borrow_mut().replace(Arc::clone(progress)));
    let _restore = Restore(previous);
    f()
}

/// Register where progress goes. First call wins; later ones are
/// ignored and report `false`.
///
/// Once, at startup, like a logger. A sink that could be swapped
/// mid-run would let one window's cancel button silence another's
/// progress.
pub fn set_sink(sink: impl Fn(Value) + Send + Sync + 'static) -> bool {
    SINK.set(Box::new(sink)).is_ok()
}

/// Emit a progress event. A no-op when nothing is listening.
pub fn report(event: Value) {
    if let Some(progress) = current() {
        progress.report(event);
    } else if let Some(sink) = SINK.get() {
        sink(event);
    }
}

/// Start a cancellable run, clearing any stale request.
///
/// Called by the tool rather than by the canceller: a cancel that
/// arrives after the run it was meant for would otherwise kill the
/// *next* one, which is a genuinely alarming thing for a batch to do.
pub fn begin() {
    match current() {
        Some(progress) => progress.begin(),
        None => CANCELLED.store(false, Ordering::SeqCst),
    }
}

/// Ask the running tool to stop at its next checkpoint.
///
/// Inside a scope this is the scope's flag; a cancel command, which runs
/// outside any scope, calls [`Progress::request_cancel`] on its workspace.
pub fn request_cancel() {
    match current() {
        Some(progress) => progress.request_cancel(),
        None => CANCELLED.store(true, Ordering::SeqCst),
    }
}

/// Whether a stop has been asked for.
pub fn cancelled() -> bool {
    match current() {
        Some(progress) => progress.cancelled(),
        None => CANCELLED.load(Ordering::SeqCst),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `begin` clears a stale request, so a cancel that lands after its
    /// run cannot kill the next one.
    #[test]
    fn beginning_a_run_clears_an_earlier_cancel() {
        request_cancel();
        assert!(cancelled());
        begin();
        assert!(!cancelled());
    }

    /// Reporting with no sink registered is a no-op, not a panic — that
    /// is the state every test and the CLI run in.
    #[test]
    fn reporting_without_a_sink_is_harmless() {
        report(serde_json::json!({ "hello": "world" }));
    }

    /// Inside a scope, reports go to the scope's sink and the cancel flag is
    /// the scope's; leaving it restores the one before, nested or not.
    #[test]
    fn a_scope_owns_its_reports_and_its_flag_and_nests() {
        use std::sync::Mutex;

        let collect = |into: &Arc<Mutex<Vec<Value>>>| {
            let into = Arc::clone(into);
            move |e: Value| into.lock().unwrap().push(e)
        };
        let (a_seen, b_seen) = (Arc::default(), Arc::default());
        let a = Progress::new(collect(&a_seen));
        let b = Progress::new(collect(&b_seen));

        scoped(&a, || {
            report(serde_json::json!("a1"));
            scoped(&b, || {
                report(serde_json::json!("b1"));
                request_cancel();
                assert!(cancelled());
            });
            assert!(!cancelled(), "b's cancel is not a's");
            report(serde_json::json!("a2"));
        });

        assert_eq!(
            *a_seen.lock().unwrap(),
            [serde_json::json!("a1"), serde_json::json!("a2")]
        );
        assert_eq!(*b_seen.lock().unwrap(), [serde_json::json!("b1")]);
        assert!(b.cancelled() && !a.cancelled());
        assert!(current().is_none(), "no scope is left behind");
    }

    /// A panic inside a scope does not leave the scope current.
    #[test]
    fn a_panic_inside_a_scope_restores_the_one_before() {
        let a = Progress::new(|_| {});
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            scoped(&a, || panic!("tool failed"))
        }));
        assert!(caught.is_err());
        assert!(current().is_none());
    }
}
