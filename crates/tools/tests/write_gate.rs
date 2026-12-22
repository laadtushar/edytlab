//! The storage check before every tool that writes (security pass, 22 Dec
//! 2026): a chat turn or a recipe runs many tools inside one command, and the
//! hosted server's quota must stop them one call past the limit at most, not
//! only when the command starts. The gate here is a quota over the session's
//! own folder, as the web server's `UserWriteGate` is over the user's.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::json;
use tools::write_gate::{self, WriteGate};

#[path = "support/batch.rs"]
mod batch;
#[path = "support/harness.rs"]
mod harness;
use harness::{err, ok, Session};

const FULL: &str = "your storage is full";

struct FolderQuota {
    dir: PathBuf,
    limit: u64,
    asked: AtomicUsize,
    told: AtomicUsize,
}

impl FolderQuota {
    fn over(dir: &Path, room: u64) -> Arc<Self> {
        Arc::new(Self {
            dir: dir.to_owned(),
            limit: size(dir) + room,
            asked: AtomicUsize::new(0),
            told: AtomicUsize::new(0),
        })
    }
}

impl WriteGate for FolderQuota {
    fn admit(&self, bytes: u64) -> Result<(), String> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if size(&self.dir) + bytes > self.limit {
            Err(format!("{FULL}: delete a project or free space first"))
        } else {
            Ok(())
        }
    }
    fn written(&self) {
        self.told.fetch_add(1, Ordering::SeqCst);
    }
}

fn size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

/// Two seconds of 48 kHz mono silence: about 190 KB on disk.
fn silence() -> serde_json::Value {
    json!({"track": 0, "at": 0.0, "duration": 2.0})
}

#[test]
fn a_run_of_writing_tools_stops_at_the_quota_and_leaves_the_project_whole() {
    let mut s = Session::with_sine(48_000, 1);
    let gate = FolderQuota::over(s.dir.path(), 1_000_000);
    s.dispatcher
        .set_write_gate(Arc::clone(&gate) as Arc<dyn WriteGate>);

    let mut done = 0;
    let mut last_write = 0;
    let refusal = loop {
        let before = size(s.dir.path());
        match s.call("insert_silence", silence()) {
            tools::ToolResult::Error(e) => break e,
            r => {
                ok(r);
                last_write = size(s.dir.path()).saturating_sub(before);
                done += 1;
                assert!(done < 50, "never stopped");
            }
        }
    };
    assert!(refusal.contains(FULL), "{refusal}");
    assert!(done >= 2, "room for a few calls first: {done}");
    assert!(
        size(s.dir.path()) <= gate.limit + last_write,
        "overshoot is the last call's output at most"
    );
    // Stricter, since a tool that knows its result's size asks the gate with
    // it before writing (`output_size::admit`): no overshoot at all.
    assert!(
        size(s.dir.path()) <= gate.limit,
        "the folder stays within the limit: {} > {}",
        size(s.dir.path()),
        gate.limit
    );

    // Refused before it ran: nothing new in history, and what is there plays.
    let head = s.head();
    let count = s.node_count();
    let state = s.state();
    assert!(err(s.call("insert_silence", silence())).contains(FULL));
    s.assert_history_unchanged(head, count, &state);
    assert!(!s.render_pcm(None).is_empty(), "the project still renders");

    // A tool that only reads is not asked and still answers.
    let asked = gate.asked.load(Ordering::SeqCst);
    ok(s.call("list_session", json!({"what": "tracks"})));
    assert_eq!(gate.asked.load(Ordering::SeqCst), asked);
    // Told after every call that entered its tool. insert_silence knows its
    // result's size, so it asks the gate with it (`output_size::admit`) from
    // inside the tool: the two refused calls passed the dispatcher's check
    // (the folder itself was still under the limit), were refused by the
    // size check before writing anything, and are told like any call that
    // ran, since a tool that fails may have written part of its output.
    assert_eq!(
        gate.told.load(Ordering::SeqCst),
        done + 2,
        "told after every call that entered its tool"
    );
}

#[test]
fn under_the_quota_nothing_changes() {
    let mut gated = Session::with_sine(48_000, 1);
    let gate = FolderQuota::over(gated.dir.path(), 1 << 40);
    gated
        .dispatcher
        .set_write_gate(Arc::clone(&gate) as Arc<dyn WriteGate>);
    let mut plain = Session::with_sine(48_000, 1);
    for _ in 0..3 {
        ok(gated.call("insert_silence", silence()));
        ok(plain.call("insert_silence", silence()));
    }
    assert_eq!(gated.node_count(), plain.node_count());
    assert_eq!(gated.render_pcm(None), plain.render_pcm(None));
    // Asked twice a call: by the dispatcher for any room at all, then by
    // the tool for its result's size on disk (`output_size::admit`).
    assert_eq!(gate.asked.load(Ordering::SeqCst), 6);
    assert_eq!(gate.told.load(Ordering::SeqCst), 3);
}

#[test]
fn a_dispatcher_with_no_gate_asks_the_one_in_scope() {
    // As a dispatcher a tool builds for itself does (apply_recipe,
    // batch_apply, rederive): the caller's gate is in scope.
    let mut s = Session::with_sine(48_000, 1);
    let gate: Arc<dyn WriteGate> = FolderQuota::over(s.dir.path(), 0);
    std::fs::write(s.dir.path().join("one-byte-over"), b"x").unwrap();
    ok(s.call("list_session", json!({"what": "tracks"})));
    let refusal = write_gate::scoped(&gate, || err(s.call("insert_silence", silence())));
    assert!(refusal.contains(FULL), "{refusal}");
    ok(s.call("insert_silence", silence()));
}

#[test]
fn a_read_only_tool_that_fills_a_cache_is_asked_too() {
    // render_preview appends no node, but its render lands in the preview
    // cache inside the project folder, which the quota counts.
    let mut s = Session::with_sine(48_000, 1);
    let gate = FolderQuota::over(s.dir.path(), 0);
    std::fs::write(s.dir.path().join("one-byte-over"), b"x").unwrap();
    s.dispatcher
        .set_write_gate(Arc::clone(&gate) as Arc<dyn WriteGate>);
    let head = s.head();
    let refusal = err(s.call("render_preview", json!({ "node_id": s.head().to_hex() })));
    assert!(refusal.contains(FULL), "{refusal}");
    assert_eq!(s.head(), head);
    assert_eq!(gate.asked.load(Ordering::SeqCst), 1);
    let cache = tools::PreviewCache::new(s.dir.path());
    assert_eq!(cache.len(), 0, "nothing cached");
}

/// Lets the first `n` writing calls through, then refuses.
struct Allow {
    left: AtomicUsize,
    asked: AtomicUsize,
}

impl WriteGate for Allow {
    fn admit(&self, _: u64) -> Result<(), String> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.left
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .map(|_| ())
            .map_err(|_| format!("{FULL}: delete a project or free space first"))
    }
    fn written(&self) {}
}

#[test]
fn a_batch_asks_before_every_step_of_every_file() {
    // batch_apply runs the recipe in a session of its own per file, with a
    // dispatcher it builds: each of those steps is asked, not only the
    // batch_apply call that started them.
    let mut s = Session::empty();
    let recipe = batch::make_recipe(&mut s);
    let takes = batch::make_folder(s.dir.path());
    let out = s.dir.path().join("out");
    let gate = Arc::new(Allow {
        left: AtomicUsize::new(3),
        asked: AtomicUsize::new(0),
    });
    s.dispatcher
        .set_write_gate(Arc::clone(&gate) as Arc<dyn WriteGate>);
    let v = match s.call(
        "batch_apply",
        json!({
            "recipe_path": recipe.to_string_lossy(),
            "input_dir": takes.to_string_lossy(),
            "output_dir": out.to_string_lossy(),
        }),
    ) {
        tools::ToolResult::Error(e) => panic!("the batch itself was let in: {e}"),
        r => ok(r),
    };
    assert!(
        gate.asked.load(Ordering::SeqCst) > 3,
        "steps inside the batch were asked: {v}"
    );
    assert_eq!(
        v["succeeded"],
        json!(1),
        "room for one file's two steps: {v}"
    );
    assert_eq!(v["refused"], json!(2), "{v}");
    assert!(
        v.to_string().contains(FULL),
        "the reason reaches the report: {v}"
    );
}
