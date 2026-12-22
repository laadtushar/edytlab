# Cloud sessions

Read before working in a Linux cloud session (claude.ai/code). The checkout is a normal Linux path and Bash runs git, pnpm and cargo directly; `windows-local.md` applies only on the owner's machine.

- **Disk is a fixed allowance** shared by every agent in the session. Give each worktree a private `CARGO_TARGET_DIR` and build with `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0`; run one cargo build at a time across parallel agents; delete the target dir when the branch is done.
- **One worktree per branch** (`git worktree add <dir> -b <branch> origin/main`), removed once the branch merges.
- **GitHub through REST.** GraphQL is refused here, so `gh pr list` and `gh pr view` fail: use `gh api repos/laadtushar/edytlab/...`, and the `/pulls/{n}/ccr/...` routes for draft, ready and auto-merge.
- **Runner starvation** (a job queued with no runner, usually macOS): re-run the job once (`gh api -X POST repos/<owner>/<repo>/actions/jobs/<job-id>/rerun`). If it is cancelled again, create a fresh eligible `pull_request` run, for example with a head update. A `workflow_dispatch` run is diagnostic only and does not satisfy PR required checks (#963).
- **Checkout.** The session's primary checkout can be a stale detached HEAD. Read `origin/main` (`git show origin/main:<path>`) and work only in worktrees branched from it.
- **TLS** goes through the session's proxy (CA bundle `/root/.ccr/ca-bundle.crt`). rustup needs `SSL_CERT_FILE=/root/.ccr/ca-bundle.crt RUSTUP_USE_CURL=1`; apt needs `update-ca-certificates` first. A reqwest built with rustls's bundled roots cannot trust the proxy, so live API tests go through `apps/desktop/e2e-native/claude-proxy.mjs` over `http://127.0.0.1:<port>`, with `NO_PROXY=127.0.0.1,localhost`. Recording the demos: "Recording in a Linux cloud session" in `website.md`.
- **CI.** `scripts/ci-green.sh <sha> [--wait]` prints `GREEN` (or `GREEN (macOS: no machine on 3 attempts)`, CLAUDE.md "Green"), `FAIL <names>` or `PENDING <names>` for the six required checks (exit 0, 1, 2); `--wait` polls every 90 s until it is not pending. It matches names literally: a regex over `build (linux-x86_64)` breaks on the parentheses.
- **Merging.** Always pass `commit_title` explicitly when squash-merging through `gh api .../merge`, as `<conventional title> (#n)`. A bot can edit the PR title (an emoji reached main once).
