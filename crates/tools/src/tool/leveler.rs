use crate::tool::util::{EffectEdit, EffectTool};
use crate::{ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::Value;

pub(crate) use audio_dsp::effects::leveler::apply_leveler;

#[derive(Debug, Deserialize)]
pub(crate) struct Args {
    track: usize,
    target_db: f32,
    start_sec: Option<f64>,
    end_sec: Option<f64>,
}

pub struct LevelerTool;

impl EffectTool for LevelerTool {
    type Args = Args;
    const NAME: &'static str = "leveler";
    const DESCRIPTION: &'static str = "Apply dynamic leveling: normalise each short window to a target RMS level. Reduces variation between loud and quiet passages. Appends a new session node.";

    fn input_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "track": { "type": "integer" },
                "target_db": { "type": "number", "description": "Target RMS level in dBFS (e.g. -18)" },
                "start_sec": { "type": "number" },
                "end_sec": { "type": "number" }
            },
            "required": ["track", "target_db"]
        })
    }

    fn apply(&self, args: Args, ctx: &mut ToolContext) -> ToolResult {
        let target = args.target_db;
        EffectEdit::on(args.track).run_in_window(
            ctx,
            args.start_sec,
            args.end_sec,
            format!("leveler track {} target={}dB", args.track, target),
            move |window, sr, channels| apply_leveler(window, sr, channels, target, 100),
        )
    }
}
