//! A lane drawing on the server is charged as editing time (#1356) and its
//! lane copy is charged once (#1369).
//!
//! Drawing a lane that needs a new flattened copy or new peaks holds an
//! edit slot ([`EditSlot::for_command`]). Its seconds go to the command's
//! edit meter, which refuses it only well past the day's time, so a
//! project still opens at zero. While that slot is held the work is paid
//! ([`edit_slot::paid_by_editing_time`]), and the drawing writes its copy
//! with [`flatten_lane_copy_paid`], which charges no render minutes: before,
//! every copy was charged the track's whole length as a render, so an hour
//! of podcast editing ran a day's render minutes out after two cuts. Every
//! other copy ([`flatten_track_file`]: a tool's, a model's) charges the
//! render meter as before. Its own test binary, because the server's slots
//! are set once per process.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use tools::edit_slot::{self, EditMeter, EditSlot, EditSlots};
use tools::{flatten_lane_copy_paid, flatten_track_file, flattened_track_path};

#[path = "support/harness.rs"]
mod harness;
use harness::Session;

/// The server's one slot, and the turn of the test that holds the guard:
/// the tests share the slot, so they run one at a time.
fn server() -> MutexGuard<'static, ()> {
    static ONCE: OnceLock<()> = OnceLock::new();
    static TURN: Mutex<()> = Mutex::new(());
    ONCE.get_or_init(|| {
        assert!(edit_slot::configure_server(EditSlots::new(
            1,
            4,
            Duration::from_secs(10)
        )));
    });
    TURN.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

const OUT: &str = "editing limit reached for today: 0 of 30 minutes left; \
                   it resets at midnight UTC";

/// A day's editing seconds with a grace for drawing.
struct Minutes {
    budget: f64,
    grace: f64,
    used: Mutex<f64>,
    checked_drawing: Mutex<usize>,
}

impl Minutes {
    fn new(budget: f64, grace: f64, used: f64) -> Arc<Self> {
        Arc::new(Self {
            budget,
            grace,
            used: Mutex::new(used),
            checked_drawing: Mutex::new(0),
        })
    }
    fn used(&self) -> f64 {
        *self.used.lock().unwrap()
    }
}

impl EditMeter for Minutes {
    fn check(&self) -> Result<(), String> {
        if self.used() < self.budget {
            Ok(())
        } else {
            Err(OUT.into())
        }
    }
    fn check_drawing(&self) -> Result<(), String> {
        *self.checked_drawing.lock().unwrap() += 1;
        if self.used() < self.budget + self.grace {
            Ok(())
        } else {
            Err(OUT.into())
        }
    }
    fn record(&self, secs: f64) {
        *self.used.lock().unwrap() += secs;
    }
}

/// Render seconds charged.
#[derive(Default)]
struct Renders(Mutex<f64>);

impl audio_engine::meter::RenderMeter for Renders {
    fn charge(&self, secs: f64) -> Result<(), String> {
        *self.0.lock().unwrap() += secs;
        Ok(())
    }
    fn refund(&self, secs: f64, _at: std::time::SystemTime) {
        *self.0.lock().unwrap() -= secs;
    }
}

fn renders() -> (Arc<Renders>, Arc<dyn audio_engine::meter::RenderMeter>) {
    let r = Arc::new(Renders::default());
    let as_meter: Arc<dyn audio_engine::meter::RenderMeter> = r.clone();
    (r, as_meter)
}

fn as_edit(m: &Arc<Minutes>) -> Arc<dyn EditMeter> {
    m.clone()
}

const RATE: u32 = 8_000;

/// Two seconds of sine with its clip moved to 1 s: a three-second track
/// whose lane needs a copy.
fn moved_clip_session() -> Session {
    let mut s = Session::with_sine(RATE, 2);
    let mut state = s.state();
    state.tracks[0].clips[0].start_in_track = u64::from(RATE);
    s.append_state("move the clip to 1 s", state);
    s
}

#[test]
fn a_drawing_is_charged_editing_time_and_its_copy_no_render_minutes() {
    let _turn = server();
    let s = moved_clip_session();
    let clips = s.state().tracks[0].clips.clone();
    let minutes = Minutes::new(60.0, 600.0, 0.0);
    let (charged, render) = renders();
    audio_engine::meter::scoped(Some(&render), || {
        edit_slot::scoped_meter(Some(&as_edit(&minutes)), || {
            let slot = EditSlot::for_command("track 0 could not be drawn").unwrap();
            assert!(slot.holds());
            assert!(edit_slot::paid_by_editing_time());
            std::thread::sleep(Duration::from_millis(50));
            flatten_lane_copy_paid(s.dir.path(), &clips).unwrap();
            drop(slot);
            assert!(!edit_slot::paid_by_editing_time(), "only while it is held");
        });
    });
    assert!(flattened_track_path(s.dir.path(), &clips).exists());
    assert_eq!(
        *charged.0.lock().unwrap(),
        0.0,
        "no render minutes for the copy"
    );
    assert!(minutes.used() >= 0.05, "the drawing's time was counted");
    assert_eq!(*minutes.checked_drawing.lock().unwrap(), 1);
}

#[test]
fn a_drawing_still_starts_at_zero_and_is_refused_only_past_the_grace() {
    let _turn = server();
    // The day used up, the grace not: drawn, and charged.
    let at_zero = Minutes::new(60.0, 600.0, 60.0);
    edit_slot::scoped_meter(Some(&as_edit(&at_zero)), || {
        let slot = EditSlot::for_command("track 0 could not be drawn").unwrap();
        assert!(slot.holds());
    });
    assert!(at_zero.used() > 60.0);

    // Past the grace too: refused before it waits, with when it resets.
    let past = Minutes::new(60.0, 600.0, 660.0);
    let refused = edit_slot::scoped_meter(Some(&as_edit(&past)), || {
        EditSlot::for_command("track 0 could not be drawn").unwrap_err()
    });
    assert_eq!(refused, OUT);
    assert_eq!(past.used(), 660.0, "a refusal costs nothing");
    assert_eq!(edit_slot::server().unwrap().state().running, 0);
}

#[test]
fn any_other_copy_is_charged_render_minutes_as_before() {
    let _turn = server();
    let s = moved_clip_session();
    let clips = s.state().tracks[0].clips.clone();
    let (charged, render) = renders();
    // No edit meter in scope: the slot is taken but charged to no one, so
    // the work is not paid, and a copy is charged the old way.
    audio_engine::meter::scoped(Some(&render), || {
        let slot = EditSlot::for_command("track 0 could not be drawn").unwrap();
        assert!(slot.holds());
        assert!(!edit_slot::paid_by_editing_time());
        flatten_track_file(s.dir.path(), &clips).unwrap();
    });
    assert_eq!(*charged.0.lock().unwrap(), 3.0);

    // A tool's or a model's copy, even under a charged slot.
    let s = moved_clip_session();
    let clips = s.state().tracks[0].clips.clone();
    let (charged, render) = renders();
    let minutes = Minutes::new(60.0, 600.0, 0.0);
    audio_engine::meter::scoped(Some(&render), || {
        edit_slot::scoped_meter(Some(&as_edit(&minutes)), || {
            let _slot = EditSlot::for_command("draw").unwrap();
            flatten_track_file(s.dir.path(), &clips).unwrap();
        });
    });
    assert_eq!(*charged.0.lock().unwrap(), 3.0);
}
