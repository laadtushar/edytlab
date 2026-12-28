//! The one call that puts a process in server mode (#1367): the shared-server
//! limits and confined reads come on together. In its own test binary, as
//! both are for the whole process and cannot be undone.

#[test]
fn server_mode_turns_on_the_limits_and_confined_reads_together() {
    assert!(!tools::output_size::on_server());
    assert!(!session::relocate::reads_confined());
    // A value the ceiling ignores puts nothing in server mode.
    tools::output_size::configure(f64::NAN);
    assert!(!tools::output_size::on_server());
    assert!(!session::relocate::reads_confined());
    tools::output_size::configure(600.0);
    assert!(tools::output_size::on_server());
    assert!(session::relocate::reads_confined());
}
