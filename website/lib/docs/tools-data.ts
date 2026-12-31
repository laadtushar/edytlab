import type { ReferenceArea } from "./reference";

/**
 * The agent's tools, as the Audio Tools Reference lists them.
 *
 * This is the one place a tool is documented. `/docs/tools` lists the
 * areas and every name; `/docs/tools/[area]` renders one area from this
 * array (`generateStaticParams` reads it), so a new tool is one entry here
 * and a new area is one more object: no page file to add.
 *
 * `crates/tools/tests/website_tool_docs.rs` reads this file as text and
 * holds its `name:` keys to exactly the tools the dispatcher registers,
 * each once. Keep a tool's key as `name` with its snake_case value quoted.
 */
export interface Tool {
  name: string;
  /** What a person might type to make the agent call it. */
  prompt: string;
  what: string;
  /** The fields of its result. */
  output: string;
  note?: string;
}

export interface ToolSection {
  title: string;
  tools: Tool[];
}

export type ToolArea = ReferenceArea<ToolSection>;

export const toolAreas: ToolArea[] = [
  {
    slug: "files-and-tracks",
    title: "Files, Tracks and Channels",
    summary: "Load audio, manage tracks, generate tones, noise, clicks, frequency sweeps and keypad signals, and convert between mono and stereo.",
    sections: [
      {
        title: "File and Track Management",
        tools: [
          {
            name: "load",
            prompt: 'load /path/to/file.wav',
            what: "Decode an audio file (WAV, MP3, FLAC, Ogg Vorbis, Opus, AIFF or Apple Lossless (ALAC) M4A everywhere, and M4A files with AAC audio on macOS and Windows) and create a new track in the session, named after the file unless a name is given.",
            output: "track_id, duration_sec",
          },
          {
            name: "add_track",
            prompt: 'add an empty track called "drums"',
            what: "Add a new empty track to the session.",
            output: "track_id",
          },
          {
            name: "remove_track",
            prompt: 'remove track 2',
            what: "Remove a track. Does not delete the source file on disk.",
            output: "node_id",
          },
          {
            name: "reorder_tracks",
            prompt: "move track 3 to the top",
            what: "Move a track to a new position in the track list. The tracks between shift by one, so later calls must use the new indices.",
            output: "node_id",
          },
          {
            name: "duplicate_track",
            prompt: "duplicate track 1",
            what: "Create an exact copy of a track (same clips, gain, pan, effects). The duplicate is appended after all existing tracks.",
            output: "node_id",
          },
          {
            name: "rename_track",
            prompt: "rename track 2 to \"guitar\"",
            what: "Rename a track.",
            output: "node_id",
          },
          {
            name: "mute_track",
            prompt: "mute track 3",
            what: "Mute or unmute a track. Muted tracks produce silence in the mix.",
            output: "node_id",
          },
          {
            name: "mute_all_tracks",
            prompt: "mute everything",
            what: "Mute or unmute every track in one call. Solo flags are left as they are.",
            output: "node_id",
          },
          {
            name: "solo_track",
            prompt: "solo the vocals",
            what: "Solo or un-solo a track. When any track is soloed, only soloed tracks play in the mix.",
            output: "node_id",
          },
          {
            name: "set_pan",
            prompt: "pan track 2 hard left",
            what: "Set the stereo pan of a track. -1.0 = full left, 0.0 = centre, 1.0 = full right.",
            output: "node_id",
          },
          {
            name: "time_shift",
            prompt: "move track 2 two seconds later",
            what: "Move a track's clips forward or backward in time. Positive offset_sec moves later, negative moves earlier (clamped to 0).",
            output: "node_id",
          },
          {
            name: "align_end_to_end",
            prompt: "put tracks 1, 2 and 3 one after another",
            what: "Place the given tracks one after another, in the order given: the first stays put, and each next track moves, clips and their spacing together, to start where the previous one ends. An optional gap_sec leaves silence between them. Other tracks do not move, and sync-lock, labels and the transcript are left alone, as with time_shift.",
            output: "node_id, moved",
          },
          {
            name: "mix_to_new_track",
            prompt: "mix tracks 1 and 2 into a new track",
            what: "Offline-render the selected tracks together and add the result as a new mixed track. track_indices selects which tracks to include. The new track is a copy: it does not follow later edits to the tracks it came from. To put an effect such as a limiter on the whole mix, use add_effect with scope \"master\" instead of mixing down.",
            output: "node_id, warnings (only when something was left out)",
          },
        ],
      },
      {
        title: "Generators",
        tools: [
          {
            name: "generate_click_track",
            prompt: "generate 8 bars of clicks at 120 BPM, with an accented downbeat",
            what: "Generate a sample-aligned click track with an accented downbeat. Give a BPM or a track to measure tempo from, beats per bar, a duration or bar count, and an optional offset before the first beat.",
            output: "node_id, track_index, duration_sec",
            note: "Works on an empty project. An explicit BPM takes precedence over the track's detected tempo. Duration includes the initial offset; bar count adds the offset before the requested bars.",
          },
          {
            name: "generate_chirp",
            prompt: "generate a 5-second logarithmic sweep from 100 Hz to 10 kHz",
            what: "Generate a linear or logarithmic frequency sweep at the session sample rate, with start and end frequencies, duration and peak amplitude.",
            output: "node_id, track_index, duration_sec",
            note: "Works on an empty project. Both frequencies must be positive and below half the sample rate.",
          },
          {
            name: "generate_dtmf",
            prompt: "generate keypad tones for 12#, with 0.1-second tones and 0.05-second gaps",
            what: "Generate dual-tone keypad signals for digits 0–9, *, # and A–D, with adjustable tone and gap durations and combined peak amplitude.",
            output: "node_id, track_index, duration_sec",
            note: "Works on an empty project. Letters are case-insensitive; tones must last at least 40 milliseconds. Gaps occur between tones, with no trailing gap. Short ramps soften tone boundaries.",
          },
          {
            name: "generate_tone",
            prompt: "generate a 440 Hz sine for 5 seconds",
            what: "Synthesize a tone (sine, square, sawtooth, or triangle wave) and add it as a new track.",
            output: "track index",
          },
          {
            name: "generate_noise",
            prompt: "generate 3 seconds of pink noise",
            what: "Generate a noise track (white, pink, or brown/Brownian noise) and add it as a new track.",
            output: "track index",
          },
        ],
      },
      {
        title: "Channel Layout",
        tools: [
          {
            name: "stereo_to_mono",
            prompt: "make track 1 mono",
            what: "Convert a stereo (or multi-channel) track to mono by averaging all channels.",
            output: "node_id",
          },
          {
            name: "mono_to_stereo",
            prompt: "make track 1 stereo",
            what: "Convert a mono track to stereo by duplicating the channel to both L and R.",
            output: "node_id",
          },
        ],
      },
    ],
  },
  {
    slug: "region-editing",
    title: "Region Editing",
    summary: "Cut, copy, paste, trim, split and move clips, with sync-lock for multitrack recordings.",
    sections: [
      {
        title: "Region Editing",
        tools: [
          {
            name: "cut_range",
            prompt: 'cut from 1:30 to 2:00 on track 1',
            what: "Remove a time range. Audio after the cut point shifts left.",
            output: "node_id, synced_tracks",
            note: "With sync-lock on, the same span comes out of every track so a multitrack recording stays aligned.",
          },
          {
            name: "set_sync_lock",
            prompt: "keep the tracks in sync when you cut",
            what: "Turn sync-lock on or off. With it on, an edit that shifts time on one track shifts every track. An interview is one track per speaker, and cutting a sentence from one of them leaves every later word on that track early while the other speaker stays put — the conversation comes apart, and nothing about the edit says it will. Affects cut_range, insert_silence, paste_region and paulstretch with a range.",
            output: "node_id, sync_lock, changed",
            note: "Each affected edit is still one undoable node covering every track it moved, so undo restores the whole edit rather than half of it. The mode is part of the session, so it survives Save As and the agent can read it before deciding whether a cut is safe.",
          },
          {
            name: "punch_in",
            prompt: "replace 1:20 to 1:35 with the retake I just recorded",
            what: "Replace a region of a track with audio from a file, in place. The region's length does not change, so everything after the punch stays exactly where it was — this is how a misread line gets fixed without re-recording the whole take or shifting the rest of the session out of sync.",
            output: "node_id, region_sec, take_sec, trimmed_sec, padded_sec",
            note: "A take longer than the region is trimmed and a shorter one is padded with silence, and the tool says which happened. It never stretches the performance and never ripples the timeline — rippling is exactly what punching in exists to avoid.",
          },
          {
            name: "copy_region",
            prompt: 'copy the section from 0:30 to 1:00',
            what: "Copy a time region to the clipboard, and persist it as a content-addressed blob so a later paste can be replayed rather than merely kept.",
            output: "clipboard_blob hash",
          },
          {
            name: "paste_region",
            prompt: 'paste at 2:00 on track 1',
            what: "Insert clipboard contents into a track. Audio shifts right at the insert point. With sync-lock on, the gap opens on every other track too so the tracks stay aligned, which moves clips on tracks the call does not name and splits a clip that straddles the insert point.",
            output: "node_id, synced_tracks",
          },
          {
            name: "trim",
            prompt: 'remove the silence at the start of track 1',
            what: "Remove silence from the start and/or end of a track.",
            output: "node_id, trimmed_start_sec, trimmed_end_sec",
          },
          {
            name: "insert_silence",
            prompt: 'add 2 seconds of silence at 0:30',
            what: "Insert a gap of silence at a position. Audio shifts right. With sync-lock on, the gap opens on every other track too so the tracks stay aligned, which moves clips on tracks the call does not name and splits a clip that straddles the position.",
            output: "node_id",
          },
          {
            name: "reverse",
            prompt: 'reverse track 1',
            what: "Reverse a region (or the full track).",
            output: "node_id",
          },
          {
            name: "silence_region",
            prompt: "silence 0:10 to 0:12",
            what: "Zero out audio samples between start_sec and end_sec on a track.",
            output: "node_id",
          },
          {
            name: "repeat_selection",
            prompt: "repeat 0:00-0:04 three more times",
            what: "Duplicate the audio region [start_sec, end_sec) on a track N additional times, appending copies after the original buffer.",
            output: "node_id",
          },
          {
            name: "split_clip",
            prompt: "split track 1 at 1:30",
            what: "Split a clip into two at the specified time position. Both resulting clips reference the same source file with adjusted offsets.",
            output: "node_id",
          },
          {
            name: "move_clip",
            prompt: "move the second clip on track 1 to 8 seconds",
            what: "Move one clip to a new start position, leaving the other clips where they are. Use time_shift to move a whole track together. Clips are re-sorted by start, so a clip dragged past its neighbour keeps the arrangement and the waveform in step.",
            output: "node_id",
          },
          {
            name: "remove_clip",
            prompt: "delete the second clip on track 1",
            what: "Remove one clip from a track. The gap it leaves is silence — this does not close up the timeline. Use remove_track to drop a whole track.",
            output: "node_id",
          },
          {
            name: "join_clips",
            prompt: "join the two halves of track 1 back into one clip",
            what: "Join adjacent clips of one track into a single clip. Clips that are back to back in the same source file become one clip over that file, with nothing rendered; any other join (a gap, a jump in the file) is rendered into a new file, and the result says so with rendered: true.",
            output: "node_id, joined_clips, rendered",
          },
          {
            name: "invert",
            prompt: "invert the polarity of track 2",
            what: "Invert (negate) audio polarity on a track, optionally within a time range.",
            output: "node_id",
          },
        ],
      },
    ],
  },
  {
    slug: "volume-and-dynamics",
    title: "Volume and Dynamics",
    summary: "Gain, fades, envelopes, buses and sends, loudness, and dynamics processors.",
    sections: [
      {
        title: "Volume and Dynamics",
        tools: [
          {
            name: "gain",
            prompt: 'boost the vocals by 3 dB',
            what: "Apply a static dB gain to a region of a track. Range: −60 to +12 dB.",
            output: "node_id",
          },
          {
            name: "set_track_gain",
            prompt: 'set track 2 gain to -3 dB',
            what: "Set the overall gain level for an entire track.",
            output: "node_id",
          },
          {
            name: "create_bus",
            prompt: 'make a bus for the drums',
            what: "Create a mix bus with its own effect chain. Tracks feed it through sends, so one chain of effects can serve several tracks instead of being applied to each. A new bus has no effects: add them with add_effect and scope \"bus\".",
            output: "node_id, bus_id",
          },
          {
            name: "set_send",
            prompt: 'send the vocal to the Vocals bus at -6 dB',
            what: "Route a track to a bus at a given level in dB. The send is tapped after the track's own gain and pan.",
            output: "node_id",
          },
          {
            name: "remove_send",
            prompt: 'stop sending the vocal to the Vocals bus',
            what: "Remove a track's send to a bus, leaving both the track and the bus in place.",
            output: "node_id",
          },
          {
            name: "normalize",
            prompt: 'normalize the peak to -1 dBFS',
            what: "Scan a track for its peak amplitude and set its gain so the peak lands on target_dbfs. Peak-based — two files normalised to the same peak can still differ by 10 LUFS in perceived loudness, so use normalize_loudness when the goal is 'as loud as everything else'.",
            output: "node_id, applied_gain_db",
          },
          {
            name: "normalize_loudness",
            prompt: 'normalize for Spotify',
            what: "Set gain so the track hits an integrated LUFS target, measured with EBU R128. Takes either a number or a platform by name — spotify, youtube, apple_podcasts, broadcast — so the target does not have to be remembered. Gain is capped at a true-peak ceiling (−1 dBFS by default) so it never clips getting there; when the cap bites, the result reports the shortfall rather than claiming success.",
            output: "node_id, measured_lufs, preset, applied_gain_db, achieved_lufs, shortfall_db, capped_by_ceiling",
            note: "Presets: spotify / youtube −14 LUFS, apple_podcasts −16, broadcast −23. A custom target_lufs still works.",
          },
          {
            name: "fade",
            prompt: 'add a 3-second fade-out',
            what: "Apply a fade-in or fade-out to a time range, with linear (default), exponential, logarithmic or S-curve gain.",
            output: "node_id",
          },
          {
            name: "crossfade",
            prompt: "crossfade these overlapping clips",
            what: "Crossfade overlapping clips on one or two tracks. Equal power by default; equal gain for correlated material.",
            output: "node_id, start_sec, end_sec",
            note: "Position clips first. Replaces envelopes with editable lane points (128 segments, −60 dB floor). Supports mixed sample rates.",
          },
          {
            name: "set_clip_envelope",
            prompt: 'set a volume fade: track 0 clip 0, from 0s at -20dB to 2s at 0dB',
            what: "Set a per-clip volume automation curve. Provide (time_sec, gain_db) pairs and the engine linearly interpolates between them.",
            output: "node_id",
          },
          {
            name: "duck_under_speech",
            prompt: "duck the music under the voiceover",
            what: "Drop a music track under the speech and bring it back in the gaps. A sidechain compressor keys on level, so a breath triggers it and a quiet line escapes it. This keys on where the speech is instead: on the transcript when there is one, and otherwise on the voice_tracks you name, where it follows the voiced (pitched) sound in their audio, so a breath, a click or hiss does not trigger it. It also ducks slightly before each line starts, which a level trigger cannot do — it only knows a line began after it has. A voice track that carries music reads as speech throughout, so name the voice alone; loud low rumble reads as speech too, and a fan that runs for part of a track is ducked under for as long as it runs.",
            output: "node_id, passages, ducks, clips, keyed_on, speech_sec, voice_tracks (when keyed on audio)",
            note: "The result is an ordinary volume-automation curve on the music clip, so it is visible in the automation lane and draggable if a duck lands wrong. Short pauses inside a sentence do not un-duck: bringing the music up for a comma is a pump, not an edit.",
          },
          {
            name: "limiter",
            prompt: "limit track 1 to -1 dBFS",
            what: "Peak limiter: turns the gain down just enough that no sample exceeds ceiling_db, then lets it recover smoothly over release_ms (default 80). Transients are tamed without the harmonic distortion of hard clipping, and all channels share one gain so the stereo image holds. Zero latency; a sample-peak ceiling, not an inter-sample true-peak one. This edit is baked into one track; to limit the whole mix and keep it limited as tracks change, use add_effect with scope \"master\".",
            output: "node_id",
          },
          {
            name: "noise_gate",
            prompt: "gate anything below -45 dB",
            what: "Apply a noise gate: audio below threshold_db is silenced. attack_ms and release_ms control how fast the gate opens/closes.",
            output: "node_id",
          },
          {
            name: "leveler",
            prompt: "even out the levels on track 1",
            what: "Apply dynamic leveling: normalise each short window to a target RMS level. Reduces variation between loud and quiet passages.",
            output: "node_id",
          },
          {
            name: "de_esser",
            prompt: "take the harshness off the s sounds",
            what: "Reduce harsh sibilant 's' and 'sh' sounds. frequency_hz sets where sibilance detection begins (default 7000Hz); threshold_db is the compression trigger level.",
            output: "node_id",
          },
          {
            name: "truncate_silence",
            prompt: "remove the long pauses",
            what: "Find and remove silent regions in a track. threshold_db is the silence floor; min_silence_ms is the minimum gap duration to remove.",
            output: "node_id",
          },
        ],
      },
    ],
  },
  {
    slug: "effects",
    title: "Effects",
    summary: "Equalizer, compressor, reverb, filters and other effects you can apply to a track.",
    sections: [
      {
        title: "Effects",
        tools: [
          {
            name: "eq",
            prompt: 'boost the highs on track 1 by 3 dB at 8 kHz',
            what: "EQ a track with biquad bands. Each band: freq_hz, gain_db, optional Q (default 1.0; 0.707 for shelves), optional type peak (default), low_shelf or high_shelf.",
            output: "node_id",
          },
          {
            name: "compressor",
            prompt: 'compress track 1: threshold -18 dB, ratio 4:1',
            what: "Apply a dynamic compressor with configurable threshold, ratio, attack, and release. Uses an envelope follower for smooth gain reduction.",
            output: "node_id",
          },
          {
            name: "noise_reduction",
            prompt: 'reduce background noise on track 1',
            what: "Remove broadband noise via spectral subtraction (realFFT + overlap-add). Estimates the noise floor from the first noise_duration_sec seconds, or from any range (noise_from / noise_to, optionally on another track with noise_track), and subtracts it from the signal.",
            output: "node_id",
          },
          {
            name: "reverb",
            prompt: "add a small room reverb",
            what: "Apply Freeverb algorithmic reverb. room_size (0-1) controls reverb length, damping (0-1) controls high-freq decay, wet (0-1) is the wet/dry blend.",
            output: "node_id",
          },
          {
            name: "echo",
            prompt: "add a 300 ms echo",
            what: "Echo: delay_ms + decay (0..1), or taps [[delay_ms, gain], ...] with feedback (0..0.65).",
            output: "node_id",
          },
          {
            name: "phaser",
            prompt: "add a slow phaser",
            what: "Apply a phaser effect using an all-pass filter chain with LFO sweep. rate_hz controls LFO speed; depth is the wet blend; stages sets the filter chain length (2-12).",
            output: "node_id",
          },
          {
            name: "wah_wah",
            prompt: "add a slow wah-wah effect",
            what: "Sweep a band-pass filter around a base frequency, with adjustable rate, depth and resonance.",
            output: "node_id",
          },
          {
            name: "tremolo",
            prompt: "add tremolo at 5 Hz",
            what: "Apply tremolo (LFO amplitude modulation). rate_hz controls oscillation speed; depth (0..1) controls modulation depth.",
            output: "node_id",
          },
          {
            name: "distortion",
            prompt: "drive track 2 a little",
            what: "Apply soft-clip distortion (tanh waveshaper) followed by a tone filter. drive > 1 increases gain before clipping; tone (0=dark, 1=bright) controls the output filter.",
            output: "node_id",
          },
          {
            name: "stereo_widener",
            prompt: "widen the stereo image",
            what: "Widen or narrow the stereo field using M/S processing. width=0 collapses to mono, width=1 is original, width=2 doubles the stereo width. Requires stereo track.",
            output: "node_id",
          },
          {
            name: "vocal_reduction",
            prompt: "take the vocals out",
            what: "Reduce center-panned vocals using L-R channel subtraction (Karaoke effect). Works on stereo tracks; results depend on how centrally the vocals are mixed.",
            output: "node_id",
          },
          {
            name: "declip",
            prompt: "repair the peaks clipped at minus 3 dBFS on track 0",
            what: "Reconstruct clipped peaks using cubic interpolation. threshold_dbfs sets the clipping level (default -0.01 dBFS). Reports runs found and repaired per channel; runs without clean edges are left alone. Restored peaks above full scale apply a shared gain (reported as gain_db) to avoid re-clipping. Unclipped audio stays byte-identical and retains its node; repaired audio appends a new node.",
            output: "node_id, runs_found, runs_repaired, gain_db",
          },
          {
            name: "repair_span",
            prompt: "repair the damaged span from 2.1 to 2.12 seconds on track 0",
            what: "Interpolate a damaged span up to 100 ms with bidirectional tonal prediction, falling back to bounded cubic interpolation. start_sec and end_sec are session seconds; two clean samples are needed on each side. Preserves duration and channels. Appends a new node.",
            output: "node_id",
          },
          {
            name: "click_removal",
            prompt: "remove the clicks",
            what: "Remove clicks and pops by detecting sample spikes (via median filter) and replacing them with interpolated values. threshold is the amplitude deviation that triggers detection.",
            output: "node_id",
          },
          {
            name: "low_pass_filter",
            prompt: "roll off everything above 8 kHz",
            what: "Apply a Butterworth low-pass filter to a track, removing frequencies above cutoff_hz.",
            output: "node_id",
          },
          {
            name: "high_pass_filter",
            prompt: "high-pass at 80 Hz",
            what: "Apply a Butterworth high-pass filter to a track, removing frequencies below cutoff_hz.",
            output: "node_id",
          },
          {
            name: "notch_filter",
            prompt: "notch out the 50 Hz hum",
            what: "Apply a notch (band-reject) filter to a track, attenuating frequencies near center_hz. q controls the width: higher Q = narrower notch.",
            output: "node_id",
          },
        ],
      },
    ],
  },
  {
    slug: "effect-chains",
    title: "Effect Chains",
    summary: "Add, edit, bypass, reorder and remove the effects in a track, bus or master chain.",
    sections: [
      {
        title: "Effect Chains",
        tools: [
          {
            name: "add_effect",
            prompt: 'put a limiter on the master at -1 dB',
            what: "Append an effect to a track's chain, pass scope \"master\" to put it on the master bus, where every track is summed, or scope \"bus\" with a bus name to put it on a bus made with create_bus. The chain is applied at render time and the source audio is never rewritten, so the parameters stay editable — unlike the destructive effect tools above, which bake their result into a new node.",
            output: "node_id, effect_index",
            note: "An effect on the master bus processes the whole mix and keeps doing so when a track is edited later, which a mix rendered down into a new track does not. A bus processes what tracks send it with set_send, so an effect on a bus nothing sends to is not heard; name a bus by the name it was created with, or by its id if two share a name. Effects run in the order they appear in the chain. Only five kinds can stream today: gain, limiter, low_pass_filter, high_pass_filter and notch_filter. add_effect refuses any other kind, on a track, on a bus or on the master bus, with a message that lists the five and, for a kind that exists as a destructive tool (reverb, echo, eq, compressor and others), names that tool to call instead. It also refuses a parameter the kind does not read, naming it and listing the kind's own, rather than saving a setting the renderer would ignore. The names, which the schema also gives the model: gain has db; limiter has ceiling_db and release_ms; low_pass_filter and high_pass_filter have cutoff_hz; notch_filter has center_hz and q. Omitted ones use defaults.",
          },
          {
            name: "set_effect_params",
            prompt: 'change that low-pass to 2 kHz',
            what: "Edit an effect already in a chain, on a track, on the master bus or on a bus. Given parameters are merged into the existing ones by default; pass replace to swap the whole set instead. A parameter name the effect's kind does not read is refused, with the kind's own names in the error. The names are the same as add_effect's: db for a gain, ceiling_db and release_ms for a limiter, cutoff_hz for the low-pass and high-pass filters, center_hz and q for the notch.",
            output: "node_id",
          },
          {
            name: "set_effect_bypassed",
            prompt: 'bypass the compressor on track 1',
            what: "Turn an effect off without removing it, on a track, on the master bus or on a bus. A bypassed effect renders byte-identically to one that is not there, so it is an A/B switch rather than an approximation.",
            output: "node_id",
          },
          {
            name: "reorder_effects",
            prompt: 'put the EQ before the compressor',
            what: "Reorder a track's chain, the master bus's or a bus's. Takes a full permutation of the existing indices — a partial list is rejected rather than silently dropping effects.",
            output: "node_id",
          },
          {
            name: "remove_effect",
            prompt: 'take the reverb off the drums',
            what: "Remove an effect from a track's chain, the master bus's or a bus's, by index.",
            output: "node_id",
          },
        ],
      },
    ],
  },
  {
    slug: "time-and-pitch",
    title: "Time and Pitch",
    summary: "Change tempo and pitch independently, change speed, or resample a track.",
    sections: [
      {
        title: "Time and Pitch",
        tools: [
          {
            name: "time_stretch",
            prompt: 'stretch track 1 to 4 minutes',
            what: "Change the duration without changing the pitch. Give end_factor (and optionally a range) for a sliding stretch: the factor ramps linearly along the input from factor to end_factor (both 0.1 to 10), for a tape-stop or a slow-down at a track's end. What follows the range moves by the length gained or lost, on every track with sync-lock.",
            output: "node_id, new_duration_sec",
          },
          {
            name: "paulstretch",
            prompt: "turn this chord into a 20x ambient pad",
            what: "Extreme stretch for ambient textures: keeps each window's pitch content, randomises its phases and overlaps the frames, so the sound becomes a smooth pad with no attacks. Works on a track or a range. factor 1 to 50, window_sec 0.02 to 5 (longer is smoother), a seed for repeatable output; the result is at most 1200 s.",
            output: "node_id, output_seconds",
          },
          {
            name: "pitch_shift",
            prompt: 'shift the vocals up 2 semitones',
            what: "Change the pitch without changing the duration. Set preserve_formants on voices so a shift sounds like the same person singing higher, not a chipmunk. Range: −12 to +12 semitones. Give end_semitones (and optionally a range) to glide the pitch linearly in semitones from semitones to end_semitones; the duration is unchanged.",
            output: "node_id",
          },
          {
            name: "change_speed",
            prompt: "speed track 1 up by 10%",
            what: "Resample a track to change playback speed without pitch preservation. factor > 1 speeds up (shorter duration), factor < 1 slows down (longer).",
            output: "node_id",
          },
          {
            name: "resample_track",
            prompt: "resample track 1 to 44.1 kHz",
            what: "Resample a track to a different sample rate using linear interpolation. Common rates: 22050, 44100, 48000, 96000.",
            output: "node_id",
          },
        ],
      },
    ],
  },
  {
    slug: "analysis",
    title: "Analysis",
    summary: "Measure and inspect audio, find silence, warp to a beat grid, and audition an effect before you apply it.",
    sections: [
      {
        title: "Analysis",
        tools: [
          {
            name: "analyze_track",
            prompt: 'analyze track 1',
            what: "Detect BPM (with a confidence and the half and double as alternatives), musical key (with the runner-up key), a beat grid, an RMS curve and integrated loudness (LUFS). Downbeats are assumed every fourth beat and sections are one whole-track section: neither is detected. BPM is null for audio with no steady beat.",
            output: "bpm, bpm_confidence, bpm_alternatives, key, key_score, key_runner_up, beats, downbeats, sections, rms_curve, lufs_integrated",
          },
          {
            name: "measure",
            prompt: 'measure the mix and check it against ACX',
            what: "Measure the mix or one track as it plays (gain and effects included), over all of it or a range of seconds: integrated, momentary-max and short-term-max loudness (EBU R128), loudness range, sample and true peak, RMS, noise floor (the quietest half second without digital silence), digital silence (exact zeros, which ACX rejects), clipping with the first times, and speech-to-background contrast. With check acx it gives a pass or fail per ACX audiobook rule (RMS -23 to -18 dBFS, peak at most -3, noise floor at most -60, no digital silence) with the measured value. Reads only; nothing is changed.",
            output: "source, start_sec, end_sec, duration_sec, loudness, peak, rms_dbfs, noise_floor, digital_silence, clipping, contrast, acx",
          },
          {
            name: "align_to_beat",
            prompt: 'find the beats, then warp this onto a steady grid',
            what: "Warp a track in time so its beats land on a target grid, without changing the pitch. Each segment between beats is stretched by its own ratio in one pass, so there is no seam at the beats. Get source_beats from analyze_track.",
            output: "node_id",
          },
          {
            name: "plot_spectrum",
            prompt: "show me the spectrum of track 1",
            what: "Compute the FFT magnitude spectrum of a track region.",
            output: "frequency/magnitude data",
          },
          {
            name: "select_region",
            prompt: "select the last thing said on the voice track",
            what: "Resolve a description of a region into a concrete time range, using the session's transcript, a voice track's audio, or its tempo map. Give a phrase to find, a passage of speech (1 is the first, -1 the last), or a beat range. Returns start_sec and end_sec for any tool that takes a range. A phrase needs a transcript (see transcribe), because finding it needs the words. A passage of speech does not: name the voice_tracks and it finds the passages where those tracks' audio has voiced (pitched) sound, so -1 is the last thing said on them, and a breath, a click or hiss is not a passage. Beat ranges need neither. A voice track that carries music reads as speech throughout, so name the voice alone; loud low rumble reads as speech too, and a fan that runs for part of a track counts as speech while it runs. The detector's thresholds were set on synthetic recordings and have not been checked on real takes, so check the range it reports before a destructive edit.",
            output: "start_sec, end_sec, duration_sec, matched, keyed_on, voice_tracks (when keyed on audio)",
            note: "It refuses rather than approximating: a phrase that is not in the transcript selects nothing, and a track with no speech has no last passage, because the next call is usually a destructive edit and a range that is nearly right is worse than none. Passages are joined by the rule duck_under_speech uses: a pause shorter than join_gap_sec (a second unless you say otherwise) stays inside one, and both tools take join_gap_sec, so with the same value the third thing said is the same in both. Every range-taking tool became describable without any of them changing.",
          },
          {
            name: "silence_finder",
            prompt: "where are the silent bits?",
            what: "Analyse a track and return the time ranges of silent regions.",
            output: "list of {start_sec, end_sec}",
          },
          {
            name: "audition_effect",
            prompt: "what would a 1 kHz low-pass sound like on the vocal?",
            what: "Hear an effect on a track, on the master bus (scope \"master\") or on a bus (scope \"bus\") without applying it. Renders a few seconds of the session with the effect added to that chain and hands back a WAV to play — no session node, so there is nothing to undo. Call add_effect with the same arguments to keep it. The parameter names are add_effect's, and any other name is refused.",
            output: "path, cached, start_sec, end_sec, target, warnings (only when something was left out)",
            note: "The audition includes gain, pan, mute, solo, sends and the master chain, so it sounds like the result will. Repeating settings you have already heard is instant.",
          },
        ],
      },
    ],
  },
  {
    slug: "speech",
    title: "Speech and Transcripts",
    summary: "Transcribe speech, split it by speaker, and cut or clean the audio by its words.",
    sections: [
      {
        title: "ML Tools",
        tools: [
          {
            name: "split_by_speaker",
            prompt: 'split track 1 by speaker: Priya 0-12s, Sam 12-30s',
            what: "Turn one track and a set of speaker segments into a track per speaker, so each voice gets its own gain, EQ and noise treatment. Writes no new audio — every speaker track points at the same source file, which is why combined playback is unchanged. Audio no segment covers goes to an 'unassigned' track rather than being dropped, and overlapping turns are awarded to whoever was listed first and reported back.",
            output: "node_id, tracks, speakers, unassigned_samples, overlapping_segments",
            note: "Segments can come from anywhere — a diariser, a transcript that names speakers, or a cue sheet you type. Speaker turns land as ordinary clips, so you correct a boundary by dragging it.",
          },
          {
            name: "diarize",
            prompt: "who is speaking on track 1? there are two of them",
            what: "Find who spoke when, on this computer, and return the speaker turns without changing the session. Give `track` (turn times are then session seconds) or `path` for a file (the file's times). Pass `num_speakers` when you know how many people speak; otherwise the count is estimated, bounded by `min_speakers` and `max_speakers`. The audio never leaves the computer, and the tool never downloads the speaker model. The user can cancel.",
            output: "speakers, turn_count, duration_sec, cached, talk_time, and the turns as [start_sec, end_sec, speaker_N] numbered by who speaks first",
            note: "The listing is bounded to 6,000 bytes; a longer conversation is cut off and says so. Hand the turns to split_by_speaker. Voices that sound alike can merge, and overlapping speech goes to one speaker. If the speaker model or the ONNX Runtime library is missing, the result says so. The user downloads the speaker model in Settings → Account.",
          },
          {
            name: "transcribe",
            prompt: 'transcribe track 1',
            what: "Transcribe speech to text on this computer and attach the words, with times, to the session as a new version, replacing the earlier transcript. Give `track` (word times are then session seconds) or `path` for a file that is not in the session (the file's times), and optionally `language` as a two-letter code; leave it out to detect it. The audio never leaves the computer. It needs the Whisper base speech model the user downloads once in Settings → Account; the tool never downloads it. Runs on the CPU, usually in under half the audio's length, and the user can cancel.",
            output: "node_id, word_count, language, duration_sec, cached, replaced_earlier_transcript, summary, and the words as [text, start_sec, end_sec] (the position is the word number cut_words takes), or sentence segments with word numbers for long audio",
            note: "The listing is bounded to 6,000 bytes for each call, and it is what the AI provider receives: the text of what was said, never the audio, and with Ollama it stays on your computer. A transcript records the track it is of; cut_words and remove_fillers cut that track and refuse another. If the model is not downloaded or cannot be loaded, the result starts with a bracketed code and the window shows a card with the fix. No speech found changes nothing. duck_under_speech and select_region's speech-passage mode do not need a transcript: they can key on a voice track's audio.",
          },
        ],
      },
      {
        title: "Transcript Editing",
        tools: [
          {
            name: "cut_words",
            prompt: "delete the bit where he repeats himself",
            what: "Delete a span of transcribed words and the audio underneath, closing the gap. Indices are into the session transcript from `transcribe`. The remaining word timings shift so they still line up with the audio, and the whole thing is one undoable node. Needs a transcript (see transcribe), and cuts the track that transcript is of.",
            output: "node_id, removed_words, removed_text, removed_sec",
            note: "The span runs from the first word's start to the last word's end — cutting from the first word's end would leave a clipped syllable behind.",
          },
          {
            name: "remove_fillers",
            prompt: "how many ums are in this?",
            what: "Find filler words in the transcript and, when asked, remove them and their audio in one undoable edit. Reports by default without changing anything — this is a destructive edit across a whole track. Hesitations (um, uh, er) go wherever they appear; discourse markers (like, actually) only where they stand alone between pauses, because speech with every hesitation stripped sounds rushed. Needs a transcript (see transcribe), and cuts the track that transcript is of.",
            output: "found, would_save_sec, per-word list; node_id when applied",
            note: "Leaves a short pause where each filler was, so the result does not sound spliced. The word list can be replaced — fillers are language- and speaker-specific.",
          },
        ],
      },
    ],
  },
  {
    slug: "stems",
    title: "Stem Separation",
    summary: "Split a track or a file into vocals, drums, bass and other on your computer, with a model you download once.",
    sections: [
      {
        title: "Separating Stems",
        tools: [
          {
            name: "separate_stems",
            prompt: 'separate the stems on track 1',
            what: "Split `track` or an audio file (`path`) into vocals, drums, bass and other stems with Demucs, on this computer. It writes four WAV files and returns their paths; the session is not changed, so `load` a stem to put it on a track. The audio never leaves the computer, and the tool never downloads the stem model. A file with more than two channels is separated from its first two, so downmix surround audio to stereo first. The user can cancel.",
            output: "model, cached, duration_sec, sample_rate, channels, stems (the paths of vocals, drums, bass and other), summary",
            note: "Plan first holds it for approval: a run writes about 40 MB for each minute of stereo at 44.1 kHz, more at higher rates. It takes about half the audio's length on the CPU and needs about 4 GB of free memory. The stems are 16-bit, at the audio's rate and length, and are estimates: each carries a little of the others. They are kept in the project's stem cache (up to about 1 GB, oldest-used first, though the newest set stays even when it alone is larger), so the same audio again is instant while its stems are still there. If the stem model or the ONNX Runtime library is missing, the result says so. The user downloads the stem model in Settings → Account. Only htdemucs is a recognised model id.",
          },
        ],
      },
    ],
  },
  {
    slug: "rendering",
    title: "Rendering and Export",
    summary: "Export the session, or a range of it, to WAV, AIFF, FLAC, MP3 or OGG, render previews, and write tracks and transcripts to files.",
    sections: [
      {
        title: "Rendering",
        tools: [
          {
            name: "render_final",
            prompt: 'export to /Users/me/Desktop/final.wav',
            what: "Render the full session, or part of it, to WAV, AIFF, FLAC, MP3 or OGG. Give range as [start, end] in session seconds to export part of the session; markers outside it are left out of the chapters, and the ones inside count from the export's start. AIFF is uncompressed. FLAC is lossless, roughly half the size. MP3 is lossy but plays anywhere (192 kbps default). OGG is lossy Opus, smaller than MP3 (128 kbps default). Takes title, artist, album, year and comment, written as Vorbis comments on FLAC and OGG and ID3v2 on MP3, and can carry the session's markers through as chapters.",
            output: "path, frames_written, sample_rate, channels, peak_dbfs, format, bitrate_kbps (mp3 and ogg), range (when asked), tagged and chapters (when tagged), warnings (only when something was left out)",
            note: "A stored effect the renderer cannot run in a chain yet (a project from an older build can hold one) is left out and the render still succeeds; warnings names each one, and a line in summary says so. Tags are applied after encoding — FLAC blocks are rewritten in place and an ID3 tag is a prefix — so tagging never touches a sample. WAV and AIFF have no standard tag container worth using and refuse metadata rather than dropping it silently. A path that is audio the project reads is refused, because the render would replace it: a file you loaded (even a lossy one the project plays a copy of), or any file an earlier step of the history plays, however the path is spelt. Choose another path; an earlier export, or a path nothing reads, is written as before.",
          },
          {
            name: "render_preview",
            prompt: "(used internally for playback)",
            what: "Render a preview WAV, cached by node id — re-previewing the same session state reuses the render instead of redoing it.",
            output: "path, warnings (only when something was left out)",
            note: "A stored effect the renderer cannot run in a chain yet is left out and listed in warnings, on a cached preview too.",
          },
          {
            name: "export_multiple",
            prompt: "export tracks 1 and 2 as separate files",
            what: "Export selected tracks as individual WAV files to a directory.",
            output: "list of exported paths, warnings (only when something was left out)",
          },
          {
            name: "export_transcript",
            prompt: "export the transcript to captions.srt",
            what: "Write the stored transcript to out_path (relative to the project, or absolute) as srt (default), vtt or txt. A new cue starts at sentence-ending punctuation and at a pause of pause_sec (default 0.75); max_cue_sec (default 6) and max_chars_per_line (1 to 200, default 42) bound a cue. Captions have at most two lines, except that one long stored word keeps its recorded times. UTF-8 with LF line endings.",
            output: "out_path, format, word_count, cue_count, byte_count, time_basis, time_note, source, summary",
            note: "Run transcribe first. Times are session seconds for a track and follow edits that move, cut or stretch it; align_to_beat leaves them stale (time_note says so). Written atomically; refuses project audio and the project's .audiograph folder. SRT keeps raw text, WebVTT escapes &, < and >. Changes no audio or history.",
          },
        ],
      },
    ],
  },
  {
    slug: "recipes-and-batch",
    title: "Recipes and Batch",
    summary: "Save an edit chain as a recipe, replay it on another recording, and run it over every file in a folder.",
    sections: [
      {
        title: "Recipes and Batch",
        tools: [
          {
            name: "export_recipe",
            prompt: "export this edit chain so I can reuse it",
            what: "Write the session's edit chain — every tool and its parameters, in order — to a JSON file with no audio in it. Reviewable by eye before anyone runs it, and replayable against the same source or a different one.",
            output: "path, steps, blockers",
            note: "Steps that cannot be replayed (ML models) are marked in the file rather than silently dropped.",
          },
          {
            name: "apply_recipe",
            prompt: "run my podcast chain on this recording",
            what: "Replay an exported edit chain. Every step is checked before any of them runs, so a recipe that cannot keep its promise is refused whole — naming the step — rather than half-applied. A recipe only makes edits and loads files: a step that is anything else (an export, a render, a compaction) refuses it too. Takes an optional different source, and a dry run that reports the plan without touching the session.",
            output: "steps_applied, head, notes",
            note: "Replaying against the same audio reproduces the same bytes; the derived files are named by their own sample rate, channel count and samples, so a drifted rebuild is detected rather than substituted. Names from projects saved by earlier builds are still recognised when a project's history is rebuilt.",
          },
          {
            name: "batch_apply",
            prompt: "run my podcast chain over every file in this folder",
            what: "Run an exported edit chain across every audio file in a folder. Each file becomes its own project with its own history — a batch is not one giant session. Every file is attempted even if an earlier one fails, and the report says what succeeded, what refused, and why.",
            output: "files, succeeded, refused, per-file results",
            note: "A chain that cannot be replayed is refused once, up front — that is a property of the chain, not of the twelve files. So is an output folder that would put a file's project where a project is open right now: each file's project goes in <output_dir>/<file name without its extension>, and a batch never writes into a project you have open, so choose another output_dir. So is a render that would land on one of the input files: output_dir defaults to the input folder, so with render_format set to the inputs' own format (wav for .wav files) each render would be written over its input. Your originals are never written over; choose another output_dir. Nothing is started in either case.",
          },
        ],
      },
    ],
  },
  {
    slug: "history-and-session",
    title: "History and Session",
    summary: "Fork, revert and compare session states, name them, list the session a page at a time, and keep it lean.",
    sections: [
      {
        title: "DAG Operations",
        tools: [
          {
            name: "fork_node",
            prompt: 'fork the session and call it "take-2"',
            what: "Fork the current node to create an independent branch. The fork becomes the new head.",
            output: "node_id",
          },
          {
            name: "revert_to",
            prompt: 'revert to before the reverb',
            what: "Move the session head to an earlier node. Does not delete any nodes.",
            output: "node_id",
          },
          {
            name: "compare_nodes",
            prompt: 'compare the current version with the one before normalization',
            what: "Generate a diff between two nodes: tracks added/removed, gain changes.",
            output: "tracks_added, tracks_removed, tracks_changed",
          },
          {
            name: "apply_diff",
            prompt: "(used internally by the agent)",
            what: "Apply a computed diff from compare_nodes to the current session.",
            output: "node_id",
          },
          {
            name: "name_node",
            prompt: 'name this state "final mix"',
            what: "Set a human-readable label on the current head node.",
            output: "node_id",
          },
        ],
      },
      {
        title: "Session Management",
        tools: [
          {
            name: "list_session",
            prompt: "list every track in this session",
            what: "List the session's tracks, buses or markers a page at a time, in the same lines the session summary in the agent's prompt uses. A session too big for that summary has each list cut and says how many it left out; this is how the agent reaches the rest. Reads only — it changes nothing, so Plan first never holds it for approval.",
            output: "summary (what range it showed of how many), text (the lines), next_offset (only while there is another page)",
            note: "A page ends at 100 items or 4,096 bytes, whichever comes first, so a model with a small context can take it: a thousand markers come in several pages, not one result. Local models are sent this tool whenever that summary was cut.",
          },
          {
            name: "compact_session",
            prompt: "this project is huge — reclaim some disk",
            what: "Prune old history and delete the audio the project made that only that history used. A file you loaded is never deleted, only the undo steps that named it. Reports what it would remove and changes nothing unless asked twice, because this removes undo steps permanently — the nodes are gone, not archived. The most recent nodes on the current chain are never pruned, so ordinary undo keeps working; what goes is the tail beyond them and any branches forked away from and never returned to.",
            output: "prunable_nodes, reclaimable_bytes, reclaimable_files; removed_nodes, removed_files, kept_files and freed_bytes when applied",
            note: "It deletes only files inside the project's own .audiograph/derived/ folder, where edits write their audio, and checks each one again just before deleting it. Anything else a pruned version named — a recording you loaded from elsewhere, clipboard audio, a cached preview — stays where it is, and the apply result counts it in kept_files. For space without losing history, nothing is needed: once a project's derived audio passes 2 GiB, the oldest audio only undo history holds is swept in the background — but only files a replay of their edits has just rebuilt, byte for byte, so undoing back to one rebuilds it. This tool is for what cannot be rebuilt that way, or for dropping history on purpose.",
          },
          {
            name: "storage_report",
            prompt: "how much disk is this session using?",
            what: "Report what the session costs on disk, split by category: audio the current version needs, audio only the undo history needs (and how much of that is rebuildable from recorded operations), audio nothing references at all, the bounded preview cache, and clipboard blobs. Every destructive edit writes a new file; audio nothing references goes when the project opens, and past 2 GiB the oldest audio only undo history holds is swept, once a replay has rebuilt it. Reads only — it deletes nothing.",
            output: "total_bytes, live, history, unreferenced, preview_cache, clipboard_blobs",
            note: "Pair it with compact_session, which does the reclaiming — this is the before-and-after measurement.",
          },
        ],
      },
    ],
  },
  {
    slug: "markers",
    title: "Markers and Labels",
    summary: "Place, find, rename, move, resize and delete markers and regions, add them in batches or at regular intervals, and move them in and out as Audacity labels.",
    sections: [
      {
        title: "Markers and Regions",
        tools: [
          {
            name: "label",
            prompt: 'mark the chorus at 1:05',
            what: "Add a named point marker or region annotation to the timeline.",
            output: "annotation_id",
          },
          {
            name: "import_labels",
            prompt: "import these Audacity labels",
            what: "Import Audacity-format label text into the session as annotations. Format: each line is 'start_sec TAB end_sec TAB name'.",
            output: "node_id",
          },
          {
            name: "export_labels",
            prompt: "export the markers as labels",
            what: "Export session annotations as Audacity-format label text (start_sec TAB end_sec TAB name, one per line).",
            output: "label text",
          },
          {
            name: "find_markers",
            prompt: "list the markers named chorus",
            what: "Find markers and regions by name (any case, part of it) and/or time range, in time order, with the ids edit_markers and delete_markers take. Regions that overlap the range count.",
            output: "text, summary, next_offset",
            note: "Read-only, so Plan first never holds it. Pages like list_session: at most 4 KB or 100 lines a call, with next_offset for the rest.",
          },
          {
            name: "add_markers",
            prompt: "put a chapter marker every 5 minutes",
            what: "Add several markers or regions in one step: a list of {name, time} or {name, start, end}, or a marker every N seconds from a start up to and including an end (default the session's end), named from a template such as \"Chapter {n}\".",
            output: "node_id, added, summary",
            note: "At most 500 a call; an interval that would place more is refused before any is. The end gets a marker when it falls on a step (every 600 s to 3600 s is seven). A list takes no from, to or name: those belong to the interval form, and the call is refused rather than ignoring them. One undoable step.",
          },
          {
            name: "edit_markers",
            prompt: "rename the second marker and move it to 1:30",
            what: "Rename, move or resize markers by id. time moves one (a region keeps its length); start and/or end set a region's edges.",
            output: "node_id, edited, summary",
            note: "All or nothing: an unknown id or an impossible region changes nothing. One undoable step. The label lane uses the same rules.",
          },
          {
            name: "delete_markers",
            prompt: "delete the markers between 2:00 and 3:00",
            what: "Delete markers by id, or every marker matching a filter (name, from, to). A filter needs at least one field; ids and a filter together are refused.",
            output: "node_id, deleted, summary",
            note: "A name is part of a name, any case (\"intro\" also takes \"Introduction\"). Unlike find_markers, a from/to range takes only labels wholly inside it, so a region that merely overlaps or spans the range stays. One undoable step; undo brings them back.",
          },
          {
            name: "edit_at_markers",
            prompt: "cut out the markers I named um on track 1",
            what: "Edit the audio under markers or regions, named or by id: cut (remove and close the gap, as cut_range), delete (remove and leave a gap), silence (zero it, as silence_region), split (cut clips at its edges) or join (make the clips under it one, as join_clips). A region is its own span; a point marker needs width seconds, except for split.",
            output: "node_id, action, spans, synced_tracks, dropped_labels, summary",
            note: "Several markers are one undoable step, worked latest first. All or nothing: an unknown or ambiguous name, a point without a width, a span past the track's end and overlapping spans change nothing. A cut follows sync-lock and moves later markers and a locked track's transcript as cut_range does; a cut region is dropped with its audio (dropped_labels), a point at the cut's start stays at the seam. delete moves nothing. silence, like silence_region, ignores sync-lock.",
          },
          {
            name: "transcript_to_markers",
            prompt: "add a marker at each transcript sentence",
            what: "Add point markers at the starts of the stored transcript's segments (default) or sentences (mode). A file or unknown-source transcript needs an explicit offset_sec, even 0. Each label is the first six words, at most 80 characters.",
            output: "node_id, marker_count, skipped_count, time_basis, time_note, source, applied_offset_sec, summary",
            note: "Run transcribe first. Times follow edits that move, cut or stretch the track; align_to_beat leaves them stale. A marker with the same name and time (within 1 ms) is skipped, and a run that adds none appends no node. One undoable step; no audio changes.",
          },
        ],
      },
    ],
  },
];
