//! edytlab's application core: the state and the logic behind the commands,
//! with no Tauri in it (ADR 0012, #389).
//!
//! The desktop crate (`apps/desktop`'s Rust crate) re-exports every module here
//! under its old path (`crate::state`, `crate::agent_settings`, ...), so the
//! commands and the integration tests did not change when these moved. A later
//! hosted server calls the same code.
//!
//! Nothing in this crate may depend on Tauri, and no command attribute may
//! live here: `cargo tree -p app-core` must not name it.

/// What the agent is built from: the provider settings, their one save and
/// the one producer of the agent (ADR 0005).
pub mod agent_settings;
pub mod archive;
pub mod bundled_skills;
pub mod chatgpt;
/// The bodies of the commands that have moved out of the desktop crate
/// (ADR 0013, §9 row 1).
pub mod commands;
pub mod compare;
pub mod crash_reports;
pub mod error;
pub mod events;
/// What the core needs from the program it runs in (ADR 0013, §3).
pub mod host;
pub mod lane_peaks;
pub mod mcp_tool;
pub mod open_project;
pub mod project;
pub mod punch;
pub mod reclaimer;
/// Every command by name, for a host with no `generate_handler!` (ADR 0013, §2).
pub mod registry;
pub mod runtime;
/// Where the core keeps secrets: the `SecretStore` seam and its own error
/// (ADR 0013, §3).
pub mod secrets;
pub mod settings;
pub mod state;
pub mod support;
pub mod window_mix;
