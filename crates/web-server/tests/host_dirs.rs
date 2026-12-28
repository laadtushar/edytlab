//! Every user's host reports the operator's folders (`--resources-dir`,
//! `--models-dir`), and only the first launch-time setting counts.

use std::path::PathBuf;

use app_core::host::{Host, HostDirs};
use web_server::host::set_dirs;
use web_server::ServerHost;

#[test]
fn every_host_reports_the_folders_set_at_launch() {
    assert_eq!(ServerHost::default().dirs(), HostDirs::default());

    let dirs = HostDirs {
        resources: Some(PathBuf::from("/srv/edytlab/resources")),
        models: Some(PathBuf::from("/srv/edytlab/models")),
    };
    assert!(set_dirs(dirs.clone()));
    assert_eq!(ServerHost::default().dirs(), dirs);
    assert_eq!(ServerHost::default().dirs(), dirs, "a second user's host");

    assert!(!set_dirs(HostDirs::default()), "a later call is ignored");
    assert_eq!(ServerHost::default().dirs(), dirs);
}
