//! The line renders wait in, and `job://queued` (ADR 0013 §2, #1189).
//!
//! The process runs one render at a time (`tools::render::RenderPermit`,
//! ADR 0011). A render command takes a [`Ticket`] here before it runs, so
//! the waiting ones are served in arrival order and each knows its place:
//! position 1 is next, 0 is running. When a waiting render has become a job
//! (the 5 s rule), each change of its place is sent as [`JOB_QUEUED`]
//! `{"job", "position", "kind"}`; `job://done` follows as usual.
//!
//! The line holds the window's render commands. The agent's renders inside
//! a turn still wait on the permit itself, unseen here, so a position is a
//! lower bound while a turn is rendering.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use app_core::host::Host;
use serde_json::json;
use tokio::sync::watch;

/// The event a queued job's place is sent as.
pub const JOB_QUEUED: &str = "job://queued";

struct Line {
    next: u64,
    /// Tickets in order; the first `slots` are running.
    order: VecDeque<(u64, watch::Sender<usize>)>,
}

/// One kind of work's line, shared by every user of the process.
pub struct JobQueue {
    kind: &'static str,
    slots: usize,
    line: Arc<Mutex<Line>>,
}

impl JobQueue {
    /// A line for `kind` (`"render"`) running `slots` at once.
    pub fn new(kind: &'static str, slots: usize) -> Self {
        Self {
            kind,
            slots: slots.max(1),
            line: Arc::new(Mutex::new(Line {
                next: 0,
                order: VecDeque::new(),
            })),
        }
    }

    /// The kind of work, as `job://queued` names it.
    pub fn kind(&self) -> &'static str {
        self.kind
    }

    /// How many are waiting, not counting the running ones.
    pub fn waiting(&self) -> usize {
        lock(&self.line).order.len().saturating_sub(self.slots)
    }

    /// Joins the end of the line.
    pub fn join(&self) -> Ticket {
        let mut line = lock(&self.line);
        let id = line.next;
        line.next += 1;
        let position = line.order.len().saturating_sub(self.slots - 1);
        let (tx, rx) = watch::channel(position);
        line.order.push_back((id, tx));
        Ticket {
            id,
            kind: self.kind,
            slots: self.slots,
            line: Arc::clone(&self.line),
            place: rx,
        }
    }
}

/// A place in a [`JobQueue`]; leaving the line (dropping it, also when the
/// work fails or panics) moves everyone behind it up.
pub struct Ticket {
    id: u64,
    kind: &'static str,
    slots: usize,
    line: Arc<Mutex<Line>>,
    place: watch::Receiver<usize>,
}

impl Ticket {
    /// 0 while running, else how many are ahead of it, counting this one
    /// (1 = next).
    pub fn position(&self) -> usize {
        *self.place.borrow()
    }

    /// A view of this ticket's place that outlives it (it reads 0 once the
    /// ticket has run), for `workspace_status`.
    pub fn watch(&self) -> watch::Receiver<usize> {
        self.place.clone()
    }

    /// Waits until it is this ticket's turn.
    pub async fn turn(&mut self) {
        // The sender lives in the line until this ticket drops it, so
        // `wait_for` only ends at position 0.
        let _ = self.place.wait_for(|p| *p == 0).await;
    }

    /// Sends this ticket's place as [`JOB_QUEUED`] for `job` through
    /// `host`; see [`announce`].
    pub fn announce(&self, job: String, host: Arc<dyn Host>) {
        announce(self.watch(), job, host, self.kind);
    }
}

/// Sends the place `place` reads as [`JOB_QUEUED`] `{job, position, kind}`
/// through `host`, now and at each change, until it reaches 0 (its turn) or
/// its ticket is gone. Spawned on the runtime; it ends by itself.
pub fn announce(
    mut place: watch::Receiver<usize>,
    job: String,
    host: Arc<dyn Host>,
    kind: &'static str,
) {
    tokio::spawn(async move {
        loop {
            let position = *place.borrow_and_update();
            if position == 0 {
                return;
            }
            host.emit(
                JOB_QUEUED,
                json!({ "job": job, "position": position, "kind": kind }),
            );
            if place.changed().await.is_err() {
                return;
            }
        }
    });
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut line = lock(&self.line);
        line.order.retain(|(id, _)| *id != self.id);
        for (i, (_, tx)) in line.order.iter().enumerate() {
            let position = (i + 1).saturating_sub(self.slots);
            tx.send_if_modified(|p| {
                let moved = *p != position;
                *p = position;
                moved
            });
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use app_core::host::test_support::CollectingHost;

    use super::*;

    #[test]
    fn places_count_from_the_running_one() {
        let queue = JobQueue::new("render", 1);
        let a = queue.join();
        let b = queue.join();
        let c = queue.join();
        assert_eq!((a.position(), b.position(), c.position()), (0, 1, 2));
        assert_eq!(queue.waiting(), 2);
        drop(a);
        assert_eq!((b.position(), c.position()), (0, 1));
        drop(b);
        assert_eq!(c.position(), 0);
        assert_eq!(queue.waiting(), 0);
    }

    #[test]
    fn leaving_from_the_middle_moves_only_those_behind() {
        let queue = JobQueue::new("render", 1);
        let a = queue.join();
        let b = queue.join();
        let c = queue.join();
        drop(b);
        assert_eq!((a.position(), c.position()), (0, 1));
    }

    #[tokio::test]
    async fn turns_come_in_arrival_order() {
        let queue = Arc::new(JobQueue::new("render", 1));
        let first = queue.join();
        let mut second = queue.join();
        let waiter = tokio::spawn(async move {
            second.turn().await;
            second.position()
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!waiter.is_finished(), "the second waits for the first");
        drop(first);
        assert_eq!(waiter.await.unwrap(), 0);
    }

    /// A queued job's place goes out as `job://queued` on each change, and
    /// nothing more once its turn has come.
    #[tokio::test]
    async fn a_waiting_job_announces_each_new_place() {
        let host = Arc::new(CollectingHost::default());
        let queue = JobQueue::new("render", 1);
        let a = queue.join();
        let b = queue.join();
        let c = queue.join();
        c.announce("j3".into(), host.clone());
        settle().await;
        drop(a);
        settle().await;
        drop(b);
        settle().await;
        let places: Vec<_> = host
            .events()
            .into_iter()
            .map(|(name, payload)| {
                assert_eq!(name, JOB_QUEUED);
                assert_eq!(payload["job"], "j3");
                assert_eq!(payload["kind"], "render");
                payload["position"].as_u64().unwrap()
            })
            .collect();
        assert_eq!(places, vec![2, 1]);
    }

    async fn settle() {
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}
