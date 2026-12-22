//! `GET /api/events`: one workspace's events as server-sent events (ADR 0013
//! §2, "`listen`: SSE, not WebSocket").
//!
//! Every event a workspace's commands send through its [`crate::ServerHost`]
//! goes into that host's [`EventHub`]: a numbered ring of the last
//! [`RING_LEN`] events or [`RING_AGE`], whichever is fewer, and a broadcast to
//! the streams open on it. A frame is `id: <epoch>-<seq>`, `event: <name>`,
//! `data: <JSON payload>`, with the desktop's event names unchanged.
//!
//! A browser that reconnects sends the last id it saw as `Last-Event-ID`.
//! If every event after it is still in the ring, they are replayed before the
//! live ones. If not (it slept past the ring, or the process restarted, which
//! changes the epoch), it gets one [`RESYNC`] event instead, on which the page
//! re-reads its state. A stream that falls behind the broadcast gets the same.
//! A comment line every [`KEEP_ALIVE`] keeps proxies from closing the stream.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use futures_util::stream::{self, Stream, StreamExt};
use tokio::sync::broadcast;

use crate::auth::User;
use crate::cmd::{error_body, refusal_status};
use crate::AppState;

/// How many events the ring keeps for a reconnecting browser (§2).
pub const RING_LEN: usize = 512;
/// How long the ring keeps an event (§2).
pub const RING_AGE: Duration = Duration::from_secs(10 * 60);
/// How often an idle stream sends a comment line (§2).
pub const KEEP_ALIVE: Duration = Duration::from_secs(15);
/// The event a browser gets when the events it missed are gone: it re-reads
/// the session head, the tracks and the workspace's status.
pub const RESYNC: &str = "workspace://resync";

/// One event as the stream sends it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// `<epoch>-<seq>`: the hub's epoch and the event's number in it.
    pub id: String,
    /// The event name, as the desktop's.
    pub event: String,
    /// The payload, serialised as JSON.
    pub data: String,
}

struct Stored {
    seq: u64,
    at: Instant,
    frame: Arc<Frame>,
}

struct Ring {
    /// The number the next event gets; the first is 1.
    next: u64,
    frames: VecDeque<Stored>,
}

impl Ring {
    fn trim(&mut self, now: Instant, len: usize, age: Duration) {
        while self.frames.len() > len {
            self.frames.pop_front();
        }
        while self
            .frames
            .front()
            .is_some_and(|f| now.saturating_duration_since(f.at) > age)
        {
            self.frames.pop_front();
        }
    }
}

/// What a new stream starts with, before the live events.
#[derive(Debug, PartialEq, Eq)]
pub enum Catchup {
    /// The events after the browser's last id, oldest first (empty for a
    /// browser with no last id, or one that is up to date).
    Replay(Vec<Arc<Frame>>),
    /// The events it missed are gone; send [`RESYNC`] with this id.
    Resync(String),
}

/// One workspace's event ring and broadcast.
pub struct EventHub {
    epoch: String,
    len: usize,
    age: Duration,
    ring: Mutex<Ring>,
    /// `None` once [`EventHub::close`] has run: open streams end after what
    /// they already have, and new ones end at once.
    live: Mutex<Option<broadcast::Sender<Arc<Frame>>>>,
}

impl Default for EventHub {
    fn default() -> Self {
        Self::with_limits(RING_LEN, RING_AGE)
    }
}

impl EventHub {
    /// A hub keeping at most `len` events, none older than `age`.
    pub fn with_limits(len: usize, age: Duration) -> Self {
        let (live, _) = broadcast::channel(len.max(1));
        Self {
            epoch: uuid::Uuid::new_v4().simple().to_string()[..8].to_owned(),
            len,
            age,
            ring: Mutex::new(Ring {
                next: 1,
                frames: VecDeque::new(),
            }),
            live: Mutex::new(Some(live)),
        }
    }

    fn live(&self) -> std::sync::MutexGuard<'_, Option<broadcast::Sender<Arc<Frame>>>> {
        self.live
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Ends every open stream once it has sent what it already has, and every
    /// later one at once. Row 8 calls it after `workspace://evicted`.
    pub fn close(&self) {
        let _ring = self.ring();
        self.live().take();
    }

    fn ring(&self) -> std::sync::MutexGuard<'_, Ring> {
        self.ring
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn id(&self, seq: u64) -> String {
        format!("{}-{seq}", self.epoch)
    }

    /// Numbers `payload` as the next event, keeps it in the ring and sends it
    /// to every open stream.
    pub fn publish(&self, event: &str, payload: &serde_json::Value) {
        self.publish_at(Instant::now(), event, payload);
    }

    fn publish_at(&self, now: Instant, event: &str, payload: &serde_json::Value) {
        let mut ring = self.ring();
        let seq = ring.next;
        ring.next += 1;
        let frame = Arc::new(Frame {
            id: self.id(seq),
            event: event.to_owned(),
            data: payload.to_string(),
        });
        ring.frames.push_back(Stored {
            seq,
            at: now,
            frame: Arc::clone(&frame),
        });
        ring.trim(now, self.len, self.age);
        // Sent under the lock, so a stream that subscribes in between sees it
        // either in its catch-up or live, never both and never neither. No
        // receiver is not an error: nobody is listening.
        if let Some(live) = self.live().as_ref() {
            let _ = live.send(frame);
        }
    }

    /// Opens a stream for a browser whose last seen id is `last_id`.
    pub fn subscribe(&self, last_id: Option<&str>) -> (Catchup, broadcast::Receiver<Arc<Frame>>) {
        self.subscribe_at(Instant::now(), last_id)
    }

    fn subscribe_at(
        &self,
        now: Instant,
        last_id: Option<&str>,
    ) -> (Catchup, broadcast::Receiver<Arc<Frame>>) {
        let mut ring = self.ring();
        ring.trim(now, self.len, self.age);
        let rx = match self.live().as_ref() {
            Some(live) => live.subscribe(),
            // Closed: a receiver whose sender is already gone ends at once.
            None => broadcast::channel(1).1,
        };
        let latest = ring.next - 1;
        let Some(last_id) = last_id else {
            return (Catchup::Replay(Vec::new()), rx);
        };
        let seen = last_id
            .split_once('-')
            .filter(|(epoch, _)| *epoch == self.epoch)
            .and_then(|(_, seq)| seq.parse::<u64>().ok())
            .filter(|seq| *seq <= latest);
        let Some(seen) = seen else {
            return (Catchup::Resync(self.id(latest)), rx);
        };
        let oldest = ring.frames.front().map_or(ring.next, |f| f.seq);
        if seen + 1 < oldest {
            return (Catchup::Resync(self.id(latest)), rx);
        }
        let missed = ring
            .frames
            .iter()
            .filter(|f| f.seq > seen)
            .map(|f| Arc::clone(&f.frame))
            .collect();
        (Catchup::Replay(missed), rx)
    }

    /// How many streams are open on this hub (row 8 evicts a workspace with
    /// none).
    pub fn subscribers(&self) -> usize {
        self.live()
            .as_ref()
            .map_or(0, broadcast::Sender::receiver_count)
    }

    /// The id the next event would follow: what a browser up to date holds.
    pub fn latest_id(&self) -> String {
        self.id(self.ring().next - 1)
    }
}

fn sse(frame: &Frame) -> Event {
    Event::default()
        .id(frame.id.clone())
        .event(frame.event.clone())
        .data(frame.data.clone())
}

fn resync(id: String) -> Event {
    Event::default().id(id).event(RESYNC).data("null")
}

/// The stream of SSE events for one subscription: the catch-up, then the
/// live events, with a resync in place of any it fell too far behind for.
/// `hold` lives as long as the stream (row 8 passes its subscriber lease).
pub fn events<G: Send + 'static>(
    host: Arc<crate::ServerHost>,
    hold: G,
    catchup: Catchup,
    rx: broadcast::Receiver<Arc<Frame>>,
) -> impl Stream<Item = Result<Event, Infallible>> + Send {
    let first: Vec<Event> = match catchup {
        Catchup::Replay(frames) => frames.iter().map(|f| sse(f)).collect(),
        Catchup::Resync(id) => vec![resync(id)],
    };
    let live = stream::unfold((host, hold, rx), |(host, hold, rx)| async move {
        let mut rx = rx;
        match rx.recv().await {
            Ok(frame) => Some((sse(&frame), (host, hold, rx))),
            Err(broadcast::error::RecvError::Lagged(_)) => {
                let id = host.events().latest_id();
                // Skip what is queued: the page re-reads its state now.
                let rx = rx.resubscribe();
                Some((resync(id), (host, hold, rx)))
            }
            Err(broadcast::error::RecvError::Closed) => None,
        }
    });
    stream::iter(first).chain(live).map(Ok)
}

/// The events route: the caller's own workspace's events. The registry only
/// ever hands a user their own workspace, so a user with none open gets 404
/// (§2: "a subscriber must own the workspace").
pub async fn stream_events(
    State(state): State<AppState>,
    Extension(User(user)): Extension<User>,
    headers: HeaderMap,
) -> Response {
    let sub = match state.registry.subscribe(&user) {
        Ok(sub) => sub,
        Err(refusal) => {
            return error_body(refusal_status(&refusal), &refusal.to_string()).into_response()
        }
    };
    let last_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let host = Arc::clone(sub.host());
    let (catchup, rx) = host.events().subscribe(last_id);
    // The subscriber rides in the stream, so the workspace counts as watched
    // until the browser goes away.
    Sse::new(events(host, sub, catchup, rx))
        .keep_alive(KeepAlive::new().interval(KEEP_ALIVE))
        .into_response()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn names(c: &Catchup) -> Vec<String> {
        match c {
            Catchup::Replay(f) => f.iter().map(|f| f.data.clone()).collect(),
            Catchup::Resync(_) => vec!["resync".into()],
        }
    }

    /// A browser that reconnects with the id of the second of four events
    /// gets the third and fourth, in order.
    #[test]
    fn a_reconnect_replays_what_came_after_its_last_id() {
        let hub = EventHub::default();
        for n in 1..=4 {
            hub.publish("e", &json!(n));
        }
        let (c, _rx) = hub.subscribe(Some(&hub.id(2)));
        assert_eq!(names(&c), vec!["3", "4"]);
    }

    /// Up to date, or with no last id: nothing to replay.
    #[test]
    fn an_up_to_date_or_new_browser_gets_no_replay() {
        let hub = EventHub::default();
        hub.publish("e", &json!(1));
        assert_eq!(
            hub.subscribe(Some(&hub.latest_id())).0,
            Catchup::Replay(vec![])
        );
        assert_eq!(hub.subscribe(None).0, Catchup::Replay(vec![]));
    }

    /// When the ring no longer holds the event after the browser's last id,
    /// it gets a resync carrying the latest id.
    #[test]
    fn a_browser_behind_the_ring_gets_a_resync() {
        let hub = EventHub::with_limits(3, RING_AGE);
        for n in 1..=6 {
            hub.publish("e", &json!(n));
        }
        // 4, 5, 6 are kept; a browser that saw 3 misses nothing.
        assert_eq!(
            names(&hub.subscribe(Some(&hub.id(3))).0),
            vec!["4", "5", "6"]
        );
        assert_eq!(
            hub.subscribe(Some(&hub.id(2))).0,
            Catchup::Resync(hub.id(6))
        );
    }

    /// Events older than the ring's age are gone too.
    #[test]
    fn old_events_leave_the_ring() {
        let hub = EventHub::with_limits(RING_LEN, Duration::from_secs(600));
        let t0 = Instant::now();
        hub.publish_at(t0, "e", &json!(1));
        hub.publish_at(t0 + Duration::from_secs(300), "e", &json!(2));
        let later = t0 + Duration::from_secs(700);
        assert_eq!(
            names(&hub.subscribe_at(later, Some(&hub.id(1))).0),
            vec!["2"]
        );
        assert!(matches!(
            hub.subscribe_at(later, Some(&hub.id(0))).0,
            Catchup::Resync(_)
        ));
    }

    /// An id from another process (another epoch), a future one or garbage
    /// is a resync, never a wrong replay.
    #[test]
    fn a_foreign_id_is_a_resync() {
        let hub = EventHub::default();
        hub.publish("e", &json!(1));
        for id in ["deadbeef-1", &hub.id(9), "nonsense"] {
            assert!(
                matches!(hub.subscribe(Some(id)).0, Catchup::Resync(_)),
                "{id}"
            );
        }
    }

    /// An event published after subscribing arrives live.
    #[tokio::test]
    async fn a_subscriber_receives_live_events() {
        let hub = EventHub::default();
        let (_, mut rx) = hub.subscribe(None);
        assert_eq!(hub.subscribers(), 1);
        hub.publish("marker-changed", &json!(null));
        let frame = rx.recv().await.expect("frame");
        assert_eq!(
            (frame.event.as_str(), frame.data.as_str(), frame.id.clone()),
            ("marker-changed", "null", hub.id(1))
        );
    }

    /// A closed hub delivers what was sent before closing (eviction's
    /// `workspace://evicted`), then ends the stream; a late stream ends at
    /// once.
    #[tokio::test]
    async fn closing_ends_streams_after_what_they_have() {
        let hub = EventHub::default();
        let (_, mut rx) = hub.subscribe(None);
        hub.publish("workspace://evicted", &json!({}));
        hub.close();
        assert_eq!(
            rx.recv().await.expect("evicted").event,
            "workspace://evicted"
        );
        assert!(matches!(
            rx.recv().await,
            Err(broadcast::error::RecvError::Closed)
        ));
        let (_, mut late) = hub.subscribe(None);
        assert!(matches!(
            late.recv().await,
            Err(broadcast::error::RecvError::Closed)
        ));
        assert_eq!(hub.subscribers(), 0);
    }
}
