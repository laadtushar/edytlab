use serde::Deserialize;
use serde_json::Value;

use crate::tool::util::{EffectEdit, EffectTool};
use crate::{ToolContext, ToolResult};

pub(crate) use audio_dsp::effects::tremolo::apply_tremolo;

#[derive(Debug, Deserialize)]
pub(crate) struct Args {
    track: usize,
    rate_hz: Option<f32>,
    depth: Option<f32>,
}

pub struct TremoloTool;

impl EffectTool for TremoloTool {
    type Args = Args;
    const NAME: &'static str = "tremolo";
    const DESCRIPTION: &'static str = "Apply tremolo (LFO amplitude modulation). rate_hz controls oscillation speed; depth (0..1) controls modulation depth. Appends a new session node.";

    fn input_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "track": { "type": "integer" },
                "rate_hz": { "type": "number", "default": 4.0, "description": "LFO rate in Hz" },
                "depth": { "type": "number", "default": 0.5, "description": "Modulation depth 0..1" }
            },
            "required": ["track"]
        })
    }

    fn apply(&self, args: Args, ctx: &mut ToolContext) -> ToolResult {
        let rate = args.rate_hz.unwrap_or(4.0).max(0.1);
        let depth = args.depth.unwrap_or(0.5).clamp(0.0, 1.0);
        let (r, d) = (rate, depth);
        EffectEdit::on(args.track).run(
            ctx,
            format!(
                "tremolo track {} rate={:.1}Hz depth={:.2}",
                args.track, rate, depth
            ),
            move |samples, sr, channels| apply_tremolo(samples, sr, channels, r, d),
        )
    }
}
