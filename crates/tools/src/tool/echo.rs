use crate::tool::util::{EffectEdit, EffectTool};
use crate::{ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::Value;

pub(crate) use audio_dsp::effects::echo::{apply_echo, apply_multitap};
use audio_dsp::effects::echo::{MAX_DELAY_MS, MAX_FEEDBACK, MAX_TAPS};

#[derive(Debug, Deserialize)]
pub(crate) struct Args {
    track: usize,
    delay_ms: Option<f32>,
    decay: Option<f32>,
    taps: Option<Vec<Tap>>,
    feedback: Option<f32>,
}

#[derive(Debug, Deserialize)]
struct Tap(f32, f32);

pub struct EchoTool;

impl EffectTool for EchoTool {
    type Args = Args;
    const NAME: &'static str = "echo";
    const DESCRIPTION: &'static str = "Echo: delay_ms + decay (0..1), or taps [[delay_ms, gain], ...] with feedback (0..0.65). Appends a new session node.";

    fn input_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "track": { "type": "integer" },
                "delay_ms": { "type": "number" },
                "taps": { "type": "array", "items": { "type": "array" } },
                "feedback": { "type": "number" },
                "decay": { "type": "number", "default": 0.5 },
                "start_sec": { "type": "number" },
                "end_sec": { "type": "number" }
            },
            "required": ["track"]
        })
    }

    fn apply(&self, args: Args, ctx: &mut ToolContext) -> ToolResult {
        let taps: Option<Vec<(f32, f32)>> = match (&args.taps, args.delay_ms) {
            (Some(_), Some(_)) => {
                return ToolResult::Error("give delay_ms or taps, not both".into())
            }
            (None, None) => return ToolResult::Error("give delay_ms or taps".into()),
            (Some(t), None) => {
                if t.is_empty() {
                    return ToolResult::Error("taps must not be empty".into());
                }
                if t.len() > MAX_TAPS {
                    return ToolResult::Error(format!("at most {MAX_TAPS} taps (got {})", t.len()));
                }
                if t.iter()
                    .any(|x| !x.0.is_finite() || x.0 <= 0.0 || !x.1.is_finite())
                {
                    return ToolResult::Error(
                        "each tap needs delay_ms > 0 and a finite gain".into(),
                    );
                }
                if let Some(x) = t.iter().find(|x| x.0 > MAX_DELAY_MS) {
                    return ToolResult::Error(format!(
                        "a tap's delay_ms is at most {MAX_DELAY_MS} (got {})",
                        x.0
                    ));
                }
                if args.decay.is_some() {
                    return ToolResult::Error(
                        "decay applies to delay_ms only; give each tap its gain".into(),
                    );
                }
                if let Some(fb) = args.feedback {
                    if !(0.0..=MAX_FEEDBACK).contains(&fb) {
                        return ToolResult::Error(format!(
                            "feedback must be in [0, {MAX_FEEDBACK}] (got {fb})"
                        ));
                    }
                }
                Some(t.iter().map(|x| (x.0, x.1)).collect())
            }
            (None, Some(d)) => {
                if args.feedback.is_some() {
                    return ToolResult::Error("feedback applies to taps only".into());
                }
                if !d.is_finite() || d <= 0.0 {
                    return ToolResult::Error("delay_ms must be positive".into());
                }
                if d > MAX_DELAY_MS {
                    return ToolResult::Error(format!(
                        "delay_ms is at most {MAX_DELAY_MS} (got {d})"
                    ));
                }
                None
            }
        };
        let decay = args.decay.unwrap_or(0.5).clamp(0.0, 1.0);
        if let Some(taps) = taps {
            let feedback = args.feedback.unwrap_or(0.0);
            let label = format!(
                "echo track {} {} taps feedback={:.2}",
                args.track,
                taps.len(),
                feedback
            );
            return EffectEdit::on(args.track).run(ctx, label, move |samples, sr, channels| {
                apply_multitap(samples, sr, channels, &taps, feedback)
            });
        }
        let delay_ms = args.delay_ms.unwrap_or_default();
        let (delay, d) = (delay_ms, decay);
        EffectEdit::on(args.track).run(
            ctx,
            format!(
                "echo track {} delay={}ms decay={:.2}",
                args.track, delay_ms, decay
            ),
            move |samples, sr, channels| apply_echo(samples, sr, channels, delay, d),
        )
    }
}
