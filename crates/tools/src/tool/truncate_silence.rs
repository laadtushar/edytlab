use crate::schema::anthropic_tool;
use crate::tool::time_edit::{apply, Rates, Scope, TimeEdit};
use crate::tool::util::{destructive_edit_then, dropped_labels_field, parse_args, source_channels};
use std::cell::RefCell;
use std::rc::Rc;

use crate::{Tool, ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::Value;

/// Returns list of (start_frame, end_frame) silent regions meeting min duration.
pub(crate) fn find_silent_regions(
    samples: &[f32],
    sr: u32,
    channels: usize,
    threshold_db: f32,
    min_silence_ms: f32,
) -> Vec<(usize, usize)> {
    let channels = channels.max(1);
    let threshold_lin = 10.0f32.powf(threshold_db / 20.0);
    let min_frames = ((min_silence_ms * 0.001 * sr as f32) as usize).max(1);
    let n_frames = samples.len() / channels;
    let mut regions = Vec::new();
    let mut silent_start: Option<usize> = None;
    for frame in 0..n_frames {
        let peak = (0..channels)
            .map(|ch| samples[frame * channels + ch].abs())
            .fold(0.0f32, f32::max);
        let is_silent = peak < threshold_lin;
        match (is_silent, silent_start) {
            (true, None) => silent_start = Some(frame),
            (false, Some(start)) => {
                if frame - start >= min_frames {
                    regions.push((start, frame));
                }
                silent_start = None;
            }
            _ => {}
        }
    }
    if let Some(start) = silent_start {
        if n_frames - start >= min_frames {
            regions.push((start, n_frames));
        }
    }
    regions
}

pub(crate) fn apply_truncate_silence(
    samples: Vec<f32>,
    sr: u32,
    channels: usize,
    threshold_db: f32,
    min_silence_ms: f32,
) -> Vec<f32> {
    let channels = channels.max(1);
    let regions = find_silent_regions(&samples, sr, channels, threshold_db, min_silence_ms);
    if regions.is_empty() {
        return samples;
    }
    let n_frames = samples.len() / channels;
    let mut keep = vec![true; n_frames];
    for (s, e) in regions {
        keep[s..e].fill(false);
    }
    let mut out = Vec::with_capacity(samples.len());
    for (frame, &kept) in keep.iter().enumerate() {
        if kept {
            for ch in 0..channels {
                out.push(samples[frame * channels + ch]);
            }
        }
    }
    out
}

#[derive(Debug, Deserialize)]
struct Args {
    track: usize,
    threshold_db: f32,
    min_silence_ms: Option<f32>,
}

pub struct TruncateSilenceTool;

impl Tool for TruncateSilenceTool {
    fn name(&self) -> &'static str {
        "truncate_silence"
    }

    fn schema(&self) -> Value {
        anthropic_tool(
            "truncate_silence",
            "Find and remove silent regions in a track. threshold_db is the silence floor; min_silence_ms is the minimum gap duration to remove. Appends a new session node.",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "track": { "type": "integer" },
                    "threshold_db": { "type": "number", "description": "Silence threshold in dBFS (e.g. -60)" },
                    "min_silence_ms": { "type": "number", "default": 500.0, "description": "Minimum silence duration to remove in ms" }
                },
                "required": ["track", "threshold_db"]
            }),
        )
    }

    // A pure edit of the head's audio and one node on top of it: safe on a
    // staged store, and safe to run again on a newer head (#421).
    fn runs_off_the_lock(&self) -> bool {
        true
    }

    fn invoke(&self, args: Value, ctx: &mut ToolContext) -> crate::Result<ToolResult> {
        let args: Args = match parse_args(args) {
            Ok(a) => a,
            Err(r) => return Ok(r),
        };
        // A level at or above full scale marks every frame silent and
        // empties the track: a sign slip (40 for -40) is the usual cause
        // (#1452).
        if !(args.threshold_db.is_finite() && args.threshold_db < 0.0) {
            return Ok(ToolResult::Error(format!(
                "threshold_db must be below 0 dBFS (e.g. -60); {} would mark the whole track \
                 as silence",
                args.threshold_db
            )));
        }
        let min_ms = args.min_silence_ms.unwrap_or(500.0).max(1.0);
        let channels = match source_channels(ctx, args.track) {
            Ok(c) => c,
            Err(e) => return Ok(ToolResult::Error(e)),
        };
        let (thresh, min) = (args.threshold_db, min_ms);

        // The spans have to escape the edit closure (#231/#276).
        // `find_silent_regions` runs inside it, against the flattened
        // buffer the helper produces, and the after-hook is the only
        // place with a `SessionState` to remap — so the two share this.
        // The closure always runs first, so the hook never reads it
        // empty by accident.
        let removed: Rc<RefCell<Vec<(usize, usize)>>> = Rc::new(RefCell::new(Vec::new()));
        let removed_edit = Rc::clone(&removed);
        let removed_hook = Rc::clone(&removed);
        // The spans are frames of the track's buffer, so they are seconds at
        // the *track's* rate, which the edit is handed and the hook is not
        // (#234, #673). The session's would put the labels and words after
        // them off by the ratio between the two.
        let track_rate = Rc::new(std::cell::Cell::new(0u32));
        let track_rate_edit = Rc::clone(&track_rate);
        let track_rate_hook = Rc::clone(&track_rate);

        Ok(destructive_edit_then(
            ctx,
            args.track,
            move |samples, sr, chans| {
                track_rate_edit.set(sr);
                *removed_edit.borrow_mut() =
                    find_silent_regions(samples, sr, channels, thresh, min);
                let result = apply_truncate_silence(samples.clone(), sr, channels, thresh, min);
                if result.is_empty() && !samples.is_empty() {
                    return Err(format!(
                        "nothing kept: the whole track is below {thresh} dBFS, so removing \
                         its silence would leave no audio"
                    ));
                }
                *samples = result;
                Ok((sr, chans))
            },
            move |state, edited| {
                // Labels and words follow the audio out (#231). Applied
                // back to front: each cut renumbers everything after it,
                // so working forwards would leave every later span
                // pointing at coordinates that no longer exist.
                let rate = f64::from(track_rate_hook.get().max(1));
                let scope = Scope::alone(edited);
                let mut dropped = 0;
                for (s, e) in removed_hook.borrow().iter().rev() {
                    let edit = TimeEdit::Cut {
                        start: *s as f64 / rate,
                        end: *e as f64 / rate,
                    };
                    dropped += apply(state, edit, &scope, &Rates::default()).dropped_labels;
                }
                dropped_labels_field(dropped)
            },
            format!(
                "truncate_silence track {} threshold={}dB min={}ms",
                args.track, args.threshold_db, min_ms
            ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{apply_truncate_silence, find_silent_regions};

    #[test]
    fn finds_silent_region() {
        let samples: Vec<f32> = [vec![0.5f32; 3], vec![0.0f32; 4], vec![0.5f32; 3]].concat();
        let regions = find_silent_regions(&samples, 10, 1, -60.0, 100.0);
        assert!(!regions.is_empty(), "should find a silent region");
        let (s, e) = regions[0];
        assert_eq!(s, 3);
        assert_eq!(e, 7);
    }

    #[test]
    fn removes_silence() {
        let samples: Vec<f32> = [vec![0.5f32; 3], vec![0.0f32; 4], vec![0.5f32; 3]].concat();
        let result = apply_truncate_silence(samples.clone(), 10, 1, -60.0, 100.0);
        assert_eq!(result.len(), 6, "silent frames removed");
    }
}
