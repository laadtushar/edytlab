//! `add_track` — append an empty track to the session (M21).
//!
//! Useful as a session-shaping primitive when the agent wants to set up
//! routing or gain on a track before deciding which file to load into it.
//! The new track has no clips; it contributes silence at render time
//! until populated.

use serde::Deserialize;
use serde_json::{json, Value};
use session::{Track, TrackId};

use crate::schema::anthropic_tool;
use crate::tool::util::{append_state, args_and_head};
use crate::{Tool, ToolContext, ToolResult};

#[derive(Debug, Deserialize)]
struct Args {
    #[serde(default)]
    name: Option<String>,
}

pub struct AddTrackTool;

impl Tool for AddTrackTool {
    fn name(&self) -> &'static str {
        "add_track"
    }

    fn schema(&self) -> Value {
        anthropic_tool(
            "add_track",
            "Append a new empty track to the current session. Returns the new session node id and the new track's index. The track contributes silence until a clip is loaded onto it.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                },
                "required": [],
                "additionalProperties": false,
            }),
        )
    }

    fn invoke(&self, args: Value, ctx: &mut ToolContext) -> crate::Result<ToolResult> {
        let (args, mut state) = match args_and_head::<Args>(args, ctx) {
            Ok(v) => v,
            Err(r) => return Ok(r),
        };

        let new_index = state.tracks.len();
        let name = match args.name {
            // A blank name means the default, as `load` reads it.
            Some(n) if !n.trim().is_empty() => {
                match crate::names::checked_name("the track name", &n) {
                    Ok(n) => n,
                    Err(e) => return Ok(ToolResult::Error(e)),
                }
            }
            _ => format!("track {new_index}"),
        };
        state.tracks.push(Track {
            id: TrackId::new(),
            name: name.clone(),
            clips: Vec::new(),
            gain_db: 0.0,
            pan: 0.0,
            muted: false,
            soloed: false,
            effects: Vec::new(),
            sends: Vec::new(),
        });

        let new_id = match append_state(ctx, state, format!("add_track {name}")) {
            Ok(id) => id,
            Err(msg) => return Ok(ToolResult::Error(msg)),
        };

        Ok(ToolResult::Ok(json!({
            "node_id": new_id.to_hex(),
            "track_index": new_index,
            "summary": format!(
                "Added empty track {new_index} ({name}); new head {}",
                new_id.to_hex(),
            ),
        })))
    }
}
