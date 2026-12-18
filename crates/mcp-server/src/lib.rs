//! edytlab's agent tools over stdio MCP, for one project (ADR 0010).
//!
//! Stage 1 is the read-only server: [`Mode::Read`], a store opened read-only
//! for every call, and the path resolver for reads. The binary is
//! `edytlab-mcp` (`src/main.rs`).

/// The path resolver: reads are confined to the project and `--import-dir` roots.
pub mod paths;
/// The MCP handler that serves the registry's tools for one project.
pub mod server;
/// The launch modes and the tool lists each serves.
pub mod tier;

pub use server::EdytlabServer;
pub use tier::Mode;
