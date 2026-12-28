use serde::Deserialize;
use serde_json::Value;

use crate::tool::util::{EffectEdit, EffectTool};
use crate::{ToolContext, ToolResult};

pub(crate) use audio_dsp::effects::stereo_widener::apply_stereo_widener;

#[derive(Debug, Deserialize)]
pub(crate) struct Args {
    track: usize,
    width: Option<f32>,
}

pub struct StereoWidenerTool;

impl EffectTool for StereoWidenerTool {
    type Args = Args;
    const NAME: &'static str = "stereo_widener";
    const DESCRIPTION: &'static str = "Widen or narrow the stereo field using M/S processing. width=0 collapses to mono, width=1 is original, width=2 doubles the stereo width. Requires stereo track. Appends a new session node.";

    fn input_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "track": { "type": "integer" },
                "width": { "type": "number", "default": 1.5, "description": "Stereo width (0=mono, 1=original, 2=extra wide)" }
            },
            "required": ["track"]
        })
    }

    fn apply(&self, args: Args, ctx: &mut ToolContext) -> ToolResult {
        let width = args.width.unwrap_or(1.5).max(0.0);
        let w = width;
        EffectEdit::on(args.track)
            .stereo_only("stereo_widener")
            .run(
                ctx,
                format!("stereo_widener track {} width={:.2}", args.track, width),
                move |samples, sr, channels| apply_stereo_widener(samples, sr, channels, w),
            )
    }
}
