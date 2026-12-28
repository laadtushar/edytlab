use crate::schema::anthropic_tool;
use crate::tool::util::{append_state, args_and_head, check_track_index};
use crate::{Tool, ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::{json, Value};
use session::TrackId;

/// `name` with " (copy)" after it, the name cut first so the whole stays
/// within [`crate::names::MAX_NAME_CHARS`]: copies of copies do not grow
/// without end (#1264).
fn copy_name(name: &str) -> String {
    const SUFFIX: &str = " (copy)";
    let room = crate::names::MAX_NAME_CHARS - SUFFIX.chars().count();
    let base: String = name.chars().take(room).collect();
    format!("{}{SUFFIX}", base.trim_end())
}

#[cfg(test)]
pub(crate) fn validate_track_idx(idx: usize, len: usize) -> Result<(), String> {
    if idx >= len {
        Err(format!("track {idx} out of range (len={len})"))
    } else {
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
struct Args {
    track: usize,
}

pub struct DuplicateTrackTool;

impl Tool for DuplicateTrackTool {
    fn name(&self) -> &'static str {
        "duplicate_track"
    }

    fn schema(&self) -> Value {
        anthropic_tool("duplicate_track",
            "Create an exact copy of a track (same clips, gain, pan, effects). The duplicate is appended after all existing tracks. Appends a new session node.",
            serde_json::json!({
                "type": "object",
                "properties": { "track": { "type": "integer" } },
                "required": ["track"]
            }))
    }

    fn invoke(&self, args: Value, ctx: &mut ToolContext) -> crate::Result<ToolResult> {
        let (args, mut state) = match args_and_head::<Args>(args, ctx) {
            Ok(v) => v,
            Err(r) => return Ok(r),
        };
        if let Err(e) = check_track_index(&state.tracks, args.track) {
            return Ok(ToolResult::Error(e));
        }
        let mut cloned = state.tracks[args.track].clone();
        cloned.id = TrackId::new();
        cloned.name = copy_name(&cloned.name);
        state.tracks.push(cloned);
        let new_id = match append_state(ctx, state, format!("duplicate_track {}", args.track)) {
            Ok(id) => id,
            Err(e) => return Ok(ToolResult::Error(e)),
        };
        Ok(ToolResult::Ok(
            json!({ "node_id": new_id.to_hex(), "summary": format!("Duplicated track {}", args.track) }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::validate_track_idx;
    #[test]
    fn rejects_out_of_range() {
        assert!(validate_track_idx(5, 3).is_err());
    }
    #[test]
    fn accepts_valid() {
        assert!(validate_track_idx(2, 5).is_ok());
    }
}
