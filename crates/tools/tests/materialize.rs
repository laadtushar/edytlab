//! Swept audio comes back before anything reads it (#98, #356).
//!
//! The history sweep deletes audio only older nodes name, once a replay
//! has proved it can come back. These check the other half: every tool
//! that renders a node or moves the head to one puts that node's audio
//! back first, through `rederive::materialize` — so a swept node plays,
//! renders and exports exactly as it did before the sweep.
//!
//! Each builds real history through the dispatcher, sweeps it with the
//! real sweep at cap 0, and then targets the head's parent, whose audio
//! the sweep removed.

use std::path::PathBuf;

use serde_json::json;
use session::NodeId;
use tools::ToolResult;

#[path = "support/harness.rs"]
mod harness;
use harness::{ok, Session};

impl Session {
    /// A take and four destructive edits to it, so the history names
    /// derived audio the head does not.
    fn with_history() -> Self {
        let mut s = Session::with_take(4.0);
        for start in [0.0, 1.0, 2.0, 3.0] {
            ok(s.call(
                "silence_region",
                json!({ "track": 0, "start_sec": start, "end_sec": start + 0.2 }),
            ));
        }
        s
    }

    /// The head's parent: history, whose derived audio the head does not
    /// name.
    fn parent(&self) -> NodeId {
        self.store
            .get(self.head())
            .expect("head node")
            .parent
            .expect("the head has a parent")
    }

    /// What `node` names, with the bytes each file holds now.
    fn audio_of(&self, node: NodeId) -> Vec<(PathBuf, Vec<u8>)> {
        self.store
            .get(node)
            .expect("node")
            .state
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter().map(|c| c.source_path.clone()))
            .map(|p| {
                let bytes = std::fs::read(&p).expect("read before the sweep");
                (p, bytes)
            })
            .collect()
    }

    /// Sweep everything the sweep may, and check it reached `node`.
    fn sweep_away(&self, node: NodeId) {
        tools::reclaim::sweep(&self.store, 0).expect("sweep");
        assert!(
            !tools::rederive::missing_paths(&self.store, node).is_empty(),
            "the sweep removed the node's audio, or this checks nothing"
        );
    }

    /// Leave nothing a replay could start from: no take to load, and no
    /// older audio to start after. A replay starts from the nearest
    /// ancestor whose audio is on disk, so removing only the take no
    /// longer strands anything.
    fn strand(&self) {
        std::fs::remove_file(self.dir.path().join("take.wav")).expect("remove the take");
        let head: Vec<PathBuf> = self
            .audio_of(self.head())
            .into_iter()
            .map(|(p, _)| p)
            .collect();
        let derived = self.dir.path().join(".audiograph").join("derived");
        for entry in std::fs::read_dir(derived).expect("derived").flatten() {
            if !head.contains(&entry.path()) {
                std::fs::remove_file(entry.path()).expect("remove history's audio");
            }
        }
    }

    fn assert_back(&self, before: &[(PathBuf, Vec<u8>)]) {
        for (path, bytes) in before {
            let now = std::fs::read(path)
                .unwrap_or_else(|_| panic!("{} was not put back", path.display()));
            assert!(&now == bytes, "{} came back different", path.display());
        }
    }
}

#[test]
fn a_swept_node_comes_back_whole_and_byte_identical() {
    let s = Session::with_history();
    let parent = s.parent();
    let before = s.audio_of(parent);
    s.sweep_away(parent);

    let rebuilt = tools::rederive::materialize(&s.store, parent).expect("materialize");

    assert!(!rebuilt.is_empty(), "it says what it rebuilt");
    s.assert_back(&before);
    assert!(tools::rederive::missing_paths(&s.store, parent).is_empty());
}

#[test]
fn a_node_with_everything_on_disk_needs_nothing() {
    let s = Session::with_history();
    let head = s.head();
    let before = s.audio_of(head);

    assert_eq!(
        tools::rederive::materialize(&s.store, head).expect("materialize"),
        Vec::<PathBuf>::new()
    );
    s.assert_back(&before);
}

/// Only `derived/` is the app's to delete, and the only place a replay
/// writes. The user's own source going missing is theirs to fix, and
/// the read reports it as it always has.
#[test]
fn a_missing_source_outside_derived_is_left_to_the_read() {
    let s = Session::with_history();
    std::fs::rename(
        s.dir.path().join("take.wav"),
        s.dir.path().join("moved.wav"),
    )
    .expect("move the take");
    let loaded = s
        .store
        .list_nodes()
        .expect("nodes")
        .into_iter()
        .find(|n| n.parent.is_none())
        .expect("the load")
        .id;

    assert_eq!(
        tools::rederive::materialize(&s.store, loaded).expect("nothing of ours is missing"),
        Vec::<PathBuf>::new()
    );
}

/// A derived file nothing can rebuild is refused, by name, rather than
/// left for a render to play as silence.
#[test]
fn a_file_nothing_can_rebuild_is_refused_by_name() {
    let s = Session::with_history();
    let parent = s.parent();
    let (victim, _) = s
        .audio_of(parent)
        .into_iter()
        .find(|(p, _)| p.starts_with(s.dir.path().join(".audiograph")))
        .expect("derived audio");
    std::fs::remove_file(&victim).expect("remove");
    s.strand();

    let err = tools::rederive::materialize(&s.store, parent).expect_err("cannot rebuild");
    let name = victim.file_name().unwrap().to_string_lossy().to_string();
    assert!(err.contains(&name), "the refusal names the file: {err}");
}

#[test]
fn revert_to_a_swept_node_puts_its_audio_back() {
    let mut s = Session::with_history();
    let parent = s.parent();
    let before = s.audio_of(parent);
    s.sweep_away(parent);

    ok(s.call("revert_to", json!({ "target": parent.to_hex() })));

    s.assert_back(&before);
}

#[test]
fn forking_at_a_swept_node_puts_its_audio_back() {
    let mut s = Session::with_history();
    let parent = s.parent();
    let before = s.audio_of(parent);
    s.sweep_away(parent);

    ok(s.call("fork_node", json!({ "from": parent.to_hex() })));

    assert_eq!(s.head(), parent, "the fork is the new head");
    s.assert_back(&before);
}

#[test]
fn a_diff_applied_to_a_swept_node_puts_its_audio_back() {
    let mut s = Session::with_history();
    let parent = s.parent();
    let before = s.audio_of(parent);
    s.sweep_away(parent);
    let track_id = s.store.get(parent).expect("node").state.tracks[0]
        .id
        .clone();
    let ops = serde_json::to_value(session::SessionDiff {
        modified: vec![(
            session::DiffOp::TrackGain {
                track_id: track_id.clone(),
                value: 0.0,
            },
            session::DiffOp::TrackGain {
                track_id,
                value: -3.0,
            },
        )],
        ..Default::default()
    })
    .expect("diff");

    ok(s.call(
        "apply_diff",
        json!({ "from_node": parent.to_hex(), "branches": [{ "ops": ops }] }),
    ));

    // The branch names the same audio as the node it came from.
    s.assert_back(&before);
}

#[test]
fn previewing_a_swept_node_puts_its_audio_back() {
    let mut s = Session::with_history();
    let parent = s.parent();
    let before = s.audio_of(parent);
    s.sweep_away(parent);

    ok(s.call("render_preview", json!({ "node_id": parent.to_hex() })));

    s.assert_back(&before);
}

#[test]
fn exporting_a_swept_node_puts_its_audio_back() {
    let mut s = Session::with_history();
    let parent = s.parent();
    let before = s.audio_of(parent);
    s.sweep_away(parent);
    let out = s.dir.path().join("export.wav");

    ok(s.call(
        "render_final",
        json!({ "node_id": parent.to_hex(), "format": "wav", "out_path": out }),
    ));

    s.assert_back(&before);
    assert!(out.is_file(), "and the export was written");
}

/// Refusing is the whole point: a revert to a node that cannot be
/// rebuilt must not leave the head on it.
#[test]
fn a_revert_that_cannot_rebuild_leaves_the_head_where_it_was() {
    let mut s = Session::with_history();
    let parent = s.parent();
    let head = s.head();
    s.sweep_away(parent);
    s.strand();

    match s.call("revert_to", json!({ "target": parent.to_hex() })) {
        ToolResult::Error(msg) => assert!(msg.contains("rebuild"), "says why: {msg}"),
        ToolResult::Ok(v) => panic!("reverted to audio that is gone: {v}"),
    }
    assert_eq!(s.head(), head);
}

/// The chain from the head down to `keep` nodes, newest first.
fn chain(s: &Session, keep: usize) -> Vec<NodeId> {
    let mut out = vec![s.head()];
    while out.len() < keep {
        let last = *out.last().unwrap();
        out.push(s.store.get(last).unwrap().parent.expect("long enough"));
    }
    out
}

/// Compaction makes the oldest node it keeps a root, so nothing is left
/// to replay that node's audio from. After a sweep took that audio, the
/// compaction has to put it back before the history it came from goes
/// (#1451), or every undo step it says it keeps is lost.
#[test]
fn compacting_after_a_sweep_keeps_every_kept_undo_step_playable() {
    let mut s = Session::with_history();
    let kept = chain(&s, 3);
    let before: Vec<_> = kept.iter().map(|n| s.audio_of(*n)).collect();
    s.sweep_away(kept[2]);

    let dry = ok(s.call("compact_session", json!({ "keep_last": 3 })));
    assert_eq!(dry["rebuilds_first"], true, "the dry run says so: {dry}");

    let out = ok(s.call("compact_session", json!({ "keep_last": 3, "apply": true })));
    assert_eq!(out["applied"], true, "{out}");

    // Rebuilding the root replayed history that then went: none of that
    // audio is left behind with nothing naming it.
    let named: std::collections::HashSet<PathBuf> = s
        .store
        .list_nodes()
        .unwrap()
        .iter()
        .flat_map(|n| n.state.tracks.iter().flat_map(|t| t.clips.iter()))
        .map(|c| c.source_path.clone())
        .collect();
    let derived = s.dir.path().join(".audiograph").join("derived");
    for entry in std::fs::read_dir(&derived).unwrap().flatten() {
        assert!(
            named.contains(&entry.path()),
            "{} is left with nothing naming it",
            entry.path().display()
        );
    }

    let root = s
        .store
        .get(kept[2])
        .expect("the oldest kept node is still there");
    assert_eq!(root.parent, None, "and is the root now");
    for (node, audio) in kept.iter().zip(&before).rev() {
        ok(s.call("revert_to", json!({ "target": node.to_hex() })));
        s.assert_back(audio);
    }
}

/// When the oldest kept node's audio cannot be rebuilt, the compaction
/// is refused and nothing is removed: no nodes, no files.
#[test]
fn a_compaction_that_cannot_rebuild_what_it_keeps_changes_nothing() {
    let mut s = Session::with_history();
    let kept = chain(&s, 3);
    s.sweep_away(kept[2]);
    s.strand();
    let nodes = s.store.list_nodes().unwrap().len();
    let derived = s.dir.path().join(".audiograph").join("derived");
    let files = std::fs::read_dir(&derived).unwrap().count();

    match s.call("compact_session", json!({ "keep_last": 3, "apply": true })) {
        ToolResult::Error(msg) => assert!(msg.contains("rebuild"), "says why: {msg}"),
        ToolResult::Ok(v) => panic!("compacted away the only way back: {v}"),
    }
    assert_eq!(s.store.list_nodes().unwrap().len(), nodes);
    assert_eq!(std::fs::read_dir(&derived).unwrap().count(), files);
    assert!(s.store.get(kept[2]).unwrap().parent.is_some());
}
