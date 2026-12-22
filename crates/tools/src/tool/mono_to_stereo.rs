use crate::schema::anthropic_tool;
use crate::tool::util::{destructive_edit_then, parse_args};
use crate::{Tool, ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::Value;

pub(crate) fn apply_mono_to_stereo(samples: &[f32]) -> Vec<f32> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        out.push(s);
        out.push(s);
    }
    out
}

#[derive(Debug, Deserialize)]
struct Args {
    track: usize,
}

pub struct MonoToStereoTool;

impl Tool for MonoToStereoTool {
    fn name(&self) -> &'static str {
        "mono_to_stereo"
    }

    fn schema(&self) -> Value {
        anthropic_tool(
            "mono_to_stereo",
            "Convert a mono track to stereo by duplicating the channel to both L and R. Appends a new session node.",
            serde_json::json!({
                "type": "object",
                "properties": { "track": { "type": "integer" } },
                "required": ["track"]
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
        Ok(destructive_edit_then(
            ctx,
            args.track,
            |samples, sr, ch| {
                // Only a mono track: duplicating every sample of a track that
                // already has two channels doubled its length on each call,
                // and a few calls in a row asked for more memory than there is.
                if ch != 1 {
                    return Err(format!(
                        "mono_to_stereo needs a mono track; this one has {ch} channels"
                    ));
                }
                let _held = crate::output_size::admit(samples.len() as f64, 2, sr)?;
                let stereo = apply_mono_to_stereo(samples);
                *samples = stereo;
                // Two channels now — writing a mono header here would
                // stretch the track to twice its length, an octave low.
                Ok((sr, 2))
            },
            |_, _| serde_json::Map::default(),
            format!("mono_to_stereo track {}", args.track),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::apply_mono_to_stereo;

    #[test]
    fn duplicates_channel() {
        let mono = vec![0.5f32, -0.3];
        let stereo = apply_mono_to_stereo(&mono);
        assert_eq!(stereo, vec![0.5, 0.5, -0.3, -0.3]);
    }
}
