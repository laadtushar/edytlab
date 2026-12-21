//! Two workspaces in one process do not see each other's progress or
//! cancel (ADR 0013 §9 PR 2, `docs/saas-evaluation.md` §4(b)).
//!
//! Each workspace gives its dispatcher its own `tools::progress::Progress`.
//! Two batches run at once on two threads; one cancels itself from its own
//! progress sink, as a user pressing Cancel does, and the other must finish
//! every file and hear none of the first one's events. The process-wide sink
//! must hear nothing at all, because every call here ran in a scope.
//!
//! In its own test binary because it registers the process-wide sink, which
//! can be registered once per process.

use std::path::Path;
use std::sync::{Arc, Barrier, Mutex};

use serde_json::{json, Value};
use tools::progress::Progress;

#[path = "support/batch.rs"]
mod batch;
#[path = "support/harness.rs"]
mod harness;
use batch::{make_folder, make_recipe};
use harness::{ok, Session};

// Shared by path, as every source-scanning guard does.
#[path = "../../../test-support/rust_source_scan.rs"]
#[allow(dead_code)]
mod rust_source_scan;
use rust_source_scan::{lex, without_test_items, Tok};

type Seen = Arc<Mutex<Vec<Value>>>;

/// Run a three-file batch in a project of its own, reporting to `seen`.
/// When `cancel_self` is set, the workspace's sink presses its own Cancel on
/// the first file. Both workspaces meet at `both_started` on their first
/// event, so the cancel lands while the other batch is running.
fn run_batch(seen: Seen, cancel_self: bool, both_started: Arc<Barrier>) -> Value {
    let progress: Arc<Mutex<Option<Arc<Progress>>>> = Arc::default();
    let me = Arc::clone(&progress);
    let sink_seen = Arc::clone(&seen);
    let workspace = Progress::new(move |e| {
        sink_seen.lock().unwrap().push(e.clone());
        if e["index"] == json!(0) {
            both_started.wait();
            if cancel_self {
                if let Some(p) = me.lock().unwrap().as_ref() {
                    p.request_cancel();
                }
            }
        }
    });
    *progress.lock().unwrap() = Some(Arc::clone(&workspace));

    let mut s = Session::empty();
    s.dispatcher.set_progress(workspace);
    let recipe = make_recipe(&mut s);
    let takes = make_folder(s.dir.path());
    ok(s.call(
        "batch_apply",
        json!({
            "recipe_path": recipe.to_string_lossy(),
            "input_dir": takes.to_string_lossy(),
            "output_dir": s.dir.path().join("out").to_string_lossy(),
        }),
    ))
}

#[test]
fn one_workspaces_progress_and_cancel_are_invisible_to_another() {
    let process_wide: Seen = Arc::default();
    let heard = Arc::clone(&process_wide);
    assert!(
        tools::progress::set_sink(move |e| heard.lock().unwrap().push(e)),
        "the only registration in this process"
    );

    let (a_seen, b_seen): (Seen, Seen) = (Arc::default(), Arc::default());
    let both_started = Arc::new(Barrier::new(2));
    let a = {
        let (seen, barrier) = (Arc::clone(&a_seen), Arc::clone(&both_started));
        std::thread::spawn(move || run_batch(seen, true, barrier))
    };
    let b = {
        let (seen, barrier) = (Arc::clone(&b_seen), Arc::clone(&both_started));
        std::thread::spawn(move || run_batch(seen, false, barrier))
    };
    let (a, b) = (a.join().unwrap(), b.join().unwrap());

    assert_eq!(a["cancelled"], json!(true), "A stopped when A asked: {a}");
    assert_eq!(a["attempted"], json!(1), "{a}");
    assert_ne!(
        b["cancelled"],
        json!(true),
        "A's cancel did not stop B: {b}"
    );
    assert_eq!(b["attempted"], json!(3), "B ran every file: {b}");

    let a_seen = a_seen.lock().unwrap().clone();
    let b_seen = b_seen.lock().unwrap().clone();
    let files =
        |events: &[Value]| -> usize { events.iter().filter(|e| e["done"].is_null()).count() };
    assert_eq!(files(&a_seen), 1, "A heard only its one file: {a_seen:?}");
    assert_eq!(
        files(&b_seen),
        3,
        "B heard its three files and no more: {b_seen:?}"
    );
    assert_eq!(
        b_seen.last().map(|e| e["done"].clone()),
        Some(json!(true)),
        "{b_seen:?}"
    );
    assert!(
        process_wide.lock().unwrap().is_empty(),
        "nothing reached the process-wide sink: {:?}",
        process_wide.lock().unwrap()
    );
}

/// The scope is thread-local, so it holds only while a tool reports and
/// reads its cancel flag on the thread that called it. A file under `src/`
/// that names `progress` must not start a thread; one that needs to takes the
/// scope's `Progress` across with it, and changes this test on purpose.
#[test]
fn no_file_that_reports_progress_starts_a_thread() {
    let mut offenders = Vec::new();
    let mut checked = 0;
    let mut dirs = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") || path.ends_with("progress.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            // Code only: no comments, literals or test-only items.
            let idents: Vec<String> = without_test_items(&lex(&source))
                .into_iter()
                .filter_map(|t| match t.tok {
                    Tok::Ident(name) => Some(name),
                    _ => None,
                })
                .collect();
            if !idents.iter().any(|i| i == "progress") {
                continue;
            }
            checked += 1;
            let starts_a_thread = idents.iter().any(|i| i == "rayon" || i == "spawn_blocking")
                || idents.windows(2).any(|w| {
                    w[0] == "thread" && matches!(w[1].as_str(), "spawn" | "scope" | "Builder")
                });
            if starts_a_thread {
                offenders.push(path.display().to_string());
            }
        }
    }
    assert!(
        checked >= 7,
        "the scan found the tools that report ({checked})"
    );
    assert!(offenders.is_empty(), "{offenders:#?}");
}
