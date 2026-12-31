//! `apps/desktop/src/lib/generated/commandTypes.ts` is generated from the Rust
//! types the commands send and take, and this test is what keeps it that way
//! (#1388).
//!
//! `tauri-bridge.ts` used to declare every one of these shapes by hand, a copy
//! of a Rust struct that no check compared with the struct: a field renamed or
//! added in Rust reached the window as `undefined` and only a person noticed.
//! Now the bridge re-exports these declarations, so a Rust change that alters
//! a shape changes this file, and `pnpm typecheck` shows every frontend use
//! that no longer fits.
//!
//! ## Regenerating
//!
//! ```text
//! UPDATE_TS_BINDINGS=1 cargo test -p app-core --test ts_bindings
//! ```
//!
//! Commit the result. A type joins the file by deriving `ts_rs::TS` behind the
//! crate's `ts` feature (`#[cfg_attr(feature = "ts", derive(ts_rs::TS))]`) and
//! being named in [`declarations`]; the bridge then re-exports it in place of
//! its hand-written copy.

use std::path::PathBuf;

use regex::Regex;
use ts_rs::{Config, TS};

const ENV_UPDATE: &str = "UPDATE_TS_BINDINGS";

fn bindings_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/desktop/src/lib/generated/commandTypes.ts")
}

/// The committed file, with line endings normalised (Git checks it out with
/// CRLF on Windows; the generator writes LF).
fn read_bindings() -> String {
    let path = bindings_path();
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("could not read {}: {e}", path.display()))
        .replace("\r\n", "\n")
}

/// One declaration per type, in the order the file lists them.
///
/// `u64` and `usize` print as `number`, not ts-rs's default `bigint`: the
/// values arrive through `JSON.parse`, which gives a `number` (exact up to
/// 2^53, far above any count or byte total these carry).
fn declarations() -> Vec<String> {
    let cfg = Config::default().with_large_int("number");
    macro_rules! decls {
        ($($ty:ty),* $(,)?) => {
            vec![$(format!("export {}", <$ty as TS>::decl(&cfg))),*]
        };
    }
    decls![
        // The transcript pane.
        app_core::commands::transcript::TranscriptWordOut,
        app_core::commands::transcript::TranscriptSourceOut,
        app_core::commands::transcript::TranscriptOut,
        session::meta::ProjectMeta,
        // Projects.
        app_core::support::ProjectInfo,
        app_core::project::ViewState,
        app_core::project::RecentProject,
        app_core::project::CopyReport,
        app_core::commands::templates::TemplateInfo,
        app_core::support::BatchLoadFailure,
        app_core::support::BatchLoadResult,
        // Tracks and the timeline.
        app_core::commands::tracks::EnvelopePointSummary,
        app_core::commands::tracks::ClipSummary,
        app_core::commands::tracks::TrackSummary,
        tools::LaneWindow,
        // History.
        app_core::commands::history::GraphNode,
        app_core::commands::history::GraphSummary,
        // Render.
        app_core::support::RenderWarningScope,
        app_core::support::RenderWarningReason,
        app_core::support::RenderWarning,
        // Providers and the agent.
        app_core::commands::settings::ModelInfoDto,
        app_core::commands::settings::ModelCatalogueDto,
        app_core::commands::settings::ProbeReportDto,
        ai::SpectrumPoint,
        ai::SetupModel,
        ai::SetupProblem,
        ai::ToolView,
        // Skills, agent profiles and capabilities.
        app_core::commands::skill_library::SkillSummary,
        app_core::commands::skill_library::SkillContent,
        app_core::commands::skill_library::CapabilityDescriptor,
        app_core::commands::skill_library::Capabilities,
        app_core::commands::agent_profiles::AgentProfileModel,
        app_core::commands::agent_profiles::AgentProfileSummary,
        app_core::commands::agent_profiles::AgentProfileContent,
        // MCP servers.
        mcp::McpServerStatus,
        app_core::commands::mcp_servers::McpServerEntry,
        app_core::commands::mcp_servers::McpServerListEntry,
        // Crash reports.
        app_core::crash_reports::CrashReportsStatus,
        app_core::crash_reports::WebviewErrorReport,
    ]
}

fn render() -> String {
    let mut out = String::from(
        "// Generated from the Rust command types by\n\
         // crates/app-core/tests/ts_bindings.rs. Do not edit by hand: run\n\
         // `UPDATE_TS_BINDINGS=1 cargo test -p app-core --test ts_bindings`.\n",
    );
    // The doc comments stay in the Rust source, where they are read and kept
    // current; ts-rs prints them inline, one field per broken line, which
    // buries the shapes this file exists to show.
    let doc = Regex::new(r"\n/\*\*(?s:.*?)\*/\n").expect("a valid pattern");
    for decl in declarations() {
        out.push('\n');
        out.push_str(&doc.replace_all(&decl, ""));
        out.push('\n');
    }
    out
}

#[test]
fn generated_command_types_are_current() {
    let fresh = render();
    if std::env::var_os(ENV_UPDATE).is_some() {
        let path = bindings_path();
        std::fs::create_dir_all(path.parent().expect("a parent directory"))
            .expect("create the generated directory");
        std::fs::write(&path, &fresh).expect("write the bindings");
        return;
    }
    assert!(
        read_bindings() == fresh,
        "apps/desktop/src/lib/generated/commandTypes.ts is out of date with the Rust \
         types. Run `{ENV_UPDATE}=1 cargo test -p app-core --test ts_bindings` and \
         commit the result."
    );
}
