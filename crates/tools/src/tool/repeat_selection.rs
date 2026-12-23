//! `repeat_selection` — duplicate a region N times, appending copies
//! after the end of the buffer.

use serde::Deserialize;
use serde_json::Value;

use crate::schema::anthropic_tool;
use crate::tool::util::{check_seconds_order, parse_args, EffectEdit};
use crate::{Tool, ToolContext, ToolResult};

/// Appends `times` copies of the region `[start_sec, end_sec)` to the
/// end of `samples`. The original samples are left untouched.
///
/// `channels` is the interleave stride (1 for mono, 2 for stereo, …).
/// Indices that fall outside the buffer are clamped silently.
pub(crate) fn apply_repeat(
    samples: &mut Vec<f32>,
    sr: u32,
    channels: usize,
    start_sec: f64,
    end_sec: f64,
    times: u32,
) {
    let (start, end) = region(samples.len(), sr, channels.max(1), start_sec, end_sec);
    if end <= start || times == 0 {
        return;
    }
    let region: Vec<f32> = samples[start..end].to_vec();
    for _ in 0..times {
        samples.extend_from_slice(&region);
    }
}

/// The sample indices `[start, end)` of `[start_sec, end_sec)`, clamped to
/// the buffer. The frame is clamped before it is scaled by `stride`, so a
/// huge second cannot overflow the product.
fn region(len: usize, sr: u32, stride: usize, start_sec: f64, end_sec: f64) -> (usize, usize) {
    let frames = len / stride;
    let to_sample = |sec: f64| ((sec * f64::from(sr)) as usize).min(frames) * stride;
    (to_sample(start_sec), to_sample(end_sec))
}

#[derive(Debug, Deserialize)]
struct Args {
    track: usize,
    start_sec: f64,
    end_sec: f64,
    times: u32,
}

pub struct RepeatSelectionTool;

impl Tool for RepeatSelectionTool {
    fn name(&self) -> &'static str {
        "repeat_selection"
    }

    fn schema(&self) -> Value {
        anthropic_tool(
            "repeat_selection",
            "Duplicate the audio region [start_sec, end_sec) on a track N additional times, \
             appending copies after the original buffer. Appends a new session node.",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "track": {
                        "type": "integer",
                        "description": "Zero-based track index"
                    },
                    "start_sec": {
                        "type": "number",
                        "description": "Start of region to repeat in seconds (inclusive)"
                    },
                    "end_sec": {
                        "type": "number",
                        "description": "End of region to repeat in seconds (exclusive)"
                    },
                    "times": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Number of additional copies to append"
                    }
                },
                "required": ["track", "start_sec", "end_sec", "times"],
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
        let args: Args = match parse_args(args) {
            Ok(a) => a,
            Err(r) => return Ok(r),
        };

        if args.start_sec >= args.end_sec {
            return Ok(ToolResult::Error("start_sec must be < end_sec".into()));
        }

        if let Err(e) = check_seconds_order(args.start_sec, args.end_sec) {
            return Ok(ToolResult::Error(e));
        }

        let (s, e, t) = (args.start_sec, args.end_sec, args.times);
        Ok(EffectEdit::on(args.track).try_run(
            ctx,
            format!(
                "repeat_selection track {} {:.3}s..{:.3}s x{}",
                args.track, args.start_sec, args.end_sec, args.times
            ),
            move |samples, sr, channels| {
                // The result is the track plus `times` copies of the region:
                // checked before the copies are made, since `times` can be
                // four billion.
                let stride = channels.max(1);
                let (start, end) = region(samples.len(), sr, stride, s, e);
                let region_frames = ((end - start) / stride) as f64;
                let frames = (samples.len() / stride) as f64 + region_frames * f64::from(t);
                let _held = crate::output_size::admit(frames, stride, sr)?;
                apply_repeat(samples, sr, channels, s, e, t);
                Ok(())
            },
        ))
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::apply_repeat;

    #[test]
    fn repeats_twice() {
        let mut samples: Vec<f32> = (0..10).map(|i| i as f32).collect();
        // sr=10, region 3.0..7.0 sec = frames 30..70 but buffer is only
        // 10 samples long, so clamped to indices 3..7 (channels=1).
        apply_repeat(&mut samples, 10, 1, 0.3, 0.7, 2);
        assert_eq!(samples.len(), 18);
        // Original is untouched.
        assert_eq!(
            &samples[0..10],
            &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0]
        );
        // First copy appended.
        assert_eq!(&samples[10..14], &[3.0, 4.0, 5.0, 6.0]);
        // Second copy appended.
        assert_eq!(&samples[14..18], &[3.0, 4.0, 5.0, 6.0]);
    }

    #[test]
    fn noop_when_times_is_zero() {
        let mut samples: Vec<f32> = vec![1.0; 10];
        apply_repeat(&mut samples, 10, 1, 0.0, 0.5, 0);
        assert_eq!(samples.len(), 10);
    }

    #[test]
    fn noop_when_region_is_empty() {
        let mut samples: Vec<f32> = vec![1.0; 10];
        apply_repeat(&mut samples, 10, 1, 0.5, 0.5, 3);
        assert_eq!(samples.len(), 10);
    }
}
