//! The bodies of the commands that have moved out of the desktop crate (ADR
//! 0013, §9 row 1), one file per family, named as the desktop's
//! `commands/` files are.
//!
//! Each body is a plain function of the workspace, the host and the
//! command's own arguments, in the order and with the names the desktop's
//! command takes them, and fails with a [`CommandError`], whose
//! kind a server maps to an HTTP status (the desktop answers its text). It is
//! synchronous: whoever calls it puts it where it may block, which for the
//! desktop is its `blocking(..)` helper and for the [`crate::registry`] is
//! Tokio's blocking pool. Keeping the wait outside the body is what lets the
//! desktop's lock scans (`tests/main_thread_commands.rs`) read a shim the same
//! way they read a command whose body never moved.
//!
//! A body moved here is listed in [`crate::registry`] with its arguments, and
//! the desktop's command becomes a shim that calls it.
//!
//! [`CommandError`]: crate::error::CommandError

/// The agent: a chat turn and the plan gate.
pub mod agent;
/// Reading the session graph and moving its head.
pub mod history;
/// Importing several files at once, a track each.
pub mod import;
/// The label lane: markers and regions.
pub mod markers;
/// The MCP servers the user has configured.
pub mod mcp_servers;
/// The user's memory files.
pub mod memory;
/// Provider settings, API keys, and the provider and model the agent runs on.
pub mod settings;
/// The Skills editor and the capabilities menu.
pub mod skill_library;
/// The mixer and the timeline: tracks, clips and their automation.
pub mod tracks;
/// The transcript pane: its words and cutting by them.
pub mod transcript;
