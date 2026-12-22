//! `edytlab-server` runs with a umask of 077, so what it creates is its
//! user's alone whatever the container or shell would have set (ADR 0013
//! §7.4). Read from the running process's own status on Linux.

#[cfg(target_os = "linux")]
#[test]
fn the_server_creates_private_files() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    let mut server = Command::new(env!("CARGO_BIN_EXE_edytlab-server"))
        .args(["--dev-user", "dana", "--bind", "127.0.0.1:0"])
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .expect("start the server");
    // It logs once it listens; by then `main` has set its mask.
    let stderr = server.stderr.take().expect("stderr");
    let mut first = String::new();
    BufReader::new(stderr)
        .read_line(&mut first)
        .expect("a log line");
    let status = std::fs::read_to_string(format!("/proc/{}/status", server.id()));
    let _ = server.kill();
    let _ = server.wait();
    let status = status.expect("its status");
    let umask = status
        .lines()
        .find_map(|l| l.strip_prefix("Umask:"))
        .map(str::trim);
    assert_eq!(umask, Some("0077"), "first line: {first}");
}
