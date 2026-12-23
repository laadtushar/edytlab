//! The launch flags for the operator's models and ONNX Runtime (#1188): a
//! wrong one stops the server at launch, with the flag named, rather than
//! every model call failing later.

use std::process::Command;

fn launch(extra: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_edytlab-server"))
        .args(["--dev-user", "dev", "--bind", "127.0.0.1:0"])
        .args(extra)
        .output()
        .expect("the server binary runs");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_models_dir_that_is_not_a_folder_stops_the_launch() {
    let (code, stderr) = launch(&["--models-dir", "/definitely/not/a/folder"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("--models-dir"), "{stderr}");
}

#[test]
fn an_onnxruntime_that_does_not_load_stops_the_launch() {
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("libonnxruntime.so");
    std::fs::write(&fake, b"not a library").unwrap();
    let (code, stderr) = launch(&["--onnxruntime", fake.to_str().unwrap()]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("--onnxruntime"), "{stderr}");
}

#[test]
fn a_track_ceiling_out_of_range_stops_the_launch() {
    for minutes in ["0", "1441"] {
        let (code, stderr) = launch(&["--max-track-minutes", minutes]);
        assert_eq!(code, Some(2), "{minutes}: {stderr}");
        assert!(
            stderr.contains("--max-track-minutes"),
            "{minutes}: {stderr}"
        );
    }
}
