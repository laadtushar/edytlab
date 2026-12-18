//! edytlab's agent tools over stdio MCP, for one project (ADR 0010).
//!
//! Stage 1 is the read-only server: [`Mode::Read`], a store opened read-only
//! for every call, and the path resolver for reads. The binary is
//! `edytlab-mcp` (`src/main.rs`).

pub mod paths;
pub mod server;
pub mod tier;

pub use server::EdytlabServer;
pub use tier::Mode;
