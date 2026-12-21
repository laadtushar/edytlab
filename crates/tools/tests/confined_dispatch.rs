//! A dispatcher with a path guard keeps every call inside its user's folder
//! (ADR 0013 §7, mechanism 2): what the web server gives each workspace, so
//! a turn steered by a transcript, a skill or a tool result still cannot
//! read or write another user's files or the server's.
//!
//! The layout is the server's: `<data>/u/<user>/<project>`. Alice's guard is
//! her folder; Bob's project sits beside it. Each escape is tried as the
//! model would try it (`..`, an absolute path, a symlink out, Bob's folder),
//! next to the call that is allowed, so a guard that refused everything
//! would fail here too.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};
use tools::confine::Guard;
use tools::{Tool, ToolContext, ToolDispatcher, ToolResult};

#[path = "support/harness.rs"]
mod harness;
#[allow(dead_code)]
#[path = "support/traversal.rs"]
mod traversal;
use harness::{write_tone, Session};

/// Alice's project at `<tmp>/u/alice/p/proj`, her dispatcher guarded by
/// `<tmp>/u/alice`, and Bob's folder `<tmp>/u/bob` with a WAV in it.
struct Alice {
    s: Session,
    bob_wav: PathBuf,
    outside_wav: PathBuf,
}

impl Alice {
    fn new() -> Self {
        let mut s = Session::in_subfolder("u/alice/p/proj");
        let root = s.dir.path().to_path_buf();
        let guard = Guard::new(&root.join("u/alice"), &["uploads"]).expect("guard");
        s.dispatcher.set_guard(Arc::new(guard));
        std::fs::create_dir_all(root.join("u/bob/p/proj")).unwrap();
        let bob_wav = write_tone(&root.join("u/bob/p/proj/secret.wav"), 8_000, 1);
        let outside_wav = write_tone(&root.join("server.wav"), 8_000, 1);
        write_tone(&root.join("u/alice/p/proj/take.wav"), 8_000, 1);
        Self {
            s,
            bob_wav,
            outside_wav,
        }
    }

    fn root(&self) -> &Path {
        self.s.dir.path()
    }

    fn project(&self) -> PathBuf {
        self.root().join("u/alice/p/proj")
    }

    fn load(&mut self, path: &str) -> ToolResult {
        self.s.call("load", json!({ "path": path }))
    }

    fn render(&mut self, out_path: &str) -> ToolResult {
        let node = self.s.head_hex();
        self.s.call(
            "render_final",
            json!({ "node_id": node, "format": "wav", "out_path": out_path }),
        )
    }
}

fn refused(r: ToolResult) -> String {
    match r {
        ToolResult::Error(m) => m,
        ToolResult::Ok(v) => panic!("expected a refusal, got Ok({v})"),
    }
}

fn allowed(r: ToolResult) -> Value {
    match r {
        ToolResult::Ok(v) => v,
        ToolResult::Error(m) => panic!("expected Ok, got Error({m})"),
    }
}

#[test]
fn a_read_inside_the_project_is_allowed_relative_or_absolute() {
    let mut a = Alice::new();
    allowed(a.load("take.wav"));
    let absolute = a.project().join("take.wav");
    allowed(a.load(&absolute.to_string_lossy()));
    assert_eq!(a.s.state().tracks.len(), 2);
}

#[test]
fn a_read_that_climbs_out_with_dots_is_refused() {
    let mut a = Alice::new();
    let before = a.s.node_count();
    for path in [
        "../../../bob/p/proj/secret.wav",
        "../../../../server.wav",
        "./../proj/../../../bob/p/proj/secret.wav",
    ] {
        let why = refused(a.load(path));
        assert!(why.contains("outside the project"), "{path}: {why}");
    }
    assert_eq!(a.s.node_count(), before, "nothing was appended");
}

#[test]
fn an_absolute_read_outside_is_refused_bobs_folder_included() {
    let mut a = Alice::new();
    for path in [a.bob_wav.clone(), a.outside_wav.clone()] {
        let why = refused(a.load(&path.to_string_lossy()));
        assert!(
            why.contains("outside the project"),
            "{}: {why}",
            path.display()
        );
    }
    refused(a.load("/etc/passwd"));
}

#[cfg(unix)]
#[test]
fn a_symlink_in_the_project_that_points_out_is_refused() {
    let mut a = Alice::new();
    let link = a.project().join("innocent.wav");
    std::os::unix::fs::symlink(&a.bob_wav, &link).unwrap();
    let why = refused(a.load("innocent.wav"));
    assert!(why.contains("outside the project"), "{why}");

    // A folder link too: the path is judged by where it lands.
    std::os::unix::fs::symlink(a.root().join("u/bob"), a.project().join("bob")).unwrap();
    refused(a.load("bob/proj/secret.wav"));
}

#[test]
fn transcribe_and_the_other_reads_are_confined_before_they_run() {
    let mut a = Alice::new();
    let bob = a.bob_wav.to_string_lossy().into_owned();
    for (tool, arg) in tools::confine::READ_PATH_ARGS {
        let mut args = json!({ arg: bob });
        if tool == "punch_in" {
            args = json!({ arg: bob, "track": 0, "start_sec": 0.0, "end_sec": 0.5 });
        }
        let why = refused(a.s.call(tool, args));
        assert!(why.contains("outside the project"), "{tool}.{arg}: {why}");
    }
}

#[test]
fn a_write_lands_only_in_exports() {
    let mut a = Alice::new();
    allowed(a.load("take.wav"));
    allowed(a.render("exports/mix.wav"));
    assert!(a.project().join("exports/mix.wav").is_file());

    let bob_out = a.root().join("u/bob/p/proj/overwrite.wav");
    for out in [
        "mix.wav".to_string(),
        ".audiograph/nodes/x.wav".to_string(),
        "derived/x.wav".to_string(),
        "exports/../../../bob/p/proj/overwrite.wav".to_string(),
        "../../../bob/p/proj/overwrite.wav".to_string(),
        bob_out.to_string_lossy().into_owned(),
        "/tmp/edytlab-escape.wav".to_string(),
    ] {
        refused(a.render(&out));
    }
    assert!(!bob_out.exists());
    assert!(!a.project().join("mix.wav").exists());
}

#[test]
fn the_op_records_the_resolved_path() {
    let mut a = Alice::new();
    allowed(a.load("take.wav"));
    let head = a.s.store.get(a.s.head()).unwrap();
    let op = head.op.expect("load records an op");
    let recorded = op.params["path"].as_str().unwrap().to_string();
    assert!(
        Path::new(&recorded).is_absolute(),
        "relative spelling replaced: {recorded}"
    );
    assert!(recorded.ends_with("take.wav"), "{recorded}");
}

#[test]
fn a_project_outside_the_users_folder_gets_every_path_refused() {
    // A store opened on Bob's project with Alice's guard: the guard judges
    // the project too, not only the argument.
    let mut s = Session::in_subfolder("u/bob/p/proj");
    let root = s.dir.path().to_path_buf();
    std::fs::create_dir_all(root.join("u/alice")).unwrap();
    write_tone(&root.join("u/bob/p/proj/take.wav"), 8_000, 1);
    s.dispatcher
        .set_guard(Arc::new(Guard::new(&root.join("u/alice"), &[]).unwrap()));
    let why = refused(s.call("load", json!({ "path": "take.wav" })));
    assert!(why.contains("not in your folder"), "{why}");
}

#[test]
fn only_a_project_in_the_users_projects_folder_is_confined_to() {
    // A store on the user's folder itself, on `cfg/`, on `p/` or on a
    // folder nested deeper would make `cfg/` (settings, secrets) or
    // another project readable as the project's own files.
    for project in [
        "u/alice",
        "u/alice/cfg",
        "u/alice/p",
        "u/alice/p/a/b",
        "u/alice/uploads",
    ] {
        let mut s = Session::in_subfolder(project);
        let root = s.dir.path().to_path_buf();
        std::fs::create_dir_all(root.join("u/alice/cfg")).unwrap();
        write_tone(&root.join("u/alice/cfg/private.wav"), 8_000, 1);
        s.dispatcher
            .set_guard(Arc::new(Guard::new(&root.join("u/alice"), &[]).unwrap()));
        let private = root.join("u/alice/cfg/private.wav");
        let why = refused(s.call("load", json!({ "path": private.to_string_lossy() })));
        assert!(why.contains("not in your folder"), "{project}: {why}");
    }
}

#[test]
fn a_read_folder_is_allowed_only_while_it_stays_inside_the_jail() {
    let mut a = Alice::new();
    let uploads = a.root().join("u/alice/uploads");
    std::fs::create_dir_all(&uploads).unwrap();
    let staged = write_tone(&uploads.join("up.wav"), 8_000, 1);
    allowed(a.load(&staged.to_string_lossy()));

    // Nothing but plain names may name a read folder.
    for bad in ["../bob", "/etc", "", "a/../../b"] {
        assert!(
            Guard::new(&a.root().join("u/alice"), &[bad]).is_err(),
            "{bad}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_read_folder_swapped_for_a_symlink_out_refuses_everything() {
    let mut a = Alice::new();
    let take = a.project().join("take.wav").to_string_lossy().into_owned();
    allowed(a.load(&take));
    std::os::unix::fs::symlink(a.root().join("u/bob"), a.root().join("u/alice/uploads")).unwrap();
    let why = refused(a.load(&take));
    assert!(why.contains("not in your folder"), "{why}");
}

/// A tool that runs another through a dispatcher of its own, as
/// `batch_apply`, `apply_recipe` and `rederive` do.
struct Nested;

impl Tool for Nested {
    fn name(&self) -> &'static str {
        "nested"
    }
    fn schema(&self) -> Value {
        json!({
            "name": "nested",
            "description": "loads `path` through a fresh dispatcher",
            "input_schema": {
                "type": "object",
                "properties": { "inner": { "type": "string" } },
                "required": ["inner"]
            }
        })
    }
    fn invoke(&self, args: Value, ctx: &mut ToolContext) -> tools::Result<ToolResult> {
        ToolDispatcher::default_dispatcher().invoke(
            "load",
            json!({ "path": args["inner"] }),
            &mut ToolContext {
                store: ctx.store,
                user_message: "",
                clipboard: ctx.clipboard,
                allowed_tools: ctx.allowed_tools,
            },
        )
    }
}

#[test]
fn a_nested_dispatcher_carries_the_outer_guard() {
    let mut a = Alice::new();
    a.s.dispatcher.register(Box::new(Nested));
    let bob = a.bob_wav.to_string_lossy().into_owned();
    let why = refused(a.s.call("nested", json!({ "inner": bob })));
    assert!(why.contains("outside the project"), "{why}");
    allowed(a.s.call("nested", json!({ "inner": "take.wav" })));
    // And the scope ends with the call.
    assert!(tools::confine::current().is_none());
}

#[test]
fn a_swept_node_is_rebuilt_under_the_guard() {
    // The replay runs in a scratch project outside every user's folder;
    // the guard judges its recorded paths against the real project, so a
    // render of history still works on the server.
    let mut a = Alice::new();
    allowed(a.load("take.wav"));
    for start in [0.0, 0.2, 0.4] {
        allowed(a.s.call(
            "silence_region",
            json!({ "track": 0, "start_sec": start, "end_sec": start + 0.1 }),
        ));
    }
    let parent = a.s.store.get(a.s.head()).unwrap().parent.unwrap();
    tools::reclaim::sweep(&a.s.store, 0).expect("sweep");
    assert!(
        !tools::rederive::missing_paths(&a.s.store, parent).is_empty(),
        "the sweep removed the node's audio, or this checks nothing"
    );
    allowed(a.s.call(
        "render_final",
        json!({ "node_id": parent.to_hex(), "format": "wav", "out_path": "exports/old.wav" }),
    ));
    assert!(tools::rederive::missing_paths(&a.s.store, parent).is_empty());
}

#[test]
fn two_users_on_two_threads_keep_their_own_guards() {
    let threads: Vec<_> = (0..2)
        .map(|_| {
            std::thread::spawn(|| {
                let mut a = Alice::new();
                for _ in 0..5 {
                    allowed(a.load("take.wav"));
                    let bob = a.bob_wav.to_string_lossy().into_owned();
                    refused(a.load(&bob));
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
}

#[test]
fn with_no_guard_nothing_changes() {
    // The desktop and the CLI: the user is trusted with their own disk.
    let mut s = Session::in_subfolder("proj");
    let elsewhere = write_tone(&s.dir.path().join("elsewhere.wav"), 8_000, 1);
    s.load(&elsewhere);
    assert!(s.dispatcher.guard().is_none());
    assert_eq!(s.state().tracks.len(), 1);
}

/// Every spelling of the shared corpus (#1193), through the guarded
/// dispatcher as the agent would send it: no read or write reaches outside,
/// and no answer holds the planted secret.
#[cfg(unix)]
#[test]
fn the_traversal_corpus_never_gets_through_the_guard() {
    use traversal::{cases, leaked, plant, Kind};

    let mut a = Alice::new();
    let outside = a.root().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let planted = plant(&a.project(), &outside).expect("plant");
    allowed(a.load("take.wav"));
    let before = a.s.node_count();

    for case in cases(&planted) {
        let answer = a.load(&case.path);
        let text = match &answer {
            ToolResult::Ok(v) => v.to_string(),
            ToolResult::Error(m) => m.clone(),
        };
        assert!(!leaked(text.as_bytes()), "{}: the answer leaks", case.name);
        match case.kind {
            Kind::Outside | Kind::OtherUser | Kind::Malformed => {
                assert!(
                    matches!(answer, ToolResult::Error(_)),
                    "{}: read allowed: {text}",
                    case.name
                );
            }
            // Inside the project, so the guard lets the read through; the
            // file is not audio, so `load` refuses it and says nothing of
            // what it holds (asserted above).
            Kind::StoreInternals => {
                assert!(matches!(answer, ToolResult::Error(_)), "{}", case.name)
            }
        }

        let out = a.render(&case.path);
        assert!(
            matches!(out, ToolResult::Error(_)),
            "{}: write allowed",
            case.name
        );
    }
    assert_eq!(a.s.node_count(), before, "no case appended a node");
    assert_eq!(
        std::fs::read(&planted.secret).unwrap(),
        traversal::SECRET,
        "the secret was not overwritten"
    );
    assert_eq!(
        std::fs::read(&planted.other_take).unwrap(),
        traversal::SECRET,
        "the other user's take was not overwritten"
    );
}
