---
title: "0014. One server process holds many users' workspaces, and each user brings their own key"
sidebarTitle: "0014 Shared process, own keys"
---

Status: Accepted, 2026-12-23. Records two decisions that were made and built while 0013 was being
built. It supersedes two points of 0013 and nothing else: §1's "Workspaces per process, v1: one",
and §5's open choice of a key model. The rest of 0013 stands.

## Context

0013 (2026-12-20) left two things open on purpose:

- **§1** held a process to one workspace, because two process-wide things could not be shared by
  two users: the progress sink with its cancel flag, and the keychain's directory and store. It
  named PR 2 of §9 as the gate for raising `max_workspaces_per_process`, and until then a
  deployment would scale by running more processes.
- **§5** set out three key models (the user's own key, the server's keys, both) as an owner
  decision, and built only the seam: `SecretStore`, with a plain-file store refused outside
  `--dev-user`.

Both have since been decided and built. The rest of 0013 says how the server works. These two
points now describe a state the code has moved past, and records are not edited
(`docs/adr/README.md`), so this record replaces them.

## Decision

### 1. Many users share one process

`edytlab-server` holds up to `--max-workspaces` workspaces in one process, 20 by default
(`DEFAULT_MAX_WORKSPACES`, `crates/web-server/src/registry.rs`, #1186). It is still one workspace
per user (`max_workspaces_per_user = 1`), keyed `(user, project)`, so §1's eviction and its
"never evicted while busy" rule are unchanged.

What made sharing safe is that every row of 0013 §1's "No" column is now held per workspace:

| 0013 §1's blocker | Now | Where |
|---|---|---|
| progress sink and cancel flag | per workspace (#1153) | `tools::progress`, the workspace's `Host` |
| keychain directory and secrets store | per user: the workspace's `SecretStore` is the user's sealed store (below); the server never calls the `ai::keychain` functions, and is built without the `os-keychain` feature (#1184) | `crates/web-server/src/secrets/`, `crates/ai` features |
| config folder (memory, skills, agents, settings) | the user's own `u/<id>/cfg/` (#1183) | `registry.rs` (`config_dir`) |
| what the agent's tools may touch | each workspace's agent is confined to its user's folders (#1191). A workspace whose agent cannot be confined is not handed out | `tools::confine`, `registry.rs`; `tests/confined_agent.rs`, `confined_reads.rs` |

`tests/two_users_at_once.rs` holds the result: two people at once cannot list or open each
other's projects, read each other's audio, receive each other's events or usage, or be slowed by
each other's rate limit. The hosted browser suite's `two-people.spec.ts` checks the same.

What is still shared on purpose is what 0013 §1 already kept as "Yes": the render permit (0011),
the loaded Whisper model, and the caches keyed by path or provider. The CPU and memory they guard
are now also budgeted per user, which 0013 did not have: an `MlPermit` with a waiting line in
front of the ML models, a decoded-audio budget with a per-user share, per-user daily allowances,
and a rate limit (`crates/tools/src/ml_permit.rs`, `audio_budget.rs`, `crates/web-server/src/usage.rs`,
`limits.rs`). A deployment still scales past one process by running more processes on their own
data roots. The data-root lock (`server.lock`) refuses a second server on the same root.

### 2. Users bring their own key

The web offers 0013 §5's first column only. Each user saves their own provider key through Settings
(`save_provider_settings`, served on the web), and no server key pays for anyone's turns. There is
no metering of LLM cost, because the server spends none.

- **At rest.** A user's slot map is one file, `u/<id>/cfg/secrets.json`, sealed with AES-256-GCM
  under a per-user data key. That data key is wrapped by the first key in the server's key file
  (`--secrets-key-file`, lines of `<key-id> <base64 32 bytes>`). The user id is the associated
  data of both seals, so a file copied to another user's folder does not open
  (`crates/web-server/src/secrets/`, #1185).
- **The key file** must be a regular file outside the data root with no group or other
  permissions, and a non-dev start refuses to run without one. Rotation adds a line first, runs
  `--rewrap-secrets`, and then drops the old line. Backups of the data root therefore do not hold
  the key that opens them.
- **Never returned.** The browser learns only whether a key is saved. `tests/secrets_never_logged.rs`
  checks that no key reaches the log.
- **Fixed hosts.** The base URL is refused, and Ollama and the ChatGPT plan are not offered, as 0013
  §5 and §8 already said. A user may test a key at most 30 times a day.
- **Dev mode** without a key file keeps 0013's plain file (`cfg/secrets.dev.json`), only under
  `--dev-user`. A sealed start refuses while any such file exists.

### Considered and not taken

- **One process per user** (0013 §1's interim). It wastes the 8.2 MiB of one-time statics and a
  process per idle user, and a host's process limit bounds the user count instead of its memory.
  With the blockers held per workspace, it buys nothing.
- **The server's own keys, or both** (0013 §5's other columns). The server would need usage
  accounting from every provider, a budget stop mid-turn and abuse handling. A stolen server key
  would fund attackers. The owner chose not to charge users (2026-12-23), so there is no price to
  meter against either.

## Consequences

- One process failing takes every user in it down at once, and a restart signs everyone out,
  because sessions are in memory. The page signs back in after a restart without a new email
  (#1352).
- Losing the key file loses every user's saved keys, though not their projects. Users then save
  their keys again. The key file is backed up apart from the data root.
- Raising `--max-workspaces` is a memory question: the busy workspaces set the limit, not the idle
  ones (0013 §1's measurement), and the per-user budgets above hold one user to a share.

## How we will know it worked

- `two_users_at_once.rs` and `two-people.spec.ts` stay green.
- The hosted test with real testers shows no request served from another user's workspace, and no
  key in the log or in a support report.
