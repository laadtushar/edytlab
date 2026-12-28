//! The handler tests again, with reads confined to each project's store as
//! the real server runs them (`session::relocate::confine_reads`, #1367).
//!
//! The server turns confinement on at start, with its limits; the other test
//! binaries leave it off. This binary includes their files, and the shared
//! helpers (`support::confine_reads_if_asked`) turn it on here, by this
//! binary's name, before the first project is made. Files whose tests set
//! other process-wide state (the track and upload ceilings, the audio
//! budget, ML flags, edit slots) or only scan the source stay out: in one
//! process they would change each other's limits.

// Each included file declares its own `mod support;` (and some the shared
// OAuth helpers), as it must to build on its own; here those load once per
// file, which is what running them again means.
#![allow(clippy::duplicate_mod)]

mod support;

#[path = "accounts.rs"]
mod accounts;
#[path = "commands.rs"]
mod commands;
#[path = "confined_agent.rs"]
mod confined_agent;
#[path = "events.rs"]
mod events;
#[path = "export.rs"]
mod export;
#[path = "files.rs"]
mod files;
#[path = "load_uploads.rs"]
mod load_uploads;
#[path = "projects.rs"]
mod projects;
#[path = "provider_keys.rs"]
mod provider_keys;
#[path = "routes_need_sign_in.rs"]
mod routes_need_sign_in;
#[path = "security_headers.rs"]
mod security_headers;
#[path = "status.rs"]
mod status;
#[path = "supabase_sign_in.rs"]
mod supabase_sign_in;
#[path = "user_folders.rs"]
mod user_folders;
#[path = "web_app.rs"]
mod web_app;

#[test]
fn reads_are_confined_in_this_binary() {
    drop(support::project());
    assert!(session::relocate::reads_confined());
}
