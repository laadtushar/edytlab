//! `audit.yml`'s `pnpm audit` job (#1214) runs on the weekly and dispatched
//! runs only. On a pull request it would turn an unrelated PR red the day an
//! npm advisory is published, so its event gate must stay. A text test, as
//! `release_gating.rs` explains: a dropped `if:` is silent on GitHub.

#[path = "support/yaml_text.rs"]
mod yaml_text;

use std::path::PathBuf;
use yaml_text::without_comment;

#[test]
fn the_pnpm_audit_job_never_runs_on_a_pull_request() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/audit.yml");
    let yaml = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("could not read {}: {e}", path.display()))
        .replace("\r\n", "\n");
    let mut lines = yaml.lines().skip_while(|l| *l != "  pnpm-audit:");
    assert!(lines.next().is_some(), "audit.yml has no `pnpm-audit` job");
    let job: Vec<&str> = lines
        .take_while(|l| l.is_empty() || l.starts_with("   ") || l.trim_start().starts_with('#'))
        .map(|l| without_comment(l).trim_end())
        .collect();
    assert!(
        job.contains(&"    if: github.event_name != 'pull_request'"),
        "the pnpm-audit job must keep its job-level event gate: {job:#?}"
    );
}
