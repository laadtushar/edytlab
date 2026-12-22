//! Opt-in probe for ADR 0013 §1 and §9 row 0: the resident memory an idle
//! [`Workspace`] costs a server process, which `max_workspaces_per_process`
//! is set from.
//!
//! An idle workspace here is what a signed-in user holds between turns:
//! `Workspace::new()` (its dispatcher with every built-in tool), a new
//! project opened in a temporary folder, and an agent built for the active
//! provider with a placeholder key (nothing is sent). The probe opens one,
//! reads resident memory, then opens `IDLE_PROBE_WORKSPACES` more (default
//! 20) and reports the average cost of each further one. It asserts no
//! threshold: the number depends on the machine and the allocator.
//!
//! Run in a fresh process, since resident memory is the process's:
//! `cargo test -p app-core --release --test idle_workspace_probe -- --ignored --nocapture`

#[path = "../../tools/tests/support/memory.rs"]
mod memory;

use app_core::open_project::open_project_with;
use app_core::state::Workspace;
use memory::memory_mib;

/// One idle workspace, and the folder its project lives in (kept alive with it).
fn idle_workspace() -> (Workspace, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let workspace = Workspace::new();
    open_project_with(&workspace, dir.path().join("project"), |_, _| {})
        .expect("a new project opens");
    workspace
        .agent_settings
        .set_api_key_cache(Some("probe-placeholder-not-a-key".to_string()));
    {
        let mut slot = workspace.agent.blocking_lock();
        app_core::agent_settings::rebuild_agent_from(
            &workspace,
            &mut slot,
            |_| None,
            |_| None,
            |_| None,
        );
        assert!(slot.is_some(), "an agent was built");
    }
    (workspace, dir)
}

#[test]
#[ignore = "measures real RSS; run alone in its own process with --ignored"]
fn idle_workspace_resident_memory() {
    let more: usize = std::env::var("IDLE_PROBE_WORKSPACES")
        .unwrap_or_else(|_| "20".to_string())
        .parse()
        .expect("IDLE_PROBE_WORKSPACES must be a positive integer");
    assert!(more > 0, "IDLE_PROBE_WORKSPACES must be positive");

    let before = memory_mib();
    let first = idle_workspace();
    let after_first = memory_mib();
    let rest: Vec<_> = (0..more).map(|_| idle_workspace()).collect();
    let after_all = memory_mib();
    eprintln!(
        "idle workspace RSS MiB ({os}): before={b:.1}, after_first={f:.1} (first={d1:.2}), \
         after_{n}_more={a:.1} (each_more={each:.2}), peak={p:.1}",
        os = std::env::consts::OS,
        b = before.0,
        f = after_first.0,
        d1 = after_first.0 - before.0,
        n = more,
        a = after_all.0,
        each = (after_all.0 - after_first.0) / more as f64,
        p = after_all.1,
    );
    drop((first, rest));
}
