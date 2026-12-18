//! Fixtures shared by the unit tests of more than one command file.

use session::SessionState;

pub(super) fn empty_session_state() -> SessionState {
    SessionState {
        tracks: Vec::new(),
        bus_routing: session::BusGraph::default(),
        master_chain: Vec::new(),
        tempo_map: session::TempoMap::default(),
        key_map: None,
        transcript: None,
        sample_rate: 48_000,
        length_samples: 0,
        annotations: Vec::new(),
        sync_lock: false,
    }
}
