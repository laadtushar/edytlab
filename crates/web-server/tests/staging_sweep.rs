//! Uploads a stopped server left half-sent (#1353). Each upload stages in
//! `<data root>/staging/<user>/<id>/` and removes its folder when it ends,
//! but a server that is killed mid-upload (a crash, an out-of-memory kill)
//! never gets to: the partial file stayed for good and counted against the
//! host disk. The server clears staging when it starts, before it listens,
//! so no upload of its own can be running yet. A second server on the same
//! data root is refused before it touches anything, so the clear can never
//! take an upload that a running server is still receiving.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};

fn server(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_edytlab-server"));
    // A budget given, because where the machine's memory cannot be read
    // (macOS, Windows) the server refuses to start without one.
    cmd.args(["--dev-user", "dana", "--bind", "127.0.0.1:0"])
        .args(["--audio-memory-mib", "1024", "--data-root"])
        .arg(root)
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    cmd
}

/// Starts a server on `root` and waits until it listens; answers it and the
/// lines it logged first.
fn listening(root: &Path) -> (Child, Vec<String>) {
    let mut child = server(root).spawn().expect("start the server");
    let stderr = child.stderr.take().expect("stderr");
    let mut lines = Vec::new();
    for line in BufReader::new(stderr).lines() {
        let line = line.expect("a log line");
        let done = line.contains("listening on");
        lines.push(line);
        if done {
            return (child, lines);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    panic!("the server stopped before it listened: {lines:?}");
}

fn stop(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// A half-sent upload as a killed server leaves it.
fn leftover(root: &Path, user: &str) -> std::path::PathBuf {
    let dir = root
        .join("staging")
        .join(user)
        .join("0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f");
    std::fs::create_dir_all(&dir).expect("mkdir");
    let file = dir.join("long-take.wav");
    std::fs::write(&file, vec![0u8; 4096]).expect("write");
    file
}

#[test]
fn starting_clears_uploads_a_stopped_server_left() {
    let root = tempfile::tempdir().expect("tempdir");
    let first = leftover(root.path(), "ann");
    let second = leftover(root.path(), "ben");
    let (child, lines) = listening(root.path());
    let staging = root.path().join("staging");
    let left: Vec<_> = std::fs::read_dir(&staging)
        .expect("staging is still there")
        .map(|e| e.expect("entry").file_name())
        .collect();
    stop(child);
    assert!(
        !first.exists() && !second.exists(),
        "leftovers survived start-up: {lines:?}"
    );
    assert!(left.is_empty(), "staging still holds {left:?}");
}

#[test]
fn a_second_server_on_the_same_data_root_is_refused_and_clears_nothing() {
    let root = tempfile::tempdir().expect("tempdir");
    let (running, _) = listening(root.path());
    // An upload the running server is receiving right now.
    let receiving = leftover(root.path(), "ann");
    let mut second = server(root.path()).spawn().expect("run a second server");
    // Refused at once; one that listens instead is stopped, so a regression
    // fails here rather than hanging.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let status = loop {
        if let Some(status) = second.try_wait().expect("wait") {
            break Some(status);
        }
        if std::time::Instant::now() > deadline {
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    if status.is_none() {
        let _ = second.kill();
    }
    let second = second.wait_with_output().expect("its output");
    let still_there = receiving.exists();
    stop(running);
    let said = String::from_utf8_lossy(&second.stderr);
    assert!(
        status.is_some_and(|s| !s.success()),
        "a second server started: {said}"
    );
    assert!(said.contains("another edytlab-server"), "it said: {said}");
    assert!(still_there, "the second server removed a running upload");
}

#[test]
fn a_server_stopped_by_a_kill_does_not_hold_the_data_root() {
    let root = tempfile::tempdir().expect("tempdir");
    let (first, _) = listening(root.path());
    // A kill, as an out-of-memory kill or a crash ends it: no clean-up runs.
    stop(first);
    let (again, _) = listening(root.path());
    stop(again);
}
