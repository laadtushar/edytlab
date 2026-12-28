use crate::tool::util::{EffectEdit, EffectTool};
use crate::{ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::Value;

pub(crate) use audio_dsp::effects::reverb::apply_reverb;

#[derive(Debug, Deserialize)]
pub(crate) struct Args {
    track: usize,
    room_size: Option<f32>,
    damping: Option<f32>,
    wet: Option<f32>,
}

pub struct ReverbTool;

impl EffectTool for ReverbTool {
    type Args = Args;
    const NAME: &'static str = "reverb";
    const DESCRIPTION: &'static str = "Apply Freeverb algorithmic reverb. room_size (0-1) controls reverb length, damping (0-1) controls high-freq decay, wet (0-1) is the wet/dry blend. Appends a new session node.";

    fn input_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "track": { "type": "integer" },
                "room_size": { "type": "number", "default": 0.5, "description": "Room size 0..1" },
                "damping": { "type": "number", "default": 0.5, "description": "High-freq damping 0..1" },
                "wet": { "type": "number", "default": 0.3, "description": "Wet mix 0..1" },
                "start_sec": { "type": "number" },
                "end_sec": { "type": "number" }
            },
            "required": ["track"]
        })
    }

    fn apply(&self, args: Args, ctx: &mut ToolContext) -> ToolResult {
        let room = args.room_size.unwrap_or(0.5);
        let damp = args.damping.unwrap_or(0.5);
        let wet = args.wet.unwrap_or(0.3);
        EffectEdit::on(args.track).run(
            ctx,
            format!(
                "reverb track {} room={:.2} wet={:.2}",
                args.track, room, wet
            ),
            move |samples, sr, channels| apply_reverb(samples, sr, channels, room, damp, wet),
        )
    }
}
