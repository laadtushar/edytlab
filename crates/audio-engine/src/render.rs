//! Offline render execution.
//!
//! ### Determinism invariant
//!
//! Every byte of the produced WAV must be a deterministic function of the
//! input `SessionState` and source file contents. To uphold that across
//! Mac and Windows we:
//!
//! * Iterate samples (and tracks) with plain `for` loops in a fixed order.
//!   No `rayon::par_iter`, no `rayon::scope`, no `iter().fold()` parallel
//!   reductions. `rayon` is in `Cargo.toml` per the Phase 1 plan but is
//!   intentionally unused here.
//! * Mix tracks in `state.tracks` insertion order — never `HashMap`-iter
//!   order, never sorted by some derived key.
//! * Apply effects in declaration order, never `HashMap`-iteration order.
//! * Avoid `f32` summations that depend on associativity. Inside a single
//!   track each sample is read once and added to the running `f32` master
//!   chunk in-place. The per-sample sum order across tracks is fixed
//!   by track index.
//! * Use `hound`'s deterministic 16-bit PCM writer with the project's
//!   sample rate and an explicit channel count chosen as `max` of the
//!   contributing sources (mono is upmixed to stereo by duplication).
//!
//! ### Mix architecture (M22 — streaming)
//!
//! M21 decoded every track fully into RAM, summed all tracks into a single
//! project-length f32 master buffer, then quantized to PCM. That keeps
//! peak memory proportional to *session length × track count*, which OOMs
//! on long sessions (10 tracks × 5 min = ~700 MB of f32 alone).
//!
//! M22 streams every source through fixed-size chunks instead:
//!
//! 1. Build a [`RenderGraph`] (one [`TrackPlan`] per track) — same as M21.
//! 2. For each contributing track, open a streaming WAV reader, set up a
//!    per-track resampler if needed, and skip past the clip's source
//!    offset. None of these allocate a full-source buffer.
//! 3. Loop: produce one [`MASTER_CHUNK_FRAMES`]-frame chunk of project-rate
//!    output. Each contributing track is asked for "up to N frames at the
//!    project rate"; track output is summed into the chunk; the chunk is
//!    quantized and written to the WAV writer; chunk buffer is reused.
//! 4. Stop when every track has reported EOF AND the master output has
//!    reached the longest track's project-rate length.
//!
//! Peak memory is now O(MASTER_CHUNK_FRAMES × tracks × channels), i.e. a
//! few MB for 8 tracks, regardless of session length.
//!
//! ### Byte-identity with the M21 buffered path
//!
//! Streaming MUST produce byte-identical output to the M21 in-memory mix
//! for any session that both paths can render. The acceptance test
//! `streaming_render_byte_equal_to_buffered_render` is the tripwire. To
//! preserve byte-identity:
//!
//! * The per-track resampler is fed in the SAME 1024-input-frame chunks as
//!   M21, with the SAME zero-padding for the trailing partial chunk. The
//!   resampler is rubato `Fft` (`FixedSync::Both`) with the same parameters.
//! * Per-track resampled output is truncated to the SAME `expected_out_frames
//!   = in_frames * out_rate / in_rate` (u128 truncated division) as M21.
//! * Per-track gain, channel up/downmix, and the per-sample sum order are
//!   identical to M21.
//! * The float values produced by the streaming WAV reader are bit-exactly
//!   equal to those produced by symphonia's i16 → f32 conversion (`s as
//!   f32 / 32_768.0`); see `audio-decoder::stream` for the equivalence
//!   table. This is what makes the float buffers fed into the resampler
//!   identical between paths.

use std::path::Path;
use std::sync::Arc;

use audio_decoder::{DecodedAudio, WavStreamReader};
use hound::{SampleFormat, WavSpec, WavWriter};
use rubato::audioadapter_buffers::direct::SequentialSliceOfVecs;
use rubato::{Fft, FixedSync, Resampler};
use session::SessionState;

use crate::graph::{self, RenderGraph, TrackPlan};
use crate::open_sources::{OpenSources, Source, MAX_OPEN_SOURCES};
use crate::{Error, RenderOutcome, RenderReport, TimeRange};

/// Linear interpolation of gain_db at `frame` from a sorted (time_samples, gain_db) list.
/// Returns 0.0 dB for an empty list.
pub(crate) fn interp_envelope_gain_db(pts: &[(u64, f32)], frame: u64) -> f32 {
    if pts.is_empty() {
        return 0.0;
    }
    if frame <= pts[0].0 {
        return pts[0].1;
    }
    if frame >= pts[pts.len() - 1].0 {
        return pts[pts.len() - 1].1;
    }
    let pos = pts.partition_point(|&(t, _)| t <= frame);
    let (t0, g0) = pts[pos - 1];
    let (t1, g1) = pts[pos];
    let alpha = (frame - t0) as f32 / (t1 - t0) as f32;
    g0 + alpha * (g1 - g0)
}

/// Resampler input chunk, in source frames.
///
/// Held at 1024 to match the M21 buffered path (same constant in
/// [`buffered_resample_track`]) so streaming and buffered renders feed the
/// resampler with bit-equal input chunks. Changing this constant changes the
/// rubato output for non-trivial rate ratios and therefore changes byte
/// output — see the byte-identity invariant in the module docs.
const RESAMPLER_CHUNK_INPUT_FRAMES: usize = 1024;

/// Master-output chunk, in project frames.
///
/// Per the M22 acceptance criterion: read each source in fixed chunks of ~1
/// second of project-rate frames. Larger chunks waste RAM, smaller chunks
/// pay more per-chunk overhead in the resampler. 1 second is the spec.
///
/// Determinism note: this constant does NOT affect output bytes — it only
/// controls how often we flush PCM to the WAV writer. The per-track
/// resampler chunk is `RESAMPLER_CHUNK_INPUT_FRAMES` (1024 source frames)
/// and is independent of the master chunk size.
const MASTER_CHUNK_FRAMES_PER_SECOND_FACTOR: u32 = 1;

fn master_chunk_frames(project_sample_rate: u32) -> usize {
    (project_sample_rate * MASTER_CHUNK_FRAMES_PER_SECOND_FACTOR) as usize
}

/// Special-case path: a unity render with no gain change must be byte-identical
/// to the source WAV. Any re-encoding (decode -> f32 -> requantize -> hound
/// write) introduces non-zero header differences (chunk ordering, fact chunks,
/// padding), so for the unity case we copy bytes directly.
///
/// Inverted check: we only take the byte-copy path when we have positively
/// verified the rendered file would be byte-equivalent to the source. Adding a
/// new processing knob (pan, effect, clip trim, mute, solo, second track) must
/// NOT silently fall through to byte-copy and bypass downstream logic.
/// Whether the render can be served by copying the source file.
///
/// `state` is consulted for the master chain *and* for sends, and that
/// is not incidental: this path byte-copies the source and never opens
/// the mixer, so either would be silently dropped — and dropped for
/// exactly the simplest sessions, which are the ones most likely to be
/// tried first.
///
/// An entirely bypassed chain still qualifies, because a bypassed
/// effect is defined to be identical to an absent one.
fn is_unity_passthrough(
    state: &SessionState,
    graph: &RenderGraph,
    range: Option<TimeRange>,
) -> bool {
    range.is_none()
        && graph.unity_passthrough_track.is_some()
        && state.master_chain.iter().all(|e| e.bypassed)
        // A send is a second signal path. Copying the source file would
        // drop it as surely as it would drop a master effect.
        && state.tracks.iter().all(|t| t.sends.is_empty())
        // Same reasoning for a per-track chain: the passthrough copies
        // the source bytes and never opens the mixer, so an active
        // effect would render as though it were not there. Twice now a
        // feature has been added above this function and silently
        // skipped by it (#110's master chain, #111's sends); a bypassed
        // chain still qualifies, because bypassed is defined to be
        // identical to absent.
        && state
            .tracks
            .iter()
            .all(|t| t.effects.iter().all(|e| e.bypassed))
}

/// Render the requested range, or the full session, checking `cancel`
/// before setup, before each block and after the last one.
pub(crate) fn render_controlled(
    state: &SessionState,
    out: &Path,
    range: Option<TimeRange>,
    cancel: &dyn Fn() -> bool,
) -> Result<RenderOutcome, Error> {
    if cancel() {
        return Ok(RenderOutcome::Cancelled);
    }
    let graph = graph::build(state)?;

    let outcome = if is_unity_passthrough(state, &graph, range) {
        RenderOutcome::Complete(render_unity_copy(&graph, out)?)
    } else {
        render_streaming(state, &graph, out, range, cancel)?
    };
    match outcome {
        RenderOutcome::Complete(mut report) => {
            report.warnings = render_warnings(state);
            Ok(RenderOutcome::Complete(report))
        }
        RenderOutcome::Cancelled => Ok(RenderOutcome::Cancelled),
    }
}

/// What a render of `state` leaves out, as the sentences
/// [`RenderReport::warnings`] carries.
///
/// A stored effect the renderer cannot run does not fail the render
/// (#520): [`effect_chain::build`](crate::effect_chain::build) skips it,
/// and this says which. It reads the stored chains and nothing else, so a
/// caller holding a cached render, which has audio but no report, gets the
/// same sentences the render that made it did, without rendering again.
pub fn render_warnings(state: &SessionState) -> Vec<String> {
    crate::effect_chain::skipped_effects(state)
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// Resolve a caller-supplied [`TimeRange`] into `(start_frame, end_frame)` in
/// the project-rate mixdown.
///
/// CRITICAL: order validation runs on the RAW values from `range` BEFORE any
/// clamping. Clamping first lets pathological inputs like
/// `start=200, end=150, total=100` collapse to `(100, 100)` and silently
/// produce a zero-frame render. Validate, then clamp.
pub(crate) fn resolve_range(
    range: Option<TimeRange>,
    total_frames: usize,
) -> Result<(usize, usize), Error> {
    match range {
        None => Ok((0, total_frames)),
        Some(r) => {
            if r.start_frame >= r.end_frame {
                return Err(Error::InvalidRange);
            }
            if (r.start_frame as usize) > total_frames {
                return Err(Error::InvalidRange);
            }
            // End may exceed total; clamping it down is defensible since the
            // caller asked for "up to" `end_frame` and the source is the
            // hard limit.
            let s = r.start_frame as usize;
            let e = (r.end_frame as usize).min(total_frames);
            Ok((s, e))
        }
    }
}

fn render_unity_copy(graph: &RenderGraph, out: &Path) -> Result<RenderReport, Error> {
    let unity = graph
        .unity_passthrough_track
        .as_ref()
        .expect("is_unity_passthrough gated this branch");
    let bytes = std::fs::read(&unity.source_path)?;
    std::fs::write(out, &bytes)?;

    // Read the source once more to compute the report (peak, frames,
    // duration). We pay this cost once per render, never per-sample, so it
    // doesn't affect the 20× real-time budget. Streamed, a chunk at a time,
    // so the report costs no more memory than one chunk however long the
    // source is (it used to decode the whole file: over a gigabyte of
    // samples for an hour of stereo). The stream converts samples exactly as
    // the decoder does; a WAV it does not open is decoded as before.
    match report_from_stream(&unity.source_path) {
        Some(report) => Ok(report),
        None => report_admitted(&unity.source_path),
    }
}

/// [`report_from_decoded`] of a whole decode of `path` that asks the
/// admission hook ([`crate::admission`]) for its memory as the decode grows
/// and keeps it until the report is made, so on a server it takes its share
/// of the shared audio budget and is refused as [`Error::NoRoom`] when the
/// budget is full. Asked in steps of [`ADMIT_STEP`], not per packet.
fn report_admitted(path: &Path) -> Result<RenderReport, Error> {
    let mut grants = Grants::new(crate::admission::admit);
    let decoded = audio_decoder::decode_file_with_room(path, usize::MAX, None, &mut |bytes| {
        grants.room(bytes)
    });
    let decoded = match decoded {
        Err(audio_decoder::DecodeError::NoRoom) => {
            return Err(crate::admission::refused(grants.refused_at))
        }
        other => other?,
    };
    let report = report_from_decoded(&decoded);
    // The samples go before the memory granted for them.
    drop(decoded);
    drop(grants);
    Ok(report)
}

/// How much more [`report_admitted`] asks for at a time.
const ADMIT_STEP: u64 = 16 * 1024 * 1024;

/// The memory a decode was granted so far, asked of `admit` as it grows: in
/// steps of [`ADMIT_STEP`] so the budget is asked rarely, and for exactly
/// what is needed when a whole step does not fit (as the budget's own
/// `Held::grow_to` does), so a budget with less than a step free still
/// admits a decode that fits.
struct Grants<A> {
    admit: A,
    tokens: Vec<Box<dyn std::any::Any + Send>>,
    granted: u64,
    /// The total asked for when a grant was last refused, to tell a full
    /// budget from one too small for the decode at all.
    refused_at: u64,
}

impl<A: FnMut(u64) -> Option<Box<dyn std::any::Any + Send>>> Grants<A> {
    fn new(admit: A) -> Self {
        Self {
            admit,
            tokens: Vec::new(),
            granted: 0,
            refused_at: 0,
        }
    }

    /// Whether the decode may hold `bytes` in all.
    fn room(&mut self, bytes: u64) -> bool {
        if bytes <= self.granted {
            return true;
        }
        let need = bytes - self.granted;
        let step = need.max(ADMIT_STEP);
        let asks: &[u64] = if step > need { &[step, need] } else { &[need] };
        for &ask in asks {
            if let Some(token) = (self.admit)(ask) {
                self.tokens.push(token);
                self.granted += ask;
                return true;
            }
        }
        self.refused_at = bytes;
        false
    }
}

/// [`report_from_decoded`] for the WAV at `path`, read a chunk at a time;
/// `None` when the streaming reader does not open it.
fn report_from_stream(path: &Path) -> Option<RenderReport> {
    let mut reader = WavStreamReader::open(path).ok()?;
    let channels = reader.channels();
    if channels == 0 {
        return None;
    }
    let sample_rate = reader.sample_rate();
    let mut chunk = vec![0.0f32; 65_536 * usize::from(channels)];
    let mut frames: u64 = 0;
    let mut peak: f32 = 0.0;
    loop {
        // A file the stream gives up on part way (cut short, say) is left
        // to the decoder, which says what it says about it.
        let got = reader.read_frames(&mut chunk).ok()?;
        if got == 0 {
            break;
        }
        frames += got as u64;
        for s in &chunk[..got * usize::from(channels)] {
            let a = s.abs();
            if a > peak {
                peak = a;
            }
        }
    }
    Some(RenderReport {
        frames_written: frames,
        sample_rate,
        channels,
        peak_dbfs: peak_to_dbfs(peak),
        warnings: Vec::new(),
    })
}

/// One contributing track, set up for streaming.
///
/// Holds the streaming WAV reader, optional resampler, per-track output
/// buffer, and clip metadata. `next_chunk` produces project-rate,
/// project-channel-count, gained, interleaved samples on demand. The caller
/// (the master mix loop) sums those into a master chunk buffer.
struct TrackStreamer {
    /// The clip's file, which the render may close between reads
    /// ([`crate::open_sources`]).
    source: Source,
    /// Source channel count (read from the WAV header).
    in_channels: usize,
    /// Source frames remaining in the clip window. Decremented every read.
    src_frames_remaining: u64,
    /// Whether `src_frames_remaining == 0` AND the resampler has been flushed.
    eof: bool,
    /// Project-rate frames already emitted for this track. Used to truncate
    /// the resampled output to `expected_out_frames` (matches M21).
    project_frames_emitted: u64,
    /// Total project-rate frames this track should produce. Computed from
    /// the clip length and the rate ratio (matches M21's `expected_out_frames`).
    project_frames_total: u64,
    /// Per-track gain in dB.
    gain_db: f32,
    /// Project-side channel count (the rendered file's channels).
    out_channels: usize,
    resampler: Option<TrackResampler>,
    /// Buffer of resampled-but-not-yet-emitted output, planar at
    /// `in_channels`. New resampler output is appended; consumed from the
    /// front during [`next_chunk`]. We channel-map and apply gain at
    /// emit-time, not at resample-time, to match M21's order.
    pending_planar: Vec<Vec<f32>>,
    /// Frames sitting in `pending_planar` (uniform across all channels).
    pending_frames: usize,
    /// Source-rate scratch reusable across reads to avoid per-call allocs.
    source_chunk_interleaved: Vec<f32>,
    /// True when the source has been fully drained from the WAV file.
    source_eof: bool,
    /// Per-clip volume automation points (sorted by time_samples).
    volume_envelope: Vec<(u64, f32)>,
    /// Project-rate frames of silence still owed before the clip's audio
    /// starts, from the clip's `start_in_track`.
    lead_frames_remaining: u64,
}

/// Per-channel gains for a pan position, `-1.0` hard left to `1.0` hard
/// right.
///
/// This is a *balance* law: it attenuates the far side and leaves the
/// near side alone. Centre is exactly `(1.0, 1.0)`.
///
/// The textbook choice is constant-power — `cos`/`sin` over a quarter
/// turn — which keeps perceived loudness even as a source sweeps across
/// the field. It cannot be used here as-is. Constant power puts centre at
/// -3 dB, and every track in every existing session defaults to pan 0, so
/// adopting it would quietly drop the level of every render ever made and
/// break the byte-determinism tests along the way. Normalising it back to
/// unity at centre instead pushes the hard-panned edges to +3 dB, which
/// invents headroom problems in the other direction.
///
/// A balance law has neither failure: centre is untouched, nothing is
/// ever boosted, and no existing render changes by a single sample. What
/// it gives up is loudness constancy — a source swept hard to one side
/// loses the other channel's energy and reads as quieter. That is the
/// honest trade for a pan control that cannot alter what is already
/// there.
fn pan_gains(pan: f32) -> (f32, f32) {
    let p = if pan.is_finite() {
        pan.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    ((1.0 - p).min(1.0), (1.0 + p).min(1.0))
}

/// One track's share of the mix: the streamers for its clips, its
/// effect chain, and its pan.
///
/// This type exists because a render plan entry is one **clip**, not one
/// track (#243). The chain and the pan belong to the track, and putting
/// them here is what makes them shared across the track's clips.
///
/// Before #243 the chain was built inside `TrackStreamer::open`, so a
/// track split into N clips got N independent chains, each starting from
/// a zeroed biquad delay line. Every split seam restarted the filter and
/// planted a click of up to ~0.37 FS — in audio that `split_clip`
/// guarantees is unchanged, since the clips it produces concatenate to
/// the original stream. It is the same failure the chunk-boundary docs
/// on `next_chunk` describe, one level up: the "built once, keeps its
/// state" guarantee held across chunks and not across clips.
struct TrackMix {
    /// Index into `state.tracks` — the owning track.
    track_index: usize,
    /// Indices into the streamer list: one per clip of this track.
    entries: Vec<usize>,
    /// Built once for the whole render, so state carries across both
    /// chunk and clip boundaries.
    effects: Vec<Box<dyn audio_dsp::Processor>>,
    pan: (f32, f32),
}

/// Group plan entries by the track they came from, keeping
/// first-appearance order.
///
/// A plan entry is one **clip**, so a track split into N clips appears N
/// times in `plans`. Returning one group per track is what lets the
/// render build one effect chain per track rather than one per clip
/// (#243) — the grouping *is* the fix, so it is separated out here to be
/// testable on its own.
///
/// That matters more than it looks. At a split seam an LTI filter cannot
/// tell the two apart: filtering two adjacent clips separately and
/// summing, with each clip's tail kept, reconstructs the continuous
/// output exactly, by superposition. So the audio-level regression test
/// for #243 barely moves when the grouping is removed — it is really
/// measuring that the tails are kept. The property that one track means
/// one chain has to be asserted here or it is not asserted at all.
///
/// First-appearance order is graph order is `state.tracks` insertion
/// order, so this preserves the determinism invariant in the module
/// docs: tracks mix in a fixed order, never a derived or hashed one.
fn group_by_track(plans: &[TrackPlan]) -> Vec<(usize, Vec<usize>)> {
    let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
    for (pi, plan) in plans.iter().enumerate() {
        match groups.iter_mut().find(|(ti, _)| *ti == plan.track_index) {
            Some((_, entries)) => entries.push(pi),
            None => groups.push((plan.track_index, vec![pi])),
        }
    }
    groups
}

impl TrackMix {
    /// Sum this track's clips into `acc`, then run its chain and pan.
    ///
    /// Two consequences of summing before processing:
    ///
    /// * **The chain runs over the whole window**, not just the frames
    ///   the clips produced. A filter's tail therefore decays into the
    ///   gap between two clips instead of being cut off at each clip's
    ///   end, which is the behaviour the streamer's own docs promise.
    /// * **Pan runs after the effects.** It was already last within a
    ///   streamer and has to stay last overall, or a nonlinear effect
    ///   would see a panned signal — the order `pan_gains` documents.
    ///   Summing before panning is exact: pan is a per-channel scalar,
    ///   so it distributes over the sum.
    ///
    /// Returns whether `acc` holds anything worth mixing.
    fn render_chunk(
        &mut self,
        streamers: &mut [Option<TrackStreamer>],
        frames: usize,
        chans: usize,
        scratch: &mut [f32],
        acc: &mut [f32],
    ) -> Result<bool, Error> {
        let n = frames * chans;
        for v in acc[..n].iter_mut() {
            *v = 0.0;
        }

        let mut produced = false;
        for &pi in &self.entries {
            let Some(streamer) = streamers[pi].as_mut() else {
                continue;
            };
            // `next_chunk` writes exactly `got * chans` samples, so only
            // that prefix of `scratch` is summed and zeroing it is
            // wasted work — the reasoning the master loop already used.
            let got = streamer.next_chunk(frames, &mut scratch[..n])?;
            if got == 0 {
                continue;
            }
            produced = true;
            for i in 0..got * chans {
                acc[i] += scratch[i];
            }
        }

        // A chain with state still has to be run on an exhausted track,
        // or its tail is truncated rather than decaying. `acc` is
        // zeroed, so this is the filter ringing out into silence.
        if self.effects.is_empty() && !produced {
            return Ok(false);
        }
        for fx in self.effects.iter_mut() {
            fx.process(&mut acc[..n], chans);
        }

        // Only the first two channels are positioned: a mono render has
        // nowhere to put a pan, and beyond stereo there is no agreed
        // meaning for a single left-right number.
        if chans >= 2 && self.pan != (1.0, 1.0) {
            for f in 0..frames {
                let base = f * chans;
                acc[base] *= self.pan.0;
                acc[base + 1] *= self.pan.1;
            }
        }

        Ok(true)
    }
}

/// After a clip's read: close its file once it has nothing more to read,
/// or while the render holds more files open than its budget. A free
/// function because the read borrows other fields of the streamer.
fn after_read(source: &mut Source, source_eof: bool) {
    if source_eof {
        source.park();
    } else {
        source.park_if_over();
    }
}

/// Convert a frame count from a source's rate into the project's rate.
///
/// `u128` intermediate so a long clip at a high rate can't overflow the
/// multiply. Identity when the rates match, which keeps the common case
/// bit-for-bit what it was before resampling entered the picture.
fn to_project_frames(source_frames: u64, in_rate: u32, project_rate: u32) -> u64 {
    if in_rate == project_rate || in_rate == 0 {
        return source_frames;
    }
    ((source_frames as u128) * (project_rate as u128) / (in_rate as u128)) as u64
}

/// One chunk through `resampler`, planar `Vec` buffers in and out.
///
/// rubato 1.0 moved the resamplers onto `audioadapter` buffers; this wraps
/// the per-channel vectors the renderer already keeps, sized to the frames the
/// resampler asks for next (the buffers may be longer, as `out_buf` is, sized
/// for `output_frames_max`). Returns `(input frames used, output frames
/// written)`.
pub(crate) fn process_planar(
    resampler: &mut Fft<f32>,
    input: &[Vec<f32>],
    output: &mut [Vec<f32>],
) -> Result<(usize, usize), Error> {
    let channels = resampler.nbr_channels();
    let input = SequentialSliceOfVecs::new(input, channels, resampler.input_frames_next())
        .map_err(Error::ResamplerBuffer)?;
    let mut output =
        SequentialSliceOfVecs::new_mut(output, channels, resampler.output_frames_next())
            .map_err(Error::ResamplerBuffer)?;
    resampler
        .process_into_buffer(&input, &mut output, None)
        .map_err(Error::ResamplerProcess)
}

struct TrackResampler {
    inner: Fft<f32>,
    /// Pre-sized resampler input/output planar buffers.
    in_buf: Vec<Vec<f32>>,
    out_buf: Vec<Vec<f32>>,
    /// Frames per resampler call (== `RESAMPLER_CHUNK_INPUT_FRAMES`).
    chunk_in: usize,
    /// Output frames still to be discarded from the head to cancel the
    /// resampler's own latency (#242).
    ///
    /// `Fft` (fixed input and output) reports `chunk_size_out / 2` of delay, and it was
    /// never queried: every off-rate track came out that much late
    /// relative to tracks already at the project rate — 11.7 ms for
    /// 48k↔44.1k, 65 ms for 8k→44.1k — and because the output is capped
    /// at the expected frame count, the delayed head pushed an equal
    /// slice off the end. In a mix that is a flam against an on-rate
    /// track; on a lone track it clips the last word.
    ///
    /// Discarding here rather than at the end is what also fixes the
    /// tail: `pending_frames` counts only frames that survive the
    /// discard, so the pump keeps feeding zero-padded input until the
    /// track's full length has been produced, which flushes the
    /// resampler.
    delay_remaining: usize,
}

impl TrackStreamer {
    fn open(
        plan: &TrackPlan,
        project_rate: u32,
        out_channels: usize,
        budget: Option<&Arc<OpenSources>>,
    ) -> Result<Self, Error> {
        let reader = WavStreamReader::open(&plan.source_path)?;
        Self::from_reader(plan, project_rate, out_channels, reader, None, budget)
    }

    /// `start_frame` is only used for validated seekable, project-rate WAVs.
    /// With a `budget` the clip's file is closed again unless the clip plays
    /// from the render's first frame and the budget has room.
    fn from_reader(
        plan: &TrackPlan,
        project_rate: u32,
        out_channels: usize,
        mut reader: WavStreamReader,
        start_frame: Option<u64>,
        budget: Option<&Arc<OpenSources>>,
    ) -> Result<Self, Error> {
        let in_rate = reader.sample_rate();
        let in_channels = reader.channels() as usize;
        if in_channels == 0 {
            return Err(Error::Decode(audio_decoder::DecodeError::Corrupt));
        }

        // Clip length in source frames, clamped against actual source
        // length (mirrors M21's `clip_end.min(total_frames)`).
        let total_frames = reader.total_frames();
        let clip_start = plan.source_offset.min(total_frames);
        let clip_end = plan
            .source_offset
            .saturating_add(plan.length)
            .min(total_frames);
        let source_frames = clip_end.saturating_sub(clip_start);

        // Project-rate frame count for this track. u128 to avoid overflow;
        // matches M21's `expected_out_frames` formula bit-for-bit.
        let project_frames_total = to_project_frames(source_frames, in_rate, project_rate);
        let lead_frames = to_project_frames(plan.start_in_track, in_rate, project_rate);
        let (project_frames_emitted, lead_frames_remaining) = match start_frame {
            Some(start) => {
                debug_assert_eq!(in_rate, project_rate);
                let consumed = start.saturating_sub(lead_frames).min(source_frames);
                reader.seek_frame(clip_start + consumed)?;
                (consumed, lead_frames.saturating_sub(start))
            }
            None => {
                reader.skip_frames(plan.source_offset)?;
                (0, lead_frames)
            }
        };
        let src_frames_remaining = source_frames - project_frames_emitted;

        let resampler = if in_rate == project_rate {
            None
        } else {
            let inner = Fft::<f32>::new(
                in_rate as usize,
                project_rate as usize,
                RESAMPLER_CHUNK_INPUT_FRAMES,
                in_channels,
                FixedSync::Both,
            )
            .map_err(Error::ResamplerInit)?;
            let chunk_in = inner.input_frames_next();
            let chunk_out = inner.output_frames_max();
            let delay_remaining = inner.output_delay();
            let in_buf: Vec<Vec<f32>> = (0..in_channels).map(|_| vec![0.0; chunk_in]).collect();
            let out_buf: Vec<Vec<f32>> = (0..in_channels).map(|_| vec![0.0; chunk_out]).collect();
            Some(TrackResampler {
                inner,
                in_buf,
                out_buf,
                chunk_in,
                delay_remaining,
            })
        };

        let pending_planar: Vec<Vec<f32>> = (0..in_channels).map(|_| Vec::new()).collect();

        // Source-side scratch sized for one resampler input chunk (or the
        // master chunk if no resampling is needed).
        let chunk_in_frames = resampler
            .as_ref()
            .map_or_else(|| master_chunk_frames(project_rate), |r| r.chunk_in);
        let source_chunk_interleaved = vec![0.0f32; chunk_in_frames * in_channels];

        // Envelope points are read in project frames from the clip's
        // start. A stored envelope marked `Project` already is; one in
        // the clip's own frames is converted the way the clip's other
        // positions are (#677), which is the identity at the project's
        // rate.
        let volume_envelope: Vec<(u64, f32)> = plan
            .volume_envelope
            .iter()
            .map(|p| {
                let at = match plan.volume_envelope_frames {
                    session::EnvelopeFrames::Project => p.time_samples,
                    session::EnvelopeFrames::Source => {
                        to_project_frames(p.time_samples, in_rate, project_rate)
                    }
                };
                (at, p.gain_db)
            })
            .collect();

        let mut source = Source::new(reader, &plan.source_path, budget)?;
        if lead_frames_remaining > 0 || src_frames_remaining == 0 {
            source.park();
        } else {
            source.park_if_over();
        }

        Ok(Self {
            source,
            in_channels,
            src_frames_remaining,
            eof: project_frames_emitted >= project_frames_total,
            project_frames_emitted,
            project_frames_total,
            gain_db: plan.gain_db,
            out_channels,
            resampler,
            pending_planar,
            pending_frames: 0,
            source_chunk_interleaved,
            source_eof: src_frames_remaining == 0,
            volume_envelope,
            lead_frames_remaining,
        })
    }

    /// Top up `pending_planar` until it holds at least `target_frames` of
    /// project-rate output, or until the source plus resampler tail are
    /// fully drained. Returns once one or the other is true.
    fn fill_pending(&mut self, target_frames: usize) -> Result<(), Error> {
        while self.pending_frames < target_frames && !self.source_finished_and_drained() {
            self.advance_one_resampler_step()?;
        }
        Ok(())
    }

    /// Run one source read + (optional) resampler step, appending to
    /// `pending_planar`. Drains the resampler's tail with zero-padded input
    /// after the source EOFs so we don't lose the trailing samples.
    fn advance_one_resampler_step(&mut self) -> Result<(), Error> {
        match &mut self.resampler {
            None => {
                // No resample: read source frames straight through. Read up
                // to one master chunk's worth, but don't exceed
                // `src_frames_remaining`.
                let want_frames = self.source_chunk_interleaved.len() / self.in_channels;
                let want = (self.src_frames_remaining as usize).min(want_frames);
                if want == 0 {
                    self.source_eof = true;
                    return Ok(());
                }
                let dst = &mut self.source_chunk_interleaved[..want * self.in_channels];
                let got = self.source.reader()?.read_frames(dst)?;
                if got == 0 {
                    // Underflow vs header — treat the remaining clip window
                    // as silence (matches M21, which trimmed against the
                    // actual decoded length).
                    self.src_frames_remaining = 0;
                    self.source_eof = true;
                    self.source.park();
                    return Ok(());
                }
                self.src_frames_remaining -= got as u64;
                if got < want || self.src_frames_remaining == 0 {
                    self.source_eof = true;
                }
                after_read(&mut self.source, self.source_eof);
                // Append straight to pending_planar (deinterleave).
                for ch in 0..self.in_channels {
                    self.pending_planar[ch].reserve(got);
                    for f in 0..got {
                        self.pending_planar[ch].push(dst[f * self.in_channels + ch]);
                    }
                }
                self.pending_frames += got;
                Ok(())
            }
            Some(rs) => {
                // Resample path: one resampler step consumes exactly
                // `chunk_in` source frames (zero-padded if necessary) and
                // emits `chunk_out` project-rate frames.
                if self.source_eof
                    && self.project_frames_emitted + (self.pending_frames as u64)
                        >= self.project_frames_total
                {
                    // Resampler tail already drained AND we have enough
                    // pending output to satisfy the per-track expected
                    // length; nothing more to do.
                    return Ok(());
                }

                // Build the input chunk: read up to `chunk_in` source
                // frames; zero-pad the rest.
                let chunk_in = rs.chunk_in;
                let want = (self.src_frames_remaining as usize).min(chunk_in);
                let mut got = 0usize;
                if want > 0 {
                    let dst = &mut self.source_chunk_interleaved[..want * self.in_channels];
                    got = self.source.reader()?.read_frames(dst)?;
                    if got > 0 {
                        for ch in 0..self.in_channels {
                            for f in 0..got {
                                rs.in_buf[ch][f] = dst[f * self.in_channels + ch];
                            }
                        }
                    }
                    self.src_frames_remaining -= got as u64;
                }
                // Zero-pad the rest of the input chunk.
                for ch in 0..self.in_channels {
                    for f in got..chunk_in {
                        rs.in_buf[ch][f] = 0.0;
                    }
                }
                if got < want || self.src_frames_remaining == 0 {
                    self.source_eof = true;
                }
                after_read(&mut self.source, self.source_eof);

                let (_in_used, out_written) =
                    process_planar(&mut rs.inner, &rs.in_buf, &mut rs.out_buf)?;

                // Drop the resampler's own latency off the front before
                // anything sees it (#242). Only what survives is counted,
                // so the pump keeps going — on zero-padded input once the
                // source is exhausted — until the track's full length has
                // been produced. That is what flushes the tail the delay
                // used to push off the end.
                let skip = rs.delay_remaining.min(out_written);
                rs.delay_remaining -= skip;
                let kept = out_written - skip;

                // Append the FULL remainder (not truncated to expected).
                // The truncation happens when `next_chunk` consumes
                // pending and hits `project_frames_total`.
                for ch in 0..self.in_channels {
                    self.pending_planar[ch].extend_from_slice(&rs.out_buf[ch][skip..out_written]);
                }
                self.pending_frames += kept;
                Ok(())
            }
        }
    }

    fn source_finished_and_drained(&self) -> bool {
        // For unity rate: source EOF means no more input. For resample: the
        // resampler may still have a tail in its internal state, but
        // `Fft` produces output strictly per call; once we stop
        // calling it (because we've already accumulated `project_frames_total`
        // samples in pending or already emitted) we're done.
        if self.resampler.is_none() {
            self.source_eof
        } else {
            self.source_eof
                && self.project_frames_emitted + (self.pending_frames as u64)
                    >= self.project_frames_total
        }
    }

    /// Emit up to `want` project-rate, project-channel-count interleaved,
    /// gained samples into `dst` starting at frame 0. `dst` must be sized
    /// for `want * out_channels` samples; only the first
    /// `returned_frames * out_channels` are written.
    ///
    /// Returns the number of project-rate frames written. A return less
    /// than `want` means this track will not contribute beyond that point —
    /// the caller pads master output with zeros.
    ///
    /// A clip that starts partway into its track emits that many frames of
    /// silence first. The silence is written explicitly rather than left to
    /// the caller: the master loop sums exactly `got * channels` samples
    /// from a scratch buffer it deliberately does not clear, so anything
    /// counted in the return value has to actually be in `dst`.
    fn next_chunk(&mut self, want: usize, dst: &mut [f32]) -> Result<usize, Error> {
        if want == 0 {
            return Ok(0);
        }
        let mut written = 0usize;
        if self.lead_frames_remaining > 0 {
            let n = (self.lead_frames_remaining as usize).min(want);
            for v in &mut dst[..n * self.out_channels] {
                *v = 0.0;
            }
            self.lead_frames_remaining -= n as u64;
            written = n;
            if written == want {
                return Ok(written);
            }
        }
        let got = self.next_audio_chunk(want - written, &mut dst[written * self.out_channels..])?;
        Ok(written + got)
    }

    /// [`next_chunk`](Self::next_chunk) past the leading silence: the clip's
    /// own audio, resampled, channel-mapped and gained.
    fn next_audio_chunk(&mut self, want: usize, dst: &mut [f32]) -> Result<usize, Error> {
        if self.eof || want == 0 {
            return Ok(0);
        }
        // Cap by per-track expected total (truncates resampler tail to
        // match M21).
        let project_remaining = self
            .project_frames_total
            .saturating_sub(self.project_frames_emitted) as usize;
        let want = want.min(project_remaining);
        if want == 0 {
            self.eof = true;
            return Ok(0);
        }

        self.fill_pending(want)?;

        let avail = self.pending_frames.min(want);
        if avail == 0 {
            // Should not happen if project_remaining > 0 and source isn't
            // truncated — defensive guard.
            self.eof = true;
            return Ok(0);
        }

        // Emit `avail` frames: channel-map (mono->N, N->N, N->1) and apply
        // gain. Writes into `dst[..avail*out_channels]`.
        emit_frames(
            &self.pending_planar,
            avail,
            self.in_channels,
            self.out_channels,
            self.gain_db,
            dst,
        )?;

        // Apply per-clip volume envelope on top of the track gain.
        // Each frame at project-rate position `project_frames_emitted + f`
        // is scaled by the envelope's interpolated linear factor.
        if !self.volume_envelope.is_empty() {
            let base_frame = self.project_frames_emitted;
            for f in 0..avail {
                let frame = base_frame + f as u64;
                let env_db = interp_envelope_gain_db(&self.volume_envelope, frame);
                let env_linear = 10.0_f32.powf(env_db / 20.0);
                let start = f * self.out_channels;
                let end = start + self.out_channels;
                for s in &mut dst[start..end] {
                    *s *= env_linear;
                }
            }
        }

        // Effects and pan used to run here, per streamer. They belong to
        // the *track*, and a streamer is one *clip* — see
        // `TrackMix::render_chunk`, which now owns both (#243).

        // Drain `avail` frames from the front of `pending_planar`.
        for ch in 0..self.in_channels {
            self.pending_planar[ch].drain(..avail);
        }
        self.pending_frames -= avail;
        self.project_frames_emitted += avail as u64;
        if self.project_frames_emitted >= self.project_frames_total {
            self.eof = true;
        }
        Ok(avail)
    }
}

/// Channel-map `frames` frames of planar input at `in_channels` to
/// interleaved output at `out_channels`, applying linear `gain_db` to each
/// output sample.
///
/// The mapping rules match M21's [`prepare_track`]: identity, mono ->
/// N-channel by duplication, N-channel -> mono by mean, anything else is
/// rejected.
///
/// `clippy::needless_range_loop` is suppressed: indexed loops are deliberate
/// here for determinism-by-inspection (no iterator-adapter aliasing surprises
/// across rustc versions), matching the M21 channel-map code this replaces.
#[allow(clippy::needless_range_loop)]
fn emit_frames(
    pending_planar: &[Vec<f32>],
    frames: usize,
    in_channels: usize,
    out_channels: usize,
    gain_db: f32,
    dst: &mut [f32],
) -> Result<(), Error> {
    let factor = if gain_db == 0.0 {
        1.0f32
    } else {
        10f32.powf(gain_db / 20.0)
    };
    if in_channels == out_channels {
        for f in 0..frames {
            for ch in 0..out_channels {
                dst[f * out_channels + ch] = pending_planar[ch][f] * factor;
            }
        }
        Ok(())
    } else if in_channels == 1 && out_channels > 1 {
        for f in 0..frames {
            let v = pending_planar[0][f] * factor;
            for ch in 0..out_channels {
                dst[f * out_channels + ch] = v;
            }
        }
        Ok(())
    } else if in_channels > 1 && out_channels == 1 {
        let recip = 1.0 / in_channels as f32;
        for f in 0..frames {
            let mut sum = 0.0f32;
            for ch in 0..in_channels {
                sum += pending_planar[ch][f];
            }
            dst[f] = sum * recip * factor;
        }
        Ok(())
    } else {
        Err(Error::UnsupportedChannelMap {
            from: in_channels as u16,
            to: out_channels as u16,
        })
    }
}

/// Check one contributing source without advancing it. A failed check retains
/// the legacy prefix path for the entire render, including earlier clips.
fn seekable_reader(
    plan: &TrackPlan,
    output_identity: Option<&session::live::Identity>,
    project_rate: u32,
    channels: usize,
) -> Option<WavStreamReader> {
    if plan.effects.iter().any(|effect| !effect.bypassed) {
        return None;
    }
    // `identify` opens the source, so check its kind before that open as
    // well as inside `open_seekable`; a FIFO must go straight to the
    // legacy reader. Like the output check, this is point-in-time.
    if !std::fs::metadata(&plan.source_path).ok()?.is_file() {
        return None;
    }
    if let Some(output) = output_identity {
        let source = session::live::identify(&plan.source_path).ok()?;
        if source.id() == output.id() {
            return None;
        }
    }
    let reader = WavStreamReader::open_seekable(&plan.source_path)?;
    if reader.sample_rate() != project_rate {
        return None;
    }
    let input_channels = usize::from(reader.channels());
    if input_channels != channels && input_channels != 1 && channels != 1 {
        // A clip that ends before the range can still trigger an
        // unsupported mapping while the legacy path warms its prefix.
        return None;
    }
    Some(reader)
}

/// Return positioned streamers only when every contributing clip can be
/// advanced without losing effect history or changing decoder behaviour.
/// New effect kinds are ineligible by default; only bypassed entries are
/// known to need no history. Off-rate sources retain the FFT warm-up path.
fn seekable_streamers(
    state: &SessionState,
    graph: &RenderGraph,
    project_rate: u32,
    channels: usize,
    start_frame: usize,
    out: &Path,
    budget: Option<&Arc<OpenSources>>,
) -> Option<Vec<Option<TrackStreamer>>> {
    if state.master_chain.iter().any(|effect| !effect.bypassed)
        || state
            .bus_routing
            .buses
            .iter()
            .any(|bus| bus.effects.iter().any(|effect| !effect.bypassed))
    {
        return None;
    }
    // A public engine caller can render onto a source even though its usual
    // callers refuse that destination. Keep the old path for aliases and
    // for any existing destination whose identity cannot be established.
    // This is a point-in-time check, not protection against replacement by
    // another process between checking the paths and opening the writer.
    let output_identity = match std::fs::metadata(out) {
        Ok(metadata) if metadata.is_file() => Some(session::live::identify(out).ok()?),
        Ok(_) => return None,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return None,
    };
    // Each clip is checked and positioned in one step, so its file can be
    // closed before the next one opens ([`crate::open_sources`]). Any clip
    // that does not qualify drops the ones made so far and keeps the old
    // path for the whole render, as checking them all first did.
    let mut streamers = Vec::with_capacity(graph.tracks.len());
    for plan in &graph.tracks {
        if !plan.contributes || plan.length == 0 {
            streamers.push(None);
            continue;
        }
        let reader = seekable_reader(plan, output_identity.as_ref(), project_rate, channels)?;
        let streamer = TrackStreamer::from_reader(
            plan,
            project_rate,
            channels,
            reader,
            Some(start_frame as u64),
            budget,
        )
        .ok()?;
        streamers.push(Some(streamer));
    }
    Some(streamers)
}

/// Inspect source headers in graph order, retaining the original error order,
/// to size the render without decoding samples. Each regular file is closed
/// once its header is read, so sizing a render holds one file at a time
/// ([`crate::open_sources`]); anything else stays open until sizing ends, as
/// every reader once did, so a FIFO's writer still has a reader meanwhile.
fn streaming_dimensions(graph: &RenderGraph) -> Result<(u16, u64), Error> {
    // Figure out the project-side channel count (max of contributing
    // sources) without decoding any audio. We peek WAV headers via the
    // streaming reader's metadata.
    let mut max_channels: u16 = 1;
    let mut total_project_frames: u64 = 0;
    let mut held: Vec<WavStreamReader> = Vec::new();

    for plan in &graph.tracks {
        if !plan.contributes || plan.length == 0 {
            continue;
        }
        let reader = WavStreamReader::open(&plan.source_path)?;
        if reader.channels() > max_channels {
            max_channels = reader.channels();
        }
        // A panned mono source has to widen the mix, or the pan is
        // silently discarded — which is the bug this whole path exists
        // to fix, reintroduced one layer down.
        if plan.pan != 0.0 && max_channels < 2 {
            max_channels = 2;
        }
        // Project-rate length per track; total render length = max.
        let in_rate = reader.sample_rate();
        let total_frames = reader.total_frames();
        let clip_start = plan.source_offset.min(total_frames);
        let clip_end = plan
            .source_offset
            .saturating_add(plan.length)
            .min(total_frames);
        let src_frames = clip_end.saturating_sub(clip_start);
        // The render runs until the last clip *ends*, which is where it
        // starts plus how long it is — not merely the longest clip. A
        // two-second clip parked at 0:30 makes a 32-second render.
        let clip_end_in_project =
            to_project_frames(src_frames, in_rate, graph.project_sample_rate).saturating_add(
                to_project_frames(plan.start_in_track, in_rate, graph.project_sample_rate),
            );
        if clip_end_in_project > total_project_frames {
            total_project_frames = clip_end_in_project;
        }
        if !std::fs::metadata(&plan.source_path).is_ok_and(|m| m.is_file()) {
            held.push(reader);
        }
    }

    // Drop the peek readers; the streamers below open fresh ones because
    // `WavStreamReader::skip_frames` operates from "frames already
    // consumed" and we want consumption from zero.
    drop(held);

    Ok((max_channels, total_project_frames))
}

fn open_streamers(
    graph: &RenderGraph,
    project_rate: u32,
    chans: usize,
    budget: Option<&Arc<OpenSources>>,
) -> Result<Vec<Option<TrackStreamer>>, Error> {
    let mut streamers = Vec::with_capacity(graph.tracks.len());
    for plan in &graph.tracks {
        if !plan.contributes || plan.length == 0 {
            streamers.push(None);
            continue;
        }
        streamers.push(Some(TrackStreamer::open(
            plan,
            project_rate,
            chans,
            budget,
        )?));
    }
    Ok(streamers)
}

/// One effect chain per track, shared across its clips and render chunks.
struct StreamingTracks {
    streamers: Vec<Option<TrackStreamer>>,
    track_mixes: Vec<TrackMix>,
    track_chunk: Vec<f32>,
    track_acc: Vec<f32>,
    chans: usize,
}

impl StreamingTracks {
    fn new(
        plans: &[TrackPlan],
        streamers: Vec<Option<TrackStreamer>>,
        project_rate: u32,
        chans: usize,
        chunk_frames: usize,
    ) -> Self {
        // Per-track scratch (one per call to `next_chunk`) sized for
        // `chunk_frames * chans`. Preallocated once and reused across master
        // chunks AND tracks, since track streamers run sequentially.
        let track_chunk = vec![0.0f32; chunk_frames * chans];
        // Where a track's clips are summed before its chain and pan run.
        // Separate from `track_chunk` because both are live at once: clips
        // land in the scratch and accumulate here.
        let track_acc = vec![0.0f32; chunk_frames * chans];

        // Plan entries are per *clip*, so several of them can name the same
        // track. Group them into one `TrackMix` each — one effect chain per
        // track, shared by all of that track's streamers, which is the whole
        // of #243. First-appearance order is graph order is `state.tracks`
        // order, so the determinism invariant is unaffected.
        //
        // The chains are built here, before the loop, so each keeps its
        // state across chunks *and* across the clips of its track — the same
        // reason bus and master chains persist across chunks. Every entry
        // in a group carries the same track's `effects` and `pan`, so the
        // first one speaks for the group.
        let groups = group_by_track(plans);
        let mut track_mixes: Vec<TrackMix> = Vec::with_capacity(groups.len());
        for (track_index, entries) in groups {
            // A group with no live streamer is a track that does not reach
            // the mix — muted, un-soloed, or zero-length. Its chain is not
            // built, which is an optimisation now and was more than that
            // before #520: `build` used to reject an unknown or
            // non-streamable effect kind, and that error failed the whole
            // render. Before the clips were grouped, the chain was built
            // inside `TrackStreamer::open`, which these plans never reached
            // — so building one here would have newly broken a render over
            // an effect on a track nobody can hear. Caught in review on
            // #312.
            if !entries.iter().any(|&pi| streamers[pi].is_some()) {
                continue;
            }
            let plan = &plans[entries[0]];
            track_mixes.push(TrackMix {
                track_index,
                effects: crate::effect_chain::build(&plan.effects, project_rate, chans),
                pan: pan_gains(plan.pan),
                entries,
            });
        }

        Self {
            streamers,
            track_mixes,
            track_chunk,
            track_acc,
            chans,
        }
    }

    // Warm only track chains. Bus and master chains are created afterward,
    // matching the legacy prefix path; they are not warmed here.
    fn warm_prefix(
        &mut self,
        start_frame: usize,
        chunk_frames: usize,
        cancel: &dyn Fn() -> bool,
    ) -> Result<bool, Error> {
        let chans = self.chans;
        let mut to_skip = start_frame;
        while to_skip > 0 {
            if cancel() {
                return Ok(false);
            }
            let step = to_skip.min(chunk_frames);
            for mix in self.track_mixes.iter_mut() {
                mix.render_chunk(
                    &mut self.streamers,
                    step,
                    chans,
                    &mut self.track_chunk,
                    &mut self.track_acc,
                )?;
            }
            to_skip -= step;
        }
        Ok(true)
    }

    fn mix_chunk(
        &mut self,
        state: &SessionState,
        any_solo: bool,
        this_chunk: usize,
        dst: &mut [f32],
        buses: &mut StreamingBuses,
        cancel: &dyn Fn() -> bool,
    ) -> Result<bool, Error> {
        let chans = self.chans;
        // Sum each track's contribution. Track order is graph order ==
        // state.tracks insertion order. Per-sample summation order is fixed
        // by track index, then by interleaved sample index. See determinism
        // invariant.
        for (n, mix) in self.track_mixes.iter_mut().enumerate() {
            // A block of a project with many tracks can take seconds (4 s
            // for the costliest project the server's caps allow, #1376), so
            // it is checked within too, every few tracks: a render the
            // meter stops ends near the moment its time runs out. A block
            // left half-mixed is never written.
            if n > 0 && n % TRACKS_PER_CHECK == 0 && cancel() {
                return Ok(false);
            }
            // Secondary mute/solo gate — primary is plan.contributes resolved
            // at graph-build time; this call ensures the predicate is live
            // and exercised so dead-code elimination cannot remove it.
            // A plan entry is one *clip*, so its position no longer names a
            // track; the owning index travels on the plan.
            let track = &state.tracks[mix.track_index];
            if !should_include_track(track.muted, track.soloed, any_solo) {
                continue;
            }
            // One call per track, not per clip: the clips are summed
            // inside, then the track's chain and pan run on the sum.
            if !mix.render_chunk(
                &mut self.streamers,
                this_chunk,
                chans,
                &mut self.track_chunk,
                &mut self.track_acc,
            )? {
                continue;
            }
            let n = this_chunk * chans;
            for (sample, track_sample) in dst[..n].iter_mut().zip(&self.track_acc[..n]) {
                *sample += *track_sample;
            }

            // Sends are parallel: the track has already gone to master
            // at full level, and this adds a scaled copy on top. The tap
            // is post-fader because `self.track_acc` is the finished track —
            // gain, automation, effects and pan all applied.
            for &(bus_index, level) in &buses.track_sends[mix.track_index] {
                let bus = &mut buses.chunks[bus_index];
                for (sample, track_sample) in bus[..n].iter_mut().zip(&self.track_acc[..n]) {
                    *sample += *track_sample * level;
                }
            }
        }

        Ok(true)
    }
}

/// How many tracks a block mixes between two stop checks inside it
/// ([`StreamingTracks::mix_chunk`]). A project with fewer is checked only
/// between blocks.
const TRACKS_PER_CHECK: usize = 16;

/// Parallel sends and their persistent bus chains in declaration order.
struct StreamingBuses {
    chains: Vec<Vec<Box<dyn audio_dsp::Processor>>>,
    chunks: Vec<Vec<f32>>,
    track_sends: Vec<Vec<(usize, f32)>>,
}

impl StreamingBuses {
    fn new(
        state: &SessionState,
        project_rate: u32,
        chans: usize,
        chunk_frames: usize,
    ) -> Result<Self, Error> {
        // Bus routing. Each bus gets a scratch buffer and its own effect
        // chain, both built once so the chains keep state across chunks —
        // same reason the master chain persists across chunks.
        //
        // A send naming a bus that does not exist is an error rather than a
        // skipped send: dropping it silently would mean the mix is missing
        // a signal path the session says is there, which is the failure
        // `master_chain` had before #110.
        // Inferred rather than annotated so this crate doesn't take a
        // `uuid` dependency for one type name.
        let bus_ids: Vec<_> = state.bus_routing.buses.iter().map(|b| b.id).collect();
        for track in &state.tracks {
            for send in &track.sends {
                if !bus_ids.contains(&send.bus_id) {
                    return Err(Error::UnknownBus(send.bus_id.to_string()));
                }
            }
        }
        let bus_chains: Vec<Vec<Box<dyn audio_dsp::Processor>>> = state
            .bus_routing
            .buses
            .iter()
            .map(|b| crate::effect_chain::build(&b.effects, project_rate, chans))
            .collect();
        let bus_chunks: Vec<Vec<f32>> = vec![vec![0.0; chunk_frames * chans]; bus_ids.len()];

        // Per-track send levels, resolved to bus indices once rather than
        // looked up by uuid inside the sample loop.
        let track_sends: Vec<Vec<(usize, f32)>> = state
            .tracks
            .iter()
            .map(|t| {
                t.sends
                    .iter()
                    .filter_map(|s| {
                        bus_ids
                            .iter()
                            .position(|id| *id == s.bus_id)
                            .map(|i| (i, 10.0f32.powf(s.level_db / 20.0)))
                    })
                    .collect()
            })
            .collect();

        Ok(Self {
            chains: bus_chains,
            chunks: bus_chunks,
            track_sends,
        })
    }

    fn clear(&mut self, this_chunk: usize, chans: usize) {
        for bus in self.chunks.iter_mut() {
            for v in bus[..this_chunk * chans].iter_mut() {
                *v = 0.0;
            }
        }
    }

    fn mix_into_master(&mut self, this_chunk: usize, chans: usize, dst: &mut [f32]) {
        // Bus chains, then buses into master. Declaration order
        // throughout, per the determinism invariant.
        for (bus_index, chain) in self.chains.iter_mut().enumerate() {
            let bus = &mut self.chunks[bus_index][..this_chunk * chans];
            for processor in chain.iter_mut() {
                processor.process(bus, chans);
            }
            for i in 0..bus.len() {
                dst[i] += bus[i];
            }
        }
    }
}

fn write_streaming_chunk(
    writer: &mut WavWriter<std::io::BufWriter<std::fs::File>>,
    dst: &[f32],
    peak: &mut f32,
) -> Result<(), Error> {
    // Quantize and write this chunk; track running peak.
    for &s in dst.iter() {
        let abs = s.abs();
        if abs > *peak {
            *peak = abs;
        }
        let q = (s * 32_768.0)
            .round()
            .clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        writer.write_sample(q)?;
    }
    Ok(())
}

/// Set up either positioned sources or the legacy readers before validating
/// the range, preserving the original opening and error order.
fn range_streamers(
    state: &SessionState,
    graph: &RenderGraph,
    chans: usize,
    total_frames: usize,
    out: &Path,
    range: Option<TimeRange>,
) -> Result<(Vec<Option<TrackStreamer>>, bool), Error> {
    let project_rate = graph.project_sample_rate;
    let budget = (!writes_onto_a_source(graph, out)).then(|| OpenSources::new(MAX_OPEN_SOURCES));
    let budget = budget.as_ref();
    // Keep the old setup and error ordering for invalid ranges: the legacy
    // path opens and skips each clip before it validates the range.
    let seek_start = range
        .and_then(|_| resolve_range(range, total_frames).ok())
        .map(|(start, _)| start)
        .filter(|&start| start > 0);
    let fast_streamers = seek_start.and_then(|start| {
        seekable_streamers(state, graph, project_rate, chans, start, out, budget)
    });
    let sought = fast_streamers.is_some();
    // Track index -> Option mirrors `graph.tracks`, preserving mix order.
    let streamers = if let Some(streamers) = fast_streamers {
        streamers
    } else {
        open_streamers(graph, project_rate, chans, budget)?
    };

    Ok((streamers, sought))
}

/// Whether `out` is, or may be, one of the render's own sources: the same
/// file by any name, or one whose identity cannot be established. Such a
/// render holds every reader open for its whole length, as all renders once
/// did, because a reader opened again would read what the render is
/// writing. A point-in-time check, like the seek path's.
fn writes_onto_a_source(graph: &RenderGraph, out: &Path) -> bool {
    let output = match std::fs::metadata(out) {
        Ok(metadata) if metadata.is_file() => match session::live::identify(out) {
            Ok(identity) => identity,
            Err(_) => return true,
        },
        Ok(_) => return true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        Err(_) => return true,
    };
    let mut seen = std::collections::HashSet::new();
    graph
        .tracks
        .iter()
        .filter(|plan| plan.contributes && plan.length > 0)
        .filter(|plan| seen.insert(plan.source_path.as_path()))
        .any(|plan| match session::live::identify(&plan.source_path) {
            Ok(source) => source.id() == output.id(),
            Err(_) => true,
        })
}

fn render_streaming(
    state: &SessionState,
    graph: &RenderGraph,
    out: &Path,
    range: Option<TimeRange>,
    cancel: &dyn Fn() -> bool,
) -> Result<RenderOutcome, Error> {
    // Recompute any_solo here so should_include_track can act as a secondary
    // gate inside the mix loop (the primary gate is plan.contributes, which
    // graph::build already resolves). Both gates must agree by construction.
    let any_solo = state.tracks.iter().any(|t| t.soloed);
    // The render's memory, asked before any source is opened and held to its
    // end: its readers first, then (once their headers name the channels)
    // its buffers.
    let contributing = graph
        .tracks
        .iter()
        .filter(|p| p.contributes && p.length > 0)
        .count();
    let readers = crate::admission::reader_bytes(contributing);
    let _readers =
        crate::admission::admit(readers).ok_or_else(|| crate::admission::refused(readers))?;
    let (max_channels, total_project_frames) = streaming_dimensions(graph)?;

    let project_rate = graph.project_sample_rate;
    let chans = max_channels as usize;

    let buffers = crate::admission::buffer_bytes(contributing, project_rate, chans);
    // Refused past the whole budget with the readers counted too: those
    // already hold their share of it.
    let _buffers = crate::admission::admit(buffers)
        .ok_or_else(|| crate::admission::refused(readers.saturating_add(buffers)))?;

    let total_frames = total_project_frames as usize;
    let (streamers, sought) = range_streamers(state, graph, chans, total_frames, out, range)?;

    let (start_frame, end_frame) = resolve_range(range, total_frames)?;
    let frames_to_write = end_frame - start_frame;

    let spec = WavSpec {
        channels: max_channels,
        sample_rate: project_rate,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    if cancel() {
        return Ok(RenderOutcome::Cancelled);
    }
    crate::encode::check_wav_size((frames_to_write as u64).saturating_mul(chans as u64), 2)?;
    let mut writer = WavWriter::create(out, spec)?;
    let mut peak: f32 = 0.0;

    let chunk_frames = master_chunk_frames(project_rate);
    let mut master_chunk = vec![0.0f32; chunk_frames * chans];
    let mut tracks =
        StreamingTracks::new(&graph.tracks, streamers, project_rate, chans, chunk_frames);
    if start_frame > 0 && !sought && !tracks.warm_prefix(start_frame, chunk_frames, cancel)? {
        return Ok(RenderOutcome::Cancelled);
    }

    let mut buses = StreamingBuses::new(state, project_rate, chans, chunk_frames)?;

    // The master chain, instantiated once so its processors keep their
    // state across chunks. Built before the loop rather than inside it
    // for exactly that reason — a chain rebuilt per chunk would reset
    // every filter's delay line at each seam.
    //
    // An entry the renderer cannot run is left out of the chain, and
    // `render` reports it. A master chain used to be ignored outright, so
    // a session with master effects rendered as though they were absent
    // and said nothing; then an unusable entry failed the render, which
    // made the whole mix unrenderable over one stored effect (#520).
    let mut master = crate::effect_chain::build(&state.master_chain, project_rate, chans);

    // Master chunk loop. Emits exactly `frames_to_write` project-rate
    // frames in total; the final chunk may be partial.
    let mut frames_remaining = frames_to_write;
    while frames_remaining > 0 {
        if cancel() {
            return Ok(RenderOutcome::Cancelled);
        }
        let this_chunk = frames_remaining.min(chunk_frames);
        let dst = &mut master_chunk[..this_chunk * chans];
        // Zero out the master chunk before summing.
        for v in dst.iter_mut() {
            *v = 0.0;
        }
        buses.clear(this_chunk, chans);
        if !tracks.mix_chunk(state, any_solo, this_chunk, dst, &mut buses, cancel)? {
            return Ok(RenderOutcome::Cancelled);
        }
        buses.mix_into_master(this_chunk, chans, dst);

        // Master chain, in declaration order — see the determinism
        // invariant. Runs after the sum and before the peak, so the
        // reported peak is the level actually written to the file.
        for processor in master.iter_mut() {
            processor.process(dst, chans);
        }

        write_streaming_chunk(&mut writer, dst, &mut peak)?;

        frames_remaining -= this_chunk;
    }

    if cancel() {
        return Ok(RenderOutcome::Cancelled);
    }
    writer.finalize()?;

    Ok(RenderOutcome::Complete(RenderReport {
        frames_written: frames_to_write as u64,
        sample_rate: project_rate,
        channels: max_channels,
        peak_dbfs: peak_to_dbfs(peak),
        warnings: Vec::new(),
    }))
}

/// Buffered per-track resample helper, retained for parity testing.
///
/// This is M21's resample-then-truncate path lifted out so the M22
/// streaming implementation can demonstrate that it produces the same
/// per-track output for any source/project rate combination. It is NOT
/// called by the production render path (which streams) but is exported
/// because the byte-identity integration test compares against a buffered
/// reference render assembled in-test from this helper plus the M21
/// channel-map / gain / sum primitives.
///
/// Stays public (rather than `pub(crate)`) so the integration test in
/// `tests/streaming.rs` — which compiles as a separate crate — can call it.
/// Production code MUST NOT use this helper; reach for the streaming path
/// via [`render_state_to_wav`](crate::render_state_to_wav) instead.
#[doc(hidden)]
pub fn buffered_resample_track(
    samples: &[f32],
    in_rate: u32,
    out_rate: u32,
    channels: usize,
) -> Result<Vec<f32>, Error> {
    if samples.is_empty() {
        return Ok(Vec::new());
    }
    let in_frames = samples.len() / channels;
    let mut resampler = Fft::<f32>::new(
        in_rate as usize,
        out_rate as usize,
        RESAMPLER_CHUNK_INPUT_FRAMES,
        channels,
        FixedSync::Both,
    )
    .map_err(Error::ResamplerInit)?;
    let chunk = resampler.input_frames_next();

    let mut planar: Vec<Vec<f32>> = (0..channels)
        .map(|ch| {
            (0..in_frames)
                .map(|f| samples[f * channels + ch])
                .collect::<Vec<f32>>()
        })
        .collect();
    let pad_to = in_frames.div_ceil(chunk) * chunk;
    for plane in &mut planar {
        plane.resize(pad_to, 0.0);
    }

    let mut out_planes: Vec<Vec<f32>> = (0..channels).map(|_| Vec::new()).collect();
    let mut in_buf: Vec<Vec<f32>> = (0..channels).map(|_| vec![0.0f32; chunk]).collect();
    let out_chunk = resampler.output_frames_max();
    let mut out_buf: Vec<Vec<f32>> = (0..channels).map(|_| vec![0.0f32; out_chunk]).collect();

    let expected_out_frames =
        ((in_frames as u128) * (out_rate as u128) / (in_rate as u128)) as usize;

    // The resampler's own latency, discarded from the head below (#242).
    // The streaming path does the same thing chunk by chunk; both have to
    // agree or the byte-identity test in `tests/streaming.rs` is comparing
    // a corrected render against an uncorrected one.
    let delay = resampler.output_delay();

    // Keep feeding — zero chunks once the real input runs out — until
    // enough output exists to cover the expected length *plus* the delay
    // that is about to be thrown away. Stopping at `pad_to`, as this used
    // to, left the last `delay` frames of the track unrendered.
    let mut pos = 0;
    let target = expected_out_frames + delay;
    while out_planes[0].len() < target {
        for ch in 0..channels {
            if pos + chunk <= pad_to {
                in_buf[ch].copy_from_slice(&planar[ch][pos..pos + chunk]);
            } else {
                in_buf[ch].iter_mut().for_each(|v| *v = 0.0);
            }
        }
        let (_in_used, out_written) = process_planar(&mut resampler, &in_buf, &mut out_buf)?;
        if out_written == 0 {
            // A resampler that stops producing would otherwise spin here.
            break;
        }
        for ch in 0..channels {
            out_planes[ch].extend_from_slice(&out_buf[ch][..out_written]);
        }
        pos += chunk;
    }

    for plane in &mut out_planes {
        let skip = delay.min(plane.len());
        plane.drain(..skip);
    }

    for plane in &mut out_planes {
        if plane.len() > expected_out_frames {
            plane.truncate(expected_out_frames);
        } else if plane.len() < expected_out_frames {
            plane.resize(expected_out_frames, 0.0);
        }
    }

    let mut out = Vec::with_capacity(expected_out_frames * channels);
    #[allow(clippy::needless_range_loop)]
    for f in 0..expected_out_frames {
        for ch in 0..channels {
            out.push(out_planes[ch][f]);
        }
    }
    Ok(out)
}

fn report_from_decoded(decoded: &DecodedAudio) -> RenderReport {
    let chans = decoded.channels as usize;
    let frames = (decoded.samples.len() / chans) as u64;
    let mut peak: f32 = 0.0;
    for s in &decoded.samples {
        let a = s.abs();
        if a > peak {
            peak = a;
        }
    }
    RenderReport {
        frames_written: frames,
        sample_rate: decoded.sample_rate,
        channels: decoded.channels,
        peak_dbfs: peak_to_dbfs(peak),
        warnings: Vec::new(),
    }
}

fn peak_to_dbfs(peak: f32) -> f32 {
    if peak <= 0.0 {
        f32::NEG_INFINITY
    } else {
        20.0 * peak.log10()
    }
}

/// Determine whether a track should contribute samples to the mix.
///
/// This mirrors the logic already baked into [`graph::build`]'s `contributes`
/// flag, but is kept here as a named, independently-testable predicate so that
/// the render loop can be audited in isolation and future callers (e.g. a
/// live-playback path that bypasses graph building) have a single source of
/// truth.
///
/// Rules (Audacity parity):
/// * A muted track never contributes, regardless of solo.
/// * If any track is soloed (`any_solo == true`), only soloed tracks contribute.
/// * Otherwise every unmuted track contributes.
pub(crate) fn should_include_track(muted: bool, soloed: bool, any_solo: bool) -> bool {
    if muted {
        return false;
    }
    if any_solo {
        return soloed;
    }
    true
}

#[cfg(test)]
mod track_grouping_tests {
    use super::{group_by_track, TrackPlan};

    /// A plan entry for a clip of `track_index`. Only that field is read
    /// by the grouping, but the rest have to be filled to build one.
    fn entry(track_index: usize) -> TrackPlan {
        TrackPlan {
            source_path: std::path::PathBuf::from("x.wav"),
            track_index,
            gain_db: 0.0,
            pan: 0.0,
            source_offset: 0,
            start_in_track: 0,
            length: 100,
            contributes: true,
            volume_envelope: Vec::new(),
            volume_envelope_frames: session::EnvelopeFrames::default(),
            effects: Vec::new(),
        }
    }

    /// The #243 property: a track split into N clips is still **one**
    /// group, so it gets one effect chain rather than N.
    #[test]
    fn a_split_track_is_one_group() {
        let groups = group_by_track(&[entry(0), entry(0), entry(0)]);
        assert_eq!(
            groups.len(),
            1,
            "three clips of one track produced {} groups; each would get its own effect chain, \
             which is #243",
            groups.len()
        );
        assert_eq!(
            groups[0],
            (0, vec![0, 1, 2]),
            "all three clips must be in it"
        );
    }

    /// And the converse, so the grouping cannot pass the test above by
    /// simply collapsing everything into one group.
    #[test]
    fn separate_tracks_stay_separate() {
        let groups = group_by_track(&[entry(0), entry(1), entry(2)]);
        assert_eq!(groups.len(), 3, "three distinct tracks must not be merged");
    }

    /// Interleaved entries still group, and groups keep first-appearance
    /// order — which is `state.tracks` order, and therefore the mix
    /// order the determinism invariant pins.
    #[test]
    fn grouping_is_order_preserving_and_not_positional() {
        // Track 2 appears first, and track 1's clips are not adjacent.
        let groups = group_by_track(&[entry(2), entry(1), entry(2), entry(1)]);
        assert_eq!(
            groups,
            vec![(2, vec![0, 2]), (1, vec![1, 3])],
            "groups must follow first appearance, and gather non-adjacent clips"
        );
    }

    #[test]
    fn no_plans_is_no_groups() {
        assert!(group_by_track(&[]).is_empty());
    }
}

#[cfg(test)]
mod mute_solo_tests {
    use super::should_include_track;
    #[test]
    fn muted_track_is_skipped_in_mix() {
        assert!(should_include_track(false, false, false)); // unmuted, no solo
        assert!(!should_include_track(true, false, false)); // muted
        assert!(should_include_track(false, true, true)); // soloed, any_solo=true
        assert!(!should_include_track(false, false, true)); // not soloed, but someone else is
    }
}

#[cfg(test)]
mod envelope_tests {
    use super::interp_envelope_gain_db;

    #[test]
    fn returns_first_point_before_start() {
        let pts = vec![(0u64, -6.0_f32), (44100u64, 0.0_f32)];
        assert!((interp_envelope_gain_db(&pts, 0) - (-6.0)).abs() < 1e-5);
    }

    #[test]
    fn interpolates_between_points() {
        let pts = vec![(0u64, -6.0_f32), (44100u64, 0.0_f32)];
        let mid = interp_envelope_gain_db(&pts, 22050);
        assert!((mid - (-3.0)).abs() < 0.01, "mid={mid}");
    }

    #[test]
    fn clamps_to_last_point_beyond_end() {
        let pts = vec![(0u64, -6.0_f32), (44100u64, 0.0_f32)];
        assert!((interp_envelope_gain_db(&pts, 88200) - 0.0).abs() < 1e-5);
    }

    #[test]
    fn empty_envelope_returns_zero_db() {
        assert!((interp_envelope_gain_db(&[], 1000) - 0.0).abs() < 1e-5);
    }
}

#[cfg(test)]
mod unity_report_tests {
    use super::*;

    fn write(path: &Path, spec: hound::WavSpec, samples: &[f32]) {
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for &s in samples {
            match spec.sample_format {
                hound::SampleFormat::Float => w.write_sample(s).unwrap(),
                hound::SampleFormat::Int => w.write_sample((s * 32_767.0) as i16).unwrap(),
            }
        }
        w.finalize().unwrap();
    }

    /// The streamed report is the decoded one, field for field, for 16-bit
    /// and float WAVs longer than one chunk.
    #[test]
    fn the_streamed_report_matches_the_decoded_one() {
        let dir = tempfile::tempdir().unwrap();
        let samples: Vec<f32> = (0..200_001 * 2)
            .map(|i| (i as f32 * 0.003).sin() * 0.7)
            .collect();
        for format in [hound::SampleFormat::Int, hound::SampleFormat::Float] {
            let spec = hound::WavSpec {
                channels: 2,
                sample_rate: 48_000,
                bits_per_sample: if format == hound::SampleFormat::Int {
                    16
                } else {
                    32
                },
                sample_format: format,
            };
            let path = dir.path().join(format!("{format:?}.wav"));
            write(&path, spec, &samples);
            let streamed = report_from_stream(&path).unwrap();
            let decoded = report_from_decoded(&audio_decoder::decode_file(&path).unwrap());
            assert_eq!(streamed.frames_written, decoded.frames_written);
            assert_eq!(streamed.sample_rate, decoded.sample_rate);
            assert_eq!(streamed.channels, decoded.channels);
            assert_eq!(streamed.peak_dbfs.to_bits(), decoded.peak_dbfs.to_bits());
        }
    }
}

#[cfg(test)]
mod grants_tests {
    use super::{Grants, ADMIT_STEP};
    use std::cell::Cell;

    /// A budget of `free` bytes, as the server's admission hook answers.
    fn budget(free: &Cell<u64>) -> impl FnMut(u64) -> Option<Box<dyn std::any::Any + Send>> + '_ {
        move |ask| {
            (ask <= free.get()).then(|| {
                free.set(free.get() - ask);
                Box::new(()) as Box<dyn std::any::Any + Send>
            })
        }
    }

    #[test]
    fn a_decode_is_asked_for_in_steps_while_they_fit() {
        let free = Cell::new(10 * ADMIT_STEP);
        let mut grants = Grants::new(budget(&free));
        assert!(grants.room(1));
        assert_eq!(grants.granted, ADMIT_STEP, "a whole step");
        assert!(grants.room(ADMIT_STEP), "within the step: not asked again");
        assert_eq!(grants.tokens.len(), 1);
        assert!(grants.room(ADMIT_STEP + 1));
        assert_eq!(grants.granted, 2 * ADMIT_STEP);
    }

    /// The end-to-end suite's server runs an 8 MiB budget, less than a step:
    /// a decode that fits is admitted for exactly what it needs.
    #[test]
    fn less_than_a_step_free_still_admits_what_fits() {
        let free = Cell::new(8 * 1024 * 1024);
        let mut grants = Grants::new(budget(&free));
        assert!(grants.room(5 * 1024 * 1024));
        assert_eq!(grants.granted, 5 * 1024 * 1024);
        assert!(grants.room(8 * 1024 * 1024));
        assert_eq!(free.get(), 0);
        assert!(
            !grants.room(8 * 1024 * 1024 + 1),
            "past the budget is refused"
        );
        assert_eq!(grants.granted, 8 * 1024 * 1024, "a refusal takes nothing");
    }
}
