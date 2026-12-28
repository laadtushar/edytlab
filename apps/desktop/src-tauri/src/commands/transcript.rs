//! The transcript pane: read the word-level transcript and cut words out of the track.
//!
//! The bodies are in [`app_core::commands::transcript`]; these are the
//! window's doors to them.

use app_core::commands::transcript;
use tauri::{AppHandle, Runtime, State};

use crate::host::TauriHost;
use crate::state::Workspace;

use super::*;

pub use app_core::commands::transcript::{TranscriptOut, TranscriptSourceOut, TranscriptWordOut};

/// The transcript at the current head: its words, and the track or file they
/// were made from.
// The store lock can be held by a running tool for its whole length, so
// the wait is on the blocking pool, off the main thread (#421) and off the
// runtime's workers (#498).
#[tauri::command]
pub async fn get_transcript<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
) -> CmdResult<TranscriptOut> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(transcript::get_transcript(state, &host)?)
    })
    .await
}

/// Cut a span of transcribed words, and the audio underneath.
// Through `run_track_tool_at` it takes the store and dispatcher locks,
// which a running tool can hold for its whole length, so the wait is on the
// blocking pool, off the main thread (#421) and off the runtime's workers
// (#498).
#[tauri::command]
pub async fn cut_transcript_words<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Workspace>,
    track: usize,
    from_word: usize,
    to_word: usize,
) -> CmdResult<String> {
    let host = TauriHost::new(app);
    blocking(&state, move |state| {
        Ok(transcript::cut_transcript_words(
            state, &host, track, from_word, to_word,
        )?)
    })
    .await
}
