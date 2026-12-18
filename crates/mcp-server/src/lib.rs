//! edytlab's agent tools over stdio MCP, for one project (ADR 0010).
//!
//! Three tiers ([`Mode`]): `read` (a store opened read-only for every call),
//! `edit` (the default) and `full` (exports to `exports/` and history
//! rewrites). Paths go through one resolver ([`paths`]); long tools report
//! `notifications/progress` and stop on `notifications/cancelled`
//! ([`progress`]). The project is also served as four resources
//! ([`resources`]) and the user's skills as prompts ([`prompts`]). The binary is `edytlab-mcp` (`src/main.rs`).

/// The path resolver: reads are confined to the project and `--import-dir`
/// roots, writes to `exports/` and `--export-dir` roots.
pub mod paths;
/// Progress notifications and cancellation for long tool calls.
pub mod progress;
/// The skills folder served as prompts.
pub mod prompts;
/// The project's tracks, buses, markers and history, served as resources.
pub mod resources;
/// The MCP handler that serves the registry's tools for one project.
pub mod server;
/// The launch modes and the tool lists each serves.
pub mod tier;

pub use server::EdytlabServer;
pub use tier::Mode;
