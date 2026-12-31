//! A recipe only makes edits and loads files.
//!
//! A recipe is a file people share, and replaying it runs its steps. So the
//! steps it may hold are the tools whose call appends a node, and `load`:
//! what an export writes, since every step is a node's recorded op. Every
//! other tool is refused before a replay starts, however the file marks it.
//!
//! `RECIPE_STEP_TOOLS` (in `src/recipe.rs`) and `NOT_RECIPE_STEPS` below
//! between them name every tool, once, so a new tool is put on one side on
//! purpose.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tools::{ToolDispatcher, RECIPE_STEP_TOOLS};

#[path = "support/batch.rs"]
mod batch;
#[path = "support/harness.rs"]
mod harness;
use batch::{make_folder, make_recipe};
use harness::{err, Session};

/// The tools a recipe never runs: reads, and tools that append no node
/// (exports and renders, a compaction, a recipe or batch, moving the head,
/// naming a node, the clipboard, stems written to files).
const NOT_RECIPE_STEPS: &[&str] = &[
    "analyze_track",
    "apply_recipe",
    "audition_effect",
    "batch_apply",
    "compact_session",
    "compare_nodes",
    "copy_region",
    "diarize",
    "export_labels",
    "export_multiple",
    "export_recipe",
    "export_transcript",
    "find_markers",
    "fork_node",
    "list_session",
    "measure",
    "name_node",
    "plot_spectrum",
    "render_final",
    "render_preview",
    "revert_to",
    "select_region",
    "separate_stems",
    "silence_finder",
    "storage_report",
];

#[test]
fn every_tool_is_on_one_side() {
    let names = ToolDispatcher::default_dispatcher().tool_names();
    for name in &names {
        let edit = RECIPE_STEP_TOOLS.contains(&name.as_str());
        let not = NOT_RECIPE_STEPS.contains(&name.as_str());
        assert!(
            edit != not,
            "`{name}` must be in exactly one of RECIPE_STEP_TOOLS and NOT_RECIPE_STEPS"
        );
    }
    for name in RECIPE_STEP_TOOLS.iter().chain(NOT_RECIPE_STEPS) {
        assert!(
            names.iter().any(|n| n == name),
            "`{name}` is listed but is not a tool"
        );
    }
}

/// `recipe` with `step` added at the end, marked replayable.
fn with_step(recipe: &Path, step: Value) {
    let mut doc: Value = serde_json::from_str(&std::fs::read_to_string(recipe).unwrap()).unwrap();
    doc["steps"].as_array_mut().unwrap().push(step);
    std::fs::write(recipe, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
}

/// Steps a shared file could carry that would act outside its edits.
fn outside_steps(dir: &Path) -> Vec<(Value, PathBuf)> {
    let written = dir.join("elsewhere.json");
    vec![
        (
            json!({ "tool": "compact_session", "params": { "apply": true, "keep_last": 1 },
                    "replayable": true }),
            written.clone(),
        ),
        (
            json!({ "tool": "export_recipe", "params": { "out_path": written.to_string_lossy() },
                    "replayable": true }),
            written,
        ),
    ]
}

#[test]
fn apply_recipe_refuses_a_step_that_is_not_an_edit_before_anything_runs() {
    for i in 0..2 {
        let mut s = Session::empty();
        let (step, written) = outside_steps(s.dir.path()).swap_remove(i);
        let recipe = make_recipe(&mut s);
        with_step(&recipe, step.clone());
        let nodes = s.store.list_nodes().unwrap().len();

        let msg = err(s.call("apply_recipe", json!({ "path": recipe.to_string_lossy() })));
        let tool = step["tool"].as_str().unwrap();
        assert!(msg.contains(tool) && msg.contains("not an edit"), "{msg}");
        assert_eq!(s.store.list_nodes().unwrap().len(), nodes, "nothing ran");
        assert!(!written.exists(), "nothing was written");
    }
}

#[test]
fn batch_apply_refuses_a_step_that_is_not_an_edit_before_any_file() {
    for i in 0..2 {
        let mut s = Session::empty();
        let (step, written) = outside_steps(s.dir.path()).swap_remove(i);
        let recipe = make_recipe(&mut s);
        with_step(&recipe, step.clone());
        let takes = make_folder(s.dir.path());
        let out = s.dir.path().join("out");

        let msg = err(s.call(
            "batch_apply",
            json!({
                "recipe_path": recipe.to_string_lossy(),
                "input_dir": takes.to_string_lossy(),
                "output_dir": out.to_string_lossy(),
            }),
        ));
        assert!(msg.contains("not an edit"), "{msg}");
        assert!(!out.exists() && !written.exists(), "nothing was touched");
    }
}
