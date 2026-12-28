//! The read tier is pinned, and checked against the registry and the tools'
//! own `READ_ONLY` list, so the two cannot drift (ADR 0010, "How we will
//! know").

use std::collections::BTreeSet;

use mcp_server::paths::{READ_PATH_ARGS, WRITE_DIR_ARGS, WRITE_PATH_ARGS};
use mcp_server::tier::{EDIT, FULL, READ};
use mcp_server::Mode;
use serde_json::Value;
use tools::ToolDispatcher;

#[test]
fn the_read_tier_is_the_registrys_non_mutating_tools() {
    let dispatcher = ToolDispatcher::default_dispatcher();
    let mut non_mutating: Vec<String> = dispatcher
        .tool_names()
        .into_iter()
        .filter(|n| !dispatcher.get(n).expect("registered").mutates())
        .collect();
    non_mutating.sort();
    assert_eq!(
        non_mutating,
        READ.to_vec(),
        "the registry's non-mutating tools and the `read` tier differ: a tool whose \
         `mutates()` changed reached or left the read tier without a decision here"
    );
}

/// `crates/tools/tests/read_only_tools.rs` pins the same set by name for Plan
/// first. Read its constant, so a change to one file fails here until the
/// other follows.
#[test]
fn the_read_tier_equals_the_tools_read_only_list() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../tools/tests/read_only_tools.rs"
    );
    let text = std::fs::read_to_string(path).expect("read_only_tools.rs");
    let start = text
        .find("const READ_ONLY: [&str;")
        .expect("READ_ONLY constant");
    let body = &text[start..];
    let body = &body[body.find('=').expect("=")..];
    let body = &body[..body.find("];").expect("end of list")];
    let listed: Vec<&str> = body
        .split('"')
        .enumerate()
        .filter(|(i, _)| i % 2 == 1)
        .map(|(_, s)| s)
        .collect();
    assert_eq!(listed, READ.to_vec());
}

#[test]
fn every_tier_name_is_registered_and_no_name_has_a_double_underscore() {
    let dispatcher = ToolDispatcher::default_dispatcher();
    for name in Mode::Full.tools() {
        assert!(dispatcher.get(name).is_some(), "{name} is not registered");
        // The app's own MCP client tools are `<server>__tool`; the server's
        // dispatcher is the default registry only, so none can be served.
        assert!(!name.contains("__"), "{name}");
    }
}

/// A new tool with a path argument fails here until it is classified in
/// `READ_PATH_ARGS`, `WRITE_PATH_ARGS` or `WRITE_DIR_ARGS` (ADR 0010,
/// section 3). Walks every tool any mode serves, and the web server's
/// (`tiers::web`, which adds `transcribe`): the tables are shared.
#[test]
fn every_path_like_argument_of_a_served_tool_is_classified() {
    let dispatcher = ToolDispatcher::default_dispatcher();
    let pathy = ["path", "file", "dir", "folder"];
    let mut found = BTreeSet::new();
    for name in tools::tiers::web() {
        let schema = dispatcher.get(name).expect("registered").schema();
        let props = schema["input_schema"]["properties"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        for (arg, def) in props {
            let is_string = def.get("type") == Some(&Value::String("string".into()));
            if is_string && pathy.iter().any(|p| arg.contains(p)) {
                found.insert(((*name).to_string(), arg));
            }
        }
    }
    // `export_labels.file_name` only names the audio file a CUE sheet
    // mentions; nothing is opened.
    found.remove(&("export_labels".to_string(), "file_name".to_string()));
    let table: BTreeSet<(String, String)> = READ_PATH_ARGS
        .iter()
        .chain(WRITE_PATH_ARGS.iter())
        .chain(WRITE_DIR_ARGS.iter())
        .map(|(t, a)| ((*t).to_string(), (*a).to_string()))
        .collect();
    assert_eq!(found, table);
}

/// What the ADR keeps out of `edit` (see the doc comment on `EDIT`).
const NOT_IN_EDIT: [&str; 9] = [
    "apply_recipe",
    "batch_apply",
    "compact_session",
    "export_multiple",
    "export_recipe",
    "export_transcript",
    "render_final",
    "revert_to",
    "transcribe",
];

/// A mutating tool is in `edit` or on the pinned list of those kept out. A
/// new tool is in neither, so this fails until someone classifies it: it
/// cannot reach a tier by being forgotten.
#[test]
fn every_mutating_tool_is_classified_for_edit_or_kept_out_by_name() {
    let dispatcher = ToolDispatcher::default_dispatcher();
    let mutating: BTreeSet<String> = dispatcher
        .tool_names()
        .into_iter()
        .filter(|n| dispatcher.get(n).expect("registered").mutates())
        .collect();
    let edit: BTreeSet<String> = EDIT.iter().map(|s| (*s).to_string()).collect();
    let kept_out: BTreeSet<String> = NOT_IN_EDIT.iter().map(|s| (*s).to_string()).collect();
    assert!(edit.is_disjoint(&kept_out));
    let classified: BTreeSet<String> = edit.union(&kept_out).cloned().collect();
    assert_eq!(
        mutating, classified,
        "a mutating tool was added, renamed or removed without a decision about the edit tier"
    );
    let mut sorted = EDIT.to_vec();
    sorted.sort_unstable();
    assert_eq!(sorted, EDIT.to_vec(), "EDIT is alphabetical");
}

/// The edit tier serves nothing that writes a file the caller names, and no
/// tool that rewrites history or takes paths from a recipe.
#[test]
fn edit_serves_no_export_and_no_history_rewrite() {
    let served = Mode::Edit.tools();
    for name in NOT_IN_EDIT {
        assert!(!served.contains(&name), "{name} must not be in edit");
    }
    for (tool, arg) in WRITE_PATH_ARGS {
        assert!(!served.contains(&tool), "{tool} writes {arg}");
        let schema = ToolDispatcher::default_dispatcher()
            .get(tool)
            .expect("registered")
            .schema();
        assert!(
            schema["input_schema"]["properties"].get(arg).is_some(),
            "{tool} has no `{arg}`: the write table is stale"
        );
    }
    assert_eq!(served.len(), READ.len() + EDIT.len());
}

#[test]
fn edit_is_the_default_mode() {
    assert_eq!(Mode::default(), Mode::Edit);
    assert_eq!("edit".parse::<Mode>(), Ok(Mode::Edit));
    assert_eq!("full".parse::<Mode>(), Ok(Mode::Full));
    assert!("bogus".parse::<Mode>().is_err());
}

/// What no tier serves (ADR 0010, section 1).
const NOT_IN_FULL: [&str; 3] = ["apply_recipe", "batch_apply", "transcribe"];

/// `full` is `edit` plus the pinned `FULL` list, every mutating tool is in
/// `edit`, `full` or the pinned list of those in no tier, and a new tool is in
/// none of them until someone decides.
#[test]
fn every_mutating_tool_is_in_a_tier_or_pinned_as_in_none() {
    let dispatcher = ToolDispatcher::default_dispatcher();
    let mutating: BTreeSet<String> = dispatcher
        .tool_names()
        .into_iter()
        .filter(|n| dispatcher.get(n).expect("registered").mutates())
        .collect();
    let set =
        |names: &[&str]| -> BTreeSet<String> { names.iter().map(|s| (*s).to_string()).collect() };
    let (edit, full, none) = (set(&EDIT), set(&FULL), set(&NOT_IN_FULL));
    assert!(edit.is_disjoint(&full) && edit.is_disjoint(&none) && full.is_disjoint(&none));
    let classified: BTreeSet<String> = edit.union(&full).chain(none.iter()).cloned().collect();
    assert_eq!(mutating, classified);
    // What `edit` keeps out is exactly `full` plus the tools in no tier.
    assert_eq!(
        set(&NOT_IN_EDIT),
        full.union(&none).cloned().collect::<BTreeSet<_>>()
    );
    let mut sorted = FULL.to_vec();
    sorted.sort_unstable();
    assert_eq!(sorted, FULL.to_vec(), "FULL is alphabetical");
    let served = Mode::Full.tools();
    assert_eq!(served.len(), READ.len() + EDIT.len() + FULL.len());
    for name in NOT_IN_FULL {
        assert!(!served.contains(&name), "{name} is in no tier");
    }
}

/// Every tool `full` adds that writes a named file or folder has its argument
/// classified, and each name in the write tables is a `full` tool whose
/// schema has that argument.
#[test]
fn every_write_path_table_entry_is_a_full_tool_with_that_argument() {
    let dispatcher = ToolDispatcher::default_dispatcher();
    for (tool, arg) in WRITE_PATH_ARGS.iter().chain(WRITE_DIR_ARGS.iter()) {
        assert!(
            FULL.contains(tool),
            "{tool} writes `{arg}` but is not in full"
        );
        let schema = dispatcher.get(tool).expect("registered").schema();
        assert!(schema["input_schema"]["properties"].get(*arg).is_some());
    }
    for tool in [
        "render_final",
        "export_transcript",
        "export_recipe",
        "export_multiple",
    ] {
        assert!(
            WRITE_PATH_ARGS
                .iter()
                .chain(WRITE_DIR_ARGS.iter())
                .any(|(t, _)| *t == tool),
            "{tool} writes a file the caller names and has no entry in a write table"
        );
    }
}
