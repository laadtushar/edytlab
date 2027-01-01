//! `diarize` tool: who spoke when, on this computer (#168 section 2).
//!
//! The turns are made by `ml_diarize` (pyannote.audio 3.1's segmentation and
//! clustering pipeline on the pinned `speaker-diarization` model), and the tool
//! is the glue around it, shaped like `transcribe` (`transcribe.rs`):
//!
//! 1. **Which audio.** `track` (the track as it sits on the timeline, so turn
//!    times are session seconds and line up with `split_by_speaker`) xor `path`
//!    (a file that is not in the session; its times are the file's).
//! 2. **Which model, never fetched.** [`SpeakerModel::locate`]: the ONNX Runtime
//!    library first, then `DIARIZE_MODEL_PATH` (a developer's folder), else the
//!    speaker model the user downloaded (`ml_pipeline::models::cached`). The
//!    tool never downloads anything (`ml-pipeline/tests/only_the_user_downloads.rs`).
//! 3. **The cache.** The turns are kept in the project's inference cache under
//!    the audio's content hash combined with the model's identity, the speaker
//!    bounds and [`DIARIZE_FORMAT`].
//! 4. **Progress and cancel.** `kind: "diarize"` events (segmentation windows,
//!    then voiceprints) and the cancel switch the window's Cancel button sets.
//! 5. **No node.** The answer is turns only. The session is not written and no
//!    node is appended: the agent hands them on to `split_by_speaker`, which
//!    already takes `(start, end, speaker)` and is held for approval as an
//!    edit. That makes this tool read-only (`mutates` is `false`); the one thing
//!    it leaves behind is an inference-cache entry.
//!
//! ## Off the store lock
//!
//! A run takes about a third of the audio's length on the CPU, so the tool runs
//! off the store lock (`runs_off_the_lock`, #421) exactly as `transcribe`
//! does: it reads the head and one track or one file and appends nothing, so a
//! lost race is a re-run that hits the cache the first run filled. See the
//! `ALLOWED` list in `tests/off_lock_tools.rs` for the `progress` spellings.
//!
//! ## What a failure says
//!
//! The answers carry no local path and no loader reason (the reason is logged):
//! tool results go to the model provider. On the desktop, the four problems
//! that are the user's to fix start with a marker ([`MARKERS`]), one stable
//! code the window turns into a card (`crate::view::ToolView::ModelSetup`,
//! made by this tool's `Tool::view`) that names the Speaker model row in
//! Settings → Account (#168 part 3, #1398). On a server the model is the
//! operator's: the answer says so and carries no marker, so there is no card.
//!
//! ## Testing without a model
//!
//! [`DiarizeTool::with`] takes any [`SpeakerModel`], so CI runs the whole tool
//! against a fake. [`PyannoteSpeakers`] is the real one.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use ml_pipeline::InferenceCache;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::ml_permit::{models_are_the_operators, MlJob, MlPermit, Refusal};
use crate::tool::local_model::{
    self, cache_key, decode_for, into_result, resolve_audio_source, round2, LoadedSlot,
    ModelLookup, ProgressStrip,
};
use crate::tool::util::parse_args_message;
use crate::{Tool, ToolContext, ToolResult};

pub use crate::tool::local_model::ModelRef;
pub use ml_diarize::Stage;

/// `(num_speakers, min_speakers, max_speakers)`.
type Bounds = (Option<usize>, Option<usize>, Option<usize>);

/// Bumped when a change to the pipeline would give different turns for the same
/// audio and model, so an entry written before it is not read after it.
pub const DIARIZE_FORMAT: u32 = 1;

/// The most the turns in a result may take, in bytes of JSON.
pub const RESULT_BUDGET_BYTES: usize = 6_000;

/// The variable a developer sets to use a folder of their own.
const MODEL_PATH_VAR: &str = "DIARIZE_MODEL_PATH";

/// The speaker model is not on this computer.
pub const MARKER_MODEL_NOT_DOWNLOADED: &str = "[speaker_model_not_downloaded]";
/// There is no usable ONNX Runtime library.
pub const MARKER_RUNTIME_UNAVAILABLE: &str = "[speaker_onnx_runtime_unavailable]";
/// The downloaded speaker model will not load.
pub const MARKER_MODEL_DAMAGED: &str = "[speaker_model_damaged]";
/// `DIARIZE_MODEL_PATH` names something that is not the speaker model.
pub const MARKER_MODEL_PATH_INVALID: &str = "[speaker_model_path_invalid]";

/// Every marker, in [`crate::view::SetupProblem::ALL`]'s order. Only this
/// module writes them and only this module's `Tool::view` reads them.
pub const MARKERS: [&str; 4] = [
    MARKER_MODEL_NOT_DOWNLOADED,
    MARKER_RUNTIME_UNAVAILABLE,
    MARKER_MODEL_DAMAGED,
    MARKER_MODEL_PATH_INVALID,
];

/// The most speakers a caller may ask for. A meeting has a dozen at the very
/// most; the cap keeps a typo from reaching the clustering.
const MAX_SPEAKERS_ASKED: usize = 64;

// ---------------------------------------------------------------------
// The seam
// ---------------------------------------------------------------------

/// Why a diarization could not be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiarizeFailure {
    /// No `DIARIZE_MODEL_PATH`, and the user has not downloaded the model.
    ModelNotDownloaded,
    /// The downloaded model is on disk and verified, and still will not load.
    ModelDamaged,
    /// The computer ran out of memory loading the model.
    OutOfMemory,
    /// `DIARIZE_MODEL_PATH` is set to something that is not the model folder.
    ModelPathInvalid,
    /// No usable ONNX Runtime. The reason is short and carries no path.
    RuntimeUnavailable(String),
    /// The speaker bounds make no sense.
    BadSpeakerCount(String),
    /// The user pressed Cancel.
    Cancelled,
    /// The server did not start the run (`crate::ml_permit`).
    Refused(Refusal),
    /// Anything else the run reported.
    Failed(String),
}

impl From<ModelLookup> for DiarizeFailure {
    fn from(lookup: ModelLookup) -> Self {
        match lookup {
            ModelLookup::RuntimeUnavailable(reason) => Self::RuntimeUnavailable(reason),
            ModelLookup::NotDownloaded => Self::ModelNotDownloaded,
            ModelLookup::PathInvalid => Self::ModelPathInvalid,
        }
    }
}

/// One stretch of one speaker talking, in seconds from the start of the audio.
/// `speaker` counts from 0 in the order the speakers first speak.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Turn {
    pub start_s: f64,
    pub end_s: f64,
    pub speaker: usize,
}

/// What a diarization made. This is also the cache's value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Heard {
    pub turns: Vec<Turn>,
    pub speakers: usize,
    pub duration_s: f64,
}

/// Speaker diarization, as the tool needs it. [`PyannoteSpeakers`] is the real
/// one; tests supply their own.
pub trait SpeakerModel: Send + Sync {
    /// Find the model and say what it is, or why it cannot be used. Loads
    /// nothing.
    fn locate(&self) -> Result<ModelRef, DiarizeFailure>;

    /// Diarize `audio` (16 kHz mono, -1 to 1). `bounds` are
    /// `(num_speakers, min_speakers, max_speakers)`. `on_progress(stage, done,
    /// total)` is called as work is done; `cancel` answers `true` once the
    /// user has asked to stop, and the run then ends with
    /// [`DiarizeFailure::Cancelled`].
    fn diarize(
        &self,
        model: &ModelRef,
        audio: &[f32],
        bounds: Bounds,
        on_progress: &dyn Fn(Stage, usize, usize),
        cancel: &(dyn Fn() -> bool + Sync),
    ) -> Result<Heard, DiarizeFailure>;
}

// ---------------------------------------------------------------------
// The real model
// ---------------------------------------------------------------------

/// Find the model without fetching anything: `env` (the value of
/// `DIARIZE_MODEL_PATH`) first, else `downloaded()`. A variable that is set wins
/// even when it is wrong: the developer asked for that folder.
pub fn resolve_model(
    env: Option<OsString>,
    downloaded: impl FnOnce() -> Option<PathBuf>,
) -> Result<ModelRef, DiarizeFailure> {
    local_model::resolve(ml_pipeline::models::speaker_diarization(), env, downloaded)
        .map_err(Into::into)
}

/// The real thing: the pinned pyannote 3.1 pipeline on ONNX Runtime.
#[derive(Debug, Default, Clone, Copy)]
pub struct PyannoteSpeakers;

/// The loaded model, kept for the next call. One slot.
static LOADED: LoadedSlot<ml_diarize::DiarizeModel> = LoadedSlot::new();

impl PyannoteSpeakers {
    fn load(model: &ModelRef) -> Result<Arc<ml_diarize::DiarizeModel>, DiarizeFailure> {
        use ml_diarize::LoadError as L;
        LOADED
            .get_or_load(model, ml_diarize::DiarizeModel::load)
            .map_err(|e| match e {
                L::RuntimeUnavailable(reason) => {
                    DiarizeFailure::RuntimeUnavailable(local_model::runtime_load_reason(&reason))
                }
                other => load_failure(&other, model.downloaded),
            })
    }
}

/// What a model that would not load is reported as. Running out of memory is
/// the computer's, not the download's, so it is checked first.
fn load_failure(error: &ml_diarize::LoadError, downloaded: bool) -> DiarizeFailure {
    // The reason names files and paths: logged, not handed on.
    tracing::warn!(%error, "the speaker model could not be loaded");
    if ml_pipeline::is_out_of_memory(&error.to_string()) {
        DiarizeFailure::OutOfMemory
    } else if downloaded {
        DiarizeFailure::ModelDamaged
    } else {
        DiarizeFailure::ModelPathInvalid
    }
}

impl SpeakerModel for PyannoteSpeakers {
    fn locate(&self) -> Result<ModelRef, DiarizeFailure> {
        // The runtime first: see `local_model::locate`.
        local_model::locate(
            ml_pipeline::models::speaker_diarization(),
            MODEL_PATH_VAR,
            ml_pipeline::models::SPEAKER_DIARIZATION_ID,
        )
        .map_err(Into::into)
    }

    fn diarize(
        &self,
        model: &ModelRef,
        audio: &[f32],
        bounds: Bounds,
        on_progress: &dyn Fn(Stage, usize, usize),
        cancel: &(dyn Fn() -> bool + Sync),
    ) -> Result<Heard, DiarizeFailure> {
        use ml_diarize::DiarizeError as D;
        let bounds = ml_diarize::SpeakerBounds::new(bounds.0, bounds.1, bounds.2)
            .map_err(|e| DiarizeFailure::BadSpeakerCount(e.to_string()))?;
        let loaded = Self::load(model)?;
        let options = ml_diarize::Options {
            bounds,
            on_progress,
            cancel,
        };
        match loaded.diarize(audio, &options) {
            Ok(d) => Ok(Heard {
                turns: d
                    .turns
                    .iter()
                    .map(|t| Turn {
                        start_s: t.start_s,
                        end_s: t.end_s,
                        speaker: t.speaker,
                    })
                    .collect(),
                speakers: d.speakers,
                duration_s: d.duration_s,
            }),
            Err(D::Cancelled) => Err(DiarizeFailure::Cancelled),
            Err(D::Bounds(e)) => Err(DiarizeFailure::BadSpeakerCount(e.to_string())),
            Err(other) => {
                tracing::warn!(error = %other, "diarization failed");
                Err(DiarizeFailure::Failed(other.to_string()))
            }
        }
    }
}

// ---------------------------------------------------------------------
// What the model is told
// ---------------------------------------------------------------------

/// The answer for a diarization that could not be made: the text of the
/// `ToolResult::Error`. On the desktop the four setup problems start with
/// one of [`MARKERS`] (see the module docs).
pub fn answer(failure: &DiarizeFailure) -> String {
    answer_for(failure, models_are_the_operators())
}

/// [`answer`], where `operators` says the model is the server's to provide
/// rather than the user's to download.
pub fn answer_for(failure: &DiarizeFailure, operators: bool) -> String {
    match failure {
        DiarizeFailure::ModelNotDownloaded
        | DiarizeFailure::RuntimeUnavailable(_)
        | DiarizeFailure::ModelDamaged
        | DiarizeFailure::ModelPathInvalid
            if operators =>
        {
            local_model::operator_answer(MlJob::Diarize.what(), MlJob::Diarize.tool(), failure)
        }
        DiarizeFailure::Refused(refusal) => refusal.answer(MlJob::Diarize),
        DiarizeFailure::ModelNotDownloaded => format!(
            "{MARKER_MODEL_NOT_DOWNLOADED} The speaker model (about {} MB) is not on this computer, so speakers cannot be told \
             apart yet. Tell the user; only they can download it, with Download on the Speaker \
             model row in Settings → Account. Do not try to download, install or configure \
             anything yourself, and do not call diarize again until the user says the model is \
             there.",
            local_model::model_megabytes(ml_pipeline::models::SPEAKER_DIARIZATION_ID)
        ),
        DiarizeFailure::RuntimeUnavailable(reason) => format!(
            "{MARKER_RUNTIME_UNAVAILABLE} {}",
            local_model::runtime_unavailable_answer("Speaker diarization", reason)
        ),
        DiarizeFailure::OutOfMemory => "Speaker diarization ran out of memory loading the speaker \
             model. Closing other programs, or a computer with more memory, is what helps. Tell \
             the user; do not try again on your own."
            .to_string(),
        DiarizeFailure::ModelDamaged => format!(
            "{MARKER_MODEL_DAMAGED} The speaker model is on this computer but could not be \
             loaded, so the download is damaged. Tell the user to press Remove and then \
             Download on the Speaker model row in Settings → Account. Do not try to repair or \
             replace files yourself."
        ),
        DiarizeFailure::ModelPathInvalid => format!(
            "{MARKER_MODEL_PATH_INVALID} {MODEL_PATH_VAR} is set, and what it names is not the speaker model: the folder has \
             to hold segmentation/model.onnx and embedding/model.onnx. Tell the user to correct \
             it or to unset it."
        ),
        DiarizeFailure::BadSpeakerCount(why) => format!(
            "invalid speaker count: {why}. Give `num_speakers` alone when the number of people \
             is known, or `min_speakers` and `max_speakers` as a range."
        ),
        DiarizeFailure::Cancelled => "Diarization was cancelled by the user. Nothing was \
             changed. Do not run it again unless they ask."
            .to_string(),
        DiarizeFailure::Failed(why) => format!("diarization failed: {why}"),
    }
}

// ---------------------------------------------------------------------
// The tool
// ---------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    #[serde(default)]
    track: Option<usize>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    num_speakers: Option<usize>,
    #[serde(default)]
    min_speakers: Option<usize>,
    #[serde(default)]
    max_speakers: Option<usize>,
}

pub struct DiarizeTool {
    model: Arc<dyn SpeakerModel>,
}

impl DiarizeTool {
    /// The tool with the real model.
    pub fn new() -> Self {
        Self::with(Arc::new(PyannoteSpeakers))
    }

    /// The tool with any model: what the tests use.
    pub fn with(model: Arc<dyn SpeakerModel>) -> Self {
        Self { model }
    }
}

impl Default for DiarizeTool {
    fn default() -> Self {
        Self::new()
    }
}

/// What the strip says a stage is doing.
fn stage_doing(stage: Stage) -> &'static str {
    match stage {
        Stage::Segmentation => "finding speech",
        Stage::Embedding => "comparing voices",
    }
}

/// The name a speaker is given in the result, and so in `split_by_speaker`.
fn label(speaker: usize) -> String {
    format!("speaker_{}", speaker + 1)
}

impl Tool for DiarizeTool {
    fn name(&self) -> &'static str {
        "diarize"
    }

    /// The setup card, for an error the user fixes: it begins with one of
    /// [`MARKERS`], which this module writes and only this module reads
    /// (#1398).
    fn view(&self, result: &ToolResult) -> Option<crate::view::ToolView> {
        crate::view::setup_card(crate::view::SetupModel::Speaker, &MARKERS, result)
    }

    fn schema(&self) -> Value {
        crate::schema::anthropic_tool(
            "diarize",
            "Find who spoke when, on this computer. Returns speaker turns [start_sec, end_sec, \"speaker_N\"] \
             (numbered by who speaks first) and changes nothing; pass them to split_by_speaker \
             as segments to give each voice a track. Give `track` (session seconds) or `path` \
             (a file's own). If the user said how many people speak, pass `num_speakers`: it is \
             the best way to improve the result; else the count is estimated, bounded by \
             `min_speakers` and `max_speakers`. Sound-alike voices can merge, and overlapping \
             speech goes to one speaker. Needs the speaker model the user downloads once; if the \
             call says the model or runtime is missing, tell the user and stop, and do not try \
             to install anything. CPU, about a third of the audio's length; cancellable.",
            json!({
                "type": "object",
                "properties": {
                    "track": {
                        "type": "integer",
                        "description": "Index of a track in the session."
                    },
                    "path": {
                        "type": "string",
                        "description": "An audio file that is not in the session."
                    },
                    "num_speakers": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Exactly this many speakers, when the user said."
                    },
                    "min_speakers": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "At least this many speakers."
                    },
                    "max_speakers": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "At most this many speakers."
                    }
                },
                "additionalProperties": false
            }),
        )
    }

    // Nothing is written to the session: the one thing a run leaves is an
    // entry in the inference cache, which `Tool::mutates` does not count.
    fn mutates(&self) -> bool {
        false
    }

    // Writes a file all the same: its answer goes into the inference cache in the project folder.
    fn writes_files(&self) -> bool {
        true
    }

    // A run takes a fraction of the audio's length and holds the store's lock
    // for none of it (#421). The module docs say why that is safe.
    fn runs_off_the_lock(&self) -> bool {
        true
    }

    fn invoke(&self, args: Value, ctx: &mut ToolContext) -> crate::Result<ToolResult> {
        Ok(into_result(self.run(args, ctx)))
    }
}

impl DiarizeTool {
    /// The call, ending at the first thing it must refuse (`Err` is the
    /// `ToolResult::Error`'s message).
    fn run(&self, args: Value, ctx: &ToolContext) -> Result<Value, String> {
        let args: Args = parse_args_message(args)?;
        for (name, v) in [
            ("num_speakers", args.num_speakers),
            ("min_speakers", args.min_speakers),
            ("max_speakers", args.max_speakers),
        ] {
            if v.is_some_and(|v| v > MAX_SPEAKERS_ASKED) {
                return Err(format!("{name} is more than {MAX_SPEAKERS_ASKED}"));
            }
        }
        let bounds = (args.num_speakers, args.min_speakers, args.max_speakers);
        if let Err(e) = ml_diarize::SpeakerBounds::new(bounds.0, bounds.1, bounds.2) {
            return Err(answer(&DiarizeFailure::BadSpeakerCount(e.to_string())));
        }

        // 1. Which audio.
        let source = resolve_audio_source(ctx, args.track, args.path.as_deref())?;
        let what = source.label;

        // 2. Which model. Nothing is loaded and nothing fetched.
        let model = self.model.locate().map_err(|e| answer(&e))?;

        // 3. The audio, at the 16 kHz mono the networks are defined for.
        // `_held` keeps the audio's memory on the server's budget until the end.
        let (decoded, duration_sec, _held) = decode_for(MlJob::Diarize, &source.path)?;
        let mono = ml_whisper::resample_to_16khz_mono(
            &decoded.samples,
            decoded.sample_rate,
            decoded.channels,
        )
        .map_err(|e| format!("resampling failed: {e}"))?;

        // 4. The cache: the audio, the model, the options.
        let key = cache_key(
            &decoded,
            &model.fingerprint,
            &format!(
                "diarize-format:{DIARIZE_FORMAT};num:{};min:{};max:{}",
                args.num_speakers.unwrap_or(0),
                args.min_speakers.unwrap_or(0),
                args.max_speakers.unwrap_or(0)
            ),
        );
        let mut ran = false;
        let mut failure: Option<DiarizeFailure> = None;
        let mut compute = || -> ml_pipeline::Result<Heard> {
            ran = true;
            // Clears a Cancel pressed before this run began.
            crate::progress::begin();
            let strip = ProgressStrip::new("diarize", what.clone());
            // On a server, wait for a turn; on the desktop this is free.
            let mut permit = match MlPermit::acquire_resident(
                MlJob::Diarize,
                duration_sec,
                LOADED.resident_bytes(&model),
                &|| crate::progress::cancelled(),
                &|ahead| strip.waiting(ahead),
            ) {
                Ok(permit) => permit,
                Err(refusal) => {
                    strip.set_cancelled(refusal == Refusal::Cancelled);
                    failure = Some(DiarizeFailure::Refused(refusal));
                    return Err(ml_pipeline::Error::Cache("no diarization".to_string()));
                }
            };
            let result = self.model.diarize(
                &model,
                &mono,
                bounds,
                &|stage, done, total| strip.step(done, total, Some(stage_doing(stage))),
                // Cancel, or a job run far past its estimate (a server's).
                &|| crate::progress::cancelled() || permit.overran(),
            );
            match result {
                Ok(heard) => {
                    // Finished: the user's allowance keeps the charge.
                    permit.commit();
                    Ok(heard)
                }
                Err(DiarizeFailure::Cancelled) if permit.overran() => {
                    let overrun = permit.overrun().unwrap_or(Refusal::Cancelled);
                    failure = Some(DiarizeFailure::Refused(overrun));
                    Err(ml_pipeline::Error::Cache("no diarization".to_string()))
                }
                Err(e) => {
                    strip.set_cancelled(e == DiarizeFailure::Cancelled);
                    failure = Some(e);
                    Err(ml_pipeline::Error::Cache("no diarization".to_string()))
                }
            }
        };
        let outcome = match InferenceCache::open(ctx.store.project_dir()) {
            Ok(cache) => cache.get_or_compute(key, compute),
            Err(e) => {
                tracing::warn!(error = %e, "the inference cache could not be opened; not caching");
                compute()
            }
        };
        let heard = match outcome {
            Ok(h) => h,
            Err(e) => {
                return Err(match failure {
                    Some(f) => answer(&f),
                    None => format!("diarization failed: {e}"),
                })
            }
        };
        let from_cache = !ran;

        // 5. The answer.
        if heard.turns.is_empty() {
            return Ok(json!({
                "speakers": 0,
                "turn_count": 0,
                "duration_sec": round2(duration_sec),
                "cached": from_cache,
                "summary": format!(
                    "No speech found in {what}; nothing to split. There is nothing to retry: the \
                     audio has no voices the model could tell apart."
                ),
            }));
        }

        let mut talk = vec![0.0_f64; heard.speakers];
        for t in &heard.turns {
            if let Some(slot) = talk.get_mut(t.speaker) {
                *slot += (t.end_s - t.start_s).max(0.0);
            }
        }
        let talk_json: Vec<Value> = talk
            .iter()
            .enumerate()
            .map(|(i, s)| json!({ "speaker": label(i), "talk_sec": round2(*s) }))
            .collect();

        // As many turns as fit the budget, in time order.
        let mut shown: Vec<Value> = Vec::new();
        let mut used = 2;
        for t in &heard.turns {
            let item = json!([round2(t.start_s), round2(t.end_s), label(t.speaker)]);
            let size = item.to_string().len() + 1;
            if !shown.is_empty() && used + size > RESULT_BUDGET_BYTES {
                break;
            }
            used += size;
            shown.push(item);
        }
        let truncated = shown.len() < heard.turns.len();

        let mut summary = format!(
            "Found {} speaker{} in {what} ({} turn{}{}). Turn times are {}.",
            heard.speakers,
            if heard.speakers == 1 { "" } else { "s" },
            heard.turns.len(),
            if heard.turns.len() == 1 { "" } else { "s" },
            if from_cache {
                ", from the cache: this audio was diarized before"
            } else {
                ""
            },
            if source.track.is_some() {
                "session seconds"
            } else {
                "the file's own seconds"
            },
        );
        summary.push_str(
            " Nothing in the session was changed. To give each voice its own track, call \
             split_by_speaker with these turns as segments {start_sec, end_sec, speaker}; the \
             names can be changed there. Overlapping speech goes to one speaker, and the user \
             can drag the boundaries afterwards.",
        );
        if truncated {
            summary.push_str(&format!(
                " Only the first {} of {} turns are listed, to keep this reply short, so do not \
                 split from this list: diarize a shorter stretch (a clip, or a file cut to the \
                 part wanted).",
                shown.len(),
                heard.turns.len()
            ));
        }

        Ok(json!({
            "speakers": heard.speakers,
            "turn_count": heard.turns.len(),
            "duration_sec": round2(duration_sec),
            "cached": from_cache,
            "talk_time": talk_json,
            "turns": shown,
            "truncated": truncated,
            "summary": summary,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_a_server_a_setup_problem_is_the_operators_and_names_no_settings_row() {
        for f in [
            DiarizeFailure::ModelNotDownloaded,
            DiarizeFailure::ModelDamaged,
            DiarizeFailure::ModelPathInvalid,
            DiarizeFailure::RuntimeUnavailable("no ONNX Runtime library was found".into()),
        ] {
            let desktop = answer_for(&f, false);
            let server = answer_for(&f, true);
            assert_ne!(desktop, server, "{f:?}");
            assert!(server.contains("not available on this server"), "{server}");
            assert!(server.contains("do not call diarize again"), "{server}");
            for word in ["Settings", "Download", "ORT_DYLIB_PATH", "_MODEL_PATH"] {
                assert!(!server.contains(word), "{f:?} names {word}: {server}");
            }
            for m in crate::tool::transcribe::MARKERS.iter().chain(&MARKERS) {
                assert!(!server.contains(m), "{f:?}: {server}");
            }
        }
        // What is not a setup problem reads the same on both.
        assert_eq!(
            answer_for(&DiarizeFailure::Cancelled, true),
            answer_for(&DiarizeFailure::Cancelled, false)
        );
        let refused = DiarizeFailure::Refused(Refusal::Busy {
            waited: std::time::Duration::from_secs(600),
        });
        assert_eq!(answer_for(&refused, true), answer_for(&refused, false));
        assert!(answer(&refused).contains("try again in a few minutes"));
    }

    #[test]
    fn running_out_of_memory_loading_is_not_called_a_damaged_download() {
        use ml_diarize::LoadError as L;
        for downloaded in [true, false] {
            let oom = L::ModelLoad("std::bad_alloc".into());
            assert_eq!(load_failure(&oom, downloaded), DiarizeFailure::OutOfMemory);
        }
        let other = L::ModelLoad("invalid protobuf".into());
        assert_eq!(load_failure(&other, true), DiarizeFailure::ModelDamaged);
        assert_eq!(
            load_failure(&other, false),
            DiarizeFailure::ModelPathInvalid
        );
    }

    #[test]
    fn a_setup_problem_on_the_desktop_draws_this_models_card() {
        use crate::view::{SetupModel, SetupProblem, ToolView};
        let tool = DiarizeTool::new();
        for (f, problem) in [
            (
                DiarizeFailure::ModelNotDownloaded,
                SetupProblem::ModelNotDownloaded,
            ),
            (
                DiarizeFailure::RuntimeUnavailable("no ONNX Runtime library was found".into()),
                SetupProblem::RuntimeUnavailable,
            ),
            (DiarizeFailure::ModelDamaged, SetupProblem::ModelDamaged),
            (
                DiarizeFailure::ModelPathInvalid,
                SetupProblem::ModelPathInvalid,
            ),
        ] {
            let text = answer_for(&f, false);
            assert_eq!(
                tool.view(&ToolResult::Error(text.clone())),
                Some(ToolView::ModelSetup {
                    model: SetupModel::Speaker,
                    problem
                }),
                "{f:?}: {text}"
            );
            // Not the speech model's card.
            for m in crate::tool::transcribe::MARKERS {
                assert!(!text.contains(m), "{f:?}: {text}");
            }
            // On a server there is nothing for the user to set up.
            let server = answer_for(&f, true);
            assert_eq!(tool.view(&ToolResult::Error(server)), None, "{f:?}");
        }
    }

    #[test]
    fn what_is_not_a_setup_problem_draws_no_card() {
        let tool = DiarizeTool::new();
        for f in [
            DiarizeFailure::BadSpeakerCount("x".into()),
            DiarizeFailure::Cancelled,
            DiarizeFailure::Refused(Refusal::Cancelled),
            DiarizeFailure::Failed("x".into()),
        ] {
            let text = answer_for(&f, false);
            assert_eq!(
                tool.view(&ToolResult::Error(text.clone())),
                None,
                "{f:?}: {text}"
            );
        }
        // A marker quoted further in is not this tool saying it, and a
        // success is never a card.
        let quoted = format!("decode failed: {}", MARKERS[0]);
        assert_eq!(tool.view(&ToolResult::Error(quoted)), None);
        assert_eq!(
            tool.view(&ToolResult::Ok(serde_json::json!({"ok": true}))),
            None
        );
    }

    #[test]
    fn labels_count_from_one() {
        assert_eq!(label(0), "speaker_1");
        assert_eq!(label(2), "speaker_3");
    }
}
