---
title: "Tools reference"
---

> Every one of the 115 tools the AI agent can call: parameters, types, and what each one does.

[//]: # "GENERATED FILE — do not edit by hand. Regenerate with: UPDATE_TOOLS_REFERENCE=1 cargo test -p tools --test tools_reference_doc. The source of truth is the tool registry itself (ToolDispatcher::default_dispatcher()), so this file cannot disagree with what the agent can actually call."

## What a tool is

Tools are deterministic functions the agent calls to manipulate the audio session. Each one receives JSON validated against the schema below, reads and writes `SessionState` through the `Store`, and appends a new DAG node when it changes something — so every edit is non-destructive and reversible.

You do not call tools directly. The agent picks them from what you ask for; this page is for knowing what exists and what it takes.

Implementations live in `crates/tools/src/tool/`. A tool that is not registered in `crates/tools/src/dispatcher.rs` is not on this page and the agent cannot call it.

### Approval with Plan first

With Plan first on and no plan from the model, the first step that would change something is shown for your approval before it runs. Tools marked read-only below never need it. Every other tool, and every tool an MCP server adds, counts as changing something.

## Index

- [`add_effect`](#add_effect) — Add a non-destructive effect to a track's chain, to the master bus with scope "master", or to a bus with scope "bus" and its name.
- [`add_markers`](#add_markers) — Add markers/regions: `markers`, or one every `every` s from `from` (0) up to and including `to` (session end), named `name` with \{n\}=1,2,...
- [`add_track`](#add_track) — Append a new empty track to the current session.
- [`align_end_to_end`](#align_end_to_end) — Place tracks one after another in the order given: the first stays put, and each next track moves, clips and spacing together, to start where the previous one ends.
- [`align_to_beat`](#align_to_beat) — Warp a track in time so the beats at source_beats land on beat_grid, without changing its pitch.
- [`analyze_track`](#analyze_track) — Analyse a track in the session, or an audio file, and return BPM, key, beat grid, downbeats, sections, an RMS curve (one bin per ~100 ms), and EBU R128 integrated loudness in LUFS.
- [`apply_diff`](#apply_diff) — Apply one or more SessionDiff specs to a parent node, producing one new sibling node per spec.
- [`apply_recipe`](#apply_recipe) — Replay an exported edit chain.
- [`audition_effect`](#audition_effect) — Hear what an effect would sound like on a track, on the master bus (scope "master") or on a bus (scope "bus") without applying it.
- [`batch_apply`](#batch_apply) — Run an exported edit chain across every audio file in a folder.
- [`change_speed`](#change_speed) — Resample a track to change playback speed without pitch preservation.
- [`click_removal`](#click_removal) — Remove clicks and pops by detecting sample spikes (via median filter) and replacing them with interpolated values.
- [`compact_session`](#compact_session) — Prune old history and delete the project's derived audio only it referenced, to reclaim disk.
- [`compare_nodes`](#compare_nodes) — Compute the structural diff between two session nodes.
- [`compressor`](#compressor) — Apply dynamic compression to a track using an envelope follower.
- [`copy_region`](#copy_region) — Copy a time range from a track into the in-memory clipboard.
- [`create_bus`](#create_bus) — Create an effects bus.
- [`crossfade`](#crossfade) — Crossfade two overlapping clips on one or two tracks over their shared session interval.
- [`cut_range`](#cut_range) — Remove [start_sample, end_sample) from a track and shift the rest left.
- [`cut_words`](#cut_words) — Delete a span of transcribed words and the audio underneath it, closing the gap.
- [`de_esser`](#de_esser) — Reduce harsh sibilant 's' and 'sh' sounds.
- [`declip`](#declip) — Reconstruct clipped peaks on a track with cubic interpolation.
- [`delete_markers`](#delete_markers) — Delete markers by `ids` (find_markers) or by filter, not both: `name` is part of a name, any case; `from`/`to` take only labels wholly inside that range.
- [`diarize`](#diarize) — Find who spoke when, on this computer.
- [`distortion`](#distortion) — Apply soft-clip distortion (tanh waveshaper) followed by a tone filter.
- [`duck_under_speech`](#duck_under_speech) — Drop a music track under the speech and bring it back in the gaps.
- [`duplicate_track`](#duplicate_track) — Create an exact copy of a track (same clips, gain, pan, effects).
- [`echo`](#echo) — Echo: delay_ms + decay (0..1), or taps [[delay_ms, gain], ...] with feedback (0..0.65).
- [`edit_at_markers`](#edit_at_markers) — Edit the audio under markers/regions, named or by id (find_markers).
- [`edit_markers`](#edit_markers) — Rename, move or resize markers by id (find_markers).
- [`eq`](#eq) — EQ a track with biquad bands.
- [`export_labels`](#export_labels) — Export markers and regions as Audacity label text, Podlove chapters JSON or a CUE sheet (at most 99 tracks).
- [`export_multiple`](#export_multiple) — Export selected tracks (or regions) as individual WAV files to a directory.
- [`export_recipe`](#export_recipe) — Export this session's edit chain — every tool and its parameters, in order — to a JSON file with no audio in it.
- [`export_transcript`](#export_transcript) — Export the stored transcript as SRT, WebVTT, or plain text.
- [`fade`](#fade) — Apply a fade-in or fade-out to a time range of a track.
- [`find_markers`](#find_markers) — Find markers/regions by name and/or time range, in time order, with the ids edit_markers and delete_markers take.
- [`fork_node`](#fork_node) — Branch the session DAG at the given node id (defaults to the current head when `from` is omitted).
- [`gain`](#gain) — Apply a constant gain in decibels to a track.
- [`generate_chirp`](#generate_chirp) — Generate a linear or logarithmic frequency sweep and add it as a new track.
- [`generate_click_track`](#generate_click_track) — Generate a percussive click track.
- [`generate_dtmf`](#generate_dtmf) — Generate standard dual-tone multifrequency keypad audio and add it as a new track.
- [`generate_noise`](#generate_noise) — Generate a noise track (white, pink, or brown/Brownian noise) and add it as a new track.
- [`generate_tone`](#generate_tone) — Synthesize a tone (sine, square, sawtooth, or triangle wave) and add it as a new track.
- [`high_pass_filter`](#high_pass_filter) — Apply a Butterworth high-pass filter to a track, removing frequencies below cutoff_hz.
- [`import_labels`](#import_labels) — Import Audacity-format label text into the session as annotations.
- [`insert_silence`](#insert_silence) — Insert a region of silence at a time offset in a track.
- [`invert`](#invert) — Invert (negate) audio polarity on a track, optionally within a time range.
- [`join_clips`](#join_clips) — Join adjacent clips of one track into one clip.
- [`label`](#label) — Place a named marker or region label in the session at the current head.
- [`leveler`](#leveler) — Apply dynamic leveling: normalise each short window to a target RMS level.
- [`limiter`](#limiter) — Peak limiter: turns the gain down just enough that no sample exceeds ceiling_db, then lets it recover smoothly over release_ms.
- [`list_session`](#list_session) — List tracks, buses or markers a page at a time, in the session block's lines.
- [`load`](#load) — Decode an audio file and add it to the session as a new track.
- [`low_pass_filter`](#low_pass_filter) — Apply a Butterworth low-pass filter to a track, removing frequencies above cutoff_hz.
- [`measure`](#measure) — Measure the mix, or one track as it plays (gain and effects included), over the whole thing or start_sec to end_sec.
- [`mix_to_new_track`](#mix_to_new_track) — Offline-render the selected tracks together and add the result as a new mixed track.
- [`mono_to_stereo`](#mono_to_stereo) — Convert a mono track to stereo by duplicating the channel to both L and R.
- [`move_clip`](#move_clip) — Move one clip to a new start position within its track, leaving the other clips where they are.
- [`mute_all_tracks`](#mute_all_tracks) — Mute or unmute every track at once.
- [`mute_track`](#mute_track) — Mute or unmute a track.
- [`name_node`](#name_node) — Set or replace the human-readable label on a session node.
- [`noise_gate`](#noise_gate) — Apply a noise gate: audio below threshold_db is silenced.
- [`noise_reduction`](#noise_reduction) — Denoise a track.
- [`normalize`](#normalize) — Scan a track for its peak amplitude and set its gain so the peak equals target_dbfs.
- [`normalize_loudness`](#normalize_loudness) — Set a track's gain so its integrated loudness (EBU R128) reaches target_lufs.
- [`notch_filter`](#notch_filter) — Apply a notch (band-reject) filter to a track, attenuating frequencies near center_hz.
- [`paste_region`](#paste_region) — Paste the clipboard audio (set by copy_region) into a track at a given offset.
- [`paulstretch`](#paulstretch) — Paulstretch: stretch a track or `range` to `factor` times its length as a smooth ambient pad.
- [`phaser`](#phaser) — Apply a phaser effect using an all-pass filter chain with LFO sweep.
- [`pitch_shift`](#pitch_shift) — Shift a track's pitch in semitones keeping its duration.
- [`plot_spectrum`](#plot_spectrum) — Compute the frequency spectrum of a track region and show the user a chart of it.
- [`punch_in`](#punch_in) — Replace a region of a track with audio from a file, in place.
- [`remove_clip`](#remove_clip) — Remove one clip from a track, leaving the other clips where they are.
- [`remove_effect`](#remove_effect) — Remove one effect, by index, from a track's chain, the master bus's (scope "master") or a bus's (scope "bus").
- [`remove_fillers`](#remove_fillers) — Find filler words in the session's transcript and, when asked, remove them and their audio in one undoable edit.
- [`remove_send`](#remove_send) — Stop routing a track to a bus.
- [`remove_track`](#remove_track) — Remove a track from the session.
- [`rename_track`](#rename_track) — Rename a track.
- [`render_final`](#render_final) — Render a session node to an audio file at the chosen path.
- [`render_preview`](#render_preview) — Render a session node to a WAV file in the project's preview cache and return its path.
- [`reorder_effects`](#reorder_effects) — Reorder a track's effect chain, the master bus's (scope "master") or a bus's (scope "bus").
- [`reorder_tracks`](#reorder_tracks) — Move a track to new_index; the tracks between shift by one, so indices change.
- [`repair_span`](#repair_span) — Interpolate a damaged span of up to 100 ms on a track, in session seconds.
- [`repeat_selection`](#repeat_selection) — Duplicate the audio region [start_sec, end_sec) on a track N additional times, appending copies after the original buffer.
- [`resample_track`](#resample_track) — Resample a track to a different sample rate using linear interpolation.
- [`reverb`](#reverb) — Apply Freeverb algorithmic reverb.
- [`reverse`](#reverse) — Reverse the sample order of a track, optionally within a sub-range.
- [`revert_to`](#revert_to) — Move the head back to an earlier node, such as a checkpoint before an edit the user wants to undo.
- [`select_region`](#select_region) — Resolve a description of a region into a concrete time range, using the session's transcript, a voice track's audio, or its tempo map.
- [`separate_stems`](#separate_stems) — Split `track` or a file (`path`) into vocals, drums, bass and other stems with Demucs, on this computer.
- [`set_clip_envelope`](#set_clip_envelope) — Replace the per-clip volume automation curve.
- [`set_effect_bypassed`](#set_effect_bypassed) — Bypass or re-enable one effect on a track, on the master bus (scope "master") or on a bus (scope "bus") without removing it, so its settings survive an A/B.
- [`set_effect_params`](#set_effect_params) — Change an effect's parameters in place, on a track, on the master bus (scope "master") or on a bus (scope "bus").
- [`set_pan`](#set_pan) — Set the stereo pan of a track.
- [`set_send`](#set_send) — Route a copy of a track to a bus at the given level.
- [`set_sync_lock`](#set_sync_lock) — Turn sync-lock on or off.
- [`set_track_gain`](#set_track_gain) — Set a track's gain in decibels (absolute, not additive).
- [`silence_finder`](#silence_finder) — Analyse a track and return the time ranges of silent regions.
- [`silence_region`](#silence_region) — Zero out audio samples between start_sec and end_sec on a track.
- [`solo_track`](#solo_track) — Solo or un-solo a track.
- [`split_by_speaker`](#split_by_speaker) — Split one track into a separate track per speaker, given speaker segments in seconds.
- [`split_clip`](#split_clip) — Split a clip in two at a time position.
- [`stereo_to_mono`](#stereo_to_mono) — Convert a stereo (or multi-channel) track to mono by averaging all channels.
- [`stereo_widener`](#stereo_widener) — Widen or narrow the stereo field using M/S processing.
- [`storage_report`](#storage_report) — Report what this session is costing on disk.
- [`time_shift`](#time_shift) — Move a track's clips forward or backward in time.
- [`time_stretch`](#time_stretch) — Stretch or compress a track in time, keeping its pitch.
- [`transcribe`](#transcribe) — Transcribe speech to text on this computer and attach the words, with times, to the session as a new version, replacing the earlier transcript that cut_words, remove_fillers and select_region's `text` work from.
- [`transcript_to_markers`](#transcript_to_markers) — Add point markers at the stored transcript's segment or sentence starts, at the stored times (they follow edits that move, cut or stretch the track; align_to_beat leaves them stale).
- [`tremolo`](#tremolo) — Apply tremolo (LFO amplitude modulation).
- [`trim`](#trim) — Keep only the half-open sample range [start_sample, end_sample) of a track and discard the rest.
- [`truncate_silence`](#truncate_silence) — Find and remove silent regions in a track.
- [`vocal_reduction`](#vocal_reduction) — Reduce center-panned vocals using L-R channel subtraction (Karaoke effect).
- [`wah_wah`](#wah_wah) — Apply a wah-wah effect with an LFO-swept band-pass filter.

---

## `add_effect`

Add a non-destructive effect to a track's chain, to the master bus with scope "master", or to a bus with scope "bus" and its name. Unlike the destructive effect tools, the parameters stay editable afterwards — set_effect_params can change them without re-running anything, because the effect is applied at render rather than baked into a new file. A track's effects apply in chain order, after track gain and volume automation and before pan. The master bus is where every track is summed, after sends: use scope "master" for a limiter, a filter or a gain on the whole mix, for example "a limiter on the master at -1 dB". It stays live when a track is edited later, which a mix rendered into a new track with mix_to_new_track does not, so prefer it to mixing down. A bus (from create_bus) processes what tracks send it with set_send, so an effect on a bus nothing sends to is not heard. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `bus` | string | no | Name of the bus to edit, as given to create_bus. Required when scope is "bus". The id create_bus returned works too, and is the only way to pick between two buses that share a name. |
| `kind` | string | yes | Effect kind, e.g. gain, limiter, low_pass_filter, high_pass_filter, notch_filter. |
| `params` | object | no | Parameter names by kind: gain: db; limiter: ceiling_db, release_ms; low_pass_filter: cutoff_hz; high_pass_filter: cutoff_hz; notch_filter: center_hz, q. Other names are refused; omitted ones use defaults. |
| `position` | integer | no | Index in the chain. Appended to the end when omitted. |
| `scope` | one of `track`, `master`, `bus` | no | Which chain to edit. "track" (the default when `track` is given) is one track's chain. "master" is the master bus, where every track is summed: an effect there processes the whole mix, and keeps processing it when a track is edited later. "bus" (the default when `bus` is given) is a bus made with create_bus. Omit `track` when scope is "master" or "bus". |
| `track` | integer | no | Zero-based track index. Required unless scope is "master" or "bus". |

## `add_markers`

Add markers/regions: `markers`, or one every `every` s from `from` (0) up to and including `to` (session end), named `name` with \{n\}=1,2,... Max 500.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `every` | number | no |  |
| `from` | number | no |  |
| `markers` | array of object | no |  |
| `name` | string | no |  |
| `to` | number | no |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `add_track`

Append a new empty track to the current session. Returns the new session node id and the new track's index. The track contributes silence until a clip is loaded onto it.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `name` | string | no |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `align_end_to_end`

Place tracks one after another in the order given: the first stays put, and each next track moves, clips and spacing together, to start where the previous one ends. Other tracks stay. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `gap_sec` | number | no | Silence between tracks. Default 0. |
| `tracks` | array of integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `align_to_beat`

Warp a track in time so the beats at source_beats land on beat_grid, without changing its pitch. Use it to fix drifting timing or to conform a performance to a click. Get source_beats from analyze_track. The two arrays must be the same length — a mismatch is an error rather than a partial warp. Each segment between consecutive beats is stretched by its own ratio in a single pass, so there is no seam at the beats. This rewrites the track's audio and appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `beat_grid` | array of number | yes | Where those beats should end up, in seconds. Must have the same number of entries as source_beats. |
| `source_beats` | array of number | yes | Where the beats are now, in seconds from the start of the track. Get these from analyze_track. |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `analyze_track`

Analyse a track in the session, or an audio file, and return BPM, key, beat grid, downbeats, sections, an RMS curve (one bin per ~100 ms), and EBU R128 integrated loudness in LUFS. `sections` is one whole-track section, not detected sections; `downbeats` are assumed every 4th beat from the first beat (4/4), not detected. `bpm_alternatives` gives the half and double of `bpm` with confidences (low `bpm_confidence`: check by ear); `bpm` is null with no steady beat. Give `track` (its index in the session) to analyse a track as it sits on the timeline, before its gain and effects; give `path` only for a file that is not in the session. Pure Rust, no models. Music features use a mono downmix; LUFS uses the original channels.

_Read-only — never held for approval._

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `path` | string | no | An audio file outside the session. |
| `track` | integer | no | A track's index. |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `apply_diff`

Apply one or more SessionDiff specs to a parent node, producing one new sibling node per spec. All new nodes are written atomically: either every branch lands on disk or none do. Use to author N alternative takes in a single step.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `branches` | array of object | yes |  |
| `from_node` | string | yes | hex node id of parent |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `apply_recipe`

Replay an exported edit chain. Every step is checked before any of them runs: if a step cannot be replayed the whole recipe is refused, naming the step, rather than half-applying it. Pass `source` to run the chain against different audio instead of the file it was recorded from. Pass `dry_run` to see what would happen without touching the session.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `dry_run` | boolean | no | Report the steps and any blockers without running them |
| `path` | string | yes | Recipe JSON to read |
| `source` | string | no | Optional audio file to run the chain against instead of the recorded one |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `audition_effect`

Hear what an effect would sound like on a track, on the master bus (scope "master") or on a bus (scope "bus") without applying it. Renders a few seconds of the session with the effect added to that chain and returns a WAV to play. Appends no session node, so there is nothing to undo — call `add_effect` with the same arguments to keep it. The audition includes gain, pan, mute, solo, sends and the master chain, so it sounds like the result will.

_Read-only — never held for approval._

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `at` | integer | no | Position in the chain; defaults to the end, as add_effect does. |
| `bus` | string | no | Name of the bus to edit, as given to create_bus. Required when scope is "bus". The id create_bus returned works too, and is the only way to pick between two buses that share a name. |
| `end_sec` | number | no | End of the region to hear |
| `kind` | string | yes | Effect kind, e.g. gain, limiter, low_pass_filter, high_pass_filter, notch_filter. |
| `params` | object | no | Parameter names by kind, as add_effect takes them: gain: db; limiter: ceiling_db, release_ms; low_pass_filter: cutoff_hz; high_pass_filter: cutoff_hz; notch_filter: center_hz, q. Other names are refused. |
| `scope` | one of `track`, `master`, `bus` | no | Which chain to edit. "track" (the default when `track` is given) is one track's chain. "master" is the master bus, where every track is summed: an effect there processes the whole mix, and keeps processing it when a track is edited later. "bus" (the default when `bus` is given) is a bus made with create_bus. Omit `track` when scope is "master" or "bus". |
| `start_sec` | number | no | Start of the region to hear |
| `track` | integer | no | Zero-based track index. Required unless scope is "master" or "bus". |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `batch_apply`

Run an exported edit chain across every audio file in a folder. Each file becomes its own project with its own history — a batch is not one giant session. Every file is attempted even if an earlier one fails, and the report says what succeeded, what refused, and why. Optionally renders each result. output_dir (default: input_dir, beside the originals) holds the projects and renders; a render that would land on an input file refuses the batch up front, so set output_dir to another folder.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `input_dir` | string | yes | Folder of audio to process |
| `output_dir` | string | no | Where the per-file projects and renders go. Defaults to input_dir, beside the originals. |
| `recipe_path` | string | yes | Recipe JSON from export_recipe |
| `render_format` | one of `wav`, `aiff`, `flac`, `mp3`, `ogg` | no | Also render each result to this format, in output_dir under the input's name (take1.wav to take1.mp3). |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `change_speed`

Resample a track to change playback speed without pitch preservation. factor > 1 speeds up (shorter duration), factor \< 1 slows down (longer). Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `factor` | number | yes | Speed multiplier, e.g. 2.0 = double speed |
| `track` | integer | yes |  |

## `click_removal`

Remove clicks and pops by detecting sample spikes (via median filter) and replacing them with interpolated values. threshold is the amplitude deviation that triggers detection. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `end_sec` | number | no |  |
| `start_sec` | number | no |  |
| `threshold` | number | no | Amplitude spike threshold (linear, 0..1 scale) |
| `track` | integer | yes |  |

## `compact_session`

Prune old history and delete the project's derived audio only it referenced, to reclaim disk. A file you loaded from outside the project is never deleted, only the undo steps that named it. This removes undo steps permanently — the nodes are gone, not archived. Reports what it would remove and changes nothing unless `apply` is true. The head's most recent `keep_last` nodes are never pruned, so ordinary undo keeps working; what goes is the tail beyond that and any abandoned branches. Disk usually needs no action: audio no node references is removed when the project is opened, and once a project's derived audio passes 2 GiB, audio only undo history holds is swept automatically in the background, oldest first — but only files that replaying their edits rebuilds, and undoing back to one rebuilds it, so undo keeps working. Use this for the audio that cannot be swept that way, or to drop history on purpose. Run `storage_report` first to see what is actually using the space.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `apply` | boolean | no | True to actually prune. Omit to see what would go without doing it. |
| `keep_last` | integer | no | How many recent nodes on the head's chain to keep. Default 20. |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `compare_nodes`

Compute the structural diff between two session nodes. Returns a `SessionDiff` JSON object with `added`, `removed`, and `modified` arrays of operations; each op identifies its target (track id, effect index, etc.) so callers can detect overlaps. Read-only.

_Read-only — never held for approval._

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `a` | string | yes | hex id of base node |
| `b` | string | yes | hex id of target node |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `compressor`

Apply dynamic compression to a track using an envelope follower. Reduces the gain of loud passages above a threshold by a given ratio. Supports configurable attack/release times and optional makeup gain. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `attack_ms` | number | yes |  |
| `makeup_db` | number | no |  |
| `ratio` | number | yes |  |
| `release_ms` | number | yes |  |
| `threshold_db` | number | yes |  |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `copy_region`

Copy a time range from a track into the in-memory clipboard. Does not modify the session graph. Use paste_region to insert it.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `range` | object | no |  |
| `track` | integer | yes | Zero-based track index |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `create_bus`

Create an effects bus. Tracks send a scaled copy of themselves to a bus with `set_send`, the bus processes that sum, and the result is added to the master mix. Use this for one chain of effects fed by several tracks, rather than the same effect applied destructively to each. A new bus has no effects: add them with `add_effect` (scope "bus", bus = this name). Returns the bus id. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `name` | string | yes | e.g. "Reverb" |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `crossfade`

Crossfade two overlapping clips on one or two tracks over their shared session interval. Replaces both clip envelopes with editable curves; does not move clips or render audio. Equal-power default; equal-gain for correlated material. Position clips to overlap first. Endpoints use the lane's -60 dB floor.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `curve` | one of `equal_power`, `equal_gain` | no |  |
| `from_clip` | integer | yes |  |
| `from_track` | integer | yes |  |
| `to_clip` | integer | yes |  |
| `to_track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `cut_range`

Remove [start_sample, end_sample) from a track and shift the rest left. Appends a new session node parented to the current head.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `end_sample` | integer | yes |  |
| `snap_to_zero_crossing` | boolean | no |  |
| `start_sample` | integer | yes |  |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `cut_words`

Delete a span of transcribed words and the audio underneath it, closing the gap. Indices are into the session's transcript, as returned by `transcribe`. The remaining word timings are shifted so they still line up with the audio, and the whole thing is one undoable node. Requires a transcript, and cuts its track.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `from_word` | integer | yes | First word to remove |
| `to_word` | integer | yes | One past the last word to remove |
| `track` | integer | no | Track the transcript describes. Defaults to the transcript's track; another is refused. Needed after a file transcript. |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `de_esser`

Reduce harsh sibilant 's' and 'sh' sounds. frequency_hz sets where sibilance detection begins (default 7000Hz); threshold_db is the compression trigger level. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `end_sec` | number | no |  |
| `frequency_hz` | number | no |  |
| `start_sec` | number | no |  |
| `threshold_db` | number | yes | Detection threshold in dBFS (e.g. -20) |
| `track` | integer | yes |  |

## `declip`

Reconstruct clipped peaks on a track with cubic interpolation. Set threshold_dbfs to the clipping level (default -0.01 dBFS, near full scale). Reports same-sign runs per channel, found and repaired; runs without clean edges are left alone. Unclipped audio is kept byte-identical. Restored peaks above full scale apply a shared gain (gain_db) to avoid re-clipping in PCM. Changed audio appends a new node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `threshold_dbfs` | number | no |  |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `delete_markers`

Delete markers by `ids` (find_markers) or by filter, not both: `name` is part of a name, any case; `from`/`to` take only labels wholly inside that range. Undo restores them.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `from` | number | no |  |
| `ids` | array of string | no |  |
| `name` | string | no |  |
| `to` | number | no |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `diarize`

Find who spoke when, on this computer. Returns speaker turns [start_sec, end_sec, "speaker_N"] (numbered by who speaks first) and changes nothing; pass them to split_by_speaker as segments to give each voice a track. Give `track` (session seconds) or `path` (a file's own). If the user said how many people speak, pass `num_speakers`: it is the best way to improve the result; else the count is estimated, bounded by `min_speakers` and `max_speakers`. Sound-alike voices can merge, and overlapping speech goes to one speaker. Needs the speaker model the user downloads once; if the call says the model or runtime is missing, tell the user and stop, and do not try to install anything. CPU, about a third of the audio's length; cancellable.

_Read-only — never held for approval._

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `max_speakers` | integer | no | At most this many speakers. |
| `min_speakers` | integer | no | At least this many speakers. |
| `num_speakers` | integer | no | Exactly this many speakers, when the user said. |
| `path` | string | no | An audio file that is not in the session. |
| `track` | integer | no | Index of a track in the session. |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `distortion`

Apply soft-clip distortion (tanh waveshaper) followed by a tone filter. drive > 1 increases gain before clipping; tone (0=dark, 1=bright) controls the output filter. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `drive` | number | no | Pre-gain multiplier (1=clean, 10=heavy) |
| `tone` | number | no | Tone brightness 0..1 |
| `track` | integer | yes |  |

## `duck_under_speech`

Drop a music track under the speech and bring it back in the gaps. Keyed on the transcript when there is one; otherwise pass voice_tracks and it keys on where those tracks' audio has voiced (pitched) sound, so a breath, click or hiss does not trigger a duck. Either way it can duck slightly before a line starts, which a live sidechain cannot, and it writes an ordinary volume-automation curve on the music track, so the result is visible and editable rather than a black box.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `attack_ms` | number | no | Time to drop. Default 120 ms. |
| `duck_db` | number | no | How far to drop, in dB. Default -12. |
| `join_gap_sec` | number | no | Speech gaps shorter than this do not un-duck. Default 1 s. |
| `music_track` | integer | yes | Track to duck |
| `pre_roll_ms` | number | no | Start ducking this long before a line. Default 150 ms. |
| `release_ms` | number | no | Time to recover. Default 400 ms. |
| `voice_tracks` | array of integer | no | Track(s) with the speech; needed when the session has no transcript. Key the ducking on where their audio has voiced sound instead of on the transcript. The voice alone: a track with music in it reads as speech throughout, and loud low rumble, or a fan that runs for part of the track, reads as speech while it lasts. |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `duplicate_track`

Create an exact copy of a track (same clips, gain, pan, effects). The duplicate is appended after all existing tracks. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `track` | integer | yes |  |

## `echo`

Echo: delay_ms + decay (0..1), or taps [[delay_ms, gain], ...] with feedback (0..0.65). Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `decay` | number | no |  |
| `delay_ms` | number | no |  |
| `end_sec` | number | no |  |
| `feedback` | number | no |  |
| `start_sec` | number | no |  |
| `taps` | array of array | no |  |
| `track` | integer | yes |  |

## `edit_at_markers`

Edit the audio under markers/regions, named or by id (find_markers). cut: remove and close the gap (as cut_range; sync-lock and labels follow). delete: remove, leave a gap. silence: zero (as silence_region). split: cut clips at the marker's edges. join: make the clips under it one (as join_clips). A point marker needs width seconds, except for split. All markers = one undo step; any problem changes nothing.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `action` | one of `cut`, `delete`, `silence`, `split`, `join` | yes |  |
| `markers` | array of string | yes | Marker names (whole, any case) or ids |
| `track` | integer | yes |  |
| `width` | number | no | Seconds a point marker spans |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `edit_markers`

Rename, move or resize markers by id (find_markers). `time` moves (a region keeps its length); `start`/`end` set a region's edges. All or nothing.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `edits` | array of object | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `eq`

EQ a track with biquad bands. Each band: freq_hz, gain_db, optional Q (default 1.0; 0.707 for shelves), optional type peak (default), low_shelf or high_shelf. Or graphic instead: 10 gains (dB) for octaves 31.5 Hz-16 kHz. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `bands` | array of object | no |  |
| `graphic` | array of number | no |  |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `export_labels`

Export markers and regions as Audacity label text, Podlove chapters JSON or a CUE sheet (at most 99 tracks). Chapters are sorted, a region at its start. Writes no file; returns the text.

_Read-only — never held for approval._

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `file_name` | string | no | cue only: the audio file it names |
| `format` | one of `audacity`, `podlove_json`, `cue` | no |  |

## `export_multiple`

Export selected tracks (or regions) as individual WAV files to a directory. Does not modify the session. Returns list of exported file paths.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `format` | one of `wav` | no |  |
| `output_dir` | string | yes | Directory to write exported files into |
| `regions` | boolean | no | Instead of track_indices: one file per region marker, each its span of the full mix |
| `track_indices` | array of integer | no | Indices of tracks to export |

## `export_recipe`

Export this session's edit chain — every tool and its parameters, in order — to a JSON file with no audio in it. The result can be reviewed by eye and replayed against the same source to reproduce it exactly, or against different audio. Steps that cannot be replayed (ML models) are marked, and the file says so before anyone runs it.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `name` | string | no | Optional human name for the chain |
| `out_path` | string | yes | Where to write the recipe JSON |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `export_transcript`

Export the stored transcript as SRT, WebVTT, or plain text. Times are session seconds for a track and follow edits that move, cut or stretch it; align_to_beat leaves them stale. Writes a file, never inside .audiograph; call transcribe first.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `format` | one of `srt`, `vtt`, `txt` | no |  |
| `max_chars_per_line` | integer | no | Maximum Unicode characters per caption line; segments normally contain at most two lines |
| `max_cue_sec` | number | no | Maximum segment duration, unless one stored word alone exceeds it |
| `out_path` | string | yes | Destination, relative to the project directory or absolute |
| `pause_sec` | number | no | Start a new segment after a pause of at least this many seconds |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `fade`

Apply a fade-in or fade-out to a time range of a track. Requires a range (start_sec, end_sec). Kind defaults to 'out'; curve to 'linear'. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `curve` | one of `linear`, `exponential`, `logarithmic`, `s_curve` | no | Gain at t: linear t, exponential t*t, logarithmic sqrt(t), s_curve t*t*(3-2*t). Fade-out uses the same curve at 1-t. |
| `kind` | one of `in`, `out` | no |  |
| `range` | object | no |  |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `find_markers`

Find markers/regions by name and/or time range, in time order, with the ids edit_markers and delete_markers take. Read-only; paged.

_Read-only — never held for approval._

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `from` | number | no | Seconds; overlapping regions count |
| `limit` | integer | no |  |
| `name` | string | no | Part of a name, any case |
| `offset` | integer | no |  |
| `to` | number | no |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `fork_node`

Branch the session DAG at the given node id (defaults to the current head when `from` is omitted). Sets head to that node so subsequent mutating tools form a new branch parented off it. Returns the branch-point node id.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `from` | string | no | hex node id; defaults to current head |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `gain`

Apply a constant gain in decibels to a track. Composes additively with any existing track gain. Appends a new session node parented to the current head.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `db` | number | yes |  |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `generate_chirp`

Generate a linear or logarithmic frequency sweep and add it as a new track. Frequencies are in Hz; duration is in seconds.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `amplitude` | number | no | Peak amplitude from 0 to 1 |
| `duration_sec` | number | yes | Sweep duration in seconds (max 600, less above 96 kHz); sample count rounds to the nearest frame |
| `end_frequency_hz` | number | yes | Sweep end frequency in Hz; must be below Nyquist |
| `method` | one of `linear`, `logarithmic` | no | Sweep shape |
| `start_frequency_hz` | number | yes | Sweep start frequency in Hz; must be below Nyquist |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `generate_click_track`

Generate a percussive click track. Supply a BPM or a track to detect tempo from, not both. Give exactly one of bars or duration_sec; duration_sec includes offset_sec. Downbeats are accented every beats_per_bar beats. Returns the new track index. BPM must be positive and at most 6000; clip length is at most 600 seconds (less above 96 kHz).

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `amplitude` | number | no | Downbeat peak amplitude, 0..1. |
| `bars` | integer | no | Number of bars to generate (positive). |
| `beats_per_bar` | integer | no | Beats in each bar, 1..32. |
| `bpm` | number | no | Explicit tempo in beats per minute; give either bpm or track, not both. |
| `duration_sec` | number | no | Total clip duration including the offset (seconds, >0 and \<=600, less above 96 kHz). |
| `offset_sec` | number | no | Initial silence before the first click, in seconds. |
| `track` | integer | no | Track index to measure tempo from when bpm is absent. |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `generate_dtmf`

Generate standard dual-tone multifrequency keypad audio and add it as a new track.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `amplitude` | number | no | Peak combined tone amplitude from 0 to 1 |
| `digits` | string | yes | One or more keypad symbols: 0-9, *, #, or A-D |
| `gap_duration_sec` | number | no | Silence between tones, in seconds (0 for none) |
| `tone_duration_sec` | number | no | Duration of each tone in seconds (minimum 40 ms; total up to 600 s, less above 96 kHz) |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `generate_noise`

Generate a noise track (white, pink, or brown/Brownian noise) and add it as a new track.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `amplitude` | number | no |  |
| `duration_sec` | number | yes |  |
| `noise_type` | one of `white`, `pink`, `brown` | no |  |

## `generate_tone`

Synthesize a tone (sine, square, sawtooth, or triangle wave) and add it as a new track. Returns the new track index.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `amplitude` | number | no | Peak amplitude 0..1 |
| `duration_sec` | number | yes | Duration in seconds |
| `frequency_hz` | number | yes | Tone frequency in Hz |
| `waveform` | one of `sine`, `square`, `sawtooth`, `triangle` | no |  |

## `high_pass_filter`

Apply a Butterworth high-pass filter to a track, removing frequencies below cutoff_hz. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `cutoff_hz` | number | yes |  |
| `end_sec` | number | no |  |
| `start_sec` | number | no |  |
| `track` | integer | yes |  |

## `import_labels`

Import Audacity-format label text into the session as annotations. Format: each line is 'start_sec TAB end_sec TAB name'. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `labels_text` | string | yes | Label file content in Audacity format |

## `insert_silence`

Insert a region of silence at a time offset in a track. Extends the track length by `duration` seconds. With sync-lock on (see `set_sync_lock`) the gap opens on every other track too, so the tracks stay aligned: the call then moves clips on tracks it does not name, and a clip that straddles `at` is split in two. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `at` | number | yes | Offset in seconds where silence is inserted |
| `duration` | number | yes | Duration of silence in seconds |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `invert`

Invert (negate) audio polarity on a track, optionally within a time range. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `end_sec` | number | no | End of invert region in seconds (exclusive). Omit to invert to end of track. |
| `start_sec` | number | no | Start of invert region in seconds (inclusive). Omit to start at 0. |
| `track` | integer | yes | Zero-based track index |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `join_clips`

Join adjacent clips of one track into one clip. Back-to-back clips of the same source file merge with nothing rendered; any other join (a gap, a jump in the file) is rendered into a new file, and the result says so. Joins first_clip and the next clip, or the run to last_clip. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `first_clip` | integer | yes |  |
| `last_clip` | integer | no | Last clip of the run, inclusive. Default first_clip + 1. |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `label`

Place a named marker or region label in the session at the current head. Provide `time` for a point marker or `start`+`end` for a region. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `end` | number | no | Region end in seconds |
| `name` | string | yes | Display name for the label |
| `start` | number | no | Region start in seconds |
| `time` | number | no | Marker position in seconds (point marker) |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `leveler`

Apply dynamic leveling: normalise each short window to a target RMS level. Reduces variation between loud and quiet passages. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `end_sec` | number | no |  |
| `start_sec` | number | no |  |
| `target_db` | number | yes | Target RMS level in dBFS (e.g. -18) |
| `track` | integer | yes |  |

## `limiter`

Peak limiter: turns the gain down just enough that no sample exceeds ceiling_db, then lets it recover smoothly over release_ms. Transients are tamed without the harmonic distortion of hard clipping, and all channels share one gain so the stereo image holds. Zero latency; the ceiling is a sample-peak ceiling, not an inter-sample true-peak one. Prevents digital clipping. This edit is baked into one track's audio; to limit the whole mix, and keep it limited as tracks change, use add_effect with scope "master" instead. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `ceiling_db` | number | yes | Maximum peak level in dBFS (e.g. -1.0) |
| `end_sec` | number | no |  |
| `release_ms` | number | no | How long the gain takes to recover after a peak, in milliseconds. Default 80. Shorter keeps the level up but distorts bass more; longer is smoother but holds the level down for longer after each peak. |
| `start_sec` | number | no |  |
| `track` | integer | yes |  |

## `list_session`

List tracks, buses or markers a page at a time, in the session block's lines. Read-only.

_Read-only — never held for approval._

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `limit` | integer | no | Default and most: 100 |
| `offset` | integer | no |  |
| `what` | one of `tracks`, `buses`, `markers` | yes |  |

## `load`

Decode an audio file and add it to the session as a new track. Opens WAV, MP3, FLAC, Ogg Vorbis, Opus (mono or stereo), AIFF and Apple Lossless (ALAC) M4A everywhere, and AAC M4A on macOS and Windows; AAC M4A on Linux and multichannel Opus are not supported (ask the user to convert only those). With no current head this creates a fresh single-track session; otherwise the file is appended as a new track on the current head, leaving existing tracks intact. `name` names the new track (default: the file's name). Returns the new session node id, the new track's index, and the source's sample rate, length, and channel count.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `name` | string | no |  |
| `path` | string | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `low_pass_filter`

Apply a Butterworth low-pass filter to a track, removing frequencies above cutoff_hz. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `cutoff_hz` | number | yes |  |
| `end_sec` | number | no |  |
| `start_sec` | number | no |  |
| `track` | integer | yes |  |

## `measure`

Measure the mix, or one track as it plays (gain and effects included), over the whole thing or start_sec to end_sec. Reports integrated, momentary-max and short-term-max loudness (LUFS, EBU R128), loudness range (LU), sample and true peak, RMS, noise floor (quietest 0.5 s without digital silence), digital silence, clipping (count and first times) and speech-to-background contrast. check "acx" adds pass or fail with the measured value for ACX audiobook rules: RMS -23 to -18 dBFS, peak at most -3, noise floor at most -60, no digital silence. Read-only.

_Read-only — never held for approval._

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `check` | one of `acx` | no |  |
| `end_sec` | number | no |  |
| `max_clip_times` | integer | no | Clip times to list. Default 10. |
| `start_sec` | number | no |  |
| `track` | integer | no | Track index; omit for the mix. |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `mix_to_new_track`

Offline-render the selected tracks together and add the result as a new mixed track. track_indices selects which tracks to include. The result is a baked copy: it does not follow later edits to the tracks it came from. To put an effect such as a limiter on the whole mix, use add_effect with scope "master" instead of mixing down. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `name` | string | no | Name for the new track |
| `track_indices` | array of integer | yes | Indices of tracks to mix |

## `mono_to_stereo`

Convert a mono track to stereo by duplicating the channel to both L and R. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `track` | integer | yes |  |

## `move_clip`

Move one clip to a new start position within its track, leaving the other clips where they are. Use time_shift to move a whole track together. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `clip_index` | integer | yes |  |
| `start_sec` | number | yes | New start of the clip, in seconds from the top of the timeline. |
| `track` | integer | yes |  |

## `mute_all_tracks`

Mute or unmute every track at once. Solo is untouched. New node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `muted` | boolean | yes |  |

## `mute_track`

Mute or unmute a track. Muted tracks produce silence in the mix. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `muted` | boolean | yes |  |
| `track` | integer | yes |  |

## `name_node`

Set or replace the human-readable label on a session node. Metadata only; does NOT change the node id (which is content-hashed over state, not label).

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `label` | string | yes | new label; pass an empty string to clear |
| `node_id` | string | yes | hex id of the node to label |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `noise_gate`

Apply a noise gate: audio below threshold_db is silenced. attack_ms and release_ms control how fast the gate opens/closes. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `attack_ms` | number | no | Gate open time in ms |
| `end_sec` | number | no |  |
| `release_ms` | number | no | Gate close time in ms |
| `start_sec` | number | no |  |
| `threshold_db` | number | yes | Gate threshold in dBFS (e.g. -40) |
| `track` | integer | yes |  |

## `noise_reduction`

Denoise a track. It uses spectral subtraction with overlap-add; the first `noise_duration_sec` seconds of the clip are used as the noise profile. `strength` controls how aggressively noise is subtracted (default 0.85); `floor` sets the minimum fraction of the original magnitude retained to avoid musical-noise artefacts (default 0.05). To learn the noise from somewhere else, pass `noise_from` and `noise_to` (seconds on the track's timeline, both together; `noise_duration_sec` is then not needed) and optionally `noise_track` (another track at the same sample rate, e.g. separately recorded room tone; default: the track itself). The range must be at least 2048 frames long. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `floor` | number | no |  |
| `noise_duration_sec` | number | no |  |
| `noise_from` | number | no |  |
| `noise_to` | number | no |  |
| `noise_track` | integer | no |  |
| `strength` | number | no |  |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `normalize`

Scan a track for its peak amplitude and set its gain so the peak equals target_dbfs. The source file is not rewritten; the engine applies the gain at render time. Appends a new session node parented to the current head.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `target_dbfs` | number | yes |  |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `normalize_loudness`

Set a track's gain so its integrated loudness (EBU R128) reaches target_lufs. Use this rather than `normalize` for delivery: -14 LUFS for Spotify and YouTube, -16 for Apple Podcasts, -23 for broadcast. Peak normalisation cannot match perceived loudness between files. If the gain needed would push peaks above true_peak_ceiling_db (default -1 dBFS), it is capped there instead of clipping, and the result reports the shortfall in `achieved_lufs` and `shortfall_db` — run `limiter` first if you need to close it. The source file is not rewritten; the engine applies the gain at render time.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `preset` | one of `spotify`, `youtube`, `apple_podcasts`, `broadcast` | no | A delivery target by name instead of a number: spotify/youtube = -14 LUFS, apple_podcasts = -16, broadcast = -23. |
| `target_lufs` | number | no | e.g. -14 for streaming, -23 for broadcast. Omit when `preset` is given. |
| `track` | integer | yes |  |
| `true_peak_ceiling_db` | number | no | Peak ceiling in dBFS; gain is capped to respect it. Default -1.0 |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `notch_filter`

Apply a notch (band-reject) filter to a track, attenuating frequencies near center_hz. q controls the width: higher Q = narrower notch. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `center_hz` | number | yes | Center frequency to reject in Hz |
| `end_sec` | number | no |  |
| `q` | number | yes | Quality factor (sharpness); typical range 0.5..30 |
| `start_sec` | number | no |  |
| `track` | integer | yes |  |

## `paste_region`

Paste the clipboard audio (set by copy_region) into a track at a given offset. The clipboard audio is spliced in; samples after the insertion point are shifted right. With sync-lock on (see `set_sync_lock`) the gap opens on every other track too, so the tracks stay aligned: the call then moves clips on tracks it does not name, and a clip that straddles the insertion point is split in two. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `at` | number | yes | Insertion point in seconds; past the end appends |
| `track` | integer | yes | Zero-based track index |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `paulstretch`

Paulstretch: stretch a track or `range` to `factor` times its length as a smooth ambient pad. Keeps the pitch, drops the attacks. factor 1 to 50; window_sec 0.02 to 5 (default 0.25; longer is smoother); same seed, same sound. Result at most 1200 s. With sync-lock on, a range opens the added time on every track. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `factor` | number | yes |  |
| `range` | object | no |  |
| `seed` | integer | no |  |
| `track` | integer | yes |  |
| `window_sec` | number | no |  |

## `phaser`

Apply a phaser effect using an all-pass filter chain with LFO sweep. rate_hz controls LFO speed; depth is the wet blend; stages sets the filter chain length (2-12). Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `depth` | number | no |  |
| `rate_hz` | number | no |  |
| `stages` | integer | no |  |
| `track` | integer | yes |  |

## `pitch_shift`

Shift a track's pitch in semitones keeping its duration. +12 is one octave up, -12 one octave down; the range is +/-48. Set `preserve_formants` for voices: the vocal tract's resonances stay put while the harmonics move, so it sounds like the same person singing higher, not a chipmunk or giant. Leave it off for instruments. Most reliable within about a fifth. Phase vocoder: attacks are kept, dense material can sound slightly phasey. `end_semitones` ramps the shift linearly in semitones along the input from `semitones` to it, for a glide; `range` limits the edit to a span. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `end_semitones` | number | no |  |
| `preserve_formants` | boolean | no |  |
| `range` | object | no |  |
| `semitones` | number | yes |  |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `plot_spectrum`

Compute the frequency spectrum of a track region and show the user a chart of it. Returns the analysis you need as numbers: peak frequency and level, energy per band (sub/bass/low_mid/mid/high_mid/air) in dBFS, spectral centroid (brightness), 85% rolloff, and the noise floor. Use these to decide on EQ moves. Does not modify audio.

_Read-only — never held for approval._

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `end_sec` | number | yes | Region end in seconds |
| `start_sec` | number | yes | Region start in seconds |
| `track` | integer | yes |  |

## `punch_in`

Replace a region of a track with audio from a file, in place. The region's length is unchanged, so everything after the punch stays where it was — this is how a misread line gets fixed without re-recording the take or shifting the rest of the session. A take longer than the region is trimmed; a shorter one is padded with silence, and the tool reports which happened. Appends one undoable node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `end_sec` | number | yes | End of the punch region |
| `start_sec` | number | yes | Start of the punch region |
| `take_path` | string | yes | Audio file holding the retake, e.g. what stop_recording wrote. |
| `track` | integer | yes | Zero-based track index |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `remove_clip`

Remove one clip from a track, leaving the other clips where they are. The gap it leaves is silence — this does not close up the timeline. Use remove_track to drop a whole track. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `clip_index` | integer | yes |  |
| `track` | integer | yes |  |

## `remove_effect`

Remove one effect, by index, from a track's chain, the master bus's (scope "master") or a bus's (scope "bus"). The rest keep their order. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `bus` | string | no | Name of the bus to edit, as given to create_bus. Required when scope is "bus". The id create_bus returned works too, and is the only way to pick between two buses that share a name. |
| `effect_index` | integer | yes |  |
| `scope` | one of `track`, `master`, `bus` | no | Which chain to edit. "track" (the default when `track` is given) is one track's chain. "master" is the master bus, where every track is summed: an effect there processes the whole mix, and keeps processing it when a track is edited later. "bus" (the default when `bus` is given) is a bus made with create_bus. Omit `track` when scope is "master" or "bus". |
| `track` | integer | no | Zero-based track index. Required unless scope is "master" or "bus". |

## `remove_fillers`

Find filler words in the session's transcript and, when asked, remove them and their audio in one undoable edit. Reports by default without changing anything: this is a destructive edit across a whole track, so it says what it found and waits. Removes hesitations (um, uh, er) wherever they appear, but discourse markers (like, actually) only where they stand alone between pauses — speech with every hesitation stripped sounds rushed. Leaves a short pause where each filler was so the result does not sound spliced. Cuts the transcript's track.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `apply` | boolean | no | Remove them. Omit to report what would be removed without touching the session. |
| `keep_gap_ms` | number | no | Pause to leave where each filler was, in milliseconds. Default 80. |
| `track` | integer | no | Track the transcript describes. Defaults to the transcript's track; another is refused. Needed after a file transcript. |
| `words` | array of string | no | Replaces the built-in list. Fillers are language- and speaker-specific. |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `remove_send`

Stop routing a track to a bus. The track keeps going to the master mix. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `bus_id` | string | yes |  |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `remove_track`

Remove a track from the session. Tracks at higher indices shift down by one. Returns the new session node id and the new track count.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `rename_track`

Rename a track. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `name` | string | yes |  |
| `track` | integer | yes |  |

## `render_final`

Render a session node to an audio file at the chosen path. wav and aiff are uncompressed, flac is lossless at about half the size, mp3 and ogg (Opus) are lossy: prefer flac when quality matters, mp3 for compatibility, ogg for size. bitrate_kbps: mp3 default 192, ogg 128 stereo. An out_path that is audio the project reads (a loaded file, or any file its history plays) is refused: choose another. range exports part of the session: for "the selection", pass the selection's seconds; ask if there is none.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `bitrate_kbps` | integer | no | MP3 or OGG target bitrate. MP3 is CBR, snapped to a valid Layer III rate; lossless formats ignore it. |
| `format` | one of `wav`, `aiff`, `flac`, `mp3`, `ogg` | yes |  |
| `markers_as_chapters` | boolean | no | Write markers as chapters. Off by default — a marker is a working annotation, and not every one is a chapter worth shipping. |
| `metadata` | object | no | Tags for the exported file. FLAC and OGG get Vorbis comments, MP3 gets ID3v2. WAV and AIFF carry none. Title, artist, album and year default to the project's own settings when not given here, so do not ask the user for them again if they have already set them on the project — pass a field only to override it for this one export. |
| `node_id` | string | yes |  |
| `out_path` | string | yes |  |
| `range` | array of number | no | [start, end] in session seconds. The end is exclusive; omit range for the whole session. |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `render_preview`

Render a session node to a WAV file in the project's preview cache and return its path. Does not create a new session node. Optional `range` is a [start_sample, end_sample) pair into the rendered output. The same node (and range) is rendered once and reused; the cache is size-capped, so an old preview may be rendered again.

_Read-only — never held for approval._

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `node_id` | string | yes |  |
| `range` | array of integer | no |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `reorder_effects`

Reorder a track's effect chain, the master bus's (scope "master") or a bus's (scope "bus"). `order` is the new sequence given as indices into the current chain — [2, 0, 1] moves the third effect to the front. Order matters: a compressor before an EQ is a different sound from one after it. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `bus` | string | no | Name of the bus to edit, as given to create_bus. Required when scope is "bus". The id create_bus returned works too, and is the only way to pick between two buses that share a name. |
| `order` | array of integer | yes | A permutation of the current indices. Must list every effect exactly once. |
| `scope` | one of `track`, `master`, `bus` | no | Which chain to edit. "track" (the default when `track` is given) is one track's chain. "master" is the master bus, where every track is summed: an effect there processes the whole mix, and keeps processing it when a track is edited later. "bus" (the default when `bus` is given) is a bus made with create_bus. Omit `track` when scope is "master" or "bus". |
| `track` | integer | no | Zero-based track index. Required unless scope is "master" or "bus". |

## `reorder_tracks`

Move a track to new_index; the tracks between shift by one, so indices change.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `new_index` | integer | yes |  |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `repair_span`

Interpolate a damaged span of up to 100 ms on a track, in session seconds. Uses bidirectional tonal prediction, or bounded cubic interpolation when prediction is unstable. Needs two clean samples on each side. Preserves duration and channels and appends a new node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `end_sec` | number | yes |  |
| `start_sec` | number | yes |  |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `repeat_selection`

Duplicate the audio region [start_sec, end_sec) on a track N additional times, appending copies after the original buffer. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `end_sec` | number | yes | End of region to repeat in seconds (exclusive) |
| `start_sec` | number | yes | Start of region to repeat in seconds (inclusive) |
| `times` | integer | yes | Number of additional copies to append |
| `track` | integer | yes | Zero-based track index |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `resample_track`

Resample a track to a different sample rate using linear interpolation. Common rates: 22050, 44100, 48000, 96000. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `target_sample_rate` | integer | yes | Target sample rate in Hz (e.g. 44100, 48000) |
| `track` | integer | yes | Track index |

## `reverb`

Apply Freeverb algorithmic reverb. room_size (0-1) controls reverb length, damping (0-1) controls high-freq decay, wet (0-1) is the wet/dry blend. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `damping` | number | no | High-freq damping 0..1 |
| `end_sec` | number | no |  |
| `room_size` | number | no | Room size 0..1 |
| `start_sec` | number | no |  |
| `track` | integer | yes |  |
| `wet` | number | no | Wet mix 0..1 |

## `reverse`

Reverse the sample order of a track, optionally within a sub-range. If range is omitted, the entire track is reversed. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `range` | object | no |  |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `revert_to`

Move the head back to an earlier node, such as a checkpoint before an edit the user wants to undo. Nothing is deleted: every node after it is kept, so the user can come back to any of them.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `target` | string | yes | hex id of the node whose state to revert to |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `select_region`

Resolve a description of a region into a concrete time range, using the session's transcript, a voice track's audio, or its tempo map. Give exactly one of: `text` (a phrase to find in the transcript), `speech_passage` (1-based, or negative from the end — -1 is the last thing said), or `from_beat`/`to_beat`. `speech_passage` reads the transcript; with no transcript, pass `voice_tracks` and it finds the speech in those tracks' audio instead, so -1 is the last thing said on them. `text` always needs the transcript, because finding a phrase needs the words. Passages join across pauses shorter than `join_gap_sec`, as in `duck_under_speech`. Returns start_sec and end_sec for any tool that takes a range, and reports what it matched and what it keyed on (transcript, audio or tempo_map), so the choice can be checked before acting on it. Refuses rather than guessing when the description does not resolve.

_Read-only — never held for approval._

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `from_beat` | integer | no |  |
| `join_gap_sec` | number | no | For `speech_passage`: pauses shorter than this stay inside one passage. Default 1 s, as in `duck_under_speech`; pass the same value to both. |
| `occurrence` | integer | no | Which occurrence of `text`. Default 1. |
| `pad_sec` | number | no | Seconds of headroom either side. Default 0. |
| `speech_passage` | integer | no | A stretch of continuous speech. 1 is the first, -1 the last. |
| `text` | string | no | Phrase to find in the transcript, case-insensitive. |
| `to_beat` | integer | no |  |
| `voice_tracks` | array of integer | no | Track(s) with the speech, for `speech_passage` when the session has no transcript. Finds the passages where their audio has voiced (pitched) sound instead of in the transcript, so a breath, click or hiss is not a passage; not for `text` or a beat range. The voice alone: a track with music in it reads as speech throughout, and loud low rumble, or a fan that runs for part of the track, reads as speech while it lasts. The detector's thresholds were set on synthetic recordings and not yet checked on real takes, so check the range before a destructive edit. |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `separate_stems`

Split `track` or a file (`path`) into vocals, drums, bass and other stems with Demucs, on this computer. Writes four WAVs and returns their paths; the session is not changed, so `load` a stem to put it on a track. Stems are estimates. Needs the stem model the user downloads once in Settings → Account, and the ONNX Runtime; if the call says either is missing, tell the user and stop, and do not try to download, install or configure anything. CPU, about half the audio's length; cancellable.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `model` | one of `htdemucs` | no |  |
| `path` | string | no |  |
| `track` | integer | no |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `set_clip_envelope`

Replace the per-clip volume automation curve. Points are (time_sec, gain_db) pairs; the engine linearly interpolates between them at render time. An empty points array clears any existing envelope (unity gain).

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `clip_index` | integer | yes | Zero-based index of the clip within the track. |
| `points` | array of object | yes | Automation points sorted by time. Each point has time_sec (seconds from clip start) and gain_db. |
| `track_index` | integer | yes | Zero-based index of the target track. |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `set_effect_bypassed`

Bypass or re-enable one effect on a track, on the master bus (scope "master") or on a bus (scope "bus") without removing it, so its settings survive an A/B. A bypassed effect renders identically to one that is absent. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `bus` | string | no | Name of the bus to edit, as given to create_bus. Required when scope is "bus". The id create_bus returned works too, and is the only way to pick between two buses that share a name. |
| `bypassed` | boolean | yes |  |
| `effect_index` | integer | yes |  |
| `scope` | one of `track`, `master`, `bus` | no | Which chain to edit. "track" (the default when `track` is given) is one track's chain. "master" is the master bus, where every track is summed: an effect there processes the whole mix, and keeps processing it when a track is edited later. "bus" (the default when `bus` is given) is a bus made with create_bus. Omit `track` when scope is "master" or "bus". |
| `track` | integer | no | Zero-based track index. Required unless scope is "master" or "bus". |

## `set_effect_params`

Change an effect's parameters in place, on a track, on the master bus (scope "master") or on a bus (scope "bus"). This is what a non-destructive chain buys: the audio is not re-processed and nothing is re-rendered until you ask, so tweaking a cutoff costs nothing and is undoable like any other edit. Keys are merged into the existing parameters by default; pass replace=true to swap the object wholesale. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `bus` | string | no | Name of the bus to edit, as given to create_bus. Required when scope is "bus". The id create_bus returned works too, and is the only way to pick between two buses that share a name. |
| `effect_index` | integer | yes |  |
| `params` | object | yes | Parameters to change, named by the effect's kind: gain: db; limiter: ceiling_db, release_ms; low_pass_filter: cutoff_hz; high_pass_filter: cutoff_hz; notch_filter: center_hz, q. Other names are refused. |
| `replace` | boolean | no | Replace all parameters instead of merging. Default false. |
| `scope` | one of `track`, `master`, `bus` | no | Which chain to edit. "track" (the default when `track` is given) is one track's chain. "master" is the master bus, where every track is summed: an effect there processes the whole mix, and keeps processing it when a track is edited later. "bus" (the default when `bus` is given) is a bus made with create_bus. Omit `track` when scope is "master" or "bus". |
| `track` | integer | no | Zero-based track index. Required unless scope is "master" or "bus". |

## `set_pan`

Set the stereo pan of a track. -1.0 = full left, 0.0 = centre, 1.0 = full right. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `pan` | number | yes |  |
| `track` | integer | yes |  |

## `set_send`

Route a copy of a track to a bus at the given level. The track still reaches the master mix at full level — this adds a parallel copy, which is how a send differs from moving the track onto the bus. Setting the same track and bus again replaces the level; use a very low level or remove_send to undo. The tap is post-fader, so changing the track's gain changes what it sends. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `bus_id` | string | yes | id returned by create_bus |
| `level_db` | number | yes | Level of the copy in dB; 0 sends at full level, -12 is subtle |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `set_sync_lock`

Turn sync-lock on or off. With it on, an edit that shifts time on one track shifts every track, so a multitrack recording stays aligned — cutting a sentence from one speaker's track in an interview moves the other speaker's track by the same amount rather than desynchronising the conversation. Affects `cut_range`, `insert_silence`, `paste_region` and `paulstretch` with a range; each is still one undoable node covering every track it moved.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `enabled` | boolean | yes | True to keep tracks aligned through edits that shift time. |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `set_track_gain`

Set a track's gain in decibels (absolute, not additive). Replaces any prior gain on the track. Use `gain` for additive composition.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `db` | number | yes |  |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `silence_finder`

Analyse a track and return the time ranges of silent regions. Does not modify audio. Returns a list of \{start_sec, end_sec\} objects.

_Read-only — never held for approval._

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `min_silence_ms` | number | no |  |
| `threshold_db` | number | yes | Silence floor in dBFS |
| `track` | integer | yes |  |

## `silence_region`

Zero out audio samples between start_sec and end_sec on a track. Appends a new session node parented to the current head.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `end_sec` | number | yes | End of silence region in seconds (exclusive) |
| `start_sec` | number | yes | Start of silence region in seconds (inclusive) |
| `track` | integer | yes | Zero-based track index |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `solo_track`

Solo or un-solo a track. When any track is soloed, only soloed tracks play in the mix. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `solo` | boolean | yes |  |
| `track` | integer | yes |  |

## `split_by_speaker`

Split one track into a separate track per speaker, given speaker segments in seconds. Each speaker's track references the same audio, so combined playback is unchanged — what changes is that each voice can now be mixed, EQ'd and de-noised on its own. Audio no segment covers goes to an 'unassigned' track so nothing is lost, and overlapping segments are awarded to the first one listed and reported back. Replaces the source track in place. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `segments` | array of object | yes | Speaker turns. Overlaps are awarded to the earlier entry. |
| `track` | integer | yes | Index of the track to split |
| `unassigned_name` | string | no | Name for the track holding audio no segment covers (default 'unassigned') |

## `split_clip`

Split a clip in two at a time position. Both resulting clips reference the same source file with adjusted offsets. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `at_sec` | number | yes | Split position, seconds from track start |
| `clip_index` | integer | yes | Zero-based clip index |
| `snap_to_zero_crossing` | boolean | no |  |
| `track` | integer | yes |  |

## `stereo_to_mono`

Convert a stereo (or multi-channel) track to mono by averaging all channels. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `track` | integer | yes |  |

## `stereo_widener`

Widen or narrow the stereo field using M/S processing. width=0 collapses to mono, width=1 is original, width=2 doubles the stereo width. Requires stereo track. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `track` | integer | yes |  |
| `width` | number | no | Stereo width (0=mono, 1=original, 2=extra wide) |

## `storage_report`

Report what this session is costing on disk. Every destructive edit writes a new audio file. Splits the derived audio three ways: files the current head needs, files only older nodes need (what undo is holding onto), and files no node references at all, plus what the bounded preview cache is holding. Reads only — it deletes nothing. Audio no node references is removed when the project is opened, and once a project's derived audio passes 2 GiB, audio only undo history holds is swept automatically in the background, oldest first — but only files that replaying their edits rebuilds, and undoing back to one rebuilds it. Audio nothing can rebuild is never swept: `compact_session` reclaims that, at the cost of dropping undo history permanently.

_Read-only — never held for approval._

Takes no parameters.

## `time_shift`

Move a track's clips forward or backward in time. Positive offset_sec moves later, negative moves earlier (clamped to 0). Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `offset_sec` | number | yes | Seconds to shift (positive=later, negative=earlier) |
| `track` | integer | yes |  |

## `time_stretch`

Stretch or compress a track in time, keeping its pitch. factor=0.5 is 2x slower (twice as long), factor=2.0 is 2x faster (half as long). `preserve_formants` does nothing here (no frequency moves); it is accepted only to match `pitch_shift`. Phase vocoder: attacks are kept, dense material can sound slightly phasey, more so far from 1.0. Use `change_speed` when the pitch should move with the speed. `end_factor` ramps the factor linearly along the input from `factor` to it (both 0.1 to 10), for a tape-stop or a closing slow-down; `range` limits the edit to a span. What follows moves by the length gained or lost, on every track with sync-lock. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `end_factor` | number | no |  |
| `factor` | number | yes |  |
| `preserve_formants` | boolean | no |  |
| `range` | object | no |  |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `transcribe`

Transcribe speech to text on this computer and attach the words, with times, to the session as a new version, replacing the earlier transcript that cut_words, remove_fillers and select_region's `text` work from. Give `track` (word times are then session seconds) or `path` for a file that is not in the session (the file's times). The audio never leaves the computer. It needs the speech model the user downloads once in Settings → Account; if the call returns a message starting with a bracketed code, tell the user what it says and stop, and do not try to download, install or configure anything. Runs on the CPU, usually in under half the audio's length; the user can cancel. Returns [text, start_sec, end_sec] per word (the position is the word number cut_words takes), or for long audio sentence segments with word numbers.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `language` | string | no | ISO 639-1 code of the language spoken (en, de, fr, es, ...). Leave out to detect it. |
| `path` | string | no | An audio file that is not in the session. |
| `track` | integer | no | Index of a track in the session. |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `transcript_to_markers`

Add point markers at the stored transcript's segment or sentence starts, at the stored times (they follow edits that move, cut or stretch the track; align_to_beat leaves them stale). Appends one node, keeps annotations and audio, skips markers that already exist. File or unknown-source transcripts require an explicit offset_sec (zero is allowed). Run transcribe first.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `mode` | one of `segment`, `sentence` | no |  |
| `offset_sec` | number | no | Explicit signed offset in seconds for aligning source times with the timeline; required for file or unknown sources |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `tremolo`

Apply tremolo (LFO amplitude modulation). rate_hz controls oscillation speed; depth (0..1) controls modulation depth. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `depth` | number | no | Modulation depth 0..1 |
| `rate_hz` | number | no | LFO rate in Hz |
| `track` | integer | yes |  |

## `trim`

Keep only the half-open sample range [start_sample, end_sample) of a track and discard the rest. Appends a new session node parented to the current head.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `end_sample` | integer | yes |  |
| `snap_to_zero_crossing` | boolean | no |  |
| `start_sample` | integer | yes |  |
| `track` | integer | yes |  |

Unlisted parameters are rejected: the dispatcher validates against this schema before the tool runs.

## `truncate_silence`

Find and remove silent regions in a track. threshold_db is the silence floor; min_silence_ms is the minimum gap duration to remove. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `min_silence_ms` | number | no | Minimum silence duration to remove in ms |
| `threshold_db` | number | yes | Silence threshold in dBFS (e.g. -60) |
| `track` | integer | yes |  |

## `vocal_reduction`

Reduce center-panned vocals using L-R channel subtraction (Karaoke effect). Works on stereo tracks; results depend on how centrally the vocals are mixed. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `end_sec` | number | no |  |
| `start_sec` | number | no |  |
| `track` | integer | yes |  |

## `wah_wah`

Apply a wah-wah effect with an LFO-swept band-pass filter. Depth controls the sweep up to two octaves either side of base_freq_hz; resonance is the filter Q. Appends a new session node.

| Parameter | Type | Required | Notes |
|---|---|---|---|
| `base_freq_hz` | number | no | Centre frequency in Hz (200 to 5000) |
| `depth` | number | no | Sweep depth (0 to 1) |
| `rate_hz` | number | no | LFO rate in Hz (0.1 to 10) |
| `resonance` | number | no | Filter Q (0.1 to 10) |
| `track` | integer | yes |  |

