---
title: "Glossary"
---

Terms the code, the docs and the architecture records use with one meaning each. Add a term when a
module is named after it; sharpen a definition when it turns out to be fuzzy.

**Session.** The project's history as a graph of nodes, each a full state (tracks, clips, effects,
markers, transcript), held by the backend's store (`crates/session`).

**Node.** One state in the session graph. Its id hashes the state, so a state reached twice is one
node (#398).

**Head.** The node the window shows and edits from.

**Path (path taken).** The sequence of heads the user actually moved through, which undo and redo
follow; not the graph's parent links (#398, #453, `lib/headTrail.ts`).

**Edit.** A change the user asks for that creates a new node and moves the head to it (a gain, a
marker, a cut). Contrast **move**.

**Move.** A change of head the session makes without a new edit from the user: undo, redo, Set as
head, Accept B, opening a project, an assistant edit. After a move the window releases held
controls and re-reads the session (ADR 0001).

**Held control.** A lane control (gain, pan, mute, solo) whose value the user set and the session has
not yet confirmed; the window shows the user's value until a read after the commit lands (#596). It is
the `variables` of a pending mutation in `useSession`, or the slider's input value before its commit.

**Line.** The order in which the window's session-changing calls run, one at a time: the mutation
scope `'session'` in `useSession` (ADR 0001), through its `edit` and `move`.

**Preview cache.** The bounded folder of rendered mixes (`previews/`); an entry can be **held** so
eviction skips it while the window needs it (#607).

**Left-out effect.** A stored effect the renderer could not run and so left out of a render, which
every render must report (#520, #531; ADR 0003).

**Plan gate.** Plan first's wait for exactly one answer to a shown plan: approve, revise, reject or
time out (ADR 0002).

**Time edit.** A cut, a gap, a scale, a warp or a shift of the timeline, with what it moves: clips,
other tracks under sync-lock, labels, words. A tool states one (`TimeEdit`) and what it is
(`Scope`), and `time_edit::apply` moves them all (ADR 0004).

**Live store.** The one `Store` per project folder, found by the folder's identity (#566).

**MCP server mode.** `edytlab-mcp`, one process serving one project's tools over stdio to an outside
agent (Claude Desktop, Claude Code, Cursor). Not the MCP client of `crates/mcp`, which lets edytlab's
own agent call other servers (ADR 0010; shipped in v0.10.0).

**Tool tier.** Which tools an MCP server mode process serves: `read`, `edit` or `full`, chosen at
launch (`edit` by default), with a tool in no tier until it is classified (ADR 0010; shipped in
v0.10.0).

**Audio store.** The project's own audio files: the three folders whose files are named by their
content (`derived/` and `clipboard/` under `.audiograph/`, `generated/` at the project's root), the
names (an `AudioName`, which only the store makes) and the one way a file is put under a name, whole
or not at all, and the one way a file is deleted: only a regular file directly in one of those folders
(`AudioStore::owns`, compared by the folder's identity), and only while no handle on the project is
staged (`Store::audio_deleter`). A replay's put-back (`Rebuilt::put_back`, under the name the node
records, the pre-#620 one included), a copied project's repair (`Counterpart::copy_in`) and Save As's
check of the head's audio (`AudioStore::owns`) go through it too. A writer's staging file
(`.cas-*.wav.part`) left in `clipboard/` or `generated/` by a writer killed mid-write is removed by
the orphan sweep once it is a day old, while nothing is staged
(`AudioDeleter::remove_stale_put_leftovers`). Stems are not in it: they stay in `stem-cache/` and
enter the project only through `load` (`session::audio_store`, #719; ADR 0008, built: every writer,
deleter, copier and resolver goes through it).

**Derived file.** Audio the project wrote under a name made from its samples, in
`.audiograph/derived/` (#620; ADR 0008). See **Audio store**.

**Turn.** One user message taken through the agent's loop: the model is called, its tool calls run,
and it loops until the model stops asking for tools or the tool budget is spent (`Agent::turn`,
`run_turn`; ADR 0007).

**Plan first.** The setting that makes a turn show its plan and wait at the plan gate before the
first step that would change the session.

**Session block.** The part of a turn's system prompt that describes the session (head, tracks,
buses, master chain, selection, markers), written within a byte budget; a list that does not fit is
cut and ends with a line naming `list_session` (`session_context.rs`, #573, #618).

**Slim tool set.** `ToolSet::Slim`: a core list of tools plus the ones the conversation names,
chosen once per turn, for a provider whose context is small (Ollama). Every other provider is sent
the full set (`tool_selection.rs`, #395).

**Tool rung.** One of the layouts the ChatGPT plan's route is offered the tools in (`ToolRung`:
namespace, slim namespace, `additional_tools`, flat), stepped down only when the route refuses the
layout and kept once one works.

**Setup marker.** The bracketed first words of a tool's error (`MARKERS` in `transcribe.rs`,
`diarize.rs` and `separate_stems.rs`, one set per tool) that tell the window to draw a setup card
for that tool's model instead of showing text; the window is never sent the error itself. Desktop
only: on a server the models are the operator's and the answers carry none.

**Inference cache.** The project's content-hashed store of what a model produced
(`.audiograph/inference-cache/`, `ml_pipeline::InferenceCache`), keyed by the input's hash, the
model's fingerprint and the options.

**Provider slot.** One saved value of the provider settings (`ai::keychain::Field`): a key or the
ChatGPT refresh token, which live in the one keychain item, or a model, base URL, effort or the
active provider, which live in `provider-settings.json` (ADR 0009).

**Account generation.** A counter that moves when the ChatGPT account changes (sign-out, start
over, another account), so that work begun for the old account teaches the new one nothing and
leaves it no pending message (`ChatGptHandle::account_generation`).

**Off the lock.** A tool that runs on a staged copy of the store (`Store::stage`) without holding
the store's lock, and commits only if the head has not moved, or runs again on the new head
(`Tool::runs_off_the_lock`, #421).

**Source frames.** The unit of a clip's `start_in_track`, `source_offset`, `length` and volume
envelope: frames of the clip's own source file, not of the session's rate (#234, #677).

**Transport.** The one seam between the frontend and whatever runs its backend: commands, events,
file URLs, native dialogs and file drops (`apps/desktop/src/lib/transport`). Only its Tauri
implementation imports `@tauri-apps/*` (`transportImports.test.ts`, #1101), and only its HTTP one,
for the browser build of ADR 0013, calls `fetch` or opens an `EventSource`.

**Workspace.** One open project's state: the agent, the store, the dispatcher, the plan gate, the
selection and the rest, behind cheap clones (`app_core::state::Workspace`, called `AppState` before
ADR 0013 phase 1). The desktop has one; a hosted server would hold one per user and project (ADR 0013
§1). Not the Cargo workspace of crates.
