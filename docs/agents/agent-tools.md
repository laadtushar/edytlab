# Agent tools

Read before adding or changing an agent tool: off-lock dispatch, result sizes, time edits, the marker tools, and how the MCP and web servers run tools.

A tool added, renamed or removed also updates its copies (the tool trigger of the Staleness sweep in `CLAUDE.md`) and moves the request-size numbers (`crates/ai/tests/request_size.rs`, `docs/agents/providers.md`).

## Off-lock tools

- Agent tools run off the store lock when `Tool::runs_off_the_lock()` is true (#421): `tools::Shared::dispatch` runs them on a `Store::stage()` handle and commits only if the head is unchanged.
- A lost race re-runs the tool on the new head, at most one re-run (two off-lock runs in all), and if both lose, a third run is made under the locks.
- A re-run is refused, with a `ToolResult::Error` for the model, when the user's edit changed a track the call names by position (a removal, or an undo that brings one back) or that track's clips, because the arguments no longer describe the session.
- The default is false, and `crates/tools/tests/off_lock_tools.rs` pins the list, so opting a tool in is a reviewed change.
- An off-lock tool reports no `progress` unless that file's `ALLOWED` list names the spelling, with its reason (`select_region`'s selection; `transcribe`'s windows, #384).
- **A read-only store runs every tool under the locks (ADR 0010, stage 1).** `Store::open_read_only` cannot be staged, so `Shared::dispatch` skips the off-lock path for it and runs the tool locked: nothing can move that store's head, so there is no user edit to race. `edytlab-mcp --mode read` opens the project that way for every call, and six of its thirteen tools (`analyze_track`, `diarize`, `measure`, `plot_spectrum`, `select_region`, `silence_finder`) are off-lock. `crates/mcp-server/tests/read_only_dispatch.rs` pins it.
- **A tool that is one effect on a track implements `util::EffectTool`, not `Tool` (#1331).** It gives `NAME`, `DESCRIPTION`, `input_schema()` and `apply(args, ctx)` (usually `EffectEdit::on(track).run(...)`), and `Tool` is implemented once for every `EffectTool`: the `anthropic_tool` wrapper, the `parse_args` preamble and `runs_off_the_lock() == true`. The fifteen tools on it are listed in `crates/tools/tests/effect_tool_shell.rs`, which pins that shared body. A tool that needs anything else from `Tool` (a different off-lock answer, `mutates`, `writes_files`, or reading the head before parsing) implements `Tool` itself. The off-lock list in `off_lock_tools.rs` still names each one.

## Result sizes

- **A tool that sizes its result from an argument checks the size before it allocates (`crates/tools/src/output_size.rs`).** The rule: no tool makes a track, a clip timeline or a generated buffer longer than the track ceiling, and it learns that from its input length and its arguments in `f64` seconds, before any `usize` product. Call `output_size::admit(frames, channels, rate)` first thing in the edit closure and keep the returned hold until the result exists: it refuses a result past the ceiling with one sentence, and on a server also holds the result's `f32` size on the memory budget (`audio_budget`). A position that moves a clip (`move_clip`, `time_shift`, `align_end_to_end`) calls `output_size::check_end`, because the next edit lays the track out to that end. The ceiling is 24 hours on the desktop (`DESKTOP_MAX_SECONDS`, only there to turn a mistyped value into a refusal instead of an allocator abort) and `edytlab-server --max-track-minutes` (default 60) on a server.
- **Two backstops cover chains of allowed edits.** `flatten_clips` checks the timeline before it allocates the window, and `destructive_edit_then` refuses to write a result past the ceiling, so copy and paste again and again, or an echo on an echo, stops at the ceiling with nothing written.
- **On a server every saved state is checked by `util::admit_project_state` (#1351, #1367): each clip names a file in the project's own store (`session::audio_store::in_store`, the rule the web open applies), and it holds at most 256 tracks, 20,000 clips, 5,000 labels and 32 buses, with at most 16 effects in any chain (track, bus or master) and 32 sends on any track (#1376: each effect and bus costs every render a pass over its whole length, and renders run one at a time).** A clip spelt as a file in another project's `derived/`, `clipboard/` or `generated/` is pointed at this project's file of that name (`audio_store::counterpart_in`), worked out from the spelling alone: the other file is never opened, tested or copied, so a Save As copy whose own audio was swept still edits. Anything else outside the store is refused. `apply_diff` also refuses a branch whose new clips name audio the project does not have, so a gap no replay can fill is never saved. The caps exist because the edits that grow a project are light (no edit slot, no editing minutes); no edit takes a count past its cap unless that count was already over and does not grow, so a project over a cap still opens and edits. It runs before the node is written, wherever one is written for an edit: `util::append_state`, `load`, `apply_diff` (each branch, against its parent: `admit_project_branch`), `append_template` and the window's `add_marker`. A new way to write a node must call it too. On a server `load` imports any file not in the store into `derived/`, as an upload is, after asking the storage limit for the decoded size (`output_size::admit_stored`), so whatever is saved also opens. Reads follow the same spelling-only rule: the server confines them at start (`session::relocate::confine_reads`), so a node naming another project's file reads this project's file of that name and the open's copy-in repair (`tools::repair`) never runs; nothing outside the project is opened, resolved or tested. A replay (`rederive::replay`) counts the replayed project's audio as its own (`session::relocate::replaying_from`). The desktop has none of these rules (`output_size::on_server()`).
- **Limits that were already lower stay:** `paulstretch` and a ramped `time_stretch` (1,200 s, `MAX_OUTPUT_SEC`), the `generate_*` tools built on `generated_audio::frame_count` (600 s), echo's delay and taps. Every check runs in the order the hosted server admits work, which the write gate shares (`tools::output_size`): arguments and the track ceiling, then the disk mark, then the quota, then the memory budget, then daily minutes, then the ML queue; a refusal gives back what earlier checks held.
- **Every whole-file decode and every render asks the shared audio budget first (`crates/tools/src/audio_budget.rs`).** Decode a clip source or a render with `audio_budget::decode_file`, never `audio_decoder::decode_file`, and keep its `Held` as long as the samples; word a failure with `audio_budget::decode_failed`. `flatten_clips` decodes each source once however many clips read it (a track split 300 times is 300 clips of one file) and holds the window, which `TrackAudio::held` carries: bind it (`held: _held`, never `..`) for as long as the window lives, as `destructive_edit_then` does through the write. A render asks through `audio_engine::admission` (its readers, then a second of buffers per contributing clip, measured at about 0.2 to 0.8 MB a clip), which `audio_budget::configure` points at the budget. On the desktop no budget is set and all of this holds nothing. A full budget answers `audio_budget::BUSY`, which the server turns into 503 with `Retry-After`.
- **Tests:** a tool that grows audio gets a refusal test (an absurd value, and the history unchanged) and an edge test at a lowered ceiling (`output_size::with_ceiling`, this thread only) in `crates/tools/tests/output_size_limits.rs`.

## Tools that shift time

- **A time edit is one call (ADR 0004, #715; `crates/tools/src/tool/time_edit.rs`).** A tool that cuts, gaps, scales, warps, keeps a window of or shifts a track does not touch clips, other tracks, labels or words itself: it states what happened to time and what it is, and `time_edit::apply(state, TimeEdit, &Scope, &Rates)` moves all of them (`TimeEditReport { synced_tracks, dropped_labels }` is what it reports).
- `TimeEdit` is `Cut`, `Hollow` (a cut that leaves the time where it was: `edit_at_markers` delete), `Keep` (`trim`), `Gap`, `Scale`, `Warp` (a ramped stretch) or `Shift` (a track's clips moved by the tool's own clamp: only the words of that track move, no label).
- `Scope` is the tool: `SyncLock::{Follows, Ignores}` (which tools follow sync-lock is a product decision, so it is declared and not widened here), `Clips::{Slide, Rewritten}` (`apply` changes the edited track's clips, or the tool already wrote a new file / moved them), `Words::{Follow, Caller}` (`cut_words` and `remove_fillers` remove the words they cut themselves; everyone else's follow the rule below).
- `Scope::rates(&state)` is asked **before** the tool edits anything and refuses a track whose clips come from files of different rates, as `track_clip_rate` does; `apply` reads no file.
- The rules it holds:
  - seconds become frames at the rate of the track they apply to (#673).
  - Labels move with every edit.
  - **Words move only when the audio they were made from did** (a transcript of a track follows an edit of that track, or any edit under sync-lock that carried it to every track; a transcript of a file never moves; one with no recorded source follows every edit that remaps a transcript, #925/#926), and a `Shift` moves only a transcript of the shifted track (#899).
  - A gap shorter than a frame splits no clip.
  - `length_samples` is not written (call `util::set_session_length` last, #678).
- A new tool that moves time states a `TimeEdit` and a `Scope` and leaves the clip and record helpers, which live inside the module, to `apply`.
- `apply` takes `&mut SessionState` where the ADR wrote `&SessionState -> SessionState`: its callers hold a `&mut` in a hook, and `remove_fillers` applies hundreds of cuts to one state.
- Destructive audio processing stays in the tool.
- The model of its tests is the module's own (`cargo test -p tools --lib time_edit`), with the mixed-rate and length cases in `clip_rate_mixed.rs`, `cut_words_mixed_rate.rs` and `length_samples_mixed.rs`.

### Sliding stretch

- **Sliding stretch (#765; `crates/tools/src/tool/ramp.rs`, `audio_time::{time_stretch_ramp, pitch_shift_ramp}`).** Not a tool of its own (a name costs bytes on the slim names line): `time_stretch` takes `end_factor` and `pitch_shift` takes `end_semitones`, and both take `range`.
- The value ramps linearly along the *input* (the factor in speed, the shift in semitones, so equal steps of time are equal musical intervals); the length of a stretch ramp is `audio_time::ramp_output_position`, the integral of 1/factor.
- Equal ends over the whole track are the plain call byte for byte; a `range` or a differing end goes through `ramp::run`, which moves marks, words and (sync-lock, range only) the other tracks like `paulstretch`.
- With a ramp or range both factors must be 0.1 to 10 and the result at most 1200 s.
- It adds 120 B to the full request (`request_size.rs`) and nothing to the slim names line; `range` has no `required` in these two schemas to keep the 60-MCP-tool slim request 500 B inside its bound (a missing bound is refused by the parser).

## Marker tools

### The four marker tools

- **Marker tools (#766 item 1; `crates/tools/src/tool/markers.rs`).** `find_markers` (read-only, on `READ_ONLY`; pages through `list_session::paged`, the lines of `session_lines::marker_line_with_id`), `add_markers` (a list, or `every` seconds from `from` to `to`, each time `from + i * every`), `edit_markers` and `delete_markers`; at most 500 items a call (`MAX_BATCH`), all or nothing, one node a call, none when nothing changes.
- What a label may be is `session::check_marker_time` / `check_region` and how an edit is read is `session::AnnotationEdit` (`validate`, `resolve`), which the window's `add_marker` / `update_marker` and these four tools call: change the rule there, its one home. That agreement covers these tools and the window only: `label` has its own looser rule and still takes a negative time.
- `find_markers` reads `from`/`to` as overlap, `delete_markers` as wholly inside (a region that spans the range is not "between" it), and both take `name` as part of a name, any case; a result or refusal repeats a name or id cut to 60 characters (`echo`).
- Of #766's other items, per-marker export (item 3), chapter files (item 4, `export_labels`'s formats) and marker-driven edits (item 2, below) are built.
- The four tools add 1,935 B to the full request (`request_size.rs`) and 57 B of names to the slim names line; `MCP_ROOM_BYTES` in `tool_selection.rs` stays 400, which the names line leaves since its compaction landed (#897); keep the room by shortening descriptors or names, not by raising `SLIM_NAMES_BUDGET_BYTES`, which would break the 500 B MCP headroom. `find`, `edit` and `delete` are in `GENERIC_TOKENS`, so only the word "marker" sends these tools to a slim (Ollama) request.

### Chapter files

- **Chapter files (#766 item 4; `crates/tools/src/tool/export_labels.rs`).** `export_labels` takes `format`: `audacity` (the default, byte-for-byte the text it returned before), `podlove_json` (Podlove Simple Chapters, https://podlove.org/simple-chapters/, as the JSON array of `{start, title}` that https://github.com/podlove/chapters writes, `start` in Normal Play Time `HH:MM:SS.mmm`) or `cue` (a CUE sheet as GNU ccd2cue documents it, https://www.gnu.org/software/ccd2cue/manual/html_node/CUE-sheet-format.html: `TITLE`, a `FILE` line named by `file_name`, then `TRACK nn AUDIO`, `TITLE` and `INDEX 01 mm:ss:ff` at 75 frames a second, minutes past 99 as they are, at most 99 tracks with the rest counted in `omitted`, titles cut to 80 characters with `"` written `'` and control characters as spaces).
- The chapter formats sort by start (stable), take a region's start, read a negative time as 0 and leave out a time that is not finite. `file_name` defaults to `audio.wav`; it is refused when blank or given with another format.
- It stays read-only (on `READ_ONLY`) and writes no file: the text comes back in `labels`. `crates/tools/tests/chapter_export.rs` pins each format's text; the formats add 225 B to the full request.

### Per-region export

- **Per-region export (#766 item 3; `crates/tools/src/tool/export_multiple.rs`)** is `export_multiple` with `regions: true` in place of `track_indices` (one or the other), not a tool of its own: it shares that tool's `output_dir` rule (relative, no `..`), its WAV-only format and its file naming, and keeps the tool count.
- One WAV per `AnnotationKind::Region` of the head, named `<n>_<sanitised name>.wav` with `n` counting the regions in time order from 1 (zero-padded to the widest) and the name cut to 60 characters, each the render of the whole session over the region's seconds (`render::render_to_wav` with a `range`, as `render_final` does), so mute, solo, buses and the master are as a full render has them. The counts below (`skipped_markers`, `skipped_not_finite`, `clamped`) are fields of a successful result; a refusal carries none.
- Point markers are left out and counted (`skipped_markers`), as is a region with a time that is not finite (`skipped_not_finite`; a stored node cannot hold one, since JSON has no NaN, so its test is a unit test of `plan_regions`). The session's end is where the render stops (`mix_length_frames`: the furthest clip over the tracks the renderer's plan mixes, so a muted track running on does not count). A region past it is cut there (`clamped`); one wholly past it, or no region at all, refuses the call.
- Every file is planned and checked by `destination::refuse_project_audio` before the first is written.
- It adds 126 B to the full request and the Responses request (`request_size.rs`) and nothing to a slim one; "each" or "every" with "export" already sends it to a slim request. `crates/tools/tests/export_regions.rs` and `render_over_source.rs` pin it.

### Marker-driven edits

- **Marker-driven edits (#766 item 2; `crates/tools/src/tool/edit_at_markers.rs`).** One tool, `edit_at_markers { action, track, markers, width? }`, `action` one of `cut`, `delete`, `silence`, `split`, `join`; `markers` are names (whole, any case) or ids, at most 500 (`MAX_BATCH`).
- It adds no audio code: `cut` is `cut_range::cut_span`, `silence` is `silence_region::silence_spans`, `split` is `split_clip::split_track_at` over `split_at`, `join` is `join_clips::join_run`, so the same span under a marker and by its time leaves the same session (`tests/marker_audio_edits.rs` compares the tracks and labels to the time-range tool's). Change a time edit in those functions, their one home.
- **Why one tool and not a `marker` argument on the four range tools:** their arguments differ (samples, seconds, a clip index, a clip run), so each would need `required` loosened and a `marker`/`markers` pair and a `width` added (four schemas, 4 x about 250 B of full request each, and a model that must know which of two ways each tool takes); one tool is 852 B of the full request (883 B of the Responses one) and 16 B of the slim names line, and the existing tools' schemas and their `runs_off_the_lock` are unchanged.
- A marker is a region's `[start, end)` or, for a point marker, `[time, time + width)`; a point without `width` is refused for every action but `split` (a split needs only a time, so a region splits at both edges and `width` is ignored).
- `delete` removes the span and leaves the gap (nothing after it moves, no label moves); `cut` closes it.
- **Sync-lock** follows `cut_range`: `cut` and `delete` take the same seconds from the other tracks when it is on (`time_edit::apply`, each in its own clip rate, #673), labels always move on a cut (#203), a locked track's transcript with it (#925); `delete` is `TimeEdit::Hollow`, which moves clips only; `silence`, `split` and `join` move nothing and, like their tools, do not follow it.
- A cut region marker collapses and is dropped with its audio (`dropped_labels`); a point marker at the cut's first instant stays at the seam, as `cut_range` keeps a mark on a cut's edge.
- Several markers are one node (one undo), worked latest first so an earlier span is still where it was; **two overlapping spans are refused** rather than merged (touching ones are fine), as is an unknown name, a name that fits two markers (the refusal lists the ids), a span past the track's end (`cut_range`'s message) and a `split` that splits nothing; a refusal appends no node.
- `join` takes the clips lying wholly under the span, needing two or more in one unbroken run.
- The tool is not `runs_off_the_lock` (it reads markers and several tracks and the join may write a file; opting in is a reviewed change, `off_lock_tools.rs`), it is held by Plan first (`mutates`), and `edit_markers` still means the markers themselves, not the audio.

## MCP server and web server

### `edytlab-mcp` tiers and write paths

- **`edytlab-mcp --mode full` (ADR 0010, stage 3)** serves `edit` plus `FULL` in `crates/tools/src/tiers.rs` (`render_final`, `export_*`, `compact_session`, `revert_to`); `batch_apply`, `apply_recipe` and `transcribe` are in no tier.
- A tool that names a file or folder it writes needs an entry in `tools::confine::WRITE_PATH_ARGS` or `WRITE_DIR_ARGS`, or `tests/tiers.rs` fails.

### Path confinement on the web server

- **On the web server** each user's `Workspace` calls `confine_tools(user_dir, &["uploads"])`: its dispatcher keeps only `tiers::web()` (`full` plus `transcribe`; `batch_apply` and `apply_recipe` are off because their paths sit inside a recipe) and gets a `tools::confine::Guard` (`ToolDispatcher::set_guard`).
- `ToolDispatcher::run` then resolves every path argument in the `confine` tables against the project of the store the call runs on, which must be one of the user's projects (`<user>/p/<name>`, never the user's folder itself or its `cfg/`), and refuses one that lands outside with a `ToolResult::Error`; the resolved path is what the op records.
- A dispatcher a tool builds for itself (`rederive`, `batch_apply`, `apply_recipe`) takes the guard through a thread-local scope (`confine::scoped`, like progress's), and `rederive`'s scratch replay is judged against the real project (`confine::replaying`).
- The registry runs each blocking command body inside the workspace's guard scope (`registry::run`, through `Workspace::in_command_scope`, which also opens the workspace's render meter, #1215), so a command that rebuilds history checks recorded paths too. An async body (a chat turn) has no single thread for that scope: its tool calls go through `tools::Shared` on the workspace's dispatcher, which carries the guard, and the work it puts on the blocking pool (`commands::blocking`) runs under `in_command_scope`.
- `web_server::registry`'s `new_workspace` makes that call for every workspace under a data root (it creates `<user>/p/` and refuses the lease if confining fails), and `edytlab-server` refuses a `--project` outside `<data-root>/u/<user>/p/` (`crates/web-server/tests/confined_agent.rs`).
- The desktop, the CLI and `edytlab-mcp` set no guard.
- `crates/tools/tests/confined_dispatch.rs` tries the escapes; `crates/app-core/tests/web_tools_confined.rs` (owner-approved guard) fails when a web tool has a path-like argument at any depth of its schema that no table holds.

### Write gate: storage inside a turn

- **Storage inside a turn:** a command is checked against the user's quota and the disk mark once, before it starts, but a chat turn or a recipe runs many tools inside one command, so each workspace's dispatcher also gets a `tools::write_gate::WriteGate` (`ToolDispatcher::set_write_gate`; on the server `web_server::quota::UserWriteGate`, disk mark then quota).
- `ToolDispatcher::run` asks it before every tool whose `Tool::writes_files` is true (every tool that mutates, plus the read-only ones that fill a cache in the project folder: `render_preview`, `audition`, `diarize`, `analyze_track`) and refuses with a `ToolResult::Error` sentence; after the tool it calls `written()` so the quota is counted again.
- A tool that knows its output size asks with it (`write_gate::admit(bytes)`); the dispatcher's `admit(0)` is the floor, so a turn passes the limit by one call at most (about 0.7 GB at the 60-minute ceiling); with a render and lane copies beside it the user's overshoot is estimated at about 2 to 3 GB, once, accepted in #1341, which records the stricter option (the render and the turn reserve their ceiling first).
- Dispatchers a tool builds take it through the thread-local scope, as the guard does, and `in_command_scope` opens it too.
- The order of start checks is the one under "Result sizes", shared with `tools::output_size`.
- `crates/tools/tests/write_gate.rs` holds the turn, batch and cache cases. The desktop sets no gate.

### Progress and cancel

- `edytlab-mcp` registers the one `tools::progress` sink and turns events into `notifications/progress` for calls that sent a `progressToken`; `notifications/cancelled` calls `progress::request_cancel`.
- A tool that can run long calls `progress::begin`, `report` and `cancelled` as the others do; `tests/progress_cancel.rs` shows the contract.
- Those calls go to the workspace's own sink and flag when the dispatcher has one (`ToolDispatcher::set_progress`, ADR 0013 §9 PR 2) and to the process's otherwise, through a thread-local scope. Each `Workspace` owns one (`Workspace::progress`, its dispatcher runs every tool in it, and `cancel_long_running_tool` calls its `request_cancel`); the desktop, which has one workspace, also makes it the process's (`progress::set_process_progress` in `lib.rs`), so the timer, which reports outside a tool call, shares the tools' sink. Its Cancel is its own (`cancel_timer_record`).
- The scope: a tool reports and reads `cancelled` on the thread that called it, and `crates/tools/tests/progress_scopes.rs` fails if a file under `crates/tools/src` that names `progress` starts a thread.

### `edytlab-mcp` resources and prompts

- **`edytlab-mcp` resources and prompts (ADR 0010, stage 4)** are served in every mode and come from the code that already owns the text.
- The four resources (`crates/mcp-server/src/resources.rs`: `edytlab://project/tracks`, `buses`, `markers`, `history`) are the lines `tools::session_lines` writes, whole rather than paged, read through `tools::head_state` (the loader the tools use) so a resource and `list_session` cannot disagree; an unknown URI is a protocol error, a project with no node reads as empty.
- The prompts (`prompts.rs`) are the enabled skills of `~/.edytlab/skills/`, bundled and the user's own, loaded with `skills::SkillLibrary::load_from` at each list and get; the server holds no copy of a skill, so a skill's text changes in `bundled_skills.rs` only.
- The folder is `<home>/.edytlab/skills` with `std::env::home_dir` (`HOME` or `USERPROFILE`), which is how `tests/resources_prompts.rs` points the binary at a temp folder; there is no flag for it.
- A new tool needs nothing here, but a new `session_lines` kind would need a resource.
