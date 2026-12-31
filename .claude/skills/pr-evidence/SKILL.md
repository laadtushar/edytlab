---
name: pr-evidence
description: Use when a pull request needs screenshots, a recording or test results posted on it, which the owner asks for on every PR. Covers taking the pictures, checking them, pushing them through the pr-evidence workflow and embedding them in a PR comment.
---

# Posting evidence on a pull request

Target: a PR comment that names the commit tested, what ran and the result, with every picture embedded
from the `pr-evidence` release. The header comment of `.github/workflows/pr-evidence.yml` is the source
of truth for the carrier branch and the file rules; where this skill and that header disagree, the
header wins, so fix this file.

## Steps

1. **Capture.** Run the change in the real app (the `run` skill, or a Playwright spec under
   `apps/desktop/e2e/`) at the PR's head commit. For a spec, a wrapper config that spreads
   `playwright.server.config.ts` with `use.screenshot: "on"` and an `outputDir` keeps every shot.
   Take pictures a person will read at `deviceScaleFactor: 2`. Where nothing is visible (a server or
   CI change), the evidence is the test output itself. Done when each behaviour the PR claims has a
   picture or a test result, taken at the head commit you will name.
2. **Check every picture by eye.** The repository and the release are public, and a pushed commit
   stays fetchable by its SHA after its branch is deleted. Each picture shows only test accounts,
   test audio and made-up names: no email, user id, token or home path. Done when you have opened
   every file and found none.
3. **Push the carrier branch.** From current `origin/main`, branch `evidence/pr-<n>`, commit the files
   under `evidence/` and nothing else, and push. This is the one branch outside your own that you push.
   Done when the "PR evidence" run for that push succeeded and the branch is gone.
4. **Comment.** Embed each file as
   `https://github.com/laadtushar/edytlab/releases/download/pr-evidence/pr<n>-<name>` in one PR
   comment that says the commit, what ran and the result, ending with the Claude Code footer.
   Done when every embedded URL loads.

## Gotchas

- The release caps at 1,000 assets and the run refuses near that: rename the release and let the next
  run create a fresh one.
- A new push to the PR makes the evidence stale; retake it for claims the push touched.
