//! `ci.yml`'s `changes` job decides which jobs of a pull request have work
//! (#1210). `frontend (test)` and `e2e (chromium)` are required checks, so
//! they always run and report; only their steps are skipped, on a pull
//! request that touches nothing either job reads.
//!
//! The first tests (on Unix, as `ml_workflow.rs`'s script tests) run the job's own shell script, taken from the workflow,
//! against real merge commits in a scratch repository, so the path rules are
//! checked as GitHub would run them (its default `bash -e`) rather than
//! restated here. The second
//! holds the wiring in place as text, as `release_gating.rs` does: a job that
//! loses `needs: changes` or its `!cancelled()` gate, or a step that loses
//! its condition, fails silently on GitHub.

#[path = "support/yaml_text.rs"]
mod yaml_text;

#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
#[cfg(unix)]
use std::process::Command;
use yaml_text::without_comment;

fn ci_yml() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/ci.yml");
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("could not read {}: {e}", path.display()))
        .replace("\r\n", "\n")
}

/// The lines of one top-level job (`  name:` at two spaces), up to the next.
fn job<'a>(yaml: &'a str, name: &str) -> Vec<&'a str> {
    let header = format!("  {name}:");
    let mut lines = yaml.lines().skip_while(|l| *l != header);
    assert!(lines.next().is_some(), "ci.yml has no `{name}` job");
    lines
        .take_while(|l| l.is_empty() || l.starts_with("   ") || l.trim_start().starts_with('#'))
        .collect()
}

#[cfg(unix)]
/// The `run: |` script of the `changes` job's diff step, dedented.
fn changes_script(yaml: &str) -> String {
    let lines = job(yaml, "changes");
    let start = lines
        .iter()
        .position(|l| l.trim() == "id: diff")
        .expect("the changes job has an `id: diff` step");
    let run = lines[start..]
        .iter()
        .position(|l| l.trim() == "run: |")
        .map(|i| start + i)
        .expect("the diff step has a `run: |` block");
    let indent = lines[run + 1].len() - lines[run + 1].trim_start().len();
    lines[run + 1..]
        .iter()
        .take_while(|l| l.is_empty() || l.len() - l.trim_start().len() >= indent)
        .map(|l| l.get(indent..).unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(unix)]
fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// GitHub runs a `run:` step with no `shell:` key as `bash -e {0}`
/// (https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax#jobsjob_idstepsshell).
#[cfg(unix)]
const GITHUB_DEFAULT: &[&str] = &["-e"];
/// What an explicit `shell: bash` runs: `bash --noprofile --norc -eo pipefail {0}`.
#[cfg(unix)]
const EXPLICIT_BASH: &[&str] = &["-eo", "pipefail"];

#[cfg(unix)]
/// The job's outputs for a pull request whose merge commit changes `files`.
fn outputs_for(script: &str, files: &[&str]) -> String {
    outputs_for_pr(script, GITHUB_DEFAULT, &[], &|d| {
        for f in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "changed").unwrap();
        }
    })
}

#[cfg(unix)]
/// The job's outputs, with the script run under `shell` flags, for a pull
/// request that starts from a base holding `base` and makes `edit`'s change.
fn outputs_for_pr(script: &str, shell: &[&str], base: &[&str], edit: &dyn Fn(&Path)) -> String {
    let dir = tempfile::tempdir().expect("temp dir");
    let d = dir.path();
    git(d, &["init", "-q", "-b", "main"]);
    std::fs::write(d.join("seed"), "seed").unwrap();
    for f in base {
        let p = d.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, format!("export const value = '{f}';\n").repeat(20)).unwrap();
    }
    git(d, &["add", "."]);
    git(d, &["commit", "-qm", "base"]);
    git(d, &["checkout", "-qb", "pr"]);
    edit(d);
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "change", "--allow-empty"]);
    git(d, &["checkout", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "-m", "merge", "pr"]);

    let output = d.join("github_output");
    let script = script.replace("${{ github.event_name }}", "pull_request");
    let out = Command::new("bash")
        .current_dir(d)
        .args(shell)
        .args(["-c", &script])
        .env("GITHUB_OUTPUT", &output)
        .output()
        .expect("bash runs");
    assert!(
        out.status.success(),
        "the script failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::read_to_string(output).unwrap()
}

#[cfg(unix)]
#[test]
fn the_frontend_jobs_have_work_unless_only_unread_files_changed() {
    let script = changes_script(&ci_yml());
    let skipped = |files: &[&str]| outputs_for(&script, files).contains("frontend=false");

    // Nothing the frontend tests or the e2e suite read.
    assert!(skipped(&["marketing/social-kit/post.md"]));
    assert!(skipped(&["docs/architecture.md", "README.md"]));
    assert!(skipped(&["docs.json", ".mintignore", "CHANGELOG.md"]));

    // apiReferenceCoverage.test.ts reads docs/api-reference.md;
    // brandTokens.test.ts and appVersion.test.ts read website files.
    assert!(!skipped(&["docs/api-reference.md"]));
    assert!(!skipped(&["website/app/globals.css"]));
    assert!(!skipped(&["website/package.json", "docs/architecture.md"]));
    assert!(!skipped(&["apps/desktop/src/App.tsx"]));
    assert!(!skipped(&["crates/session/src/store.rs"]));
    assert!(!skipped(&[".github/workflows/ci.yml"]));
}

#[cfg(unix)]
#[test]
fn the_native_legs_keep_their_rule() {
    let script = changes_script(&ci_yml());
    let native = |files: &[&str]| outputs_for(&script, files).contains("native=true");
    assert!(!native(&["website/app/globals.css"]));
    assert!(!native(&["docs/api-reference.md"]));
    assert!(native(&["apps/desktop/src/App.tsx"]));
}

/// A long list of names is read whole under GitHub's default shell and
/// under an explicit `shell: bash`, whose `pipefail` would fail a pipe that
/// `grep -q` closed early and read a large app change as no work.
#[cfg(unix)]
#[test]
fn a_long_change_list_is_read_whole() {
    let script = changes_script(&ci_yml());
    let names: Vec<String> = (0..3000)
        .map(|i| format!("apps/desktop/src/generated/file_with_a_long_name_{i:05}.ts"))
        .collect();
    for shell in [GITHUB_DEFAULT, EXPLICIT_BASH] {
        let out = outputs_for_pr(&script, shell, &[], &|d| {
            for f in &names {
                let p = d.join(f);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(&p, "changed").unwrap();
            }
        });
        assert!(out.contains("native=true"), "{shell:?}: {out}");
        assert!(out.contains("frontend=true"), "{shell:?}: {out}");
    }
}

/// Moving an app file into marketing/ or docs/ removes it from the app, so
/// the old path counts: git's rename detection would list only the new one.
#[cfg(unix)]
#[test]
fn a_file_moved_out_of_the_app_still_counts() {
    let script = changes_script(&ci_yml());
    for to in ["marketing/helper.ts", "docs/helper.ts"] {
        let out = outputs_for_pr(
            &script,
            GITHUB_DEFAULT,
            &["apps/desktop/src/helper.ts"],
            &|d| {
                std::fs::create_dir_all(d.join(to).parent().unwrap()).unwrap();
                std::fs::rename(d.join("apps/desktop/src/helper.ts"), d.join(to)).unwrap();
            },
        );
        assert!(out.contains("native=true"), "{to}: {out}");
        assert!(out.contains("frontend=true"), "{to}: {out}");
    }
}

#[test]
fn the_frontend_jobs_always_report_and_skip_only_their_steps() {
    let yaml = ci_yml();
    for name in ["frontend", "e2e"] {
        let lines = job(&yaml, name);
        let code: Vec<&str> = lines
            .iter()
            .map(|l| without_comment(l).trim_end())
            .collect();
        assert!(
            code.contains(&"    needs: changes"),
            "{name} must need `changes`"
        );
        assert!(
            code.contains(&"    if: ${{ !cancelled() }}"),
            "{name} must run even when `changes` failed, or a required check goes unreported"
        );
        assert!(
            code.contains(&"      RUN_FRONTEND: ${{ needs.changes.outputs.frontend != 'false' }}"),
            "{name} must run in full unless `changes` said false"
        );
        // Every step carries the condition, so a skipped run spends nothing.
        let steps: Vec<usize> = code
            .iter()
            .enumerate()
            .filter(|(_, l)| l.starts_with("      - name:"))
            .map(|(i, _)| i)
            .collect();
        assert!(!steps.is_empty(), "{name} has steps");
        for (n, &at) in steps.iter().enumerate() {
            let end = steps.get(n + 1).copied().unwrap_or(code.len());
            let gated = code[at..end].iter().any(|l| {
                l.trim_start().starts_with("if:") && l.contains("env.RUN_FRONTEND == 'true'")
            });
            assert!(
                gated,
                "{name}: `{}` is not gated on RUN_FRONTEND",
                code[at].trim()
            );
        }
    }
}
