//! `apply_diff` — atomically emit N alternative branches off a parent
//! node by applying N distinct [`SessionDiff`]s (M24).
//!
//! This is the AI's primary "compare alternatives" surface: in one tool
//! call, the model authors three (or more) variants of "what should
//! the drop sound like" and the store appends three sibling nodes off
//! the parent in a single transactional update. The caller can then
//! `compare_nodes` and `revert_to` whichever variant wins.

use serde::Deserialize;
use serde_json::{json, Value};
use session::{NodeId, SessionDiff};

use crate::schema::anthropic_tool;
use crate::tool::util::parse_args;
use crate::{Tool, ToolContext, ToolResult};

#[derive(Debug, Deserialize)]
struct BranchSpec {
    ops: SessionDiff,
    #[serde(default)]
    label: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Args {
    from_node: String,
    branches: Vec<BranchSpec>,
}

pub struct ApplyDiffTool;

impl Tool for ApplyDiffTool {
    fn name(&self) -> &'static str {
        "apply_diff"
    }

    fn schema(&self) -> Value {
        anthropic_tool(
            "apply_diff",
            "Apply one or more SessionDiff specs to a parent node, producing one new sibling node per spec. All new nodes are written atomically: either every branch lands on disk or none do. Use to author N alternative takes in a single step.",
            json!({
                "type": "object",
                "properties": {
                    "from_node": { "type": "string", "description": "hex node id of parent" },
                    "branches": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "properties": {
                                "ops": { "type": "object" },
                                "label": { "type": "string" }
                            },
                            "required": ["ops"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["from_node", "branches"],
                "additionalProperties": false,
            }),
        )
    }

    fn invoke(&self, args: Value, ctx: &mut ToolContext) -> crate::Result<ToolResult> {
        let args: Args = match parse_args(args) {
            Ok(a) => a,
            Err(r) => return Ok(r),
        };

        let parent = match NodeId::from_hex(&args.from_node) {
            Ok(id) => id,
            Err(e) => return Ok(ToolResult::Error(format!("invalid node id: {e}"))),
        };

        // Its audio may have been swept from history; put it back first.
        if let Err(e) = crate::rederive::materialize(ctx.store, parent) {
            return Ok(ToolResult::Error(e));
        }

        let parent_state = match ctx.store.get(parent) {
            Ok(n) => n.state,
            Err(e) => return Ok(ToolResult::Error(format!("parent not found: {e}"))),
        };

        // Pre-compute every branch's resulting state. If ANY apply
        // fails, we abort before touching disk.
        let mut staged: Vec<(session::SessionState, Option<String>)> =
            Vec::with_capacity(args.branches.len());
        for (i, spec) in args.branches.iter().enumerate() {
            let mut s = parent_state.clone();
            if let Err(e) = spec.ops.apply(&mut s) {
                return Ok(ToolResult::Error(format!("branch {i} apply failed: {e}")));
            }
            // On a server, each branch is held to the rules every saved
            // state is (#1367): its audio is the project's own and it stays
            // within the caps, judged against the parent it grows from.
            if let Err(refusal) =
                crate::tool::util::admit_project_branch(ctx.store, &parent_state, &mut s)
            {
                return Ok(ToolResult::Error(format!("branch {i}: {refusal}")));
            }
            // A clip the diff brings in must name audio this project has: a
            // name with no file behind it is a gap no replay can fill. Only
            // this project's own paths are looked at, after the check above.
            if crate::tool::util::server_project_rules() {
                if let Some(gap) = new_gap(ctx.store.project_dir(), &parent_state, &s) {
                    return Ok(ToolResult::Error(format!(
                        "branch {i}: a clip names audio this project does not have ({})",
                        gap.file_name().unwrap_or_default().to_string_lossy()
                    )));
                }
            }
            staged.push((s, spec.label.clone()));
        }

        let ids = match ctx.store.append_branches(parent, staged) {
            Ok(ids) => ids,
            Err(e) => {
                return Ok(ToolResult::Error(format!(
                    "transactional append failed: {e}"
                )))
            }
        };

        Ok(ToolResult::Ok(json!({
            "branches": ids.iter().map(|id| id.to_hex()).collect::<Vec<_>>(),
            "summary": format!(
                "Authored {} branch{} off {}",
                ids.len(),
                if ids.len() == 1 { "" } else { "es" },
                args.from_node
            ),
        })))
    }
}

/// The first clip path in `next` that is not on disk and that `parent` (its
/// paths pointed at this project's store as the server check points them)
/// does not name: audio a diff named that the project does not have.
fn new_gap(
    project_dir: &std::path::Path,
    parent: &session::SessionState,
    next: &session::SessionState,
) -> Option<std::path::PathBuf> {
    let mut known = parent.clone();
    // A parent that does not pass is judged by its paths as they are.
    let _ = crate::tool::util::own_sources(project_dir, &mut known);
    let known: std::collections::HashSet<&std::path::Path> = known
        .tracks
        .iter()
        .flat_map(|t| t.clips.iter().map(|c| c.source_path.as_path()))
        .chain(
            parent
                .tracks
                .iter()
                .flat_map(|t| t.clips.iter().map(|c| c.source_path.as_path())),
        )
        .collect();
    next.tracks
        .iter()
        .flat_map(|t| t.clips.iter().map(|c| c.source_path.as_path()))
        .find(|p| !known.contains(p) && !p.is_file())
        .map(std::path::Path::to_path_buf)
}
