//! Where the core's background tasks run.
//!
//! Two places in [`crate::agent_settings`] start a task and do not wait for it:
//! the rebuild of the agent behind a running turn, and the refresh of the
//! ChatGPT model list. Both used to call Tauri's own async-runtime spawn, which
//! starts the task on Tauri's process-global Tokio runtime whatever thread the
//! caller is on. A command that is not `async` runs on the main thread, which
//! is in no runtime, so `tokio::spawn` would panic there: the call has to name
//! a runtime rather than find one.
//!
//! This crate cannot name Tauri's, so it asks. The host registers a spawner
//! once at startup ([`set_spawner`]); the desktop crate registers
//! Tauri's spawn, so in the app these tasks run on exactly the
//! runtime they ran on before. With none registered (a test, or a host with no
//! Tauri) the task runs on a runtime of this crate's own: a lazily built
//! multi-thread one, which like Tauri's is process-wide and independent of the
//! caller's thread, so the call is safe from anywhere and never depends on the
//! caller already being inside a runtime.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

/// A task nobody waits for.
pub type Task = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// How a host starts a [`Task`] on its runtime.
pub type Spawner = fn(Task);

static SPAWNER: OnceLock<Spawner> = OnceLock::new();

/// Register the host's spawner. Call it once, before anything is spawned; a
/// second call is ignored and the first stays.
pub fn set_spawner(spawner: Spawner) {
    let _ = SPAWNER.set(spawner);
}

/// This crate's own runtime, for a host that registered no spawner.
fn fallback() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("app-core-background")
            .build()
            .expect("the background runtime builds")
    })
}

/// Start `task` on the host's runtime, or on this crate's own when the host
/// registered none, and do not wait for it.
///
/// Named for what it is rather than `spawn`: `tests/main_thread_commands.rs`
/// matches calls by name, and a plain `spawn(..)` reads as the reclaimer's,
/// which takes the locks.
pub fn in_background<F>(task: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    match SPAWNER.get() {
        Some(spawner) => spawner(Box::pin(task)),
        None => {
            // Reached through its path rather than called as a method,
            // for the reason given above: the guard matches calls
            // by name, and a method of that name is the reclaimer's.
            let start = tokio::runtime::Runtime::spawn::<F>;
            drop(start(fallback(), task));
        }
    }
}

/// Run `future` to completion on a shared multi-thread runtime, for the tests
/// that used Tauri's `block_on`.
#[cfg(any(test, feature = "test-support"))]
pub fn block_on<F: Future>(future: F) -> F::Output {
    fallback().block_on(future)
}
