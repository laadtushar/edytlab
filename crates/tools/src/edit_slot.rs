//! Editing tools take turns for the server's cores (#1340).
//!
//! The rule: on a server, a tool call that works on audio, the agent's or
//! a window command's (which run the same tools), runs only while it holds
//! one of a few shared edit slots, taken first come, first served, and the
//! seconds it holds one count toward its user's daily editing minutes.
//! Drawing a lane that needs a new flattened copy or new peaks waits for a
//! slot too ([`EditSlot::for_command`]), so moving clips with a light tool
//! cannot set off decodes that skip the line, and its seconds count toward
//! the same minutes (#1356), refused only well past them
//! ([`EditMeter::check_drawing`]) so a project still opens at zero.
//!
//! One piece of work is charged once: a drawing that holds a charged slot
//! ([`paid_by_editing_time`]) writes its lane copy without charging render
//! minutes as well (#1369).
//!
//! Every tool that reads samples takes time in step with the audio's length
//! (a time stretch of an hour-long track keeps a core busy for half a
//! minute), and a chat turn may make twenty calls. Without this, four users
//! each running such a turn fill a 4-core server and everyone's commands,
//! uploads and renders slow down. With it, at most [`EditSlots::places`]
//! cores edit at once (one fewer than the server has, at least one) and the
//! rest wait their turn in a [`Line`], which also passes over a user who
//! already holds a slot while someone else waits.
//!
//! Which calls take a slot: every tool but the [`LIGHT`] ones, which never
//! read samples, the model tools, which wait in their own line
//! ([`crate::ml_permit`]) and must not hold an edit slot for minutes while
//! they do, and the [`RENDERS`], which wait for the render permit and are
//! charged render minutes. A new tool takes a slot until someone lists it as light, so a
//! slow tool cannot slip past by being forgotten. A tool that runs others
//! (`batch_apply`) holds one slot for the lot: a call on a thread that
//! already holds one takes no second.
//!
//! The daily minutes are counted as the import slot's are (#1286): the
//! seconds the call held its slot, recorded when it lets go, so a call that
//! is cancelled, fails or panics is charged only for the time it held the
//! slot. A user with none left is refused before waiting, with the meter's
//! own sentence, which says when the day resets.
//!
//! Until a server calls [`configure_server`] nothing here applies: the
//! desktop, the CLI and `edytlab-mcp` run every tool at once, as before.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::line::{Line, Refused};

/// The tools that never read samples: they change only what the session
/// says about its audio (names, gains, pans, markers, effect settings, clip
/// positions) or list it, and stay fast on a large project (each under
/// 0.2 s at 128 tracks and 38,400 clips, measured; storage_report, which
/// walks every node, took 11 s there and takes a slot). Alphabetical.
/// `tests/edit_slot_light_tools.rs` runs each against a budget with no room
/// for any audio and fails if one reads any, so a tool listed here by
/// mistake is caught.
pub const LIGHT: [&str; 31] = [
    "add_effect",
    "add_markers",
    "add_track",
    "create_bus",
    "delete_markers",
    "duplicate_track",
    "export_labels",
    "find_markers",
    "gain",
    "label",
    "list_session",
    "move_clip",
    "mute_all_tracks",
    "mute_track",
    "name_node",
    "remove_clip",
    "remove_effect",
    "remove_send",
    "remove_track",
    "rename_track",
    "reorder_effects",
    "reorder_tracks",
    "set_clip_envelope",
    "set_effect_bypassed",
    "set_effect_params",
    "set_pan",
    "set_send",
    "set_sync_lock",
    "set_track_gain",
    "solo_track",
    "time_shift",
];

/// The tools that are a render and nothing much else: they wait for the one
/// render permit (`render::MAX_CONCURRENT_RENDERS`) and are charged the
/// user's render minutes, so an edit slot would only charge them twice and
/// hold a core's place while they wait their render turn.
pub const RENDERS: [&str; 3] = ["export_multiple", "render_final", "render_preview"];

/// Whether a call of `tool` takes an edit slot on a server.
pub fn takes_a_slot(tool: &str) -> bool {
    let model = [
        crate::ml_permit::MlJob::Transcribe,
        crate::ml_permit::MlJob::Diarize,
        crate::ml_permit::MlJob::Stems,
    ]
    .iter()
    .any(|job| job.tool() == tool);
    !model && !RENDERS.contains(&tool) && !LIGHT.contains(&tool)
}

/// The tool whose first call on each upload is never refused for want of
/// editing time (#1356). `load` decodes its whole file every time, so it is
/// charged like any edit (else a loop of `load` and `remove_track` kept a
/// slot busy all day for nothing). But refusing a user with no time left
/// the file they just uploaded looks like a broken import, so an upload
/// grants one load of what it imported ([`grant_first_load`]): that call is
/// charged but not refused. How many there can be is bounded by uploads,
/// which the import minutes charge (#1286).
pub const FIRST_LOAD_TOOL: &str = "load";

/// Uploads whose first load is still to come, kept at most this long: a
/// day, so a grant does not outlive the day whose import paid for it.
pub const FIRST_LOAD_KEPT: Duration = Duration::from_secs(24 * 60 * 60);

/// Grants one user may hold at once; past it the oldest goes.
pub const MAX_FIRST_LOADS_PER_USER: usize = 64;

/// Each user's uploads whose first load is still to come.
static FIRST_LOADS: Mutex<Vec<(Arc<str>, PathBuf, Instant)>> = Mutex::new(Vec::new());

/// The path a grant is kept under: the file itself, however it was named.
fn grant_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Records that `user` uploaded `path`, so its first load is charged but
/// never refused for want of editing time. Called by the server when an
/// upload's import is in; held in memory only (a restart drops grants, and
/// a load then is charged and checked like any edit).
pub fn grant_first_load(user: &str, path: &Path) {
    let key = grant_key(path);
    let now = Instant::now();
    let mut grants = FIRST_LOADS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    grants.retain(|(_, _, at)| now.duration_since(*at) < FIRST_LOAD_KEPT);
    grants.retain(|(u, p, _)| !(&**u == user && *p == key));
    let held = grants.iter().filter(|(u, _, _)| &**u == user).count();
    if held >= MAX_FIRST_LOADS_PER_USER {
        if let Some(oldest) = grants.iter().position(|(u, _, _)| &**u == user) {
            grants.remove(oldest);
        }
    }
    grants.push((Arc::from(user), key, now));
}

/// Whether a call of `tool` with `args` by `user` is the first load of an
/// upload, taking its grant if `take`.
fn first_load(tool: &str, args: &serde_json::Value, user: Option<&str>, take: bool) -> bool {
    let (Some(user), true) = (user, tool == FIRST_LOAD_TOOL) else {
        return false;
    };
    let Some(path) = args.get("path").and_then(serde_json::Value::as_str) else {
        return false;
    };
    let key = grant_key(Path::new(path));
    let now = Instant::now();
    let mut grants = FIRST_LOADS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(at) = grants.iter().position(|(u, p, when)| {
        &**u == user && *p == key && now.duration_since(*when) < FIRST_LOAD_KEPT
    }) else {
        return false;
    };
    if take {
        grants.remove(at);
    }
    true
}

/// Counts the seconds a user's calls hold an edit slot.
pub trait EditMeter: Send + Sync {
    /// Whether the user has any editing time left today, or the sentence
    /// the call is refused with (it says when the day resets).
    fn check(&self) -> Result<(), String>;
    /// Whether drawing a lane may still start: charged like an edit, but
    /// refused only well past the day's time, so a user who has used it up
    /// can still open a project and see it (#1356), while drawing cannot
    /// become free audio work. With no grace of its own, as [`Self::check`].
    fn check_drawing(&self) -> Result<(), String> {
        self.check()
    }
    /// Adds `secs` the user's call held a slot.
    fn record(&self, secs: f64);
}

/// The longest a call waits for a slot unless the operator says otherwise.
/// A call at the 60-minute track ceiling takes up to about 40 s (a time
/// stretch, measured), so two minutes is a few calls ahead.
pub const DEFAULT_MAX_WAIT: Duration = Duration::from_secs(120);

/// Calls that may wait at once unless the operator says otherwise. Each
/// waiter holds a workspace's lock and maybe its decoded audio.
pub const DEFAULT_MAX_WAITING: usize = 16;

/// Calls one user may have waiting at once: past it only that user is
/// refused (busy, try again shortly), so a page drawing twenty lanes, or a
/// user's several tabs, cannot fill the line for everyone else.
pub const MAX_WAITING_PER_USER: usize = 4;

/// The server's slots.
#[derive(Debug)]
pub struct EditSlots {
    line: Arc<Line>,
}

impl EditSlots {
    /// `places` slots (at least one), refusing a waiter beyond
    /// `max_waiting` and one that waited `max_wait`.
    pub fn new(places: usize, max_waiting: usize, max_wait: Duration) -> Self {
        Self {
            line: Line::with_owner_limit(places, max_waiting, MAX_WAITING_PER_USER, max_wait),
        }
    }

    /// Its number of slots.
    pub fn places(&self) -> usize {
        self.line.places()
    }

    /// Calls holding a slot and calls waiting for one.
    pub fn state(&self) -> crate::line::LineState {
        self.line.state()
    }

    /// The slot for a call of `tool` with `args` by `user`, charged to
    /// `meter`: see [`EditSlot::acquire`].
    pub fn acquire(
        &self,
        tool: &str,
        args: &serde_json::Value,
        user: Option<Arc<str>>,
        meter: Option<Arc<dyn EditMeter>>,
        cancelled: &dyn Fn() -> bool,
        waiting: &dyn Fn(usize),
    ) -> Result<EditSlot, String> {
        if !takes_a_slot(tool) || HELD.with(Cell::get) {
            return Ok(EditSlot::none());
        }
        // The first load of an upload is charged but not refused; its grant
        // is taken only once the call has its slot, so a busy refusal
        // leaves it for the retry.
        let first = first_load(tool, args, user.as_deref(), false);
        if let (Some(meter), false) = (&meter, first) {
            meter.check()?;
        }
        let owner = user.clone();
        let told = Cell::new(false);
        let taken = self.line.take(user, cancelled, &|ahead| {
            told.set(true);
            waiting(ahead);
        });
        if told.get() {
            // The wait is over either way: the strip goes.
            waited(tool);
        }
        let place = taken.map_err(|refused| refusal(tool, refused))?;
        if first {
            first_load(tool, args, owner.as_deref(), true);
        }
        Ok(EditSlot::held(place, meter))
    }
}

/// The words every refusal for want of a slot carries, by which the server
/// answers it as busy (503 with `Retry-After`) rather than as a failure.
pub const BUSY: &str = "the server is busy with other users' edits right now";

/// What a call that got no slot answers. Nothing was changed.
fn refusal(tool: &str, refused: Refused) -> String {
    match refused {
        Refused::Cancelled => {
            format!("{tool} was cancelled while it waited its turn; nothing was changed")
        }
        Refused::Busy { .. } | Refused::Full { .. } => format!(
            "{tool} did not start: {BUSY}. Nothing was changed. \
             Tell the user to try again in a few minutes."
        ),
    }
}

thread_local! {
    /// Whether this thread holds an edit slot now.
    static HELD: Cell<bool> = const { Cell::new(false) };
    /// Whether the slot this thread holds is charged to an edit meter.
    static PAID: Cell<bool> = const { Cell::new(false) };
    /// The edit meter of the command running on this thread: see
    /// [`scoped_meter`].
    static METER: RefCell<Option<Arc<dyn EditMeter>>> = const { RefCell::new(None) };
}

/// Whether this thread holds an edit slot whose seconds are charged to an
/// edit meter. Work done under it is paid by that time, so a lane drawing
/// writes its copy charging no render minutes as well (#1369): one piece of
/// work, one charge. Off a server, and under an uncharged slot, `false`.
pub fn paid_by_editing_time() -> bool {
    HELD.with(Cell::get) && PAID.with(Cell::get)
}

/// Runs `f` with `meter` as the edit meter of the command on this thread,
/// restored after, also on a panic: what [`EditSlot::for_command`] charges,
/// and what a dispatcher with no meter of its own charges its tools to.
/// `None` runs `f` with whatever is in scope already.
pub fn scoped_meter<R>(meter: Option<&Arc<dyn EditMeter>>, f: impl FnOnce() -> R) -> R {
    let Some(meter) = meter else {
        return f();
    };
    struct Restore(Option<Arc<dyn EditMeter>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let before = self.0.take();
            METER.with(|m| *m.borrow_mut() = before);
        }
    }
    let _restore = Restore(METER.with(|m| m.borrow_mut().replace(Arc::clone(meter))));
    f()
}

/// The edit meter in scope on this thread, if any ([`scoped_meter`]).
pub fn current_meter() -> Option<Arc<dyn EditMeter>> {
    METER.with(|m| m.borrow().clone())
}

/// A call's edit slot, given back when dropped (so also on a panic or an
/// early return), recording the seconds it was held to its meter. On the
/// desktop, and for a call that takes none, it holds nothing.
#[derive(Debug)]
#[must_use = "the slot is given back as soon as this is dropped"]
pub struct EditSlot {
    place: Option<crate::line::Place>,
    meter: Option<(Arc<dyn EditMeter>, Instant)>,
}

impl std::fmt::Debug for dyn EditMeter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EditMeter")
    }
}

impl EditSlot {
    /// A slot taken at `place`, charged to `meter` from now.
    fn held(place: crate::line::Place, meter: Option<Arc<dyn EditMeter>>) -> Self {
        HELD.with(|h| h.set(true));
        PAID.with(|p| p.set(meter.is_some()));
        Self {
            place: Some(place),
            meter: meter.map(|m| (m, Instant::now())),
        }
    }

    fn none() -> Self {
        Self {
            place: None,
            meter: None,
        }
    }

    /// Whether it holds a slot.
    pub fn holds(&self) -> bool {
        self.place.is_some()
    }

    /// The slot for a call of `tool` with `args` by `user` under the
    /// server's slots, or
    /// none where no server configured them. A user with no editing time
    /// left is refused before waiting; a call that waited too long, found
    /// the line full or was cancelled is refused with a sentence for the
    /// agent.
    pub fn acquire(
        tool: &str,
        args: &serde_json::Value,
        user: Option<Arc<str>>,
        meter: Option<Arc<dyn EditMeter>>,
        cancelled: &dyn Fn() -> bool,
        waiting: &dyn Fn(usize),
    ) -> Result<Self, String> {
        match SERVER.get() {
            Some(slots) => slots.acquire(tool, args, user, meter, cancelled, waiting),
            None => Ok(Self::none()),
        }
    }

    /// The slot for work a command does on audio outside the agent's tools:
    /// drawing a lane whose clips need a new flattened copy or new peaks
    /// (#1340). The same line, so a user cannot set off decodes by moving
    /// clips that skip it, and charged to the command's edit meter
    /// ([`scoped_meter`], #1356), which may refuse it only well past the
    /// day's time ([`EditMeter::check_drawing`]) before it waits. It cannot
    /// be cancelled and reports nothing while it waits, as the request is
    /// the wait. On the desktop it is no slot at once.
    pub fn for_command(what: &str) -> Result<Self, String> {
        let Some(slots) = SERVER.get() else {
            return Ok(Self::none());
        };
        if HELD.with(Cell::get) {
            return Ok(Self::none());
        }
        let meter = current_meter();
        if let Some(meter) = &meter {
            meter.check_drawing()?;
        }
        let place = slots
            .line
            .take(crate::audio_budget::current_user(), &|| false, &|_| {})
            .map_err(|refused| match refused {
                Refused::Cancelled => format!("{what} was cancelled"),
                Refused::Busy { .. } | Refused::Full { .. } => {
                    format!("{what}: {BUSY}; try again in a few seconds")
                }
            })?;
        Ok(Self::held(place, meter))
    }
}

impl Drop for EditSlot {
    fn drop(&mut self) {
        if self.place.take().is_some() {
            HELD.with(|h| h.set(false));
            PAID.with(|p| p.set(false));
        }
        if let Some((meter, since)) = self.meter.take() {
            meter.record(since.elapsed().as_secs_f64());
        }
    }
}

/// Tells the progress strip that a call of `tool` waits behind `ahead`
/// others, the way a model job's wait is shown.
pub fn report_waiting(tool: &str, ahead: usize) {
    crate::progress::report(serde_json::json!({
        "kind": "edit",
        "index": 0,
        "total": 1,
        "queued": ahead,
        "file": format!(
            "{tool} (waiting for {ahead} other edit{} to finish)",
            if ahead == 1 { "" } else { "s" }
        ),
    }));
}

/// Takes the waiting strip down.
fn waited(tool: &str) {
    crate::progress::report(serde_json::json!({
        "kind": "edit",
        "file": tool,
        "done": true,
    }));
}

static SERVER: OnceLock<EditSlots> = OnceLock::new();

/// Makes `slots` the process's edit slots. Once, at launch, by the server
/// only; `false` if set already (the first stays).
pub fn configure_server(slots: EditSlots) -> bool {
    SERVER.set(slots).is_ok()
}

/// The server's slots, if any.
pub fn server() -> Option<&'static EditSlots> {
    SERVER.get()
}

/// Slots for a server with `cores` cores: one fewer, so commands, uploads
/// and renders keep a core, and at least one.
pub fn places_for(cores: usize) -> usize {
    cores.saturating_sub(1).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn never() -> bool {
        false
    }
    fn quiet(_: usize) {}

    #[derive(Default)]
    struct Minutes {
        left: Mutex<f64>,
        used: Mutex<f64>,
    }
    impl EditMeter for Minutes {
        fn check(&self) -> Result<(), String> {
            if *self.left.lock().unwrap() <= 0.0 {
                Err("editing limit reached for today: 0 of 30 minutes left; it resets at midnight UTC".into())
            } else {
                Ok(())
            }
        }
        fn record(&self, secs: f64) {
            *self.used.lock().unwrap() += secs;
            *self.left.lock().unwrap() -= secs;
        }
    }

    #[test]
    fn slots_leave_a_core_and_never_drop_to_none() {
        assert_eq!(places_for(4), 3);
        assert_eq!(places_for(2), 1);
        assert_eq!(places_for(1), 1);
        assert_eq!(places_for(0), 1);
    }

    #[test]
    fn model_render_and_light_tools_take_no_slot_and_every_other_tool_does() {
        for tool in RENDERS {
            assert!(!takes_a_slot(tool), "{tool}");
        }
        assert!(!takes_a_slot("transcribe"));
        assert!(!takes_a_slot("diarize"));
        assert!(!takes_a_slot("separate_stems"));
        assert!(takes_a_slot("time_stretch"));
        assert!(takes_a_slot("a_tool_nobody_listed"));
        for tool in LIGHT {
            assert!(!takes_a_slot(tool), "{tool}");
        }
    }

    #[test]
    fn a_call_is_charged_the_time_it_held_its_slot_even_when_it_fails() {
        let slots = EditSlots::new(1, 4, Duration::from_secs(5));
        let meter = Arc::new(Minutes::default());
        *meter.left.lock().unwrap() = 60.0;
        let as_meter: Arc<dyn EditMeter> = meter.clone();
        let run = || -> Result<(), String> {
            let _slot = slots.acquire(
                "reverb",
                &serde_json::Value::Null,
                None,
                Some(as_meter.clone()),
                &never,
                &quiet,
            )?;
            std::thread::sleep(Duration::from_millis(120));
            Err("the tool failed".into())
        };
        assert!(run().is_err());
        let used = *meter.used.lock().unwrap();
        assert!((0.1..1.0).contains(&used), "charged {used} s");
        assert_eq!(slots.state().running, 0, "the slot is back");
    }

    #[test]
    fn a_panicking_call_gives_its_slot_back_and_is_charged_its_time() {
        let slots = Arc::new(EditSlots::new(1, 4, Duration::from_secs(5)));
        let meter = Arc::new(Minutes::default());
        *meter.left.lock().unwrap() = 60.0;
        let (s, m): (_, Arc<dyn EditMeter>) = (Arc::clone(&slots), meter.clone());
        let crashed = std::thread::spawn(move || {
            let _slot = s
                .acquire(
                    "reverb",
                    &serde_json::Value::Null,
                    None,
                    Some(m),
                    &never,
                    &quiet,
                )
                .unwrap();
            std::thread::sleep(Duration::from_millis(50));
            panic!("a tool crashed");
        })
        .join();
        assert!(crashed.is_err());
        assert_eq!(slots.state().running, 0, "the slot is back");
        assert!(*meter.used.lock().unwrap() >= 0.05);
        // And the next call gets it at once.
        let _next = slots
            .acquire(
                "reverb",
                &serde_json::Value::Null,
                None,
                None,
                &never,
                &quiet,
            )
            .unwrap();
    }

    #[test]
    fn a_cancelled_wait_is_refused_holds_nothing_and_is_not_charged() {
        let slots = EditSlots::new(1, 4, Duration::from_secs(5));
        std::thread::scope(|scope| {
            let holder = scope.spawn(|| {
                let slot = slots
                    .acquire(
                        "reverb",
                        &serde_json::Value::Null,
                        None,
                        None,
                        &never,
                        &quiet,
                    )
                    .unwrap();
                std::thread::sleep(Duration::from_millis(300));
                drop(slot);
            });
            while slots.state().running == 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
            let meter = Arc::new(Minutes::default());
            *meter.left.lock().unwrap() = 60.0;
            let m: Arc<dyn EditMeter> = meter.clone();
            let err = slots
                .acquire(
                    "reverb",
                    &serde_json::Value::Null,
                    None,
                    Some(m),
                    &|| true,
                    &quiet,
                )
                .unwrap_err();
            assert!(err.contains("cancelled"), "{err}");
            assert_eq!(*meter.used.lock().unwrap(), 0.0, "a wait costs nothing");
            holder.join().unwrap();
        });
        assert_eq!(slots.state().running, 0);
    }

    /// One user may keep at most `MAX_WAITING_PER_USER` calls waiting: the
    /// next is refused as busy at once, and only theirs; another user's
    /// call still joins the line and gets the slot (#1340).
    #[test]
    fn past_their_own_waiting_limit_only_that_user_is_refused() {
        let slots = EditSlots::new(1, 16, Duration::from_secs(5));
        let (a, b): (Arc<str>, Arc<str>) = (Arc::from("a"), Arc::from("b"));
        let held = slots
            .acquire(
                "reverb",
                &serde_json::Value::Null,
                Some(Arc::clone(&a)),
                None,
                &never,
                &quiet,
            )
            .unwrap();
        std::thread::scope(|scope| {
            for _ in 0..MAX_WAITING_PER_USER {
                let (slots, a) = (&slots, Arc::clone(&a));
                scope.spawn(move || {
                    drop(
                        slots
                            .acquire(
                                "reverb",
                                &serde_json::Value::Null,
                                Some(a),
                                None,
                                &never,
                                &quiet,
                            )
                            .unwrap(),
                    )
                });
            }
            while slots.state().waiting < MAX_WAITING_PER_USER {
                std::thread::sleep(Duration::from_millis(2));
            }
            // On its own thread: this one holds a slot, so a call here
            // would be a nested one, which takes none.
            let err = {
                let (slots, a) = (&slots, Arc::clone(&a));
                scope
                    .spawn(move || {
                        slots
                            .acquire(
                                "reverb",
                                &serde_json::Value::Null,
                                Some(a),
                                None,
                                &never,
                                &quiet,
                            )
                            .map(drop)
                    })
                    .join()
                    .unwrap()
                    .unwrap_err()
            };
            assert!(err.contains(BUSY), "{err}");
            let other = {
                let (slots, b) = (&slots, Arc::clone(&b));
                scope.spawn(move || {
                    slots
                        .acquire(
                            "reverb",
                            &serde_json::Value::Null,
                            Some(b),
                            None,
                            &never,
                            &quiet,
                        )
                        .map(drop)
                })
            };
            while slots.state().waiting < MAX_WAITING_PER_USER + 1 {
                std::thread::sleep(Duration::from_millis(2));
            }
            drop(held);
            assert!(other.join().unwrap().is_ok(), "another user still gets in");
        });
        assert_eq!(slots.state().running, 0);
        assert_eq!(slots.state().waiting, 0);
    }

    #[test]
    fn a_user_with_no_time_left_is_told_when_it_resets_before_waiting() {
        let slots = EditSlots::new(1, 4, Duration::from_secs(5));
        let meter = Arc::new(Minutes::default());
        let m: Arc<dyn EditMeter> = meter;
        let err = slots
            .acquire(
                "time_stretch",
                &serde_json::Value::Null,
                None,
                Some(m),
                &never,
                &quiet,
            )
            .unwrap_err();
        assert!(err.contains("resets at midnight UTC"), "{err}");
        assert_eq!(slots.state().running, 0);
    }

    /// A load is charged like any edit and refused at zero, except the
    /// first load of an upload (#1356): charged, never refused. The grant
    /// is one load, the uploader's alone, of the file however it is
    /// spelled, and a busy refusal leaves it for the retry.
    #[test]
    fn only_the_first_load_of_an_upload_is_spared_at_zero() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("upload.wav");
        std::fs::write(&file, b"RIFF").unwrap();
        let args = serde_json::json!({ "path": file.to_str().unwrap() });
        let user: Arc<str> = Arc::from("first-load-dana");
        let slots = EditSlots::new(1, 4, Duration::from_millis(100));
        // Out of time: `left` is 0.
        let meter = Arc::new(Minutes::default());
        let m: Arc<dyn EditMeter> = meter.clone();
        let load = |args: &serde_json::Value, who: &Arc<str>| {
            slots.acquire(
                "load",
                args,
                Some(Arc::clone(who)),
                Some(m.clone()),
                &never,
                &quiet,
            )
        };

        let err = load(&args, &user).unwrap_err();
        assert!(err.contains("resets at midnight UTC"), "{err}");
        assert_eq!(*meter.used.lock().unwrap(), 0.0, "a refusal costs nothing");

        grant_first_load(&user, &file);
        // Someone else's grant is not theirs.
        let eve: Arc<str> = Arc::from("first-load-eve");
        assert!(load(&args, &eve).is_err());

        // A busy refusal leaves the grant. The slot is held on a thread of
        // its own: a thread holding one takes no second.
        let (taken, release) = (std::sync::Barrier::new(2), std::sync::Barrier::new(2));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let other: Arc<str> = Arc::from("first-load-other");
                let held = slots
                    .acquire(
                        "reverb",
                        &serde_json::Value::Null,
                        Some(other),
                        None,
                        &never,
                        &quiet,
                    )
                    .unwrap();
                taken.wait();
                release.wait();
                drop(held);
            });
            taken.wait();
            let busy = load(&args, &user).unwrap_err();
            assert!(busy.contains(BUSY), "{busy}");
            release.wait();
        });

        // The same file spelled another way: loaded, and charged.
        let spelled = dir.path().join(".").join("upload.wav");
        let slot = load(
            &serde_json::json!({ "path": spelled.to_str().unwrap() }),
            &user,
        )
        .expect("the first load of an upload is never refused at zero");
        std::thread::sleep(Duration::from_millis(20));
        drop(slot);
        assert!(*meter.used.lock().unwrap() >= 0.02, "and is charged");

        // Once only.
        let again = load(&args, &user).unwrap_err();
        assert!(again.contains("resets at midnight UTC"), "{again}");
    }

    #[test]
    fn a_user_holds_a_bounded_number_of_first_loads() {
        let dir = tempfile::tempdir().unwrap();
        let user = "first-load-many";
        let files: Vec<PathBuf> = (0..=MAX_FIRST_LOADS_PER_USER)
            .map(|i| dir.path().join(format!("{i}.wav")))
            .collect();
        for f in &files {
            grant_first_load(user, f);
        }
        let args = |f: &Path| serde_json::json!({ "path": f.to_str().unwrap() });
        assert!(
            !first_load("load", &args(&files[0]), Some(user), false),
            "the oldest went"
        );
        assert!(first_load("load", &args(&files[1]), Some(user), false));
        assert!(!first_load(
            "normalize",
            &args(&files[1]),
            Some(user),
            false
        ));
        assert!(!first_load("load", &args(&files[1]), None, false));
    }

    #[test]
    fn a_nested_call_takes_no_second_slot() {
        let slots = EditSlots::new(1, 0, Duration::from_millis(100));
        let outer = slots
            .acquire(
                "batch_apply",
                &serde_json::Value::Null,
                None,
                None,
                &never,
                &quiet,
            )
            .unwrap();
        assert!(outer.holds());
        let inner = slots
            .acquire(
                "reverb",
                &serde_json::Value::Null,
                None,
                None,
                &never,
                &quiet,
            )
            .unwrap();
        assert!(!inner.holds(), "the caller's slot covers it");
        drop(inner);
        drop(outer);
        assert_eq!(slots.state().running, 0);
    }
}
