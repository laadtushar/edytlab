//! Splice silence into a buffer at a given offset.

use crate::schema::anthropic_tool;
use crate::tool::time_edit::{apply, Clips, Scope, SyncLock, TimeEdit, Words};
use crate::tool::util::{destructive_edit_then, load_head_state, parse_args, track_channels};
use crate::{Tool, ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::Value;

/// Splice `duration_sec` of silence in at `at_sec`.
///
/// Both the position and the length are counted in *frames* and scaled
/// by `channels`. Treating an interleaved buffer as mono put the
/// silence at the wrong place and made it the wrong length — but the
/// real damage was an odd sample count, which shifts every frame after
/// the splice by one and swaps left and right for the entire remainder
/// of the track.
pub fn apply_insert_silence(
    samples: &mut Vec<f32>,
    sample_rate: u32,
    channels: usize,
    at_sec: f64,
    duration_sec: f64,
) -> Result<(), InsertSilenceError> {
    if duration_sec < 0.0 {
        return Err(InsertSilenceError::NegativeDuration(duration_sec));
    }
    if at_sec < 0.0 {
        return Err(InsertSilenceError::NegativeOffset(at_sec));
    }
    let stride = channels.max(1);
    let total_frames = samples.len() / stride;
    let at_frame = ((at_sec * sample_rate as f64) as usize).min(total_frames);
    let frames = (duration_sec * sample_rate as f64) as usize;
    let offset = at_frame * stride;
    let count = frames * stride;
    samples.splice(offset..offset, std::iter::repeat_n(0.0, count));
    Ok(())
}

#[derive(Debug, Deserialize)]
pub struct InsertSilenceParams {
    pub at: f64,
    pub duration: f64,
}

pub fn dispatch_insert_silence(
    params: InsertSilenceParams,
    samples: &mut Vec<f32>,
    sample_rate: u32,
    channels: usize,
) -> Result<(), InsertSilenceError> {
    apply_insert_silence(samples, sample_rate, channels, params.at, params.duration)
}

#[derive(Debug, thiserror::Error)]
pub enum InsertSilenceError {
    #[error("duration must be >= 0; got {0}")]
    NegativeDuration(f64),
    #[error("at must be >= 0; got {0}")]
    NegativeOffset(f64),
}

// ---------------------------------------------------------------------------
// Tool trait impl
// ---------------------------------------------------------------------------

pub struct InsertSilenceTool;

impl Tool for InsertSilenceTool {
    fn name(&self) -> &'static str {
        "insert_silence"
    }

    fn schema(&self) -> Value {
        anthropic_tool(
            "insert_silence",
            "Insert a region of silence at a time offset in a track. \
             Extends the track length by `duration` seconds. \
             With sync-lock on (see `set_sync_lock`) the gap opens on every other track too, \
             so the tracks stay aligned: the call then moves clips on tracks it does not name, \
             and a clip that straddles `at` is split in two. \
             Appends a new session node.",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "track": { "type": "integer" },
                    "at": { "type": "number", "description": "Offset in seconds where silence is inserted" },
                    "duration": { "type": "number", "description": "Duration of silence in seconds" }
                },
                "required": ["track", "at", "duration"],
                "additionalProperties": false
            }),
        )
    }

    // A pure edit of the head's audio and one node on top of it: safe on a
    // staged store, and safe to run again on a newer head (#421).
    fn runs_off_the_lock(&self) -> bool {
        true
    }

    fn invoke(&self, args: Value, ctx: &mut ToolContext) -> crate::Result<ToolResult> {
        #[derive(serde::Deserialize)]
        struct Args {
            track: usize,
            at: f64,
            duration: f64,
        }

        let parsed: Args = match parse_args(args) {
            Ok(a) => a,
            Err(r) => return Ok(r),
        };

        let at = parsed.at;
        let duration = parsed.duration;
        let track = parsed.track;

        let channels = match track_channels(ctx, track) {
            Ok(c) => c,
            Err(e) => return Ok(ToolResult::Error(e)),
        };
        // Sync-lock needs each other track's own rate (#234, #673): the gap
        // is a span of time, and a second is not the same number of frames
        // on a 16 kHz voice as on a 48 kHz bed. Asked before anything is
        // edited, so a track that has no single rate refuses the whole edit.
        let scope = Scope::new(track, SyncLock::Follows, Clips::Rewritten, Words::Follow);
        let rates = match load_head_state(ctx).and_then(|state| scope.rates(&state)) {
            Ok(r) => r,
            Err(e) => return Ok(ToolResult::Error(e)),
        };
        Ok(destructive_edit_then(
            ctx,
            track,
            move |samples, sample_rate, chans| {
                if !duration.is_finite() || duration < 0.0 {
                    return Err(format!(
                        "duration must be a finite number of seconds >= 0; got {duration}"
                    ));
                }
                let stride = channels.max(1);
                let frames = (samples.len() / stride) as f64 + duration * f64::from(sample_rate);
                let _held = crate::output_size::admit(frames, stride, sample_rate)?;
                apply_insert_silence(samples, sample_rate, channels, at, duration)
                    .map_err(|e| e.to_string())?;
                Ok((sample_rate, chans))
            },
            move |state, _edited| {
                // The gap opens on every track under sync-lock, in the same
                // node as the sample edit, because "keep the tracks aligned"
                // is one thing to undo; the other tracks get a timeline
                // shift rather than a rewrite, which costs no derived file.
                // Labels move whether or not sync-lock is on: an insert
                // lengthens the recording, and every mark after the splice
                // point is now that much later (#203). The words of a
                // transcript made from a track that moved follow (#231,
                // #925): a word after the splice is now that much later, and
                // `cut_words` reads these positions back as sample offsets.
                apply(state, TimeEdit::Gap { at, len: duration }, &scope, &rates);
                serde_json::Map::default()
            },
            format!("insert {duration:.2}s silence at {at:.2}s on track {track}"),
        ))
    }
}
