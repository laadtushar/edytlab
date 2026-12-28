//! `Store::list_node_headers`: what the History graph reads (#1206).
//!
//! The read skips each node's state and keeps what it read per file, so
//! these tests pin that it still lists what `list_nodes` lists, that a
//! state which no longer parses does not hide its node, and that a change
//! to the files (through this store or another) shows on the next read.

use std::collections::BTreeMap;
use std::fs;

use session::{NodeHeader, NodeId, Store};
use tempfile::TempDir;

mod support;
use support::{node, node_file};

fn by_id(headers: Vec<NodeHeader>) -> BTreeMap<String, NodeHeader> {
    headers.into_iter().map(|h| (h.id.to_hex(), h)).collect()
}

fn append_labelled(store: &mut Store, length: u64, label: &str) -> NodeId {
    let mut n = node(length);
    n.label = Some(label.into());
    store.append(n).unwrap()
}

#[test]
fn headers_match_the_full_nodes() {
    let dir = TempDir::new().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    for i in 1..=5 {
        append_labelled(&mut store, i, &format!("edit {i}"));
    }

    let headers = by_id(store.list_node_headers().unwrap());
    let nodes = store.list_nodes().unwrap();
    assert_eq!(headers.len(), nodes.len());
    for n in &nodes {
        assert_eq!(headers[&n.id.to_hex()], NodeHeader::from(n));
    }
}

#[test]
fn headers_come_in_the_same_order_on_every_read() {
    let dir = TempDir::new().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    for i in 1..=20 {
        append_labelled(&mut store, i, &format!("edit {i}"));
    }
    let ids = |s: &Store| -> Vec<NodeId> {
        s.list_node_headers()
            .unwrap()
            .iter()
            .map(|h| h.id)
            .collect()
    };
    let first = ids(&store);
    // The second read comes from the cache, the first from the files.
    assert_eq!(ids(&store), first);
    let full: Vec<NodeId> = store.list_nodes().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(first, full, "headers list in the order list_nodes does");
}

#[test]
fn a_node_whose_state_does_not_parse_still_lists() {
    let dir = TempDir::new().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let root = append_labelled(&mut store, 1, "root");
    let broken = append_labelled(&mut store, 2, "broken");

    let path = node_file(dir.path(), broken);
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    json["state"] = serde_json::json!({ "tracks": "not a list" });
    fs::write(&path, serde_json::to_vec_pretty(&json).unwrap()).unwrap();

    assert!(
        store.list_nodes().is_err(),
        "the full read should refuse it"
    );
    let headers = by_id(
        Store::open(dir.path())
            .unwrap()
            .list_node_headers()
            .unwrap(),
    );
    let header = &headers[&broken.to_hex()];
    assert_eq!(header.label.as_deref(), Some("broken"));
    assert_eq!(header.parent, Some(root));
}

#[test]
fn a_rename_through_this_store_shows_on_the_next_read() {
    let dir = TempDir::new().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let id = append_labelled(&mut store, 1, "aaaa");
    assert_eq!(
        by_id(store.list_node_headers().unwrap())[&id.to_hex()]
            .label
            .as_deref(),
        Some("aaaa")
    );

    // Same length, so only the store's own invalidation can tell.
    store.set_label(id, Some("bbbb".into())).unwrap();
    assert_eq!(
        by_id(store.list_node_headers().unwrap())[&id.to_hex()]
            .label
            .as_deref(),
        Some("bbbb")
    );

    store.detach_parent(id).unwrap();
    store.set_label(id, None).unwrap();
    assert_eq!(
        by_id(store.list_node_headers().unwrap())[&id.to_hex()].label,
        None
    );
}

#[test]
fn a_rename_through_another_store_shows_on_the_next_read() {
    let dir = TempDir::new().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let id = append_labelled(&mut store, 1, "first label");
    assert_eq!(
        by_id(store.list_node_headers().unwrap())[&id.to_hex()]
            .label
            .as_deref(),
        Some("first label")
    );

    let mut other = Store::open(dir.path()).unwrap();
    other.set_label(id, Some("second label".into())).unwrap();
    assert_eq!(
        by_id(store.list_node_headers().unwrap())[&id.to_hex()]
            .label
            .as_deref(),
        Some("second label")
    );
}

#[test]
fn appended_and_removed_nodes_show_on_the_next_read() {
    let dir = TempDir::new().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let a = append_labelled(&mut store, 1, "a");
    let b = append_labelled(&mut store, 2, "b");
    assert_eq!(store.list_node_headers().unwrap().len(), 2);

    let c = append_labelled(&mut store, 3, "c");
    assert!(store.remove_node(a).unwrap());
    let headers = by_id(store.list_node_headers().unwrap());
    let ids: Vec<String> = headers.into_keys().collect();
    let mut want = [b.to_hex(), c.to_hex()];
    want.sort();
    assert_eq!(ids, want);
}

#[test]
fn a_staged_handle_lists_what_it_appended() {
    let dir = TempDir::new().unwrap();
    let mut shared = Store::open(dir.path()).unwrap();
    let base = append_labelled(&mut shared, 1, "base");

    let mut staged = shared.stage().unwrap();
    let mut n = node(2);
    n.label = Some("staged".into());
    let new = staged.append(n).unwrap();

    let headers = by_id(staged.list_node_headers().unwrap());
    assert_eq!(headers.len(), 2);
    assert_eq!(headers[&new.to_hex()].parent, Some(base));
    assert_eq!(headers[&new.to_hex()].label.as_deref(), Some("staged"));
    assert_eq!(shared.list_node_headers().unwrap().len(), 1);
}
