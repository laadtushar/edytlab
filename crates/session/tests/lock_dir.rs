//! A process can keep its cross-process locks in a folder of its own
//! (#1409): the hosted server's per-user data folder is read-only in its
//! container, so every project open there warned that it could not lock.
//! Its own test binary, because the choice is once per process.

use session::Store;

#[test]
fn locks_go_in_the_folder_the_process_chose() {
    let tmp = tempfile::tempdir().unwrap();
    let locks = tmp.path().join("locks");
    let project = tmp.path().join("project");
    std::fs::create_dir(&project).unwrap();

    assert!(session::live::set_lock_dir(locks.clone()));
    // Once per process: a second choice changes nothing.
    assert!(!session::live::set_lock_dir(tmp.path().join("other")));

    // Strict refuses a folder it cannot lock, so opening proves the lock was
    // taken, and taken here.
    let store = Store::open_shared_strict(&project).unwrap();
    let names: Vec<String> = std::fs::read_dir(&locks)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.iter().any(|n| n.ends_with(".lock")), "{names:?}");
    assert!(!tmp.path().join("other").exists());
    drop(store);
}
