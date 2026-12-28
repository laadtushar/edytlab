use crate::schema::anthropic_tool;
use crate::tool::util::{append_state, check_track_index, load_head_state, parse_args};
use crate::{Tool, ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Debug, Deserialize)]
struct Args {
    track: usize,
    name: String,
}

pub struct RenameTrackTool;

impl Tool for RenameTrackTool {
    fn name(&self) -> &'static str {
        "rename_track"
    }

    fn schema(&self) -> Value {
        anthropic_tool(
            "rename_track",
            "Rename a track. Appends a new session node.",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "track": { "type": "integer" },
                    "name": { "type": "string", "minLength": 1 }
                },
                "required": ["track", "name"]
            }),
        )
    }

    fn invoke(&self, args: Value, ctx: &mut ToolContext) -> crate::Result<ToolResult> {
        let args: Args = match parse_args(args) {
            Ok(a) => a,
            Err(r) => return Ok(r),
        };
        let name = match crate::names::checked_name("the track name", &args.name) {
            Ok(n) => n,
            Err(e) => return Ok(ToolResult::Error(e)),
        };
        let mut state = match load_head_state(ctx) {
            Ok(s) => s,
            Err(e) => return Ok(ToolResult::Error(e)),
        };
        if let Err(e) = check_track_index(&state.tracks, args.track) {
            return Ok(ToolResult::Error(e));
        }
        state.tracks[args.track].name = name.clone();
        let new_id = match append_state(
            ctx,
            state,
            format!("rename_track {} -> {}", args.track, name),
        ) {
            Ok(id) => id,
            Err(e) => return Ok(ToolResult::Error(e)),
        };
        Ok(ToolResult::Ok(
            json!({ "node_id": new_id.to_hex(), "summary": format!("Renamed track {} to {:?}", args.track, name) }),
        ))
    }
}
