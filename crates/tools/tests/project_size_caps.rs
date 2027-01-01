//! A project on a shared server holds at most so many tracks, clips and
//! labels (#1351), buses, effects in a chain and sends on a track (#1376). The edits that grow a project are light (no edit slot, no
//! editing minutes), so without a cap one user could grow a project until
//! every call on it is slow. The rule: no edit takes a count past its cap
//! unless it was already over and does not grow, so a project made before
//! the cap still opens and edits. The desktop has no caps.
//!
//! The same check holds every saved state to the project's own audio
//! (#1367): on a server no clip may name a file outside the project's
//! folder. `apply_diff`, which takes whole tracks from its arguments, is
//! held to both rules.

use serde_json::json;
use session::diff::{DiffOp, SessionDiff};
use session::{Annotation, AnnotationId, AnnotationKind, SessionNode, SessionState};

#[path = "support/harness.rs"]
mod harness;
use harness::{write_sine, Session};

use tools::{
    with_project_limits, SERVER_MAX_BUSES, SERVER_MAX_CLIPS, SERVER_MAX_EFFECTS_PER_CHAIN,
    SERVER_MAX_LABELS, SERVER_MAX_SENDS_PER_TRACK, SERVER_MAX_TRACKS,
};

/// One tone track, loaded as on a server, so its clip is in the store.
fn one_track() -> Session {
    with_project_limits(|| Session::with_tones(8_000, 800, &[(220.0, 0.5)]))
}

/// Make `state` the head, as a project saved before the cap would be.
fn set_state(s: &mut Session, state: SessionState) {
    s.store
        .append(SessionNode {
            id: session::NodeId([0u8; 32]),
            parent: None,
            created_at: chrono::Utc::now(),
            label: Some("test".into()),
            reasoning: None,
            state,
            op: None,
        })
        .unwrap();
}

/// The one track copied until the project has `n` tracks.
fn with_tracks(s: &mut Session, n: usize) {
    let mut state = s.state();
    let track = state.tracks[0].clone();
    state.tracks = (0..n)
        .map(|i| {
            let mut t = track.clone();
            t.id = session::TrackId(uuid::Uuid::new_v4());
            t.name = format!("Track {i}");
            t
        })
        .collect();
    set_state(s, state);
}

/// The first track's first clip copied until the project has `n` clips.
fn with_clips(s: &mut Session, n: usize) {
    let mut state = s.state();
    let clip = state.tracks[0].clips[0].clone();
    state.tracks[0].clips = vec![clip; n];
    set_state(s, state);
}

fn with_labels(s: &mut Session, n: usize) {
    let mut state = s.state();
    state.annotations = (0..n)
        .map(|i| Annotation {
            id: AnnotationId::new(),
            name: format!("m{i}"),
            kind: AnnotationKind::Marker {
                time_sec: 0.01 * (i % 50) as f64,
            },
        })
        .collect();
    set_state(s, state);
}

#[test]
fn duplicate_track_stops_at_the_track_cap_on_a_server() {
    let mut s = one_track();
    with_tracks(&mut s, SERVER_MAX_TRACKS);
    let head = s.store.head();
    let err = with_project_limits(|| s.err("duplicate_track", json!({ "track": 0 })));
    assert!(
        err.starts_with(&format!(
            "a project on this server can hold at most {SERVER_MAX_TRACKS} tracks"
        )),
        "{err}"
    );
    assert_eq!(s.store.head(), head, "a refusal adds no node");
    // The desktop has no cap.
    s.ok("duplicate_track", json!({ "track": 0 }));
    assert_eq!(s.state().tracks.len(), SERVER_MAX_TRACKS + 1);
}

#[test]
fn load_stops_at_the_track_cap_on_a_server() {
    let mut s = one_track();
    with_tracks(&mut s, SERVER_MAX_TRACKS);
    let src = write_sine(&s.dir.path().join("more.wav"), 8_000, 330.0, 0.5, 800);
    let head = s.store.head();
    let err = with_project_limits(|| s.err("load", json!({ "path": src.to_str().unwrap() })));
    assert!(err.contains("at most 256 tracks"), "{err}");
    assert_eq!(s.store.head(), head);
}

#[test]
fn split_clip_stops_at_the_clip_cap_on_a_server() {
    let mut s = one_track();
    with_clips(&mut s, SERVER_MAX_CLIPS);
    let head = s.store.head();
    let err = with_project_limits(|| {
        s.err(
            "split_clip",
            json!({ "track": 0, "clip_index": 0, "at_sec": 0.05 }),
        )
    });
    assert!(
        err.contains(&format!("at most {SERVER_MAX_CLIPS} clips")),
        "{err}"
    );
    assert_eq!(s.store.head(), head);
}

#[test]
fn add_markers_stops_at_the_label_cap_on_a_server() {
    let mut s = one_track();
    with_labels(&mut s, SERVER_MAX_LABELS - 1);
    // One more fits; two more do not.
    with_project_limits(|| {
        s.ok(
            "add_markers",
            json!({ "markers": [{ "name": "last", "time": 0.02 }] }),
        )
    });
    let err = with_project_limits(|| {
        s.err(
            "add_markers",
            json!({ "markers": [{ "name": "over", "time": 0.03 }] }),
        )
    });
    assert!(
        err.contains(&format!("at most {SERVER_MAX_LABELS} labels")),
        "{err}"
    );
    assert_eq!(s.state().annotations.len(), SERVER_MAX_LABELS);
}

#[test]
fn a_project_already_over_a_cap_still_edits_and_can_shrink() {
    let mut s = one_track();
    with_tracks(&mut s, SERVER_MAX_TRACKS + 4);
    with_project_limits(|| {
        // An edit that leaves the count alone goes through.
        s.ok("rename_track", json!({ "track": 0, "name": "Lead" }));
        s.ok("set_track_gain", json!({ "track": 1, "db": -3.0 }));
        // One that shrinks it goes through.
        s.ok("remove_track", json!({ "track": 2 }));
        // One that grows it does not, even though it was over already.
        let err = s.err("duplicate_track", json!({ "track": 0 }));
        assert!(err.contains("at most 256 tracks"), "{err}");
    });
    assert_eq!(s.state().tracks.len(), SERVER_MAX_TRACKS + 3);
    assert_eq!(s.state().tracks[0].name, "Lead");
}

/// `apply_diff` from the head with one branch made of `added`.
fn apply_added(s: &mut Session, added: Vec<DiffOp>) -> tools::ToolResult {
    let diff = SessionDiff {
        added,
        removed: vec![],
        modified: vec![],
    };
    let head = s.head_hex();
    s.call(
        "apply_diff",
        json!({ "from_node": head, "branches": [{ "ops": serde_json::to_value(&diff).unwrap() }] }),
    )
}

/// The first track, with a new id and its clips reading `source`.
fn track_reading(s: &Session, source: &std::path::Path) -> session::Track {
    let mut track = s.state().tracks[0].clone();
    track.id = session::TrackId(uuid::Uuid::new_v4());
    for clip in &mut track.clips {
        clip.source_path = source.to_path_buf();
    }
    track
}

fn refusal(r: tools::ToolResult) -> String {
    match r {
        tools::ToolResult::Error(e) => e,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn apply_diff_is_held_to_the_caps_on_a_server() {
    let mut s = one_track();
    let labels = (0..=SERVER_MAX_LABELS)
        .map(|i| Annotation {
            id: AnnotationId::new(),
            name: format!("m{i}"),
            kind: AnnotationKind::Marker { time_sec: 0.0 },
        })
        .collect();
    let head = s.store.head();
    let err = refusal(with_project_limits(|| {
        apply_added(&mut s, vec![DiffOp::Annotations { value: labels }])
    }));
    assert!(err.contains("at most 5000 labels"), "{err}");

    let mut track = s.state().tracks[0].clone();
    track.id = session::TrackId(uuid::Uuid::new_v4());
    track.clips = vec![track.clips[0].clone(); SERVER_MAX_CLIPS + 1];
    let err = refusal(with_project_limits(|| {
        apply_added(
            &mut s,
            vec![DiffOp::Track {
                position: 1,
                track: Box::new(track),
            }],
        )
    }));
    assert!(err.contains("at most 20000 clips"), "{err}");
    assert_eq!(s.store.head(), head, "a refused branch writes no node");
}

#[test]
fn a_clip_cannot_name_audio_outside_the_project_on_a_server() {
    let mut s = Session::in_subfolder("u/alice/p/proj");
    let root = s.dir.path().to_path_buf();
    let take = write_sine(
        &root.join("u/alice/p/proj/take.wav"),
        8_000,
        220.0,
        0.5,
        800,
    );
    with_project_limits(|| s.ok("load", json!({ "path": take.to_str().unwrap() })));
    std::fs::create_dir_all(root.join("u/bob/p/proj")).unwrap();
    let other = write_sine(&root.join("u/bob/p/proj/other.wav"), 8_000, 440.0, 0.5, 800);
    let head = s.store.head();

    // Named directly, through `..`, and through a link out of the project.
    let dotted = root.join("u/alice/p/proj/../../../bob/p/proj/other.wav");
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut spellings = vec![other.clone(), dotted];
    #[cfg(unix)]
    {
        let link = root.join("u/alice/p/proj/inside.wav");
        std::os::unix::fs::symlink(&other, &link).unwrap();
        spellings.push(link);
        // A link in the store's own folder counts as outside too.
        let derived = session::audio_store::derived_dir(&root.join("u/alice/p/proj"));
        let stored = derived.join("linked.wav");
        std::os::unix::fs::symlink(&other, &stored).unwrap();
        spellings.push(stored);
    }
    for source in spellings {
        let track = track_reading(&s, &source);
        let err = refusal(with_project_limits(|| {
            apply_added(
                &mut s,
                vec![DiffOp::Track {
                    position: 1,
                    track: Box::new(track),
                }],
            )
        }));
        assert!(
            err.contains("only use audio stored in this project"),
            "{source:?}: {err}"
        );
    }
    assert_eq!(s.store.head(), head, "a refused branch writes no node");

    // A file in another project's content-named folder is taken as this
    // project's file of that name, from the spelling alone, and the other
    // file is never read. With no file of that name here, the answer is the
    // same refusal whether the other file exists or not.
    let theirs = root.join("u/bob/p/proj/.audiograph/derived");
    std::fs::create_dir_all(&theirs).unwrap();
    write_sine(&theirs.join("aa.wav"), 8_000, 440.0, 0.5, 800);
    let mut answers = vec![];
    for name in ["aa.wav", "bb.wav"] {
        let track = track_reading(&s, &theirs.join(name));
        let err = refusal(with_project_limits(|| {
            apply_added(
                &mut s,
                vec![DiffOp::Track {
                    position: 1,
                    track: Box::new(track),
                }],
            )
        }));
        answers.push(err.replace(name, "NAME"));
    }
    assert_eq!(answers[0], answers[1]);
    assert!(answers[0].contains("does not have"), "{}", answers[0]);
    assert_eq!(s.store.head(), head, "a refused branch writes no node");
    // With this project's own file of the name, the clip reads that file.
    let own_file = s.state().tracks[0].clips[0].source_path.clone();
    let spelt_as_theirs = theirs.join(own_file.file_name().unwrap());
    let track = track_reading(&s, &spelt_as_theirs);
    let r = with_project_limits(|| {
        apply_added(
            &mut s,
            vec![DiffOp::Track {
                position: 1,
                track: Box::new(track),
            }],
        )
    });
    assert!(matches!(r, tools::ToolResult::Ok(_)), "{r:?}");
    assert_eq!(s.state().tracks[1].clips[0].source_path, own_file);
    assert!(!spelt_as_theirs.exists(), "nothing was written there");

    // A track that reads the project's own audio is a branch like any other.
    let own = s.state().tracks[0].clips[0].source_path.clone();
    let track = track_reading(&s, &own);
    with_project_limits(|| {
        apply_added(
            &mut s,
            vec![DiffOp::Track {
                position: 1,
                track: Box::new(track),
            }],
        )
    });
    assert_eq!(s.state().tracks.len(), 3);

    // The desktop lets a clip point anywhere the user chose.
    let track = track_reading(&s, &other);
    let r = apply_added(
        &mut s,
        vec![DiffOp::Track {
            position: 2,
            track: Box::new(track),
        }],
    );
    assert!(matches!(r, tools::ToolResult::Ok(_)), "{r:?}");
}

#[test]
fn load_imports_a_file_from_outside_the_project_on_a_server() {
    let mut s = Session::in_subfolder("u/alice/p/proj");
    let root = s.dir.path().to_path_buf();
    std::fs::create_dir_all(root.join("u/alice/other")).unwrap();
    let outside = write_sine(&root.join("u/alice/other/take.wav"), 8_000, 220.0, 0.5, 800);
    with_project_limits(|| s.ok("load", json!({ "path": outside.to_str().unwrap() })));
    let source = s.state().tracks[0].clips[0].source_path.clone();
    let project = std::fs::canonicalize(root.join("u/alice/p/proj")).unwrap();
    assert!(
        std::fs::canonicalize(&source)
            .unwrap()
            .starts_with(&project),
        "the clip reads a copy inside the project, not {source:?}"
    );

    // The desktop references the file where it is.
    s.ok("load", json!({ "path": outside.to_str().unwrap() }));
    assert_eq!(s.state().tracks[1].clips[0].source_path, outside);
}

#[test]
fn a_history_rebuild_reads_the_projects_own_audio_on_a_server() {
    // A rebuild replays an edit in a scratch project, whose states read the
    // real project's audio; that audio is the project's own.
    let mut s = Session::in_subfolder("u/alice/p/proj");
    let root = s.dir.path().to_path_buf();
    let take = write_sine(
        &root.join("u/alice/p/proj/take.wav"),
        8_000,
        220.0,
        0.5,
        800,
    );
    with_project_limits(|| {
        s.ok("load", json!({ "path": take.to_str().unwrap() }));
        s.ok("load", json!({ "path": take.to_str().unwrap() }));
    });
    // Track 0 is untouched, so the replayed state still reads its audio
    // from the real project. The take is 0.1 s long, so the range is inside
    // it: one past the end changes nothing and is refused (#1452).
    s.ok(
        "silence_region",
        json!({ "track": 1, "start_sec": 0.02, "end_sec": 0.05 }),
    );
    let head = s.store.head().unwrap();
    with_project_limits(|| tools::rederive::replay(&s.store, head))
        .map(drop)
        .expect("the replay passes the server's checks");
}

/// A storage gate with room for nothing more: the dispatcher's "any room
/// at all?" (0 bytes) passes, a write of any size does not.
struct Full;
impl tools::write_gate::WriteGate for Full {
    fn admit(&self, bytes: u64) -> Result<(), String> {
        if bytes == 0 {
            Ok(())
        } else {
            Err("your storage is full".into())
        }
    }
    fn written(&self) {}
}

#[test]
fn a_server_load_asks_the_storage_limit_before_it_copies() {
    let mut s = Session::in_subfolder("u/alice/p/proj");
    let root = s.dir.path().to_path_buf();
    std::fs::create_dir_all(root.join("u/alice/other")).unwrap();
    let outside = write_sine(&root.join("u/alice/other/take.wav"), 8_000, 220.0, 0.5, 800);
    let gate: std::sync::Arc<dyn tools::write_gate::WriteGate> = std::sync::Arc::new(Full);
    let r = tools::write_gate::scoped(&gate, || {
        with_project_limits(|| s.call("load", json!({ "path": outside.to_str().unwrap() })))
    });
    assert!(refusal(r).contains("storage is full"));
    assert_eq!(s.store.head(), None, "nothing was loaded");
    let derived = session::audio_store::derived_dir(&root.join("u/alice/p/proj"));
    assert!(
        std::fs::read_dir(&derived).map_or(true, |d| d.count() == 0),
        "nothing was copied"
    );
}

fn gain() -> session::EffectInstance {
    session::EffectInstance {
        kind: "gain".into(),
        params: json!({ "db": -1.0 }),
        bypassed: false,
    }
}

#[test]
fn each_chain_stops_at_the_effect_cap_on_a_server() {
    let mut s = one_track();
    with_project_limits(|| {
        s.ok("create_bus", json!({ "name": "verb" }));
        for scope in [
            json!({ "track": 0 }),
            json!({ "scope": "master" }),
            json!({ "scope": "bus", "bus": "verb" }),
        ] {
            let mut args = scope.clone();
            args["kind"] = json!("gain");
            args["params"] = json!({ "db": -1.0 });
            for _ in 0..SERVER_MAX_EFFECTS_PER_CHAIN {
                s.ok("add_effect", args.clone());
            }
            let err = s.err("add_effect", args);
            assert!(err.contains("at most 16 effects"), "{scope}: {err}");
        }
    });
    let state = s.state();
    assert_eq!(state.tracks[0].effects.len(), SERVER_MAX_EFFECTS_PER_CHAIN);
    assert_eq!(state.master_chain.len(), SERVER_MAX_EFFECTS_PER_CHAIN);
    assert_eq!(
        state.bus_routing.buses[0].effects.len(),
        SERVER_MAX_EFFECTS_PER_CHAIN
    );
    // The desktop has no cap.
    s.ok(
        "add_effect",
        json!({ "track": 0, "kind": "gain", "params": { "db": -1.0 } }),
    );
}

#[test]
fn a_chain_already_over_the_cap_still_plays_edits_and_shrinks() {
    let mut s = one_track();
    let mut state = s.state();
    state.tracks[0].effects = vec![gain(); SERVER_MAX_EFFECTS_PER_CHAIN + 4];
    set_state(&mut s, state);
    with_project_limits(|| {
        // It renders, and an edit that leaves the chain alone goes through.
        s.ok("measure", json!({ "track": 0 }));
        s.ok("set_track_gain", json!({ "track": 0, "db": -3.0 }));
        s.ok(
            "set_effect_params",
            json!({ "track": 0, "effect_index": 0, "params": { "db": -2.0 } }),
        );
        s.ok("remove_effect", json!({ "track": 0, "effect_index": 0 }));
        // Growing it, or another chain past the cap, does not.
        let err = s.err(
            "add_effect",
            json!({ "track": 0, "kind": "gain", "params": { "db": -1.0 } }),
        );
        assert!(err.contains("at most 16 effects"), "{err}");
        // Another chain may still fill up to the cap.
        for _ in 0..SERVER_MAX_EFFECTS_PER_CHAIN {
            s.ok(
                "add_effect",
                json!({ "scope": "master", "kind": "gain", "params": { "db": 0.0 } }),
            );
        }
        let err = s.err(
            "add_effect",
            json!({ "scope": "master", "kind": "gain", "params": { "db": 0.0 } }),
        );
        assert!(err.contains("at most 16 effects"), "{err}");
    });
    assert_eq!(
        s.state().tracks[0].effects.len(),
        SERVER_MAX_EFFECTS_PER_CHAIN + 3
    );
}

#[test]
fn buses_and_sends_stop_at_their_caps_on_a_server() {
    let mut s = one_track();
    with_project_limits(|| {
        for i in 0..SERVER_MAX_BUSES {
            s.ok("create_bus", json!({ "name": format!("bus {i}") }));
        }
        let err = s.err("create_bus", json!({ "name": "one more" }));
        assert!(err.contains("at most 32 buses"), "{err}");
    });
    assert_eq!(s.state().bus_routing.buses.len(), SERVER_MAX_BUSES);

    // `set_send` keeps one send per bus; a diff could repeat them.
    let bus_id = s.state().bus_routing.buses[0].id;
    let mut track = s.state().tracks[0].clone();
    track.id = session::TrackId(uuid::Uuid::new_v4());
    track.sends = vec![
        session::Send {
            bus_id,
            level_db: -6.0,
        };
        SERVER_MAX_SENDS_PER_TRACK + 1
    ];
    let head = s.store.head();
    let err = refusal(with_project_limits(|| {
        apply_added(
            &mut s,
            vec![DiffOp::Track {
                position: 1,
                track: Box::new(track),
            }],
        )
    }));
    assert!(err.contains("at most 32 sends"), "{err}");
    assert_eq!(s.store.head(), head);
}

#[test]
fn apply_diff_is_held_to_the_effect_cap_on_a_server() {
    let mut s = one_track();
    let mut track = s.state().tracks[0].clone();
    track.id = session::TrackId(uuid::Uuid::new_v4());
    track.effects = vec![gain(); SERVER_MAX_EFFECTS_PER_CHAIN + 1];
    let head = s.store.head();
    let err = refusal(with_project_limits(|| {
        apply_added(
            &mut s,
            vec![DiffOp::Track {
                position: 1,
                track: Box::new(track),
            }],
        )
    }));
    assert!(err.contains("at most 16 effects"), "{err}");
    assert_eq!(s.store.head(), head, "a refused branch writes no node");
}
