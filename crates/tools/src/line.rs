//! A first-come, first-served line for a few places, shared by the server's
//! queues: model jobs ([`crate::ml_permit`]) and editing tools
//! ([`crate::edit_slot`], #1340).
//!
//! A waiter takes a ticket and waits until it is first in line and a place
//! is free. It is told how many are ahead each time that changes (for the
//! progress strip), reads its Cancel switch while it waits, and is refused
//! once it has waited the line's longest wait. A line that already has its
//! most waiters refuses one more at once, since each waiter may hold memory.
//!
//! A waiter may say whose it is. While anyone else waits, an owner who
//! already holds a place is passed over for the next waiter who holds none,
//! so one user's several tabs cannot take every place. Waiters with no owner
//! are never passed over and never count as holding.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How often a waiter wakes to read its Cancel switch and the clock.
const POLL: Duration = Duration::from_millis(200);

/// Why a waiter got no place. It holds nothing in any of these cases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The line already had its most waiters.
    Full { waiting: usize },
    /// Every place stayed taken for the whole wait.
    Busy { waited: Duration },
    /// The user pressed Cancel while it waited.
    Cancelled,
}

/// The line as it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineState {
    /// Places taken now.
    pub running: usize,
    /// Waiters, in arrival order.
    pub waiting: usize,
}

#[derive(Debug, Default)]
struct Queue {
    running: usize,
    /// Tickets waiting, first come first, with their owners.
    waiting: VecDeque<(u64, Option<Arc<str>>)>,
    next_ticket: u64,
    /// Places each owner holds now.
    holding: HashMap<Arc<str>, usize>,
}

impl Queue {
    /// The ticket that goes next when a place is free: the first whose
    /// owner holds no place, or holds some while no one else waits.
    fn next(&self) -> Option<u64> {
        self.waiting
            .iter()
            .find(|(_, owner)| match owner {
                None => true,
                Some(o) => {
                    self.holding.get(o).copied().unwrap_or(0) == 0
                        || self
                            .waiting
                            .iter()
                            .all(|(_, other)| other.as_ref() == Some(o))
                }
            })
            .map(|(ticket, _)| *ticket)
    }
}

/// A line for `places` holders at once.
#[derive(Debug)]
pub struct Line {
    places: usize,
    max_waiting: usize,
    max_waiting_per_owner: usize,
    max_wait: Duration,
    queue: Mutex<Queue>,
    turn: Condvar,
}

impl Line {
    /// A line with `places` places (at least one), refusing a waiter beyond
    /// `max_waiting` at once and one that waited `max_wait`.
    pub fn new(places: usize, max_waiting: usize, max_wait: Duration) -> Arc<Self> {
        Self::with_owner_limit(places, max_waiting, usize::MAX, max_wait)
    }

    /// [`Line::new`] where one owner may have at most `per_owner` waiters
    /// at once: past that only that owner is refused, so one user's burst
    /// (a page drawing twenty lanes) cannot fill the line for everyone.
    pub fn with_owner_limit(
        places: usize,
        max_waiting: usize,
        per_owner: usize,
        max_wait: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            places: places.max(1),
            max_waiting,
            max_waiting_per_owner: per_owner,
            max_wait,
            queue: Mutex::new(Queue::default()),
            turn: Condvar::new(),
        })
    }

    /// Its number of places.
    pub fn places(&self) -> usize {
        self.places
    }

    /// The line as it stands now.
    pub fn state(&self) -> LineState {
        let queue = self.lock();
        LineState {
            running: queue.running,
            waiting: queue.waiting.len(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        // The queue only changes under the lock: poisoning is ignored.
        self.queue.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Waits for a place for `owner`. `cancelled` is read while it waits;
    /// `waiting(ahead)` is told how many are ahead each time that changes,
    /// and not at all when a place is free at once.
    pub fn take(
        self: &Arc<Self>,
        owner: Option<Arc<str>>,
        cancelled: &dyn Fn() -> bool,
        waiting: &dyn Fn(usize),
    ) -> Result<Place, Refused> {
        let started = Instant::now();
        let mut queue = self.lock();
        let free_now = queue.waiting.is_empty() && queue.running < self.places;
        if !free_now && queue.waiting.len() >= self.max_waiting {
            return Err(Refused::Full {
                waiting: queue.waiting.len(),
            });
        }
        if !free_now {
            if let Some(o) = &owner {
                let theirs = queue
                    .waiting
                    .iter()
                    .filter(|(_, other)| other.as_ref() == Some(o))
                    .count();
                if theirs >= self.max_waiting_per_owner {
                    return Err(Refused::Full {
                        waiting: queue.waiting.len(),
                    });
                }
            }
        }
        let ticket = queue.next_ticket;
        queue.next_ticket += 1;
        queue.waiting.push_back((ticket, owner.clone()));
        let mut told: Option<usize> = None;
        loop {
            if queue.running < self.places && queue.next() == Some(ticket) {
                queue.waiting.retain(|(t, _)| *t != ticket);
                queue.running += 1;
                if let Some(o) = &owner {
                    *queue.holding.entry(Arc::clone(o)).or_insert(0) += 1;
                }
                break;
            }
            let position = queue
                .waiting
                .iter()
                .position(|(t, _)| *t == ticket)
                .expect("a waiting ticket stays in the line until it leaves");
            let ahead = position + queue.running;
            if told != Some(ahead) {
                told = Some(ahead);
                // Not under the lock: the callback reports progress.
                drop(queue);
                waiting(ahead);
                queue = self.lock();
                continue;
            }
            let waited = started.elapsed();
            let refused = if cancelled() {
                Some(Refused::Cancelled)
            } else if waited >= self.max_wait {
                Some(Refused::Busy { waited })
            } else {
                None
            };
            if let Some(refused) = refused {
                queue.waiting.retain(|(t, _)| *t != ticket);
                drop(queue);
                // The waiter behind this one may be next now.
                self.turn.notify_all();
                return Err(refused);
            }
            let wait = POLL.min(self.max_wait - waited);
            queue = self
                .turn
                .wait_timeout(queue, wait)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
        Ok(Place {
            line: Arc::clone(self),
            owner,
        })
    }

    fn release(&self, owner: Option<&Arc<str>>) {
        let mut queue = self.lock();
        queue.running = queue.running.saturating_sub(1);
        if let Some(o) = owner {
            if let Some(n) = queue.holding.get_mut(o) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    queue.holding.remove(o);
                }
            }
        }
        drop(queue);
        self.turn.notify_all();
    }
}

/// A place in a [`Line`], given back when dropped (so also on a panic or an
/// early return).
#[derive(Debug)]
#[must_use = "the place is given back as soon as this is dropped"]
pub struct Place {
    line: Arc<Line>,
    owner: Option<Arc<str>>,
}

impl Drop for Place {
    fn drop(&mut self) {
        self.line.release(self.owner.as_ref());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn never() -> bool {
        false
    }
    fn quiet(_: usize) {}

    #[test]
    fn places_are_taken_in_turn_and_given_back_on_drop() {
        let line = Line::new(1, 4, Duration::from_secs(5));
        let first = line.take(None, &never, &quiet).unwrap();
        assert_eq!(line.state().running, 1);
        let line2 = Arc::clone(&line);
        let waiter = std::thread::spawn(move || line2.take(None, &never, &quiet).map(drop));
        while line.state().waiting == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(first);
        waiter.join().unwrap().unwrap();
        assert_eq!(
            line.state(),
            LineState {
                running: 0,
                waiting: 0
            }
        );
    }

    #[test]
    fn a_full_line_and_a_long_wait_are_refused_and_cancel_stops_a_wait() {
        let line = Line::new(1, 0, Duration::from_millis(300));
        let _held = line.take(None, &never, &quiet).unwrap();
        assert_eq!(
            line.take(None, &never, &quiet).unwrap_err(),
            Refused::Full { waiting: 0 }
        );
        let line = Line::new(1, 4, Duration::from_millis(300));
        let _held = line.take(None, &never, &quiet).unwrap();
        assert!(matches!(
            line.take(None, &never, &quiet),
            Err(Refused::Busy { .. })
        ));
        assert_eq!(
            line.take(None, &|| true, &quiet).unwrap_err(),
            Refused::Cancelled
        );
        assert_eq!(line.state().waiting, 0, "refused waiters leave the line");
    }

    #[test]
    fn past_its_own_limit_only_that_owner_is_refused() {
        let line = Line::with_owner_limit(1, 16, 2, Duration::from_secs(5));
        let (a, b): (Arc<str>, Arc<str>) = (Arc::from("a"), Arc::from("b"));
        let held = line.take(Some(Arc::clone(&a)), &|| false, &|_| {}).unwrap();
        std::thread::scope(|s| {
            for _ in 0..2 {
                let (line, a) = (Arc::clone(&line), Arc::clone(&a));
                s.spawn(move || drop(line.take(Some(a), &|| false, &|_| {}).unwrap()));
            }
            while line.state().waiting < 2 {
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(matches!(
                line.take(Some(Arc::clone(&a)), &|| false, &|_| {}),
                Err(Refused::Full { .. })
            ));
            let other = {
                let (line, b) = (Arc::clone(&line), Arc::clone(&b));
                s.spawn(move || line.take(Some(b), &|| false, &|_| {}).map(drop))
            };
            while line.state().waiting < 3 {
                std::thread::sleep(Duration::from_millis(2));
            }
            drop(held);
            assert!(other.join().unwrap().is_ok(), "another owner still gets in");
        });
        assert_eq!(
            line.state(),
            LineState {
                running: 0,
                waiting: 0
            }
        );
    }

    #[test]
    fn an_owner_holding_a_place_is_passed_over_while_someone_else_waits() {
        let line = Line::new(2, 4, Duration::from_secs(5));
        let a: Arc<str> = Arc::from("a");
        let b: Arc<str> = Arc::from("b");
        let _a1 = line.take(Some(Arc::clone(&a)), &never, &quiet).unwrap();
        let x = line.take(None, &never, &quiet).unwrap();
        // Both places taken. A second "a" waits first, then "b".
        let (l1, a2) = (Arc::clone(&line), Arc::clone(&a));
        let second_a = std::thread::spawn(move || l1.take(Some(a2), &never, &quiet));
        while line.state().waiting < 1 {
            std::thread::sleep(Duration::from_millis(5));
        }
        let (l2, b2) = (Arc::clone(&line), Arc::clone(&b));
        let first_b = std::thread::spawn(move || l2.take(Some(b2), &never, &quiet));
        while line.state().waiting < 2 {
            std::thread::sleep(Duration::from_millis(5));
        }
        // A place frees: "b" goes before the earlier "a", who holds one.
        drop(x);
        let b_place = first_b.join().unwrap().unwrap();
        assert_eq!(line.state().waiting, 1, "the second \"a\" still waits");
        drop(b_place);
        // No one else waits now, so "a" may hold a second place.
        drop(second_a.join().unwrap().unwrap());
    }
}
