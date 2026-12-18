//! edytlab's agent tools over stdio MCP, for one project (ADR 0010).
//!
//! Three tiers ([`Mode`]): `read` (a store opened read-only for every call),
//! `edit` (the default) and `full` (exports to `exports/` and history
//! rewrites). Paths go through one resolver ([`paths`]); long tools report
//! `notifications/progress` and stop on `notifications/cancelled`
//! ([`progress`]). The binary is `edytlab-mcp` (`src/main.rs`).

pub mod paths;
pub mod progress;
pub mod server;
pub mod tier;

pub use server::EdytlabServer;
pub use tier::Mode;
