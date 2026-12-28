//! Edit slots through the dispatcher (#1340), as a server runs every tool:
//! a call that is cancelled while it runs, or that crashes, gives its slot
//! back and is charged only for the time it held it, never for its wait;
//! and a user with no editing time left is told when it resets, before
//! the tool runs. Its own test binary, because the server's slots are set
//! once per process.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tools::dispatcher::{Tool, ToolContext, ToolDispatcher};
use tools::edit_slot::{self, EditMeter, EditSlots};
use tools::progress::Progress;
use tools::ToolResult;

/// One slot, so a second call waits behind the first.
fn server() -> &'static EditSlots {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        assert!(edit_slot::configure_server(EditSlots::new(
            1,
            4,
            Duration::from_secs(10)
        )));
    });
    edit_slot::server().unwrap()
}

/// A day's editing seconds: `left` to spend, `used` so far.
#[derive(Default)]
struct Minutes {
    left: Mutex<f64>,
    used: Mutex<f64>,
}

impl EditMeter for Minutes {
    fn check(&self) -> Result<(), String> {
        if *self.left.lock().unwrap() > *self.used.lock().unwrap() {
            Ok(())
        } else {
            Err("editing limit reached for today: 0 of 30 minutes left; \
                 it resets at midnight UTC"
                .into())
        }
    }

    fn record(&self, secs: f64) {
        *self.used.lock().unwrap() += secs;
    }
}

fn minutes(left: f64) -> Arc<Minutes> {
    let m = Arc::new(Minutes::default());
    *m.left.lock().unwrap() = left;
    m
}

/// A tool that works until it is cancelled (`stop`), sleeps `ms`
/// (`sleep`), or panics (`crash`), as a slow edit can.
struct Probe;

impl Tool for Probe {
    fn name(&self) -> &'static str {
        "probe_edit"
    }

    fn schema(&self) -> Value {
        json!({
            "name": "probe_edit",
            "description": "test probe",
            "input_schema": {
                "type": "object",
                "properties": {"how": {"type": "string"}, "ms": {"type": "integer"}},
                "required": ["how"]
            }
        })
    }

    fn invoke(&self, args: Value, _ctx: &mut ToolContext) -> tools::Result<ToolResult> {
        match args["how"].as_str() {
            Some("stop") => {
                while !tools::progress::cancelled() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(ToolResult::Error("cancelled; nothing was changed".into()))
            }
            Some("crash") => {
                std::thread::sleep(Duration::from_millis(60));
                panic!("the tool crashed");
            }
            _ => {
                let ms = args["ms"].as_u64().unwrap_or(0);
                std::thread::sleep(Duration::from_millis(ms));
                Ok(ToolResult::Ok(json!({"done": true})))
            }
        }
    }
}

/// Runs the probe `how` through a dispatcher charging `meter`, reporting
/// to `progress`, as a user's workspace does.
fn run(how: Value, meter: &Arc<Minutes>, progress: &Arc<Progress>) -> ToolResult {
    let mut dispatcher = ToolDispatcher::new();
    dispatcher.register(Box::new(Probe));
    let m: Arc<dyn EditMeter> = meter.clone();
    dispatcher.set_edit_meter(m);
    dispatcher.set_progress(Arc::clone(progress));
    let prepared = dispatcher
        .prepare("probe_edit", &how, None)
        .expect("prepare");
    let dir = tempfile::tempdir().unwrap();
    let mut store = session::Store::open(dir.path()).expect("store");
    let mut clipboard = None;
    let mut ctx = ToolContext {
        store: &mut store,
        user_message: "",
        clipboard: &mut clipboard,
        allowed_tools: None,
    };
    ToolDispatcher::run(&prepared, how, &mut ctx).expect("run")
}

fn used(meter: &Minutes) -> f64 {
    *meter.used.lock().unwrap()
}

fn wait_until_running(slots: &EditSlots) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while slots.state().running == 0 {
        assert!(Instant::now() < deadline, "the call never took its slot");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// One test, as the cases share the server's one slot.
#[test]
fn slots_are_given_back_and_only_the_time_held_is_charged() {
    let slots = server();

    // Cancelled while it runs: the slot comes back and the call is charged
    // the ~150 ms it held it.
    let meter = minutes(60.0);
    let progress = Progress::unwired();
    std::thread::scope(|s| {
        let call = s.spawn(|| run(json!({"how": "stop"}), &meter, &progress));
        wait_until_running(slots);
        std::thread::sleep(Duration::from_millis(150));
        progress.request_cancel();
        assert!(matches!(call.join().unwrap(), ToolResult::Error(_)));
    });
    assert_eq!(slots.state().running, 0, "the slot is back");
    let held = used(&meter);
    assert!((0.14..1.0).contains(&held), "charged {held} s");

    // Crashed: the slot comes back and the crash is charged its time.
    let meter = minutes(60.0);
    let crashed = std::thread::scope(|s| {
        s.spawn(|| run(json!({"how": "crash"}), &meter, &Progress::unwired()))
            .join()
    });
    assert!(crashed.is_err(), "the probe panics");
    assert_eq!(slots.state().running, 0, "the slot is back after a crash");
    assert!(
        (0.05..1.0).contains(&used(&meter)),
        "charged {} s",
        used(&meter)
    );

    // Waited 400 ms behind another user's call, then ran 100 ms: charged
    // the 100 ms it held, not the wait.
    let (first, second) = (minutes(60.0), minutes(60.0));
    std::thread::scope(|s| {
        let a = s.spawn(|| {
            run(
                json!({"how": "sleep", "ms": 400}),
                &first,
                &Progress::unwired(),
            )
        });
        wait_until_running(slots);
        let b = s.spawn(|| {
            run(
                json!({"how": "sleep", "ms": 100}),
                &second,
                &Progress::unwired(),
            )
        });
        assert!(matches!(a.join().unwrap(), ToolResult::Ok(_)));
        assert!(matches!(b.join().unwrap(), ToolResult::Ok(_)));
    });
    let waited_then_held = used(&second);
    assert!(
        (0.09..0.3).contains(&waited_then_held),
        "charged {waited_then_held} s for 100 ms held after a 400 ms wait"
    );
    assert!(used(&first) >= 0.39);

    // No time left: told when it resets, before the tool runs.
    let spent = minutes(60.0);
    spent.record(60.0);
    let ToolResult::Error(answer) = run(
        json!({"how": "sleep", "ms": 0}),
        &spent,
        &Progress::unwired(),
    ) else {
        panic!("a user with no editing time left ran a tool");
    };
    assert!(answer.contains("it resets at midnight UTC"), "{answer}");
    assert_eq!(used(&spent), 60.0, "a refusal costs nothing");
    assert_eq!(slots.state().running, 0);
}
