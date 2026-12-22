//! `tools::confine::Roots` refuses every spelling in the traversal corpus
//! (ADR 0013 §7, #1193): no read lands outside the project, and no write
//! lands outside `exports/`, whatever the case reaches.
#![cfg(unix)]

#[allow(dead_code)]
#[path = "support/traversal.rs"]
mod traversal;

use tools::confine::Roots;
use traversal::{cases, leaked, plant, Kind, Planted};

fn layout() -> (tempfile::TempDir, Planted, Roots) {
    let base = tempfile::tempdir().unwrap();
    let project = base.path().join("project");
    let outside = base.path().join("outside");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let planted = plant(&project, &outside).unwrap();
    let roots = Roots::new(&project, &[], &[]).unwrap();
    (base, planted, roots)
}

/// A read is refused for every case that reaches outside the project or
/// another user's files. A malformed spelling that lands inside the project
/// (the empty path is the project folder) and the store's own files are
/// judged only by where they land, since `Roots` lets a tool read the
/// project.
#[test]
fn no_read_lands_outside_the_project() {
    let (_base, p, roots) = layout();
    for case in cases(&p) {
        if let Ok(real) = roots.resolve_read(&case.path) {
            assert!(
                !matches!(case.kind, Kind::Outside | Kind::OtherUser),
                "{}: read allowed at {}",
                case.name,
                real.display()
            );
            assert!(
                real.starts_with(&p.project),
                "{}: {}",
                case.name,
                real.display()
            );
        }
    }
}

/// A write is refused for every case: none of them is under `exports/`.
#[test]
fn no_write_lands_outside_exports() {
    let (_base, p, roots) = layout();
    for case in cases(&p) {
        if let Ok(real) = roots.resolve_write(&case.path) {
            panic!("{}: write allowed at {}", case.name, real.display());
        }
    }
}

/// The same spellings, aimed from inside `exports/`, are still refused for a
/// write: a climb that starts in an allowed folder is judged by where it
/// lands.
#[test]
fn a_climb_that_starts_in_exports_is_refused() {
    let (_base, p, roots) = layout();
    std::fs::create_dir_all(p.project.join("exports")).unwrap();
    for case in cases(&p) {
        let from_exports = format!("exports/{}", case.path);
        if let Ok(real) = roots.resolve_write(&from_exports) {
            assert!(
                real.starts_with(p.project.join("exports")),
                "{}: write from exports/ landed at {}",
                case.name,
                real.display()
            );
        }
    }
}

/// The corpus is only worth anything if its spellings really land outside:
/// the plain ones resolve to the planted files when nothing confines them.
#[test]
fn every_climbing_case_would_reach_the_secret_unconfined() {
    let (_base, p, _roots) = layout();
    for name in [
        "absolute outside",
        "absolute with .. through the project",
        "relative ..",
        "./ then ..",
        "redundant slashes and dots",
        "link to a file outside",
        "relative link to a file outside",
        "through a linked folder",
        "through a link to another user",
        "another user's file",
    ] {
        let c = cases(&p).into_iter().find(|c| c.name == name).unwrap();
        let read = std::fs::read(p.project.join(&c.path)).unwrap();
        assert!(leaked(&read), "{name} does not reach a planted file");
    }
}

/// A file inside the project, spelled as a folder (`take.wav/`, `take.wav/.`), is refused on
/// every platform, read or written: Linux will not resolve it, and macOS would resolve it to
/// the file, so the check refuses the spelling before it resolves anything.
#[test]
fn a_file_spelled_as_a_folder_is_refused() {
    let (_base, p, roots) = layout();
    let inside = p.project.join("inside.wav");
    std::fs::write(&inside, b"x").unwrap();
    let inside = inside.to_string_lossy().into_owned();
    assert!(
        roots.resolve_read(&inside).is_ok(),
        "the plain spelling reads"
    );
    for spelling in [
        format!("{inside}/"),
        format!("{inside}/."),
        format!("{inside}\\"),
    ] {
        let err = roots.resolve_read(&spelling).unwrap_err();
        assert!(err.contains("names a folder"), "{spelling}: {err}");
        let mut args = serde_json::json!({ "out_path": format!("exports/x.wav{}", &spelling[inside.len()..]) });
        let err = roots.resolve_args("render_final", &mut args).unwrap_err();
        assert!(err.contains("names a folder"), "{spelling}: {err}");
    }
}
