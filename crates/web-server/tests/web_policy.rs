//! The web serves a command only once it is cleared (ADR 0013 §8): every
//! moved command is classified, and everything not served answers 501 with
//! its reason before it runs.

mod support;

use app_core::registry::{self, Body};
use axum::http::StatusCode;
use serde_json::json;
use web_server::policy::{
    policy, served, Disk, Load, Paths, Policy, COMMANDS, NOT_CLEARED, OFF, SERVED,
};
use web_server::routes::router;

/// A command whose body has moved into the registry, whatever kind of body
/// it has (an async one such as a chat turn included), must be on one of
/// the lists, so a family that moves cannot reach the web unclassified.
/// Widened from blocking bodies only with the owner's approval.
#[test]
fn every_moved_command_is_classified() {
    let unclassified: Vec<&str> = registry::commands()
        .iter()
        .filter(|c| !matches!(c.body, Body::NotMoved))
        .map(|c| c.name)
        .filter(|n| !SERVED.contains(n) && !OFF.iter().any(|(o, _)| o == n))
        .collect();
    assert!(
        unclassified.is_empty(),
        "moved commands on neither list in web_server::policy: {unclassified:?}"
    );
}

/// The commands that take a raw server path are refused whatever moves: the
/// web opens and saves by project id (#1187), never by a path the page
/// names. Moving one of these into SERVED fails here. (`batch_load` and
/// `render_range` take paths too, but only through `Served::check_args`:
/// uploaded files, and `exports/<file name>`, with the traversal corpus run
/// against both in `path_args.rs`.)
#[test]
fn the_raw_path_commands_are_never_served() {
    for name in [
        "open_project",
        "save_project_as",
        "forget_recent_project",
        "list_recent_projects",
    ] {
        assert!(
            matches!(policy(name), Policy::Off(r) if r != NOT_CLEARED),
            "{name} must stay on OFF with its reason"
        );
    }
}

/// Adding or restarting an MCP server starts a program on the server, so
/// both stay refused with their own reason; listing, reading and removing
/// an entry start nothing and are served.
#[test]
fn starting_an_mcp_server_is_never_served() {
    for name in ["upsert_mcp_server", "restart_mcp_server"] {
        assert!(
            matches!(policy(name), Policy::Off(r) if r != NOT_CLEARED),
            "{name} must stay on OFF with its reason"
        );
    }
}

/// Both lists name real commands, and no command is on both.
#[test]
fn the_lists_name_registry_commands_once() {
    for name in SERVED.iter().chain(OFF.iter().map(|(n, _)| n)) {
        assert!(registry::find(name).is_some(), "{name} is not a command");
    }
    for name in SERVED {
        assert!(
            !OFF.iter().any(|(o, _)| o == name),
            "{name} is on both lists"
        );
        assert_eq!(
            SERVED.iter().filter(|s| *s == name).count(),
            1,
            "{name} is on SERVED twice"
        );
    }
    for (name, _) in OFF {
        assert_eq!(
            OFF.iter().filter(|(o, _)| o == name).count(),
            1,
            "{name} is on OFF twice"
        );
    }
}

/// Every §8 command answers 501 with its reason, whether or not its body has
/// moved, and a command nobody cleared answers 501 too.
#[tokio::test]
async fn what_the_web_does_not_serve_is_refused_with_a_reason() {
    let dir = support::project();
    let app = router(support::state_with(dir.path()));
    let cookie = support::sign_in(&app).await;

    for (name, reason) in OFF {
        let (status, body) = support::invoke(&app, &cookie, name, json!({})).await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{name}");
        assert_eq!(body, json!({ "error": reason }), "{name}");
    }

    let uncleared = registry::commands()
        .iter()
        .map(|c| c.name)
        .find(|n| policy(n) == Policy::Off(NOT_CLEARED))
        .expect("some command is not cleared yet");
    let (status, body) = support::invoke(&app, &cookie, uncleared, json!({})).await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{uncleared}");
    assert_eq!(body, json!({ "error": NOT_CLEARED }));
}

/// The served commands with each load, written out so any change shows in
/// the diff: a turn and a render hold the user's one place, a render spends
/// the render budget, and a key test counts against the day's tests.
#[test]
fn the_heavy_and_metered_commands_are_pinned() {
    let with = |load: Load| -> Vec<&str> {
        let mut names: Vec<&str> = COMMANDS
            .iter()
            .filter(|(n, _)| served(n).is_some_and(|s| s.load() == load))
            .map(|(n, _)| *n)
            .collect();
        names.sort_unstable();
        names
    };
    assert_eq!(
        with(Load::Render),
        ["prepare_compare", "render_preview", "render_range"]
    );
    assert_eq!(with(Load::Turn), ["send_message"]);
    assert_eq!(with(Load::KeyTest), ["test_api_key", "test_api_key_for"]);
}

/// The served commands that take a path, and how each is narrowed; the
/// traversal corpus in `path_args.rs` runs against both.
#[test]
fn the_commands_that_take_a_path_are_pinned() {
    let taking: Vec<(&str, Paths)> = COMMANDS
        .iter()
        .filter_map(|(n, _)| served(n).map(|s| (*n, s.paths())))
        .filter(|(_, p)| *p != Paths::NoPath)
        .collect();
    assert_eq!(
        taking,
        [
            ("batch_load", Paths::UploadedOnly),
            ("render_range", Paths::ExportOnly)
        ]
    );
}

/// A command named as a write may not be marked as running over quota: the
/// name says it writes, so `Reads` or `Frees` on it is a mistake. And the
/// read-named command that writes a flattened copy stays `Grows` (#1245).
#[test]
fn a_write_by_name_is_never_let_over_quota() {
    const WRITE_NAMES: &[&str] = &[
        "set_", "save_", "upsert_", "write_", "add_", "move_", "rename_", "accept_",
    ];
    for (name, _) in COMMANDS {
        let Some(line) = served(name) else { continue };
        if line.runs_over_quota() {
            assert!(
                !WRITE_NAMES.iter().any(|p| name.starts_with(p)),
                "{name} is named as a write but runs over quota"
            );
        }
    }
    assert_eq!(
        served("get_lane_peaks").map(|s| s.disk()),
        Some(Disk::Grows)
    );
}

/// A project command the server answers itself is not also served from
/// the registry: without a data root it reaches the registry, which must
/// refuse it with a reason.
#[test]
fn the_servers_own_project_commands_are_not_served_from_the_registry() {
    for name in web_server::projects::SERVER_COMMANDS {
        if registry::find(name).is_some() {
            assert!(
                matches!(policy(name), Policy::Off(r) if r != NOT_CLEARED),
                "{name} reaches the registry without a data root"
            );
        }
    }
}
