use crate::tool::util::{EffectEdit, EffectTool};
use crate::{ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::Value;

pub(crate) use audio_dsp::effects::notch_filter::apply_notch;

#[derive(Debug, Deserialize)]
pub(crate) struct Args {
    track: usize,
    center_hz: f32,
    q: f32,
    start_sec: Option<f64>,
    end_sec: Option<f64>,
}

pub struct NotchFilterTool;

impl EffectTool for NotchFilterTool {
    type Args = Args;
    const NAME: &'static str = "notch_filter";
    const DESCRIPTION: &'static str = "Apply a notch (band-reject) filter to a track, attenuating frequencies near center_hz. q controls the width: higher Q = narrower notch. Appends a new session node.";

    fn input_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "track": { "type": "integer" },
                "center_hz": { "type": "number", "description": "Center frequency to reject in Hz" },
                "q": { "type": "number", "description": "Quality factor (sharpness); typical range 0.5..30" },
                "start_sec": { "type": "number" },
                "end_sec": { "type": "number" }
            },
            "required": ["track", "center_hz", "q"]
        })
    }

    fn apply(&self, args: Args, ctx: &mut ToolContext) -> ToolResult {
        if args.center_hz <= 0.0 {
            return ToolResult::Error("center_hz must be positive".into());
        }
        if args.q <= 0.0 {
            return ToolResult::Error("q must be positive".into());
        }
        let (center, q, s, e) = (args.center_hz, args.q, args.start_sec, args.end_sec);
        EffectEdit::on(args.track).run(
            ctx,
            format!(
                "notch_filter track {} center={:.0}Hz q={:.1}",
                args.track, center, q
            ),
            move |samples, sr, channels| apply_notch(samples, sr, channels, center, q, s, e),
        )
    }
}
