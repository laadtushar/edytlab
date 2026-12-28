use serde::Deserialize;
use serde_json::Value;

use crate::tool::util::{EffectEdit, EffectTool};
use crate::{ToolContext, ToolResult};

pub(crate) use audio_dsp::effects::distortion::apply_distortion;

#[derive(Debug, Deserialize)]
pub(crate) struct Args {
    track: usize,
    drive: Option<f32>,
    tone: Option<f32>,
}

pub struct DistortionTool;

impl EffectTool for DistortionTool {
    type Args = Args;
    const NAME: &'static str = "distortion";
    const DESCRIPTION: &'static str = "Apply soft-clip distortion (tanh waveshaper) followed by a tone filter. drive > 1 increases gain before clipping; tone (0=dark, 1=bright) controls the output filter. Appends a new session node.";

    fn input_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "track": { "type": "integer" },
                "drive": { "type": "number", "default": 3.0, "description": "Pre-gain multiplier (1=clean, 10=heavy)" },
                "tone": { "type": "number", "default": 0.5, "description": "Tone brightness 0..1" }
            },
            "required": ["track"]
        })
    }

    fn apply(&self, args: Args, ctx: &mut ToolContext) -> ToolResult {
        let drive = args.drive.unwrap_or(3.0).max(1.0);
        let tone = args.tone.unwrap_or(0.5).clamp(0.0, 1.0);
        let (dr, tn) = (drive, tone);
        EffectEdit::on(args.track).run(
            ctx,
            format!(
                "distortion track {} drive={:.1} tone={:.2}",
                args.track, drive, tone
            ),
            move |samples, sr, channels| apply_distortion(samples, sr, channels, dr, tn),
        )
    }
}
