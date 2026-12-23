//! Every effect tool shares one `Tool` body (#1331).
//!
//! Fifteen tools that apply one effect to a track used to each spell out
//! the same `impl Tool`: the name, the `anthropic_tool` wrapper, running off
//! the lock and the argument preamble. SonarCloud counted the copies as
//! duplication. They now implement `util::EffectTool`, and `Tool` is
//! implemented once for all of them. `tools_reference_doc` pins their names
//! and schemas, and `off_lock_tools` pins that they run off the lock. This
//! test pins the rest of the shared body: arguments that do not parse are
//! refused in the shared words, and the session is left as it was.

use serde_json::json;
use tools::{ToolContext, ToolResult};

#[path = "support/harness.rs"]
mod harness;
use harness::Session;

/// The tools on the shared body, by name.
const EFFECT_TOOLS: [&str; 15] = [
    "click_removal",
    "de_esser",
    "distortion",
    "echo",
    "invert",
    "leveler",
    "noise_gate",
    "notch_filter",
    "phaser",
    "repeat_selection",
    "reverb",
    "stereo_widener",
    "tremolo",
    "vocal_reduction",
    "wah_wah",
];

/// Run `tool` straight, past the dispatcher's schema check, as the agent's
/// call reaches it once that check has passed.
fn invoke(s: &mut Session, tool: &str, args: serde_json::Value) -> ToolResult {
    let mut ctx = ToolContext {
        store: &mut s.store,
        user_message: "",
        clipboard: &mut s.clipboard,
        allowed_tools: None,
    };
    s.dispatcher
        .get(tool)
        .unwrap_or_else(|| panic!("{tool} is not served"))
        .invoke(args, &mut ctx)
        .unwrap_or_else(|e| panic!("{tool} failed outside its result: {e}"))
}

#[test]
fn an_argument_that_does_not_parse_is_refused_and_changes_nothing() {
    for tool in EFFECT_TOOLS {
        let mut s = Session::with_sine(48_000, 1);
        let (head, count, state) = (s.head(), s.node_count(), s.state());
        // No track index: the call fails in parsing, the shared preamble.
        let message = match invoke(&mut s, tool, json!({ "track": -1 })) {
            ToolResult::Error(m) => m,
            ToolResult::Ok(v) => panic!("{tool}: expected a refusal, got Ok({v})"),
        };
        assert!(
            message.starts_with("invalid arguments: "),
            "{tool}: expected the shared refusal, got {message:?}"
        );
        s.assert_history_unchanged(head, count, &state);
    }
}

#[test]
fn every_effect_tool_runs_off_the_lock_under_its_own_name() {
    let s = Session::with_sine(48_000, 1);
    for tool in EFFECT_TOOLS {
        let t = s
            .dispatcher
            .get(tool)
            .unwrap_or_else(|| panic!("{tool} is not served"));
        assert_eq!(t.name(), tool);
        assert_eq!(
            t.schema()["name"],
            tool,
            "{tool}: schema names another tool"
        );
        assert!(t.runs_off_the_lock(), "{tool} no longer runs off the lock");
    }
}
