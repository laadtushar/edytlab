use crate::tool::util::{EffectEdit, EffectTool};
use crate::{ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::Value;

fn median3(a: f32, b: f32, c: f32) -> f32 {
    let mut v = [a, b, c];
    v.sort_by(|x, y| x.partial_cmp(y).unwrap());
    v[1]
}

pub(crate) fn apply_click_removal(samples: &mut [f32], _sr: u32, channels: usize, threshold: f32) {
    let channels = channels.max(1);
    let n_frames = samples.len() / channels;
    if n_frames < 3 {
        return;
    }
    for frame in 1..n_frames - 1 {
        for ch in 0..channels {
            let prev = samples[(frame - 1) * channels + ch];
            let curr = samples[frame * channels + ch];
            let next = samples[(frame + 1) * channels + ch];
            let med = median3(prev, curr, next);
            if (curr - med).abs() > threshold {
                samples[frame * channels + ch] = med;
            }
        }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct Args {
    track: usize,
    threshold: Option<f32>,
    start_sec: Option<f64>,
    end_sec: Option<f64>,
}

pub struct ClickRemovalTool;

impl EffectTool for ClickRemovalTool {
    type Args = Args;
    const NAME: &'static str = "click_removal";
    const DESCRIPTION: &'static str = "Remove clicks and pops by detecting sample spikes (via median filter) and replacing them with interpolated values. threshold is the amplitude deviation that triggers detection. Appends a new session node.";

    fn input_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "track": { "type": "integer" },
                "threshold": { "type": "number", "default": 0.5, "description": "Amplitude spike threshold (linear, 0..1 scale)" },
                "start_sec": { "type": "number" },
                "end_sec": { "type": "number" }
            },
            "required": ["track"]
        })
    }

    fn apply(&self, args: Args, ctx: &mut ToolContext) -> ToolResult {
        let threshold = args.threshold.unwrap_or(0.5).max(0.0);
        let thresh = threshold;
        EffectEdit::on(args.track).run_in_window(
            ctx,
            args.start_sec,
            args.end_sec,
            format!(
                "click_removal track {} threshold={:.3}",
                args.track, threshold
            ),
            move |window, sr, channels| apply_click_removal(window, sr, channels, thresh),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::apply_click_removal;

    #[test]
    fn removes_spike() {
        let mut samples = vec![0.1f32; 100];
        samples[50] = 10.0;
        apply_click_removal(&mut samples, 44100, 1, 3.0);
        assert!(
            samples[50].abs() < 1.0,
            "spike should be attenuated, got {}",
            samples[50]
        );
        assert!((samples[49] - 0.1).abs() < 0.02, "neighbors untouched");
    }
}
