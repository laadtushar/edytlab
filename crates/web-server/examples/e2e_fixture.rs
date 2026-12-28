//! Writes the e2e suite's fixture project (ADR 0013 §9 row 7): a project
//! whose head is one empty ten-second node labelled "start", the same
//! history `tests/support::project` builds. `open_project` and the load
//! commands are not served yet, so the browser suite cannot make one itself.
//!
//! `cargo run -p web-server --example e2e_fixture -- <dir>`

fn main() {
    let dir = std::env::args_os()
        .nth(1)
        .expect("usage: e2e_fixture <dir>");
    let mut store = session::Store::open(std::path::Path::new(&dir)).expect("store");
    let state = session::SessionState {
        tracks: Vec::new(),
        bus_routing: session::BusGraph::default(),
        master_chain: Vec::new(),
        tempo_map: session::TempoMap::default(),
        key_map: None,
        transcript: None,
        sample_rate: 48_000,
        length_samples: 480_000,
        annotations: Vec::new(),
        sync_lock: false,
    };
    let node = store
        .append(session::SessionNode {
            id: session::NodeId([0u8; 32]),
            parent: None,
            created_at: chrono::Utc::now(),
            label: Some("start".into()),
            reasoning: None,
            state,
            op: None,
        })
        .expect("append");
    println!("{}", node.to_hex());
}
