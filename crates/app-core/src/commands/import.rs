//! Importing several files into a multi-track session in one call.

use crate::error::CommandError;
use crate::host::Host;
use crate::open_project;
use crate::state::Workspace;

pub use crate::support::{BatchLoadFailure, BatchLoadResult};

/// Load several audio files into the session in sequence, one track per file.
///
/// Each file goes through the same `"load"` tool the agent uses, so the
/// session graph gets a node per file with the same invariants as a single
/// load. A file the tool refuses (not audio, missing, unreadable) is reported
/// in `failures` and does not stop the others; the tool refuses before it
/// writes anything, so a failed file leaves no node behind.
///
/// Fails with [`CommandError::ImportFailed`] only when nothing can start: no
/// files, or no store to load into.
///
/// `names`, when given, names each new track: one per path, blank meaning the
/// file's name (a recorded take is stored under the hash of its bytes, #1201).
///
/// The paths are read as given. A server must narrow them to its own staged
/// uploads before calling this (ADR 0013 §5); the body does not.
pub fn batch_load(
    ws: &Workspace,
    _host: &dyn Host,
    paths: Vec<String>,
    names: Option<Vec<String>>,
) -> Result<BatchLoadResult, CommandError> {
    open_project::load_files_named(ws, &paths, names.as_deref()).map_err(CommandError::ImportFailed)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::host::test_support::CollectingHost;
    use crate::registry;

    /// A mono 16-bit PCM WAV of `frames` silent samples, written by hand
    /// so the test needs no audio dependency.
    fn write_wav(path: &std::path::Path, frames: u32) {
        let data_len = frames * 2;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes()); // PCM
        b.extend_from_slice(&1u16.to_le_bytes()); // mono
        b.extend_from_slice(&48_000u32.to_le_bytes());
        b.extend_from_slice(&96_000u32.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        b.resize(b.len() + data_len as usize, 0);
        std::fs::write(path, b).unwrap();
    }

    fn node_count(ws: &Workspace) -> usize {
        let handle = ws.store_handle().unwrap();
        let store = handle.lock().unwrap();
        store.list_nodes().unwrap().len()
    }

    fn project() -> (tempfile::TempDir, Workspace) {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::new();
        open_project::open_project_with(&ws, tmp.path().to_path_buf(), |_, _| {}).unwrap();
        (tmp, ws)
    }

    fn path(p: &std::path::Path) -> String {
        p.to_string_lossy().into_owned()
    }

    /// #1264: every name is checked before the first file loads, so a bad
    /// one refuses the whole batch and leaves the project as it was.
    #[test]
    fn a_bad_name_refuses_the_batch_before_anything_loads() {
        let (tmp, ws) = project();
        let a = tmp.path().join("a.wav");
        let b = tmp.path().join("b.wav");
        write_wav(&a, 480);
        write_wav(&b, 480);
        let before = node_count(&ws);
        for bad in [
            "x".repeat(tools::names::MAX_NAME_CHARS + 1),
            "line\nbreak".into(),
        ] {
            let err = batch_load(
                &ws,
                &CollectingHost::default(),
                vec![path(&a), path(&b)],
                Some(vec!["Lead".into(), bad.clone()]),
            )
            .unwrap_err();
            let text = err.to_string();
            assert!(
                text.contains("name 2 of 2: the track name"),
                "{bad:?}: {text}"
            );
        }
        assert_eq!(node_count(&ws), before, "nothing loaded");

        let out = batch_load(
            &ws,
            &CollectingHost::default(),
            vec![path(&a), path(&b)],
            Some(vec![" Lead ".into(), String::new()]),
        )
        .unwrap();
        assert_eq!(out.tracks_loaded, 2, "{out:?}");
    }

    #[test]
    fn no_files_is_an_import_failure() {
        let (_tmp, ws) = project();
        let err = batch_load(&ws, &CollectingHost::default(), vec![], None).unwrap_err();
        assert!(matches!(err, CommandError::ImportFailed(_)), "{err:?}");
    }

    #[test]
    fn a_file_that_does_not_exist_is_a_failure_not_a_track() {
        let (tmp, ws) = project();
        let missing = path(&tmp.path().join("nope.wav"));

        let out = batch_load(&ws, &CollectingHost::default(), vec![missing.clone()], None).unwrap();

        assert_eq!(out.tracks_loaded, 0);
        assert_eq!(out.last_node_id, None);
        assert_eq!(out.failures.len(), 1);
        assert_eq!(out.failures[0].path, missing);
        assert!(!out.failures[0].error.is_empty());
        assert_eq!(node_count(&ws), 0, "a refused load wrote a node");
    }

    #[test]
    fn a_file_that_is_not_audio_is_a_failure_not_a_track() {
        let (tmp, ws) = project();
        let bad = tmp.path().join("notes.wav");
        std::fs::write(&bad, "this is not a wav file\n").unwrap();

        let out = batch_load(&ws, &CollectingHost::default(), vec![path(&bad)], None).unwrap();

        assert_eq!(out.tracks_loaded, 0);
        assert_eq!(out.failures.len(), 1);
        assert_eq!(out.failures[0].path, path(&bad));
        assert_eq!(node_count(&ws), 0);
    }

    #[test]
    fn one_bad_file_does_not_stop_the_good_ones() {
        let (tmp, ws) = project();
        let a = tmp.path().join("a.wav");
        let b = tmp.path().join("b.wav");
        let bad = tmp.path().join("bad.wav");
        write_wav(&a, 4_800);
        write_wav(&b, 4_800);
        std::fs::write(&bad, "nope").unwrap();
        let paths = vec![path(&a), path(&bad), path(&b)];

        let out = batch_load(&ws, &CollectingHost::default(), paths.clone(), None).unwrap();

        assert_eq!(out.tracks_loaded, 2);
        assert_eq!(out.failures.len(), 1);
        assert_eq!(out.failures[0].path, paths[1]);
        assert!(out.last_node_id.is_some());
        assert_eq!(
            node_count(&ws),
            2,
            "one node per loaded file, none for the refusal"
        );
    }

    /// #1354: the import store keeps identical audio once, but a track is
    /// named after the file it was loaded from, so two identical files on
    /// the desktop keep their own names. (The browser hands over one stored
    /// path for both and must pass the names; `lib/file-open` does.)
    #[test]
    fn identical_files_keep_their_own_names() {
        let (tmp, ws) = project();
        let a = tmp.path().join("kick.wav");
        let b = tmp.path().join("snare.wav");
        write_wav(&a, 4_800);
        write_wav(&b, 4_800);
        assert_eq!(std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());

        let out = batch_load(
            &ws,
            &CollectingHost::default(),
            vec![path(&a), path(&b)],
            None,
        )
        .unwrap();

        assert_eq!(out.tracks_loaded, 2, "{out:?}");
        let handle = ws.store_handle().unwrap();
        let store = handle.lock().unwrap();
        let head = store.get(store.head().unwrap()).unwrap();
        let names: Vec<&str> = head.state.tracks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["kick", "snare"]);
    }

    #[tokio::test]
    async fn the_registry_loads_a_file() {
        let (tmp, ws) = project();
        let a = tmp.path().join("a.wav");
        write_wav(&a, 4_800);

        let out = registry::call(
            "batch_load",
            ws.clone(),
            Arc::new(CollectingHost::default()),
            json!({ "paths": [path(&a)] }),
        )
        .await
        .unwrap();

        assert_eq!(out["tracks_loaded"], 1);
        assert_eq!(out["failures"], json!([]));
        assert_eq!(node_count(&ws), 1);
    }
}
