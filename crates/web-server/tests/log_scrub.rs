//! No user id reaches the server's log (#1361): a real line that names a
//! user, through the same writer `edytlab-server` logs with.

mod support;

use std::time::Duration;

use web_server::log_scrub::{global, BufferSink, ScrubbingWriter};

const USER: &str = "3f2b1c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d";

#[tokio::test(flavor = "current_thread")]
async fn an_evicted_workspace_is_logged_with_a_tag_not_the_user_id() {
    let sink = BufferSink::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(ScrubbingWriter::to(sink.clone()))
        .with_max_level(tracing::Level::INFO)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let dir = support::project();
    let state = support::state(web_server::registry::Limits {
        idle_ttl: Duration::ZERO,
        ..Default::default()
    });
    support::open(&state, USER, dir.path());
    let _sweeper = state.registry.spawn_sweeper(Duration::from_millis(5));
    // An error that carries the user's folder, as an io error would.
    tracing::warn!(error = %format!("/data/u/{USER}/cfg/usage.json: denied"), "could not save");
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(10)).await;
        if String::from_utf8_lossy(&sink.0.lock().unwrap()).contains("evicted an idle workspace") {
            break;
        }
    }

    let log = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("evicted an idle workspace"), "{log}");
    assert!(!log.contains(USER), "{log}");
    let tag = global().tag(USER);
    assert!(log.contains(&format!("user=\"{tag}\"")), "{log}");
    assert!(
        log.contains(&format!("/data/u/{tag}/cfg/usage.json")),
        "{log}"
    );
}
