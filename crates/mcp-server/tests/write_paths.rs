//! The write resolver (ADR 0010, section 3): `<project>/exports` and
//! `--export-dir`, never the store's own folders, judged by where a path
//! lands and not by how it is spelled.

use mcp_server::paths::Roots;

fn roots(project: &std::path::Path, export: &[std::path::PathBuf]) -> Roots {
    Roots::new(project, &[], export).expect("roots")
}

#[test]
fn a_write_in_exports_is_allowed_even_when_the_folder_is_not_there_yet() {
    let dir = tempfile::tempdir().unwrap();
    let r = roots(dir.path(), &[]);
    let got = r.resolve_write("exports/mix.wav").unwrap();
    assert!(got.starts_with(r.project().join("exports")));
    assert!(got.ends_with("mix.wav"));
    let nested = r.resolve_write("exports/a/b/mix.wav").unwrap();
    assert!(nested.ends_with("mix.wav"));
}

#[test]
fn a_write_outside_exports_or_in_the_stores_folders_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let r = roots(dir.path(), &[]);
    for bad in [
        "mix.wav",
        ".audiograph/head",
        "derived/x.wav",
        "generated/x.wav",
        "exports/../mix.wav",
        "exports/../.audiograph/head",
        "../mix.wav",
        "/etc/passwd-not-ours",
    ] {
        assert!(r.resolve_write(bad).is_err(), "{bad} must be refused");
    }
}

#[cfg(unix)]
#[test]
fn a_symlink_out_of_exports_is_refused_after_canonicalising() {
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("exports")).unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), dir.path().join("exports/out")).unwrap();
    let r = roots(dir.path(), &[]);
    assert!(r.resolve_write("exports/out/mix.wav").is_err());
}

#[test]
fn an_export_dir_is_a_write_root_and_its_store_folders_are_not() {
    let dir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let r = roots(dir.path(), &[out.path().to_path_buf()]);
    let ok = r
        .resolve_write(&out.path().join("take.wav").to_string_lossy())
        .unwrap();
    assert!(ok.ends_with("take.wav"));
    assert!(r
        .resolve_write(&out.path().join("..").join("x.wav").to_string_lossy())
        .is_err());
}
