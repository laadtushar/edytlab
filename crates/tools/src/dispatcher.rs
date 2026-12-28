//! Dispatcher: trait, registry, and per-call context.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use jsonschema::Validator;
use serde_json::Value;

use crate::{DispatchError, Result, ToolResult};

/// Mutable references handed to tools for the duration of a single
/// invocation. It carries the session store and the clipboard;
/// later phases may add caches, logging sinks, etc.
///
/// The lifetime parameter ties the borrows to the caller â€” tools must
/// not stash these references beyond the call.
///
/// What `store` is depends on how the call was dispatched. Under
/// [`crate::Shared::dispatch`] a tool that says [`Tool::runs_off_the_lock`]
/// is given a *staged* handle (`session::Store::stage`) and a fresh
/// clipboard of its own, and no lock is held while it runs; every other
/// tool is given the app's store and clipboard with their locks held for
/// the whole call, as before (#421). Renders are serialised by
/// [`crate::render::RenderPermit`], not by a lock the call holds.
pub struct ToolContext<'a> {
    pub store: &'a mut session::Store,
    pub user_message: &'a str,
    /// In-memory audio clipboard shared between `copy_region` and
    /// `paste_region`. Held behind a mutable reference so both tools
    /// can read/write without cloning large sample buffers.
    pub clipboard: &'a mut Option<crate::Clipboard>,
    /// Tools this turn is allowed to run, or `None` for unrestricted.
    ///
    /// This lives on the *context* rather than the dispatcher because
    /// the context is what reaches a tool, and meta-tools are where the
    /// restriction used to be lost: `batch_apply`, `apply_recipe` and
    /// `rederive` each build a fresh `default_dispatcher()`, which never
    /// saw the whitelist. The capabilities checkbox was consequently a
    /// suggestion — unticking `render_final` still let the model reach
    /// it by calling the enabled-by-default `batch_apply` (#238).
    ///
    /// It is a required field, deliberately. A future meta-tool that
    /// builds its own sub-context cannot silently forget to carry the
    /// policy forward: leaving it out is a compile error, not a hole.
    pub allowed_tools: Option<&'a std::collections::HashSet<String>>,
}

/// A single tool exposed to the model.
///
/// Implementations must return a stable canonical [`Tool::name`] and a
/// full Anthropic-shaped [`Tool::schema`] (name + description +
/// input_schema). The dispatcher validates the `args` JSON against
/// `schema().input_schema` before calling [`Tool::invoke`].
pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;

    /// Returns the tool descriptor in the Anthropic tool-use format:
    /// `{ "name": ..., "description": ..., "input_schema": { ... } }`.
    fn schema(&self) -> Value;

    /// Whether a call to this tool can change anything the user owns.
    ///
    /// A call "mutates" if it can append a session node, move the head,
    /// label or rename a version, overwrite the clipboard, or write or
    /// delete any file other than the app's own caches.
    ///
    /// **A tool that writes only the app's own caches does not mutate.** A
    /// cache is that when all of these hold:
    ///
    /// * content-addressed: a file is named by what it holds, so asking
    ///   again is a hit and nothing a person made is ever overwritten;
    /// * bounded: something other than the caller keeps it from growing
    ///   without limit. `previews/` and `auditions/` are size-capped and
    ///   evict their least recently used entries (`PreviewCache`).
    ///   `derived/track-<hash>.wav` has no size cap: there is at most one
    ///   per clip list some node holds, and the reclaim sweep removes the
    ///   ones only history holds;
    /// * rebuildable: an evicted entry is derived again, byte for byte,
    ///   from the project;
    /// * and the tool leaves no *other* file. A temp or staging file that
    ///   outlives the call is a write somewhere a cap does not reach, which
    ///   is what this exemption does not cover (#535).
    ///
    /// Today those are `derived/track-<hash>.wav` (which the app's
    /// `list_tracks` command also writes), `.audiograph/previews/` and
    /// `.audiograph/auditions/` (`PreviewCache`). That is why
    /// `render_preview` and `audition_effect` are read-only although they
    /// render and write files. A new preview-like tool that stores its
    /// output through `PreviewCache` is on the same side of the line, and
    /// the read-only test already allows what it writes; naming it in that
    /// test's list is the review that it does only that.
    ///
    /// **One more thing a read-only tool may write: audio put back.** A tool
    /// that renders a node first calls `rederive::materialize`, which
    /// writes the node's missing `derived/<hash>.wav` files again (and those
    /// of the history it is rebuilt from) when a history sweep removed them.
    /// Those are not a cache and not new: each is byte-identical to the file
    /// that was there, under the content-addressed name the node already
    /// references, so the project holds nothing it did not already name.
    /// The reclaim sweep bounds them, not a cap. `render_preview` is the
    /// read-only tool this applies to.
    ///
    /// Plan first relies on this flag (#415): with it on and no plan from
    /// the model, the first step that includes a mutating call is shown
    /// to the user for approval before anything in it runs.
    ///
    /// The default is `true`, deliberately. A new tool, and every tool
    /// an MCP server adds, is held for approval unless someone marks it
    /// read-only on purpose; `tests/read_only_tools.rs` pins that list,
    /// so widening it is a reviewed decision rather than an oversight.
    ///
    /// Per tool, not per call: the one place arguments change the answer
    /// is `apply_recipe`'s dry run, and that is held conservatively.
    fn mutates(&self) -> bool {
        true
    }

    /// Whether a call may write files, so a server's storage check asks
    /// before it runs ([`crate::write_gate`]). Every tool that mutates does;
    /// a read-only tool that fills a cache in the project folder (a preview,
    /// an audition, a flattened track, a model's answer) says so here, since
    /// those bytes count against the user's quota as much as an edit's.
    fn writes_files(&self) -> bool {
        self.mutates()
    }

    /// What the window draws for this call, read from the tool's own result
    /// (#1388): a chart, a player, or a card for an error the user fixes.
    ///
    /// The agent loop asks the tool that ran, so only that tool decides; a
    /// result that merely looks like another tool's (an MCP server's JSON
    /// tagged `"type": "audition"`) draws nothing. Most tools have no view.
    fn view(&self, _result: &ToolResult) -> Option<crate::view::ToolView> {
        None
    }

    /// Fields of an `Ok` result that only the view needs, taken out of the
    /// model's copy after [`Tool::view`] has read them: `plot_spectrum`'s
    /// curve (tens of kilobytes the model cannot read) and `audition_effect`'s
    /// path (which the model would only recite, #258).
    fn view_only_fields(&self) -> &'static [&'static str] {
        &[]
    }

    /// Whether this tool may run without the app's store lock held (#421).
    ///
    /// A long tool (a time-stretch of a 32 s stereo track takes ten
    /// seconds in a debug build) used to hold the store and
    /// clipboard locks for all of it, and every UI read waited behind it.
    /// A tool that returns `true` here is run by [`crate::Shared::dispatch`]
    /// against a staged store handle with no lock held. Its appends are
    /// kept in memory and published under the lock only if the session's
    /// head has not moved meanwhile; if it has — the user edited while the
    /// tool ran — the tool is run again on the new head, so the user's
    /// edit is kept and the tool's result lands on top of it. The exception
    /// is an edit that changes what the call's arguments mean: if the call
    /// names a track by its position (an argument with `track` in its name,
    /// see [`crate::shared::addressed_tracks`]) and the user removed or
    /// restored a track so that position holds another one, or changed that
    /// track's clips, the tool is not run again. The call returns an error
    /// for the model to read, because `track: 1` on a session where track 1
    /// is a different track edits audio nobody asked about.
    ///
    /// A tool may say `true` only if all of these hold:
    ///
    /// * its session access is `head`, `get`, `project_dir` and `append`,
    ///   plus `set_op` on a node it appended. A staged handle refuses
    ///   anything that rewrites history (`set_head`, `set_label`,
    ///   `remove_node`, `detach_parent`, `append_branches`, `fork`);
    /// * it never touches `ctx.clipboard`: in an off-lock run it is a
    ///   local empty clipboard, not the app's;
    /// * it builds no nested dispatcher, and reports no `progress` unless
    ///   `tests/off_lock_tools.rs` allows that spelling, with its reason: a
    ///   run that loses the race would have reported for nothing. A tool that
    ///   appends nothing is never run again, so what it reports is the
    ///   call's own (`select_region`'s selection). `transcribe` reports its
    ///   windows and reads the cancel switch: `report` takes no lock, and the
    ///   re-run of a lost race is a hit in the inference cache the first run
    ///   filled, so its windows are not reported twice;
    /// * running it again on a newer head is correct, because it may be.
    ///   It runs on the arguments it was given, so it must read the head
    ///   it is run on rather than remember anything from the first run.
    ///   A tool that names a track must do so in an argument with `track`
    ///   in its name, holding a whole number or a list of them, so the
    ///   guard above sees it (`tests/off_lock_tools.rs` checks);
    /// * every file it writes outside the session is named by its own
    ///   content or by a unique temporary name, and is put in place
    ///   whole. A run that loses the race leaves its files behind, unnamed
    ///   by any node, for the sweep to remove.
    ///
    /// The default is `false`, deliberately: a new tool, and every tool an
    /// MCP server adds, runs under the lock as every tool did before.
    /// `tests/off_lock_tools.rs` pins the list, and scans each opted-in
    /// tool's source for what a staged run cannot do, so widening it is a
    /// reviewed decision.
    fn runs_off_the_lock(&self) -> bool {
        false
    }

    /// Invoked with `args` already validated against `input_schema`.
    fn invoke(&self, args: Value, ctx: &mut ToolContext) -> Result<ToolResult>;
}

/// A tool plus its precompiled `input_schema` validator.
///
/// We compile the JSON schema once at [`ToolDispatcher::register`] time
/// and reuse it on every dispatch â€” schema compilation is comparatively
/// expensive and the schema is stable for the lifetime of the tool.
///
/// `compiled_schema` is `Err(reason)` when the tool's advertised schema
/// is malformed (missing `input_schema`, non-object, or fails to
/// compile). The error is surfaced from [`ToolDispatcher::invoke`] as
/// [`DispatchError::MalformedToolSchema`] so the panic-free API stays
/// panic-free.
struct Registered {
    // Shared so a call can be admitted under the dispatcher's lock and run
    // after it is released ([`ToolDispatcher::prepare`]).
    tool: Arc<dyn Tool>,
    compiled_schema: std::result::Result<Validator, String>,
}

/// A call that passed [`ToolDispatcher::prepare`]: the tool, ready to run
/// without the dispatcher.
///
/// Holds its own reference to the tool, so the dispatcher's lock can be
/// dropped before [`ToolDispatcher::run`] — a tool unregistered meanwhile
/// (an MCP server removed) finishes the call it was admitted for.
pub struct Prepared {
    tool: Arc<dyn Tool>,
    /// The name the caller used. Never `Tool::name()`, which leaks a
    /// `String` per call for an MCP tool.
    name: String,
    /// The dispatcher's workspace progress, so a call run after the lock is
    /// dropped still reports to, and is cancelled by, its own workspace.
    progress: Option<Arc<crate::progress::Progress>>,
    /// The dispatcher's path guard, for the same reason.
    guard: Option<Arc<crate::confine::Guard>>,
    /// The dispatcher's render meter, for the same reason.
    render_meter: Option<Arc<dyn audio_engine::meter::RenderMeter>>,
    /// The dispatcher's user allowance for heavy model jobs, for the same
    /// reason.
    ml_meter: Option<Arc<dyn crate::ml_permit::MlMeter>>,
    /// The dispatcher's storage check, for the same reason.
    write_gate: Option<Arc<dyn crate::write_gate::WriteGate>>,
    /// The user the dispatcher's audio memory is counted to, for the same
    /// reason.
    audio_user: Option<Arc<str>>,
    /// The dispatcher's editing minutes, for the same reason.
    edit_meter: Option<Arc<dyn crate::edit_slot::EditMeter>>,
}

impl Prepared {
    /// See [`Tool::runs_off_the_lock`].
    pub fn runs_off_the_lock(&self) -> bool {
        self.tool.runs_off_the_lock()
    }

    /// The name the call was made under.
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// Registry of tools keyed by canonical name.
///
/// Use [`register`](ToolDispatcher::register) to add tools at startup,
/// then [`invoke`](ToolDispatcher::invoke) per model tool call. Use
/// [`tool_schemas`](ToolDispatcher::tool_schemas) when constructing the
/// `tools` parameter for the Anthropic API.
#[derive(Default)]
pub struct ToolDispatcher {
    tools: HashMap<String, Registered>,
    /// Where the tools this dispatcher runs report progress and read their
    /// cancel flag. `None` is the process-wide sink and flag of
    /// [`crate::progress`], which is what the desktop, the CLI and
    /// `edytlab-mcp` use: one user per process.
    progress: Option<Arc<crate::progress::Progress>>,
    /// What confines the path arguments of every call this dispatcher runs,
    /// and of every call those run in turn ([`crate::confine::Guard`]).
    /// `None` on the desktop, the CLI and `edytlab-mcp`.
    guard: Option<Arc<crate::confine::Guard>>,
    /// Counts the audio the tools this dispatcher runs render, for one user
    /// on the hosted server (#1215); `None` everywhere else.
    render_meter: Option<Arc<dyn audio_engine::meter::RenderMeter>>,
    /// The user's daily allowance the heavy model jobs this dispatcher runs
    /// are charged to (#1189). `None` charges nobody: the desktop, the CLI,
    /// `edytlab-mcp`.
    ml_meter: Option<Arc<dyn crate::ml_permit::MlMeter>>,
    /// Asked before every tool that writes and told after it, for one user's
    /// storage on the hosted server ([`crate::write_gate`]); `None`
    /// everywhere else.
    write_gate: Option<Arc<dyn crate::write_gate::WriteGate>>,
    /// The user the audio memory the tools this dispatcher runs hold is
    /// counted to on the shared budget ([`crate::audio_budget::as_user`],
    /// #1309); `None` everywhere but the hosted server.
    audio_user: Option<Arc<str>>,
    /// The user's daily editing minutes, charged the seconds this
    /// dispatcher's tools hold an edit slot ([`crate::edit_slot`], #1340);
    /// `None` everywhere but the hosted server.
    edit_meter: Option<Arc<dyn crate::edit_slot::EditMeter>>,
}

impl ToolDispatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Give this dispatcher a workspace's own progress sink and cancel flag
    /// (ADR 0013 §9 PR 2). Every tool it runs from now on reports to
    /// `progress` and stops on its cancel, and on nobody else's.
    pub fn set_progress(&mut self, progress: Arc<crate::progress::Progress>) {
        self.progress = Some(progress);
    }

    /// Charge the heavy model jobs (`transcribe`, `diarize`,
    /// `separate_stems`) this dispatcher runs to `meter`, one user's daily
    /// allowance kept by the server (`crate::ml_permit`, #1189).
    pub fn set_ml_meter(&mut self, meter: Arc<dyn crate::ml_permit::MlMeter>) {
        self.ml_meter = Some(meter);
    }

    /// Count every render the tools this dispatcher runs make against
    /// `meter` (ADR 0013 §7, #1215): the call runs inside
    /// [`audio_engine::meter::scoped`].
    pub fn set_render_meter(&mut self, meter: Arc<dyn audio_engine::meter::RenderMeter>) {
        self.render_meter = Some(meter);
    }

    /// Ask `gate` before every tool this dispatcher runs that writes
    /// ([`Tool::mutates`]), and tell it after, so a command that runs many
    /// tools (a chat turn, `apply_recipe`) stops at the user's storage quota
    /// rather than only being checked when it starts ([`crate::write_gate`]).
    pub fn set_write_gate(&mut self, gate: Arc<dyn crate::write_gate::WriteGate>) {
        self.write_gate = Some(gate);
    }

    /// Charge the seconds this dispatcher's tools hold an edit slot to one
    /// user's daily editing minutes ([`crate::edit_slot`], #1340).
    pub fn set_edit_meter(&mut self, meter: Arc<dyn crate::edit_slot::EditMeter>) {
        self.edit_meter = Some(meter);
    }

    /// Count the audio memory the tools this dispatcher runs hold to `user`
    /// on the server's shared budget, so one user cannot crowd out the rest
    /// ([`crate::audio_budget::as_user`], #1309). It is also whose turn an
    /// edit slot is ([`crate::edit_slot`]).
    pub fn set_audio_user(&mut self, user: Arc<str>) {
        self.audio_user = Some(user);
    }

    /// The meter set by [`Self::set_edit_meter`], if any.
    pub fn edit_meter(&self) -> Option<&Arc<dyn crate::edit_slot::EditMeter>> {
        self.edit_meter.as_ref()
    }

    /// The user set by [`Self::set_audio_user`], if any.
    pub fn audio_user(&self) -> Option<&Arc<str>> {
        self.audio_user.as_ref()
    }

    /// The gate set by [`Self::set_write_gate`], if any.
    pub fn write_gate(&self) -> Option<&Arc<dyn crate::write_gate::WriteGate>> {
        self.write_gate.as_ref()
    }

    /// The workspace progress set by [`Self::set_progress`], if any.
    pub fn progress(&self) -> Option<&Arc<crate::progress::Progress>> {
        self.progress.as_ref()
    }

    /// Confine every call this dispatcher runs with `guard` (ADR 0013 §7):
    /// before a tool runs, each of its path arguments is resolved against
    /// the project of the store it runs on, and a call whose path lands
    /// outside is refused with the reason, for the model to read. A tool
    /// that runs others through a dispatcher of its own carries the guard
    /// to them ([`crate::confine::scoped`]).
    pub fn set_guard(&mut self, guard: Arc<crate::confine::Guard>) {
        self.guard = Some(guard);
    }

    /// The guard set by [`Self::set_guard`], if any.
    pub fn guard(&self) -> Option<&Arc<crate::confine::Guard>> {
        self.guard.as_ref()
    }

    /// Construct a dispatcher pre-populated with the default tool set:
    /// `load`, `transcribe`, `separate_stems`, `analyze_track`, `cut_range`,
    /// `trim`, `gain`, `normalize`, `time_stretch`, `pitch_shift`,
    /// `align_to_beat`, `add_track`, `remove_track`, `set_track_gain`,
    /// `render_preview`, `render_final`.
    ///
    /// Callers that need a different mix (e.g. tests omitting the
    /// Whisper-dependent `transcribe`) should use [`Self::new`] and
    /// register individually.
    pub fn default_dispatcher() -> Self {
        use crate::tool::{
            AddEffectTool, AddMarkersTool, AddTrackTool, AlignEndToEndTool, AlignToBeatTool,
            AnalyzeTrackTool, ApplyDiffTool, ApplyRecipeTool, AuditionEffectTool, BatchApplyTool,
            ChangeSpeedTool, ClickRemovalTool, CompactSessionTool, CompareNodesTool,
            CompressorTool, CopyRegionTool, CreateBusTool, CrossfadeTool, CutRangeTool,
            CutWordsTool, DeEsserTool, DeclipTool, DeleteMarkersTool, DiarizeTool, DistortionTool,
            DuckUnderSpeechTool, DuplicateTrackTool, EchoTool, EditAtMarkersTool, EditMarkersTool,
            EqTool, ExportLabelsTool, ExportMultipleTool, ExportRecipeTool, ExportTranscriptTool,
            FadeTool, FindMarkersTool, ForkNodeTool, GainTool, GenerateChirpTool,
            GenerateClickTrackTool, GenerateDtmfTool, GenerateNoiseTool, GenerateToneTool,
            HighPassFilterTool, ImportLabelsTool, InsertSilenceTool, InvertTool, JoinClipsTool,
            LabelTool, LevelerTool, LimiterTool, ListSessionTool, LoadTool, LowPassFilterTool,
            MeasureTool, MixToNewTrackTool, MonoToStereoTool, MoveClipTool, MuteAllTracksTool,
            MuteTrackTool, NameNodeTool, NoiseGateTool, NoiseReductionTool, NormalizeLoudnessTool,
            NormalizeTool, NotchFilterTool, PasteRegionTool, PaulstretchTool, PhaserTool,
            PitchShiftTool, PlotSpectrumTool, PunchInTool, RemoveClipTool, RemoveEffectTool,
            RemoveFillersTool, RemoveSendTool, RemoveTrackTool, RenameTrackTool, RenderFinalTool,
            RenderPreviewTool, ReorderEffectsTool, ReorderTracksTool, RepairSpanTool,
            RepeatSelectionTool, ResampleTrackTool, ReverbTool, ReverseTool, RevertToTool,
            SelectRegionTool, SeparateStemsTool, SetClipEnvelopeTool, SetEffectBypassedTool,
            SetEffectParamsTool, SetPanTool, SetSendTool, SetSyncLockTool, SetTrackGainTool,
            SilenceFinderTool, SilenceRegionTool, SoloTrackTool, SplitBySpeakerTool, SplitClipTool,
            StereoToMonoTool, StereoWidenerTool, StorageReportTool, TimeShiftTool, TimeStretchTool,
            TranscribeTool, TranscriptToMarkersTool, TremoloTool, TrimTool, TruncateSilenceTool,
            VocalReductionTool, WahWahTool,
        };
        let mut d = Self::new();
        d.register(Box::new(LoadTool));
        d.register(Box::new(TranscribeTool::new()));
        d.register(Box::new(ExportTranscriptTool));
        d.register(Box::new(TranscriptToMarkersTool));
        d.register(Box::new(SeparateStemsTool::new()));
        d.register(Box::new(SplitBySpeakerTool));
        d.register(Box::new(DiarizeTool::new()));
        d.register(Box::new(AnalyzeTrackTool));
        d.register(Box::new(CutRangeTool));
        d.register(Box::new(TrimTool));
        d.register(Box::new(GainTool));
        d.register(Box::new(NormalizeTool));
        d.register(Box::new(NormalizeLoudnessTool));
        d.register(Box::new(TimeStretchTool));
        d.register(Box::new(PitchShiftTool));
        d.register(Box::new(AlignToBeatTool));
        d.register(Box::new(AddTrackTool));
        d.register(Box::new(CreateBusTool));
        d.register(Box::new(SetSendTool));
        d.register(Box::new(RemoveSendTool));
        d.register(Box::new(RemoveTrackTool));
        d.register(Box::new(ReorderTracksTool));
        d.register(Box::new(SetTrackGainTool));
        d.register(Box::new(SetSyncLockTool));
        d.register(Box::new(RenderPreviewTool));
        d.register(Box::new(RenderFinalTool));
        // M24: branching DAG ops.
        d.register(Box::new(ForkNodeTool));
        d.register(Box::new(ApplyDiffTool));
        d.register(Box::new(CompareNodesTool));
        d.register(Box::new(RevertToTool));
        d.register(Box::new(NameNodeTool));
        // D1-D3: destructive sample edits.
        d.register(Box::new(EqTool));
        d.register(Box::new(CompressorTool));
        d.register(Box::new(FadeTool));
        d.register(Box::new(CrossfadeTool));
        d.register(Box::new(ReverseTool));
        d.register(Box::new(ReverbTool));
        d.register(Box::new(InsertSilenceTool));
        d.register(Box::new(ClickRemovalTool));
        d.register(Box::new(DeclipTool));
        d.register(Box::new(RepairSpanTool));
        d.register(Box::new(EchoTool));
        // D4-D6: copy/paste + labels.
        d.register(Box::new(CopyRegionTool));
        d.register(Box::new(PasteRegionTool));
        d.register(Box::new(LabelTool));
        // D7: spectral noise reduction.
        d.register(Box::new(NoiseReductionTool));
        // D8: noise gate.
        d.register(Box::new(NoiseGateTool));
        // A2: de_esser (sibilance reduction).
        d.register(Box::new(DeEsserTool));
        // D9-D10: leveler and limiter.
        d.register(Box::new(LevelerTool));
        d.register(Box::new(LimiterTool));
        // Task 6: per-clip volume envelope.
        d.register(Box::new(SetClipEnvelopeTool));
        // #168: make every range-taking tool describable.
        d.register(Box::new(SelectRegionTool));
        // A1 task 5: change_speed linear resampling.
        d.register(Box::new(ChangeSpeedTool));
        // A1: silence_finder (analysis), silence region, invert, repeat_selection.
        d.register(Box::new(SilenceFinderTool));
        d.register(Box::new(SilenceRegionTool));
        d.register(Box::new(InvertTool));
        d.register(Box::new(RepeatSelectionTool));
        // #203: fix a misread line without redoing the take.
        d.register(Box::new(PunchInTool));
        // A1 task 2: metadata mutation.
        d.register(Box::new(SetPanTool));
        d.register(Box::new(RenameTrackTool));
        d.register(Box::new(ResampleTrackTool));
        // A1 task 6: time_shift, duplicate_track.
        d.register(Box::new(TimeShiftTool));
        d.register(Box::new(DuplicateTrackTool));
        // A1 task 7: mute_track, solo_track.
        d.register(Box::new(MuteTrackTool));
        d.register(Box::new(SoloTrackTool));
        // #848: mute or unmute every track.
        d.register(Box::new(MuteAllTracksTool));
        // A1 task 8: split_clip.
        d.register(Box::new(SplitClipTool));
        // #103: single-clip placement and deletion.
        d.register(Box::new(MoveClipTool));
        d.register(Box::new(RemoveClipTool));
        // #771: one clip from several, and tracks laid end to end.
        d.register(Box::new(JoinClipsTool));
        d.register(Box::new(AlignEndToEndTool));
        // #102: non-destructive per-track effect chains.
        d.register(Box::new(StorageReportTool));
        // #98: the deliberate half of reclamation.
        d.register(Box::new(CompactSessionTool));
        // #162: the edit chain as a portable file.
        d.register(Box::new(ExportRecipeTool));
        // #166: hear an effect before committing to it.
        d.register(Box::new(AuditionEffectTool));
        d.register(Box::new(ApplyRecipeTool));
        // #169: one chain across a folder.
        d.register(Box::new(BatchApplyTool));
        // #157: editing the audio by editing the transcript.
        d.register(Box::new(CutWordsTool));
        // #165: the most-performed edit in podcast production.
        d.register(Box::new(RemoveFillersTool));
        // #168: music under voice, keyed on words rather than level.
        d.register(Box::new(DuckUnderSpeechTool));
        d.register(Box::new(AddEffectTool));
        d.register(Box::new(RemoveEffectTool));
        d.register(Box::new(ReorderEffectsTool));
        d.register(Box::new(SetEffectParamsTool));
        d.register(Box::new(SetEffectBypassedTool));
        // A1 task 9: biquad filters.
        d.register(Box::new(HighPassFilterTool));
        d.register(Box::new(LowPassFilterTool));
        d.register(Box::new(NotchFilterTool));
        // truncate_silence.
        d.register(Box::new(TruncateSilenceTool));
        // Channel conversion: stereo_to_mono, mono_to_stereo.
        d.register(Box::new(MonoToStereoTool));
        d.register(Box::new(StereoToMonoTool));
        // Audio generators: synthesize tones and noise.
        d.register(Box::new(GenerateToneTool));
        d.register(Box::new(GenerateNoiseTool));
        d.register(Box::new(GenerateClickTrackTool));
        d.register(Box::new(GenerateChirpTool));
        d.register(Box::new(GenerateDtmfTool));
        // vocal_reduction: L-R center cancellation for stereo.
        d.register(Box::new(VocalReductionTool));
        // mix_to_new_track: offline-render selected tracks into a new track.
        d.register(Box::new(MixToNewTrackTool));
        // A3 task 2: FFT magnitude spectrum analysis.
        d.register(Box::new(PlotSpectrumTool));
        // A3 task 3: tremolo, phaser, distortion, stereo_widener.
        d.register(Box::new(DistortionTool));
        d.register(Box::new(PhaserTool));
        d.register(Box::new(StereoWidenerTool));
        d.register(Box::new(TremoloTool));
        d.register(Box::new(WahWahTool));
        d.register(Box::new(PaulstretchTool));
        // A3 task 4: export_labels, import_labels (Audacity format).
        d.register(Box::new(ExportLabelsTool));
        d.register(Box::new(ImportLabelsTool));
        // export_multiple: non-destructive per-track WAV export.
        d.register(Box::new(ExportMultipleTool));
        // #618: the way to the tracks, buses and markers the session block
        // cut.
        d.register(Box::new(ListSessionTool));
        // #766: find, add, edit and delete markers and regions.
        d.register(Box::new(FindMarkersTool));
        d.register(Box::new(AddMarkersTool));
        d.register(Box::new(EditMarkersTool));
        d.register(Box::new(EditAtMarkersTool));
        d.register(Box::new(DeleteMarkersTool));
        // #763: loudness, peaks, noise floor, clipping and the ACX check.
        d.register(Box::new(MeasureTool));
        d
    }

    /// Register a tool. The tool's `input_schema` is extracted and
    /// compiled once here so per-dispatch validation is cheap.
    ///
    /// In debug builds this triggers a `debug_assert!` if a tool with
    /// the same name is already registered; in release builds the
    /// previous entry is silently replaced (last write wins). Either
    /// way, call sites should avoid duplicate registration.
    ///
    /// If the tool's schema is malformed (missing `input_schema`, not
    /// an object, or fails to compile as a JSON Schema), the failure is
    /// stored and surfaced later as
    /// [`DispatchError::MalformedToolSchema`] on `invoke`. We don't
    /// fail registration â€” that would force the API to grow a `Result`
    /// for what is fundamentally a tool-author bug.
    pub fn register(&mut self, tool: Box<dyn Tool>) {
        let name = tool.name();
        debug_assert!(
            !self.tools.contains_key(name),
            "tool already registered: {name}",
        );

        let compiled_schema = compile_tool_schema(tool.as_ref());

        self.tools.insert(
            name.to_string(),
            Registered {
                tool: Arc::from(tool),
                compiled_schema,
            },
        );
    }

    /// Look up a tool by name without invoking it.
    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.tools.get(name).map(|r| r.tool.as_ref())
    }

    /// Remove a previously-registered tool. Returns `true` when a
    /// tool with that name was present.
    pub fn unregister(&mut self, name: &str) -> bool {
        self.tools.remove(name).is_some()
    }

    /// Remove every tool whose name starts with `prefix`. Returns the
    /// number removed. Used by the MCP integration to clear a single
    /// server's remote tools â€” wire names are namespaced
    /// `<server>__<tool>` so the prefix is `"<server>__"`.
    pub fn unregister_prefix(&mut self, prefix: &str) -> usize {
        let names: Vec<String> = self
            .tools
            .keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect();
        let n = names.len();
        for name in names {
            self.tools.remove(&name);
        }
        n
    }

    /// Schemas for every registered tool, shaped for the Anthropic API's
    /// `tools` parameter. Order is unspecified.
    pub fn tool_schemas(&self) -> Value {
        Value::Array(self.tools.values().map(|r| r.tool.schema()).collect())
    }

    /// Names of every registered tool. Order is unspecified.
    pub fn tool_names(&self) -> Vec<String> {
        self.tools.keys().cloned().collect()
    }

    /// Everything that must hold before a call may run: the tool is
    /// permitted this turn, it exists, its own schema compiled, and `args`
    /// satisfy that schema. Checked in that order, with those errors.
    ///
    /// This is the single pre-dispatch path. [`Self::invoke`] runs it, and
    /// [`Self::would_mutate`] asks it, so the approval gate and the
    /// dispatch cannot disagree about which calls would be refused.
    fn admit(
        &self,
        name: &str,
        args: &Value,
        allowed: Option<&HashSet<String>>,
    ) -> Result<&Registered> {
        // Before the registry lookup, so a refused tool is refused
        // whether or not it exists.
        //
        // The whitelist used to be applied only when trimming the
        // schema list sent to the model, and never here — so a model
        // that named a filtered-out tool anyway got it executed, and any
        // nested dispatcher bypassed the restriction entirely (#238).
        if let Some(allowed) = allowed {
            if !allowed.contains(name) {
                return Err(DispatchError::NotPermitted(name.to_string()));
            }
        }

        let entry = self
            .tools
            .get(name)
            .ok_or_else(|| DispatchError::Unknown(name.to_string()))?;

        let compiled = entry.compiled_schema.as_ref().map_err(|reason| {
            DispatchError::MalformedToolSchema {
                tool: name.to_string(),
                reason: reason.clone(),
            }
        })?;

        if !compiled.is_valid(args) {
            return Err(DispatchError::SchemaValidation(crate::schema::join_errors(
                compiled, args,
            )));
        }

        Ok(entry)
    }

    /// Whether dispatching `name` with `args` would change the session
    /// (see [`Tool::mutates`]).
    ///
    /// A call that would be refused before it ran — not permitted, an
    /// unknown tool, arguments that fail the schema — runs nothing, so it
    /// needs no approval and answers `false`. Sharing [`Self::admit`] with
    /// `invoke` is what keeps this from drifting from what dispatch does.
    pub fn would_mutate(
        &self,
        name: &str,
        args: &Value,
        allowed: Option<&HashSet<String>>,
    ) -> bool {
        // `name` here is the model's, never `Tool::name()`: that leaks a
        // `String` per call for an MCP tool.
        self.admit(name, args, allowed)
            .is_ok_and(|entry| entry.tool.mutates())
    }

    /// Validate `args` against the tool's precompiled `input_schema`
    /// and dispatch.
    ///
    /// Errors:
    /// * [`DispatchError::Unknown`] if `name` is not registered.
    /// * [`DispatchError::MalformedToolSchema`] if the tool's own
    ///   `input_schema` was missing, non-object, or invalid at register
    ///   time. This is a tool-author bug and is distinct from
    ///   `SchemaValidation`, which signals a bad caller payload.
    /// * [`DispatchError::SchemaValidation`] if `args` does not match
    ///   the tool's `input_schema`.
    pub fn invoke(&self, name: &str, args: Value, ctx: &mut ToolContext) -> Result<ToolResult> {
        let prepared = self.prepare(name, &args, ctx.allowed_tools)?;
        Self::run(&prepared, args, ctx)
    }

    /// Admit a call — the checks of [`Self::invoke`], with the same errors —
    /// and return it ready to run without this dispatcher (#421).
    ///
    /// The point of splitting `invoke` in two is the lock: a caller that
    /// shares the dispatcher behind a mutex takes it for this and drops it
    /// before [`Self::run`], so a tool that takes seconds does not hold
    /// up everything else that wants the registry.
    pub fn prepare(
        &self,
        name: &str,
        args: &Value,
        allowed: Option<&HashSet<String>>,
    ) -> Result<Prepared> {
        let entry = self.admit(name, args, allowed)?;
        Ok(Prepared {
            tool: Arc::clone(&entry.tool),
            name: name.to_string(),
            progress: self.progress.clone(),
            guard: self.guard.clone(),
            render_meter: self.render_meter.clone(),
            ml_meter: self.ml_meter.clone(),
            write_gate: self.write_gate.clone(),
            audio_user: self.audio_user.clone(),
            edit_meter: self.edit_meter.clone(),
        })
    }

    /// Run an admitted call: the tool, then the provenance record for the
    /// node it produced. This is the second half of [`Self::invoke`], with
    /// no registry needed.
    pub fn run(prepared: &Prepared, args: Value, ctx: &mut ToolContext) -> Result<ToolResult> {
        let result = Self::run_uncounted(prepared, args, ctx);
        count_call(&prepared.name, &result);
        result
    }

    fn run_uncounted(
        prepared: &Prepared,
        args: Value,
        ctx: &mut ToolContext,
    ) -> Result<ToolResult> {
        let name = prepared.name.as_str();
        // Before the tool runs, so the op recorded below holds the flag the
        // cut used and a replay snaps the same way with no message (#1204).
        let args = snap_from_message(name, args, ctx.user_message);

        // Provenance is recorded here rather than in each tool, and that
        // is the whole reason it is feasible: this is the one place every
        // edit passes through, so every tool is covered by one code path
        // and a tool added tomorrow is covered without being touched.
        // Threading it through the tools instead would mean editing every
        // tool's file and would drift the first time someone forgot — the
        // failure mode this repo already keeps guard tests for.
        // Paths first, on the arguments the tool will run on and the op will
        // record, so a replay reads back the resolved path. This is the one
        // place every call passes through, the re-run of an off-lock race and
        // a nested dispatcher's calls included: a dispatcher with no guard of
        // its own takes the one the tool that built it runs under.
        let mut args = args;
        let guard = prepared.guard.clone().or_else(crate::confine::current);
        if let Some(guard) = &guard {
            if let Err(reason) = guard.resolve(name, &mut args, ctx.store.project_dir()) {
                crate::counters::refused("path_guard");
                return Ok(ToolResult::Error(reason));
            }
        }

        // The storage check before a tool that writes: the dispatcher's own
        // gate, else the one in scope (a dispatcher a tool built for itself),
        // so every call a chat turn or a recipe makes is asked, not only the
        // command that started them. Refused before anything runs, with the
        // reason for the model to pass on.
        let writes = prepared.tool.writes_files();
        let gate = prepared
            .write_gate
            .clone()
            .or_else(crate::write_gate::current);
        if writes {
            if let Some(gate) = &gate {
                if let Err(reason) = gate.admit(0) {
                    crate::counters::refused("write_gate");
                    return Ok(ToolResult::Error(reason));
                }
            }
        }

        let head_before = ctx.store.head();
        // Inside the workspace's scope when it has one. With none, the
        // current scope is left alone, so a tool that runs others through a
        // dispatcher of its own (`batch_apply`) keeps reporting to its caller.
        // The guard's scope the same way, the storage check, the render meter
        // (#1215) and the user's allowance (#1189): with no meter, a nested
        // dispatcher's calls are charged to its caller's, and its edit slot to
        // the command's edit meter (#1356). Nesting: guard,
        // then write gate, then audio user (#1309), then render meter, then
        // progress, then edit slot (#1340), then ML meter, then the tool.
        let metered = |ctx: &mut ToolContext| match &prepared.ml_meter {
            Some(meter) => {
                crate::ml_permit::scoped_meter(meter, || prepared.tool.invoke(args.clone(), ctx))
            }
            None => prepared.tool.invoke(args.clone(), ctx),
        };
        // On a server, the call waits its turn for an edit slot (#1340),
        // inside the progress scope so the wait shows on the strip and the
        // Cancel button stops it; the slot is let go when the tool returns.
        let slotted = |ctx: &mut ToolContext| {
            let _slot = match crate::edit_slot::EditSlot::acquire(
                name,
                &args,
                prepared.audio_user.clone(),
                prepared
                    .edit_meter
                    .clone()
                    .or_else(crate::edit_slot::current_meter),
                &crate::progress::cancelled,
                &|ahead| crate::edit_slot::report_waiting(name, ahead),
            ) {
                Ok(slot) => slot,
                Err(refusal) => return Ok(ToolResult::Error(refusal)),
            };
            metered(ctx)
        };
        let invoke = |ctx: &mut ToolContext| {
            audio_engine::meter::scoped(prepared.render_meter.as_ref(), || {
                match &prepared.progress {
                    Some(progress) => crate::progress::scoped(progress, || slotted(ctx)),
                    None => slotted(ctx),
                }
            })
        };
        let counted = |ctx: &mut ToolContext| match &prepared.audio_user {
            Some(user) => crate::audio_budget::as_user(user, || invoke(ctx)),
            None => invoke(ctx),
        };
        let gated = |ctx: &mut ToolContext| match &prepared.write_gate {
            Some(gate) => crate::write_gate::scoped(gate, || counted(ctx)),
            None => counted(ctx),
        };
        let result = match &prepared.guard {
            Some(guard) => crate::confine::scoped(guard, || gated(ctx)),
            None => gated(ctx),
        };
        // Counted whether the tool succeeded or not: a failed one may have
        // written part of its output.
        if writes {
            if let Some(gate) = &gate {
                gate.written();
            }
        }
        let result = result?;

        // A moved head means a node was appended, and that node is the
        // one this call produced.
        if let Some(new_head) = ctx.store.head() {
            if Some(new_head) != head_before {
                // A tool that reads outside the session may have closed
                // over what it read and recorded a richer op itself
                // (#163) — `load` pins its source by content hash,
                // `paste_region` names the CAS blob its clipboard went
                // to. Only those few do; everything else is covered by
                // the default below, which is the point of recording
                // here rather than in every tool.
                let already_recorded = ctx
                    .store
                    .get(new_head)
                    .map(|n| n.op.is_some())
                    .unwrap_or(false);
                if already_recorded {
                    return Ok(result);
                }

                // A range the call took from the chat message is part of
                // what it did: a replay has no message, so record it as
                // the range the call used (#377). Typed ranges win in
                // `range_resolver::resolve`, so the replay reads exactly
                // these seconds back.
                let mut params = args;
                if READS_RANGE_FROM_MESSAGE.contains(&name)
                    && params.get("range").is_none_or(Value::is_null)
                {
                    if let Some(range) = crate::util::range_resolver::from_message(ctx.user_message)
                    {
                        params["range"] = serde_json::json!(range);
                    }
                }
                let op = session::NodeOp {
                    tool: name.to_string(),
                    params,
                    engine_version: env!("CARGO_PKG_VERSION").to_string(),
                    reproducible: !READS_OUTSIDE_THE_SESSION.contains(&name),
                    inputs: serde_json::Value::Null,
                };
                // Provenance is metadata about an edit that has already
                // happened and is already durable. Failing the call now
                // would report an error for work that succeeded, so a
                // write failure is logged and swallowed; the node simply
                // reads as "not known to be rebuildable", which is the
                // safe direction.
                if let Err(e) = ctx.store.set_op(new_head, op) {
                    tracing::warn!(tool = name, error = %e, "failed to record node provenance");
                }
            }
        }
        Ok(result)
    }
}

/// Tools whose output depends on something the session does not contain.
///
/// This is the **fallback** classification, applied when the tool did not
/// record an op of its own. Since #163 three of the four close over what
/// they read and record themselves, so the entry here only applies when
/// that recording failed — a clipboard blob that could not be written,
/// say — and the safe reading is the one this list gives.
///
/// * `paste_region` splices `ToolContext::clipboard`. It used to live
///   only in memory, so after a paste that audio existed *only* in the
///   derived file; `copy_region` now persists it as a CAS blob and the
///   paste references it.
/// * `load` reads a file from somewhere else on disk that may have moved
///   or changed since; it now pins the *audio* by content hash, so a
///   move is still recognised and a change is refused by name.
/// * `transcribe` records its model and stays here permanently: model
///   weights are not part of the session and should not be.
/// * `separate_stems` appends no node at all — it writes stems and
///   returns their paths — so it has no op to classify. Listed anyway,
///   because the day it does append one, the safe default is this one.
///
/// This list is an optimisation and a diagnostic, not the safety
/// mechanism. The safety mechanism is that a derived file is named by a
/// hash of its own samples (`provenance::audio_hash`), so any rebuild is
/// checked against the name it has to produce — a misclassification here
/// cannot corrupt audio, it can only waste a rebuild attempt.
/// `tool_provenance.rs` pins these names against the registry so a rename
/// cannot quietly drop one.
/// Tools that, when a call names no `range`, take it from the
/// `[apply to …]` prefix the app puts on a chat message for a selection.
///
/// The dispatcher records that range in the op, so the call replays.
/// Only these: a tool that ignores the message would replay a range it
/// never used. `tool_provenance.rs` checks that every tool reading the
/// message is listed.
pub const READS_RANGE_FROM_MESSAGE: &[&str] = &["copy_region", "fade", "paulstretch", "reverse"];

/// Tools that cut at a point and take `snap_to_zero_crossing` (#771).
///
/// With the timeline's snap toggle on, the app puts [`SNAP_MARKER`] on the
/// chat message, and a call to one of these that does not say otherwise
/// snaps (#1204). The app's own snap picks the selection's edges on an
/// 8 kHz copy of one channel, and the edges reach the model as text, so it
/// is only where the highlight is drawn; the cut is snapped here, on the
/// source samples of every channel. A call that sets the flag itself, to
/// either value, keeps it.
pub const SNAPS_FROM_MESSAGE: &[&str] = &["cut_range", "split_clip", "trim"];

/// What the app puts on a chat message while the timeline's snap toggle is
/// on (`Chat.tsx`). Matched exactly, with no case folding: the app writes it
/// and nothing else does.
pub const SNAP_MARKER: &str = "[snap cuts to zero crossings]";

/// `args` with `snap_to_zero_crossing: true` when `name` is one of
/// [`SNAPS_FROM_MESSAGE`], `message` carries [`SNAP_MARKER`] and the call
/// does not set the flag. Anything else comes back unchanged.
pub(crate) fn snap_from_message(name: &str, mut args: Value, message: &str) -> Value {
    if !SNAPS_FROM_MESSAGE.contains(&name) || !message.contains(SNAP_MARKER) {
        return args;
    }
    if let Some(obj) = args.as_object_mut() {
        if obj.get("snap_to_zero_crossing").is_none_or(Value::is_null) {
            obj.insert("snap_to_zero_crossing".into(), Value::Bool(true));
        }
    }
    args
}

pub const READS_OUTSIDE_THE_SESSION: &[&str] =
    &["load", "paste_region", "transcribe", "separate_stems"];

/// Extract `input_schema` from `tool.schema()` and compile it. Returns
/// `Err(reason)` for any tool-author bug so the dispatcher can surface
/// it as [`DispatchError::MalformedToolSchema`] on dispatch.
fn compile_tool_schema(tool: &dyn Tool) -> std::result::Result<Validator, String> {
    let schema = tool.schema();
    let input_schema = schema
        .get("input_schema")
        .ok_or_else(|| "missing input_schema".to_string())?;
    if !input_schema.is_object() {
        return Err("input_schema is not a JSON object".to_string());
    }
    jsonschema::options()
        .with_draft(jsonschema::Draft::Draft7)
        .build(input_schema)
        .map_err(|e| format!("invalid input_schema: {e}"))
}

/// Counts one call in the process's totals (#1358): `tool_ok.<tool>` when it
/// answered, `tool_error.<tool>` when it answered with an error the model is
/// told, `tool_failed.<tool>` when it failed outright. A tool is named only
/// when it is one of the app's own ([`crate::tiers`]), so a remote MCP
/// server's tool names, which its owner chose, are counted as `other`.
fn count_call(name: &str, result: &Result<ToolResult>) {
    let group = match result {
        Ok(ToolResult::Ok(_)) => "tool_ok",
        Ok(ToolResult::Error(_)) => "tool_error",
        Err(_) => "tool_failed",
    };
    crate::counters::bump(group, known_tool(name));
    // A tool call refused for memory or an edit slot counts once more, by
    // why (#1358); a chat turn's refusals show only here.
    if let Ok(ToolResult::Error(text)) = result {
        if let Some(why) = crate::counters::budget_refusal(text) {
            crate::counters::bump("tool_refused", why);
        }
    }
}

/// `name` as the app's own table spells it, or `other`.
fn known_tool(name: &str) -> &'static str {
    crate::tiers::READ
        .iter()
        .chain(crate::tiers::EDIT.iter())
        .chain(crate::tiers::FULL.iter())
        .chain(crate::tiers::WEB_EXTRA.iter())
        .find(|known| **known == name)
        .copied()
        .unwrap_or("other")
}

#[cfg(test)]
mod count_tests {
    use super::*;

    #[test]
    fn only_the_apps_own_tools_are_named_in_the_counts() {
        assert_eq!(known_tool("split_clip"), "split_clip");
        assert_eq!(known_tool("transcribe"), "transcribe");
        assert_eq!(known_tool("someones_mcp_tool"), "other");
        assert_eq!(known_tool("../etc/passwd"), "other");
    }

    #[test]
    fn a_refused_tool_call_counts_once_by_why_and_once_as_an_error() {
        let counts = crate::counters::global();
        let (busy, err) = (
            counts.get("tool_refused", "edit_busy"),
            counts.get("tool_error", "split_clip"),
        );
        let refused = Ok(ToolResult::Error(format!(
            "{}; try again",
            crate::edit_slot::BUSY
        )));
        count_call("split_clip", &refused);
        assert_eq!(counts.get("tool_refused", "edit_busy"), busy + 1);
        assert_eq!(counts.get("tool_error", "split_clip"), err + 1);
        // An ordinary error is not a refusal.
        let plain = counts.get("tool_refused", "too_large");
        count_call("split_clip", &Ok(ToolResult::Error("no such track".into())));
        assert_eq!(counts.get("tool_refused", "too_large"), plain);
    }
}
