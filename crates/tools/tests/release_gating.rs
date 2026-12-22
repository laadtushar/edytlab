//! The auto-release job must refuse to act on anything but a push to
//! this repository.
//!
//! `auto-release.yml` tags a commit in this repo and then dispatches
//! `release-dev.yml` at that tag, where `workflow_dispatch` executes the
//! workflow file *as it exists at the ref*. So whatever can reach this
//! job can run arbitrary code in a first-party run with a writable
//! `GITHUB_TOKEN` and repository secrets, and publish the result under a
//! genuine `v0.1.0-dev.N` tag.
//!
//! For a while, what could reach it was any fork PR. The only guard was
//! `conclusion == 'success'`, and the `branches: [main]` trigger filter
//! reads like a base-branch restriction but is not one: GitHub matches
//! it against the *triggering run's* `head_branch`, which for a
//! `pull_request`-triggered CI run is the PR's source branch. A fork
//! with a branch named `main` matched it.
//!
//! ## Why a text test
//!
//! There is no way to unit-test a GitHub Actions expression, and no
//! staging repo to fire the real event against — proving the fix by
//! execution would mean actually attempting the attack. What a test can
//! do is hold the boundary in place: these conditions are easy to drop
//! while refactoring a YAML `if:`, and their absence is silent until
//! someone exploits it.
//!
//! Deliberately crude, in the same spirit as `website_tool_docs.rs`:
//! read the workflow as text and insist the conditions appear.

#[path = "support/yaml_text.rs"]
mod yaml_text;

use std::path::PathBuf;
use yaml_text::without_comment;

fn read_workflow(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.github/workflows")
        .join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("could not read {}: {e}", path.display()))
}

/// Collapse whitespace so a condition split across lines by a YAML
/// folded scalar still matches.
fn normalised(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn auto_release_refuses_runs_that_are_not_pushes_to_this_repo() {
    let yaml = normalised(&read_workflow("auto-release.yml"));

    assert!(
        yaml.contains("github.event.workflow_run.conclusion == 'success'"),
        "auto-release.yml no longer requires CI to have passed"
    );

    // The condition that closes the fork-PR vector. `branches: [main]`
    // does not do this: it matches the triggering run's head branch,
    // which a fork controls.
    assert!(
        yaml.contains("github.event.workflow_run.event == 'push'"),
        "auto-release.yml no longer requires the CI run to have come from \
         a push. Without this, a fork PR whose source branch is named \
         `main` reaches the job, and it will tag the fork's commit in \
         this repo and dispatch release-dev.yml from attacker-controlled \
         source. The `branches:` trigger filter is not a substitute — it \
         matches the triggering run's head_branch."
    );

    assert!(
        yaml.contains("github.event.workflow_run.head_repository.full_name == github.repository"),
        "auto-release.yml no longer checks that the CI run belongs to \
         this repository rather than a fork"
    );
}

/// The gap was reachable partly because the header said the opposite of
/// what the workflow did — it claimed to fire "after CI completes on
/// main", so the `branches:` filter read as a boundary it never was.
#[test]
fn auto_release_documents_that_the_branch_filter_is_not_a_boundary() {
    let yaml = read_workflow("auto-release.yml");
    let header: String = yaml.lines().take_while(|l| !l.starts_with("on:")).collect();
    let header = header.to_lowercase();

    assert!(
        header.contains("head_branch"),
        "auto-release.yml's header no longer explains that `branches:` \
         matches the triggering run's head_branch. That misreading is \
         what let the fork-PR escalation sit unnoticed."
    );
}

/// Any other consumer of `workflow_run` inherits the same trust
/// problem: the triggering run may belong to a fork. Today they are
/// `auto-release.yml`, `coverage-report.yml` and `rerun-unacquired.yml`, each
/// with a test that holds its gate, and this fails if another appears without
/// being considered.
#[test]
fn every_workflow_run_consumer_is_known() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows");
    let mut consumers: Vec<String> = Vec::new();

    for entry in std::fs::read_dir(&dir).expect("workflows dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("yml") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("read workflow");
        // A `workflow_run:` trigger key, not a mention in a comment —
        // ci.yml discusses this workflow in prose.
        let triggers = text.lines().any(|l| {
            l.trim_start().starts_with("workflow_run:") && !l.trim_start().starts_with('#')
        });
        if triggers {
            consumers.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }

    consumers.sort();
    assert_eq!(
        consumers,
        vec![
            "auto-release.yml".to_string(),
            "coverage-report.yml".to_string(),
            "rerun-unacquired.yml".to_string(),
        ],
        "a new `workflow_run` consumer appeared. The triggering run can \
         belong to a fork, so it must gate on `workflow_run.event` and \
         `head_repository` exactly as auto-release.yml does — then add it \
         to this list."
    );
}

/// The workflow's lines without its comments, each trimmed: a gate quoted in
/// a comment is not a gate, and a comment naming a field is not a use of it.
fn code_lines(yaml: &str) -> Vec<String> {
    yaml.lines()
        .map(without_comment)
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

#[test]
fn a_gate_in_a_comment_is_not_code() {
    let yaml = "    if: ${{ github.event.workflow_run.event == 'pull_request' }} \
                # && github.event.workflow_run.actor.login == 'dependabot[bot]'\n\
                # permissions: {}\n\
                uses: actions/checkout@abc # v7\n\
                name: 'a # in quotes'";
    assert_eq!(
        code_lines(yaml),
        vec![
            "if: ${{ github.event.workflow_run.event == 'pull_request' }}",
            "uses: actions/checkout@abc",
            "name: 'a # in quotes'",
        ]
    );
}

/// `rerun-unacquired.yml` holds `actions: write` and starts on every CI
/// run's completion, a fork's included. It must take only this repository's
/// runs, start from no permissions, and never check out or run anything: the
/// triggering run reaches it only as an id passed to the API.
#[test]
fn rerun_unacquired_acts_only_on_this_repos_runs() {
    let lines = code_lines(&read_workflow("rerun-unacquired.yml"));
    let code = normalised(&lines.join("\n"));

    for gate in [
        "github.event.workflow_run.head_repository.full_name == github.repository",
        "github.event.workflow_run.run_attempt == 1",
    ] {
        assert!(
            code.contains(gate),
            "rerun-unacquired.yml no longer gates on `{gate}`; without it a \
             fork's run, or a run it already re-ran, reaches a job that can \
             re-run this repository's workflows"
        );
    }
    assert!(
        lines.iter().any(|l| l == "permissions: {}"),
        "rerun-unacquired.yml no longer drops every permission at the top level"
    );
    for forbidden in [
        "actions/checkout",
        "head_branch",
        "head_commit",
        "head_sha }}",
    ] {
        assert!(
            !code.contains(forbidden),
            "rerun-unacquired.yml uses `{forbidden}`: it must not check out or \
             read the triggering run's code or refs"
        );
    }
}

/// `coverage-report.yml` runs with `id-token: write` on the completion of a
/// pull request's Coverage run, so it must take only Dependabot's runs in this
/// repository, never a fork's, and must never check out anything of the
/// triggering run: its artifacts are the only thing it takes, and only as data.
#[test]
fn coverage_report_acts_only_on_this_repos_dependabot_runs() {
    let lines = code_lines(&read_workflow("coverage-report.yml"));
    let code = normalised(&lines.join("\n"));

    for gate in [
        "github.event.workflow_run.event == 'pull_request'",
        "github.event.workflow_run.conclusion != 'cancelled'",
        "github.event.workflow_run.head_repository.full_name == github.repository",
        "github.event.workflow_run.actor.login == 'dependabot[bot]'",
    ] {
        assert!(
            code.contains(gate),
            "coverage-report.yml no longer gates on `{gate}`; without it a \
             fork's run reaches a job that can mint this repository's OIDC tokens"
        );
    }
    assert!(
        lines.iter().any(|l| l == "permissions: {}"),
        "coverage-report.yml no longer drops every permission at the top level"
    );
    assert!(
        lines.iter().any(|l| l == "persist-credentials: false"),
        "coverage-report.yml's checkout keeps its credentials"
    );

    // The only checkout is the default branch: no `ref:` or `repository:`
    // on any step, and the triggering run is named only to the CLI.
    for key in ["ref:", "repository:"] {
        assert!(
            !lines.iter().any(|l| l.starts_with(key)),
            "coverage-report.yml sets `{key}` on a step; it must check out \
             only the default branch"
        );
    }
    for field in ["head_branch", "head_commit", "pull_requests", "refs/pull"] {
        assert!(
            !code.contains(field),
            "coverage-report.yml reads `{field}` of the triggering run"
        );
    }
    let head_sha_uses: Vec<&String> = lines
        .iter()
        .filter(|l| l.contains("workflow_run.head_sha"))
        .collect();
    assert_eq!(
        head_sha_uses,
        vec!["commit: ${{ github.event.workflow_run.head_sha }}"],
        "coverage-report.yml uses the triggering run's head commit somewhere \
         other than the report's `commit:`"
    );

    // The two halves of one rule: coverage.yml skips Dependabot's runs, this
    // workflow takes exactly those, both by the run's original actor.
    let coverage = normalised(&code_lines(&read_workflow("coverage.yml")).join("\n"));
    assert!(
        coverage.contains("github.actor != 'dependabot[bot]'"),
        "coverage.yml's report job no longer skips Dependabot's runs, which \
         coverage-report.yml reports"
    );
}

/// `release-dev.yml` cancels a superseded auto dev build, and only that.
/// The group and `cancel-in-progress` must both require auto-release's own
/// dispatch (github-actions[bot], channel dev, not a dry run): drop one
/// condition and a real release, dispatched by a person at `main`, could
/// share the group and be cancelled halfway, as v0.10.0's was on 20 Dec,
/// leaving a half-built draft. The draft cleanup must be held to the same
/// conditions, or it would delete a real release's draft.
#[test]
fn only_auto_dev_builds_cancel_each_other() {
    let lines = code_lines(&read_workflow("release-dev.yml"));
    let auto_dev = "github.event_name == 'workflow_dispatch' && \
                    github.actor == 'github-actions[bot]' && \
                    inputs.channel == 'dev' && !inputs.dry_run";

    let value = |key: &str| -> String {
        let prefix = format!("{key}:");
        lines
            .iter()
            .find(|l| l.starts_with(&prefix))
            .unwrap_or_else(|| panic!("release-dev.yml has no `{key}:` line"))[prefix.len()..]
            .trim()
            .to_string()
    };

    let group = value("group");
    assert!(
        group.contains(&format!("({auto_dev}) && 'auto-dev' || github.run_id")),
        "release-dev.yml's concurrency group is no longer `auto-dev` only for \
         auto-release's dispatches and the run id for every other run: {group}"
    );
    let cancel = value("cancel-in-progress");
    assert_eq!(
        cancel,
        format!("${{{{ {auto_dev} }}}}"),
        "release-dev.yml's cancel-in-progress no longer requires an auto dev build"
    );
    let discard = lines
        .iter()
        .find(|l| l.starts_with("if: ${{ cancelled()"))
        .expect("release-dev.yml no longer discards a cancelled build's draft");
    assert!(
        discard.contains(auto_dev),
        "release-dev.yml's draft cleanup no longer requires an auto dev build: {discard}"
    );
}
