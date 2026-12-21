//! The user's memory files: the global one and the open project's.
//!
//! Both are plain text the agent reads at the start of a turn. `scope` is
//! `"global"` or `"project"`; any other value is refused before a path is
//! built, so no name reaches the file system.

use crate::error::CommandError;
use crate::host::Host;
use crate::state::Workspace;

/// The memory file for `scope`, or an empty string when it does not exist
/// yet.
pub fn read_memory(
    ws: &Workspace,
    _host: &dyn Host,
    scope: String,
) -> Result<String, CommandError> {
    let store = ws.memory_handle().ok_or(CommandError::NoMemory)?;
    let scope = memory::Scope::parse(&scope).ok_or(CommandError::InvalidMemoryScope(scope))?;
    Ok(store.read(scope)?)
}

/// Replace the memory file for `scope` with `contents`.
pub fn write_memory(
    ws: &Workspace,
    _host: &dyn Host,
    scope: String,
    contents: String,
) -> Result<(), CommandError> {
    let store = ws.memory_handle().ok_or(CommandError::NoMemory)?;
    let scope = memory::Scope::parse(&scope).ok_or(CommandError::InvalidMemoryScope(scope))?;
    store.write(scope, &contents)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::{json, Value};

    use super::*;
    use crate::host::test_support::CollectingHost;
    use crate::registry::call;

    #[test]
    fn no_store_and_an_unknown_scope_are_their_own_errors() {
        let host = CollectingHost::default();
        let err = read_memory(&Workspace::new(), &host, "global".into()).expect_err("no store");
        assert!(matches!(err, CommandError::NoMemory), "{err}");

        let dir = tempfile::tempdir().expect("tempdir");
        let ws = Workspace::new();
        ws.install_memory_store(dir.path().join("memory.md"));
        let err = write_memory(&ws, &host, "../etc".into(), "x".into()).expect_err("scope");
        assert!(matches!(err, CommandError::InvalidMemoryScope(_)), "{err}");
        assert_eq!(std::fs::read_dir(dir.path()).expect("dir").count(), 0);
    }

    /// The registry reads `scope` and `contents` as Tauri does, and a unit
    /// result is `null`.
    #[tokio::test]
    async fn the_global_memory_round_trips_through_the_registry() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ws = Workspace::new();
        ws.install_memory_store(dir.path().join("memory.md"));
        let host: Arc<dyn Host> = Arc::new(CollectingHost::default());

        let wrote = call(
            "write_memory",
            ws.clone(),
            Arc::clone(&host),
            json!({"scope": "global", "contents": "likes warm mixes"}),
        )
        .await
        .expect("write");
        assert_eq!(wrote, Value::Null);

        let read = call("read_memory", ws, host, json!({"scope": "global"}))
            .await
            .expect("read");
        assert_eq!(read, json!("likes warm mixes"));
    }
}
