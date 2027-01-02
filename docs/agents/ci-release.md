# CI and releases

Read before touching a workflow, cutting a release, changing a dependency (notices), the ML workflow, the Mintlify docs, or saying whether a feature has shipped.

## Shipped in

The website and `marketing/` describe the released app, so a feature's copy there changes with the release that ships it, not with the PR that lands its code. This table is the one record of which release first carried each feature these guides discuss; the release PR moves its rows from "pending" to the version (Release day, step 1). Until a row names a release that is Latest on GitHub, describe the feature as on `main` and not yet released.

| Feature | First release |
|---|---|
| ONNX Runtime bundled in every installer (#383) | v0.7.0 |
| Transcription: `transcribe` and the speech model row (#384) | v0.8.0 |
| ChatGPT plan, a preview (#474) | v0.9.0 |
| Speaker diarization: `diarize` and the speaker model row (#168) | v0.9.3 |
| Opus import (#764) | v0.9.3 |
| Recording-latency calibration (#203) | v0.9.3 |
| Stem separation: `separate_stems` and the stem model row (#385) | v0.9.4 |
| M4A/AAC import on macOS and Windows (#764) | v0.9.4 |
| Punch-in (#203) | v0.9.4 |
| Marker tools (#766) | v0.9.4 |
| Chapter files: `export_labels` `format` (#766 item 4) | v0.9.5 |
| Per-region export: `export_multiple` with `regions: true` (#766) | v0.9.5 |
| Graphic EQ: `eq` `graphic` (#765) | v0.9.5 |
| `edytlab-mcp`, the MCP server, in the installers (#762) | v0.10.0 |
| ALAC import (#867) | v0.10.0 |
| M4A offered on Linux, ALAC opens from the picker (#1120) | v0.10.1 |
| Recordings offered back after a crash (#1240) | v0.11.0 |
| Takes stream to disk and save inside the open project (#1201, #1203) | v0.11.0 |
| Mix streamed from a loopback media server (#1220) | v0.11.0 |
| Linux installers need glibc 2.39: Ubuntu 24.04, Debian 13 or newer (#1199) | v0.11.0 |
| Built on Tauri 2.13 (#1299) | v0.12.0 |
| Audio read only through the media server; asset protocol off (#1370) | v0.12.0 |
| Unreadable skills listed under "Couldn't read" (#1368) | v0.12.0 |
| Measure waits for the devices to settle, about 15 s (#1421) | v0.12.0 |
| Default model Claude Sonnet 5.6, Opus 5.6 in the list; saved models kept (#1401) | v0.13.0 |
| Progress notes between steps on Anthropic's own API, not at a custom base URL (#1401, #1440) | v0.13.0 |
| Conversation cached within a request (#1438) | v0.13.0 |
| A state with a NaN or infinity is refused, not stored unreadable (PR 1467) | v0.13.1 |
| Header Stop cancels a timed take; skill and MCP server names can't clash; one bad profile or mcp.json no longer loses settings (PR 1467) | v0.13.1 |
| MCP server env can't read a model provider's keychain slot; recipes only edit and load (PR 1469) | v0.13.1 |
| Leading byte order mark dropped before the stream parser (PR 1465, RUSTSEC-2026-0733) | v0.13.1 |
| Setup cards for the speaker and stem models; the site's user guide (Stem Separation, Who Speaks When) gains a line on them with the next minor release, v0.14.0 (not in v0.13.1) (#1398) | pending |
| I and O set the selection at the playhead; single-key shortcuts can be turned off in the shortcuts overlay, and Ctrl/Cmd+/ opens it; the site's getting-started shortcuts table and user guide (Playback) gain them with this release (#1456) | pending |
| While a take records or a timed recording is armed, New, Open and Save As are off and the backend refuses them; opening a project starts its selection, zoom and playhead from its own view and ends an A/B compare; the site's user guide (Recording and Punching In) gains a line on it with this release (#1455) | pending |
| An MCP tool call may take two minutes, not 10 seconds, and the chat's Stop ends the wait and tells the server (#1461); no site page names the limit | pending |

## CI

### `ci.yml` jobs

- `ci.yml` runs on push to main + PRs. Check names (keep them stable: branch rules and `auto-release.yml` name them): `build (linux-x86_64)`, `build (macos-arm64)`, `build (windows-x86_64)`, `frontend (test)`, `e2e (chromium)`, `website (test)`, plus `changes`.
- Each `build` leg runs clippy and `cargo nextest run --workspace --profile ci` (`.config/nextest.toml`; a process per test, so no `--test-threads=1`) and `cargo test --doc` (nextest runs no doctests); `cargo fmt --check` and the Linux-only ONNX Runtime smoke run on the Linux leg.
- The frontend (vitest, slow-scheduler vitest, `tsc -b` + vite build) is its own `frontend (test)` job on Linux, not part of `build`; it also runs the script tests nothing else ran (#1211): `node --test` over `apps/desktop/e2e-native/*.test.mjs` and the Python unittest files `scripts/test_installer_ml_runtime.py` and `scripts/word-timing-eval/test_prepare.py`. A new script test file goes there too, or into the workflow that owns its area (as `marketing.yml` runs the marketing ones).
- `e2e (chromium)` is Playwright against a production build of the frontend, Linux only; `website (test)` is the site's vitest suite, `pnpm typecheck`, `pnpm lint` (`eslint .`) and `pnpm build` (`next build`).
- CI sets `CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_PROFILE_TEST_DEBUG=0`. On Windows `target/` is a Dev Drive (ReFS) mounted at `<workspace>/target` (`samypr100/setup-dev-drive`), its VHDX on the fixed volume with the most free space (a step picks it and prints every volume; the default `D:` is the workspace drive and fills first), and a step after the tests prints the volumes again.
- `native (linux, trial)` (#1345) builds the real debug app on Linux (restoring the Linux leg's cargo cache through `shared-key`) and runs four `apps/desktop/e2e-native` stories under WebKitGTK, judged by `e2e-native/ci-verdict.mjs`. It is a trial, outside green (`continue-on-error`, in no required list) until it meets the reliability measure on #1345, and a PR touching only `website/`, `marketing/` or `docs/` starts no runner for it.
- Tauri bundle is intentionally NOT in CI (too slow); release workflows cover that.

### Path filters (the `changes` job)

- The `changes` job makes the macOS and Windows legs skip their steps (the job still runs and reports Success, so the check names stay) on a PR that touches only `website/`, `marketing/`, `docs/`, root-level `*.md`, `docs.json` or `.mintignore`; the Linux leg always runs everything, because Rust tests read the site and the docs.
- The same job makes `frontend (test)` and `e2e (chromium)` skip their steps (each job still needs `changes`, runs under `if: ${{ !cancelled() }}` and reports Success) on a PR that touches only `marketing/`, `docs/` other than `docs/api-reference.md`, root-level `*.md`, `docs.json` or `.mintignore`: the frontend tests read `website/` files and `docs/api-reference.md`.
- `crates/tools/tests/ci_changes_filter.rs` runs the job's script against real merge commits and holds both jobs' gates.
- Gate `build` only at the step level, through `changes`; never with a job-level `if:` or a `paths:` filter: a skipped matrix job reports one unexpanded check name and a path-filtered workflow leaves required checks Pending.

### Main-branch concurrency

- Main-branch runs share one concurrency group with `cancel-in-progress: false`: a started run is never cancelled, and a newer push replaces one still pending, so a burst of merges runs CI on the running commit and the newest only (`coverage.yml` does the same). Main runs, Coverage and dev builds once used half of the account's 20 concurrent job slots (5 macOS).

### Auto dev builds (`auto-release.yml`)

- `auto-release.yml` fires off CI's `workflow_run` on main: tags `v<version>-dev.<run_number>` (e.g. `v0.3.0-dev.N`) and dispatches `release-dev.yml`, unless an auto dev build that is still running or succeeded started in the last `DEV_BUILD_MIN_HOURS` (4); a green main run inside the window tags nothing.
- A newer auto dev build cancels an older one still running (`release-dev.yml`'s `concurrency:`), so only the latest takes a macOS runner, and the cancelled run's `discard-superseded-draft` job deletes its draft.
- The group holds only github-actions[bot]'s channel-dev, non-dry-run dispatches; a real release, a human's dispatch and a tag push each get a group of their own and are never cancelled (`release_gating.rs` pins this).

## Separate workflows

Each of these is its own workflow, apart from `ci.yml`, so that a failure there can never turn the "CI" run `auto-release.yml` waits on red.

### `audit.yml` (workflow `Audit`)

- `audit.yml` (workflow `Audit`) runs `cargo audit` on `Cargo.lock` weekly, on dispatch and on PRs that change `Cargo.lock` or a `Cargo.toml`; a vulnerability fails it, unmaintained/unsound/yanked crates only warn.
- Clear a red one by bumping the crate (`cargo update -p <crate> --precise <version>`), never by adding an `ignore`; the `cargo-audit` version is pinned in the workflow's `CARGO_AUDIT_VERSION`.
- Its `pnpm audit` job covers the app's and the site's npm dependencies (#1214): on the weekly and dispatched runs only, never on a PR, it runs `pnpm audit --prod --audit-level high` on the root workspace's lockfile and on `website/`'s (`--ignore-workspace`); a high or critical advisory in a production dependency turns that weekly run red. Dependabot alerts are off and FOSSA fails no check, so nothing else covers them.
- `marketing/studio/pnpm-lock.yaml` (the video studio, which ships to nobody) is out of its scope.
- Clear a red run by updating the dependency (in `website/`, by hand: Dependabot has no entry for it).

### Third-party notices (`notices.yml`, workflow `Notices`)

- **Third-party notices** (`apps/desktop/src-tauri/licenses/THIRD_PARTY_NOTICES.txt`, generated and committed, bundled in every installer through `bundle.resources`, shown in Settings → Account → Open source licences by the `third_party_notices` command).
- Rust crates by `cargo-about` (pinned 0.9.2, cross-checked against `cargo tree` per target, because it drops a crate now and then; `scripts/third-party-notices/about.toml` is the allow-list of licences and the `clarify` entries, `about.hbs` the template), the JavaScript bundle by `rollup-plugin-license` (`EDYTLAB_NOTICES_JSON`, off in a normal build), and `credits.txt` by hand (the code the Rust crates were derived from, the models, the test data).
- A dependency under a licence outside `accepted` (GPL, LGPL, EPL, unknown) makes the generator fail: stop and ask the owner before adding it.
- **Every dependency change, a Dependabot bump too, needs `node scripts/third-party-notices/generate.mjs` run and the file committed** (done when `--check` passes): `notices.yml` (workflow `Notices`) runs it with `--check` on PRs and pushes to main that change `Cargo.lock`, a `Cargo.toml`, `pnpm-lock.yaml`, `apps/desktop/package.json`, `vite.config.ts`, anything under `apps/desktop/src/`, the generator's inputs or the file, and weekly; `installer-ml-runtime.py check` fails an installer without the file.
- A package that declares an allowed licence but ships no licence file (`react-compiler-runtime@1.0.0`) is covered by `SUPPLIED_LICENCES` in `generate.mjs`: an exact `name@version` mapped to the upstream's licence text under `scripts/third-party-notices/supplied-licences/`; add an entry only with the owner's approval, and a version bump needs a new one.
- New code derived from a third-party project goes in `credits.txt` (with its licence text) and starts with a comment naming the upstream, its licence and copyright, and what changed.
- How each FOSSA obligation is met: "Third-party licences" in `docs/development-guide.md`.

### `ml.yml` (workflow `ML`)

- `ml.yml` (workflow `ML`) runs the tests CI cannot, on Linux with `--ignored` (the one exception is the `stems-memory` job: `tools`' `stem_memory_probe`, #868, on a macOS and a Windows leg, reporting resident and peak memory after a stem separation with no threshold): the real whisper-base model on the pinned ONNX Runtime (`ml-whisper`'s `transcribe_known_words` and `transcribe_smoke`, plus the lib test that a decoder step does not copy the key-value cache (#657), `tools`' `transcribe_end_to_end` and `transcribe_load_errors`) and the real download (`ml-pipeline`'s `model_real_download`), and the speaker model (`ml-diarize`'s `real_model`, and `tools`' `diarize_end_to_end`: the `diarize` tool on the same AMI excerpt through `load`, two speakers, no node, a cache hit the second time, #168), and `tools`' `transcribe_cost_probe` and `diarize_cost_probe`: seconds per audio-minute and peak resident memory of each real tool on five minutes of a repeated fixture, printed into the job summary with no threshold, for ADR 0013 §6; and `app-core`'s `idle_workspace_probe`, the resident memory of an idle `Workspace`, for §1, after ci.yml's `install-linux-build-deps.sh`, which app-core's ALSA and D-Bus links need).
- It is opt-in: `workflow_dispatch` only (`gh workflow run ml.yml --ref <branch>`), never on push, a PR or a schedule, because it downloads ~139 MB of model and the runtime.
- The runtime and the model are cached by the hash of their manifests; `scripts/fetch-ml-runtime.sh` and `scripts/fetch-ml-model.sh` run on a cache hit too and re-download what no longer matches the pin, so a damaged cache costs a download, not a wrong result.
- `crates/tools/tests/ml_workflow.rs` pins all of it (and runs the model script against a damaged folder).
- A new ignored model test goes in the workflow in the same PR as the test.

### `coverage.yml` (workflow `Coverage`)

- `coverage.yml` (workflow `Coverage`) measures test coverage on every PR and push to main and sends it to DeepSource's Code Coverage: Rust through `cargo llvm-cov nextest --workspace --profile ci` (key `rust`), the frontend through `pnpm --filter @edytlab/desktop test:coverage`, vitest's V8 provider with its settings in `apps/desktop/vite.config.ts` (key `javascript`).
- The jobs that run the code hold only `contents: read` and pass their LCOV files on as artifacts; a separate `report` job, which runs neither the tests nor the build, is the only one with `id-token: write` and authenticates by OIDC (`--use-oidc`; no DeepSource secret exists), and reports against the PR's head commit (`--commit`), not the merge commit, so the report lands on the commit DeepSource analyses; it checks out only `.github/actions`, from the commit the workflow file comes from, so the action and its CLI pin always match the workflow.
- It runs on docs- and marketing-only PRs too, on purpose: DeepSource has no setting that accepts a commit with no report, so skipping the upload turns its Test coverage check into a failure ("Timed out: Artifact was never reported") 30 minutes after the push (test PR #1246, #1213). That check is advisory, but keep the run unless the owner chooses the saved minutes over a red status.
- Fork and Dependabot PRs run with a read-only token and no documented OIDC token, so `report` skips them. `coverage-report.yml` (workflow `Coverage report`, on `workflow_run` for `dependabot/**` branches) sends Dependabot's instead: it acts only on pull request runs from this repository by `dependabot[bot]` that were not cancelled, runs from the default branch with `id-token: write` and `actions: read`, checks out only the default branch, and reports against the run's head commit with `--commit`; without it DeepSource's Test coverage check timed out on every Dependabot PR. Fork PRs stay unreported: handling a stranger's artifacts in a job that can mint this repository's OIDC tokens is not worth it. `release_gating.rs` holds its gate as it holds `auto-release.yml`'s.
- Both report through `.github/actions/deepsource-coverage`, which pins the DeepSource CLI by archive name and SHA-256, never the `curl | sh` installer, which takes whatever is latest; bump it there from `https://cli.deepsource.com/manifest.json`.
- Its Linux build deps come from `scripts/ci/install-linux-build-deps.sh`, as every Linux build's do (`ci.yml`, both release workflows): it retries only the download, under `timeout`, and installs from the downloaded archives under none, so a timeout never stops dpkg part-way; `apt_retry_budget.rs` checks every caller's step cap against the script's numbers.

### `rerun-unacquired.yml` (workflow `Re-run unacquired jobs`)

- `rerun-unacquired.yml` (workflow `Re-run unacquired jobs`) starts when a CI run completes (`workflow_run`), with a 20-minute schedule as a backstop and a dispatch.
- The schedule alone is not enough: GitHub made no scheduled run of it in its first seven hours, and this repository's weekly crons run 9 to 20 hours late.
- It re-runs, once, a CI run on its first attempt that has a job GitHub cancelled with "The job was not acquired by Runner of type hosted even after multiple attempts" (no runner name, no step ran; GitHub gives up on a job it could not place, 16 to 196 minutes after it queued, mostly `build (macos-arm64)` during macOS arm64 capacity shortages). It skips a run that is no longer for its PR's head or main's head.
- Such a job is not a `timeout-minutes` failure (that clock starts when a runner picks the job up) and not a test failure.
- It never makes a second re-run. The 3 attempts that "Green" in `CLAUDE.md` counts for a macOS leg GitHub never gave a machine are the first run, this workflow's re-run (attempt 2) and one re-run by hand (`gh api -X POST repos/laadtushar/edytlab/actions/runs/<run>/rerun-failed-jobs`), which GitHub takes only once attempt 2 has completed.
- Its job takes a completed run only from this repository (`head_repository`), never a fork's, and only on attempt 1; `release_gating.rs` holds that gate. It checks out nothing and holds only `actions: write`, `checks: read` and `pull-requests: read`.

### Mintlify docs (`docs.json`, workflow `Docs`)

- `docs.json` at the root publishes `docs/` and `GLOSSARY.md` to Mintlify; `.mintignore` decides what is public (everything else, and `docs/specs/`, `docs/superpowers/`, `docs/brand/`, `docs/saas-evaluation.md`, `docs/archive/`, `docs/agents/`, stay private).
- A new published doc goes into `docs.json` `navigation`, is valid MDX (no HTML comments, no bare `<` or `{` outside code) and takes its title from `title:` front matter, not a `#` heading; Mintlify never publishes a file named `README` or `CONTRIBUTING`, so those stay GitHub-only.
- `docs/tools-reference.md` is generated: its escaping lives in `tools_reference_doc.rs`.
- The `Docs` workflow (`docs.yml`) runs `mint validate` and `mint broken-links` at a pinned version.

## Scanner dashboards

FOSSA and DeepSource keep part of their configuration in their own dashboards, reached through the FOSSA API (the session's proxy adds the key) and the DeepSource connector.

### FOSSA

- Project `git+github.com/laadtushar/edytlab`.
- Each issue no change in this repository can fix is ignored in FOSSA with its reason, so a red status names something new or fixable.
- A GitHub quick-import: it scans every lockfile, `marketing/` included, and does not read `.fossa.yml`, which configures a `fossa-cli` scan.
- List issues with `GET https://app.fossa.com/api/v2/issues?category=<quality|licensing|vulnerability>&scope[type]=project&scope[id]=git%2Bgithub.com%2Flaadtushar%2Fedytlab&status=<active|ignored>&count=100` (without `count` it returns 20).
- The quality policy flags a dependency three or more majors behind.
- Ignore an issue only when no change here fixes it (the latest release of what requires the old version still requires it, or it is only in `marketing/`), with that chain and the registry date in the ignore's notes; FOSSA raises a new issue when the locked version changes.
- An upgrade this repository can make is the fix, not an ignore.
- On 2026-12-25 (counted from the API): quality 0 active, 29 ignored; licensing 0 active, 26 ignored; vulnerability 0 active, 2 ignored. Recount from the API when an issue is ignored or fixed, and correct this line.

### DeepSource

- It analyses with the config stored in its dashboard, not `.deepsource.toml`: change both together (the DeepSource connector's `save_repository_config` writes the stored one).
- Main's coverage is `coverage.yml`'s own run on the push. "Report inference on the default branch" (`infer_default_branch_coverage`) is off since 2026-11-09: with it on, DeepSource refused main's uploads ("couldn't be uploaded for merge commit ... since report inference on the default branch is enabled") and timed the check out after 30 minutes whenever it could not match a squash commit to its PR (062de2d, f328b11). `coverage.yml` on main reports within 10-20 minutes of the push.
- Report a wrong finding with the connector's `report_false_positive`, with the reason; one reported on a PR comes back on main under a new id after the squash merge, so report it there too (a4fcc89: four PTC-W6004 on writes through `checked_reel_path`).
- Repository ignore rule: BAN-B607 (a process started by a partial executable path) under `marketing/**`, whose 20 calls all pass an argument list without `shell=True`.

## Release day

Moved from `CLAUDE.md` (#1318). Do these in order; each step is done only when its criterion holds.

1. **Release PR merges first.** The `claude/chore/release-<version>` PR bumps every manifest and `Cargo.lock`, adds the changelog entry in `website/app/changelog/page.tsx`, and moves the version's rows in the "Shipped in" table above. Done when it is squash-merged green.
2. **Hold other pushes while it waits on CI.** macOS runners are scarce, and every push to a PR queues another macOS leg ahead of it. Keep holding merges to main until main's CI run on the release merge commit has started: main runs share one concurrency group, and a newer push replaces one still pending. Done when that run is in progress.
3. **Main is green.** Done when the `CI` run on the merge commit succeeded.
4. **Dispatch the release.** `gh workflow run release-dev.yml --ref main -f tag=vX.Y.Z -f channel=release -f notes='…'`. Done when that run succeeded.
5. **Verify it.** `gh api repos/laadtushar/edytlab/releases/latest` names `vX.Y.Z`, `prerelease` is false, and it carries 9 assets; the release list has no new draft (a failed leg leaves one; this session cannot delete a release, so list it on #366 for the owner). Done when all hold.
6. **Merge the site and marketing PRs that describe the release** (they describe the released app, so they wait for it). Done when merged and the live site shows the version (`website/lib/releases.ts` reads GitHub, cached up to an hour).
7. **Then tool PRs, one at a time.** Merge main into the next, re-run `cargo test -p ai --test request_size -- --nocapture` and update its ratchets, recompute the tool counts (Staleness sweep in `CLAUDE.md`), wait for green, merge. Done when the queue is empty.

## Releases

To cut a versioned release: follow Release day above. What the release must carry is under "Asset count" below.

### Channels and workflows

- `release-dev.yml` has a `channel` dispatch input: `dev` (default: prerelease, not Latest, "unsigned dev build") and `release` (a real versioned release, not a prerelease, marked Latest). Tag pushes are always `dev`; a bare `vX.Y.Z` tag deliberately does not trigger it, so `release-signed.yml` owns those tags once certs exist. Both channels emit the same install warnings, because those describe the artifact rather than the channel.
- `release-dev.yml` uses a `create-release` job + matrix to avoid the parallel-job race that produced duplicate releases for the same tag.
- Signed releases (`release-signed.yml`) are manual `workflow_dispatch` and require Apple/Windows signing secrets.
- Same `create-release` + matrix + `publish` shape as `release-dev.yml`.
- tauri-action is given neither `tagName` nor `releaseId` there: it only builds, and upload happens after signing, so unsigned artifacts can never reach the release.
- Bundle targets are explicit in `tauri.conf.json`: `["app", "dmg", "msi", "nsis", "deb", "appimage"]`. Keep the explicit list: `"all"` silently dropped installer formats under some build conditions.

### ONNX Runtime in the installers

- Both release workflows ship the ONNX Runtime (#383): each leg runs `scripts/fetch-ml-runtime.sh` (and `scripts/installer-ml-runtime.py stage-vc-runtime` on Windows), builds with `--config src-tauri/tauri.ml-runtime.<os>.conf.json`, and runs `scripts/installer-ml-runtime.py check` on every installer before uploading it.
- Keep the runtime in those `tauri.ml-runtime.<os>.conf.json` overlays, never in `tauri.conf.json` itself: tauri-build fails on a resource that was not fetched.
- `release-dev.yml` gives tauri-action no `releaseId` (it would upload before the check) and uploads in its own step; `crates/tools/tests/release_ml_runtime.rs` pins all of this.
- To try a release build on a branch, dispatch `release-dev.yml` there with `dry_run: true`: it builds and checks, keeps the installers as a workflow artifact, and creates no tag or release.

### Tauri bundler tools

- Both release workflows fetch the Tauri bundler's tools themselves (`scripts/fetch-bundler-tools.py`, with its cache step, wrapped in the local composite action `.github/actions/bundler-tools/action.yml` that both workflows call before tauri-action on the Linux and Windows legs; macOS downloads none).
- `tauri build` downloads WiX and NSIS (Windows) and AppRun and linuxdeploy (Linux) from GitHub with no retry and no mirror of its own, so one 504 ended a leg (dev.677 on Windows, dev.688 on Linux and Windows).
- It skips a download when the file is already in `<cache dir>/tauri` (`~/.cache/tauri`, `%LOCALAPPDATA%\tauri`), so the script downloads the same files from the same URLs with retries, checks each against a pinned hash (WiX SHA-256 and the NSIS SHA-1s are the bundler's own; AppRun and linuxdeploy, which the bundler does not check, are pinned to the SHA-256 of the assets as downloaded on 2026-11-09), and lays them out as the bundler would.
- A body that ends before its `Content-Length` counts as a failed attempt and is retried. A download that still fails is a warning and the bundler tries itself; a hash mismatch fails the leg.
- The AppImage plugin (`continuous` release, unpinnable) is fetched with retries and never cached.
- The cache holds the verified downloads, keyed on OS, the bundler version and the script's hash, and the script checks them again on a hit.
- The pins are one bundler release's constants: `@tauri-apps/cli` 2.12.6 depends on `tauri-bundler =2.10.6`, and `crates/tools/tests/release_bundler_tools.rs` fails when the locked CLI moves off the script's `TAURI_CLI_VERSION`.
- On that bump, read `tauri-bundler-<version>/src/bundle/{windows/msi/mod.rs, windows/nsis/mod.rs, linux/appimage/linuxdeploy.rs}` for the new URLs and hashes and move the script and both workflows' cache keys together. Done when the script's URLs, hashes and `TAURI_CLI_VERSION` and both cache keys match the new release and that test passes.
- The MSI's embedded WebView2 bootstrapper (`go.microsoft.com`, `embedBootstrapper`) is downloaded into a folder the bundler empties each run, so it cannot be prefetched; a cache written by a tag-push run is visible to that tag only, so the cache is populated by a dispatch on `main`.

### The `edytlab-mcp` binary and the release assets

- **`edytlab-mcp` ships both ways (ADR 0010, stage 5; owner's decision 2026-11-16).** The binary is the `edytlab-mcp` target of the `mcp-server` crate, stdio MCP for one project.
- *Built and staged.* Each leg runs `scripts/stage-mcp-sidecar.sh <triple>` before tauri-action (`mcp_target` in the matrix: `universal-apple-darwin`, `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`). It runs `cargo build --locked --release -p mcp-server --bin edytlab-mcp --target <triple>` and copies the result to `apps/desktop/src-tauri/binaries/edytlab-mcp-<triple>[.exe]` (gitignored), the name Tauri's `bundle.externalBin` requires. A universal macOS build needs three names (`-aarch64-apple-darwin`, `-x86_64-apple-darwin`, and the `lipo`-joined `-universal-apple-darwin`): tauri-build runs once per architecture and the bundler then looks for the universal one.
- *Bundled.* `"externalBin": ["binaries/edytlab-mcp"]` is in the three `tauri.ml-runtime.<os>.conf.json` overlays and **never in `tauri.conf.json`**: tauri-build fails the app's own compile when a configured sidecar is missing, so naming it in the base config would break every `cargo build`, clippy and test leg. `ci.yml` runs no `tauri build`, so it neither stages nor bundles it. Tauri strips the triple on install. On macOS the bundler signs the sidecar with the app (hardened runtime, the app's `entitlements.plist`: all unrestricted, so the CLI is not affected, cf. tauri-apps/tauri#16211) and notarization covers the whole `.app`.
- *Where it lands* (what a user passes to `claude mcp add edytlab -- <path>`): macOS `/Applications/edytlab.app/Contents/MacOS/edytlab-mcp`; Windows the install folder beside the app's exe (`%LOCALAPPDATA%\edytlab\edytlab-mcp.exe` for the NSIS setup, `C:\Program Files\edytlab\edytlab-mcp.exe` for the MSI); Linux `.deb` `/usr/bin/edytlab-mcp` (seen in the dry run's `.deb`, beside `/usr/bin/edytlab-desktop`). The `.AppImage` carries it at `usr/bin/edytlab-mcp` inside the image, which is not a stable path, so Linux AppImage users take the `.deb` or the standalone archive. The macOS (universal Mach-O, beside `edytlab-desktop`) and Linux paths were read from a `release-dev.yml` dry run on #1081; the Windows install folder follows the bundler's defaults and is unconfirmed until a real install, so correct it from the first release that carries it.
- *Standalone.* `scripts/package-mcp-archive.py <binary> <platform> <version> <outdir>` writes `edytlab-mcp-<version>-<platform>.tar.gz` (`.zip` on Windows; `<platform>` is the matrix leg: `macos-universal`, `windows-x86_64`, `linux-x86_64`; `<version>` is the tag without its `v`) holding `edytlab-mcp[.exe]` and `LICENSE`. The same step uploads it with the installers (it is appended to the upload list). In `release-signed.yml` the archive is packed from signed bytes: the Windows exe is signed with signtool in the same step as the installers, and the macOS one is the binary inside the notarized `.app` (`codesign --verify --strict` first). In `release-dev.yml` it is the unsigned build, and a dry run keeps it with the installers.
- *Asset count.* A release is Latest, not a prerelease, and carries **9 assets**: the six installers (`.dmg` and `.app.tar.gz`, `.msi` and NSIS `.exe`, `.deb` and `.AppImage`) and the three standalone `edytlab-mcp` archives. Both `publish` jobs run `Check the draft's assets` first, which fails the release when the draft has not exactly 3 `edytlab-mcp-*` archives (`release-dev.yml` also checks the total of 9). If the installer set changes, move that number, Release day step 5 above and this paragraph together.
