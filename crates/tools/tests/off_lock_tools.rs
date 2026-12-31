//! The list of tools that run without the store's lock held (#421).
//!
//! `Tool::runs_off_the_lock` defaults to `false`: a new tool, and every tool
//! an MCP server adds, runs under the store and clipboard locks as
//! every tool did before. A tool that says `true` is run on a staged store
//! handle by `Shared::dispatch`, and run again on a newer head if the user
//! edited while it ran. That is only correct for a tool that cannot tell
//! the difference, so the list is pinned here by name, and each tool on it
//! is checked for the things a staged run cannot do. Widening the list
//! shows up as a diff of this file, with a reason, instead of arriving as a
//! one-line override in the middle of a tool.

use std::path::PathBuf;

use serde_json::Value;
use tools::schema::{anthropic_tool, object_schema};
use tools::{Tool, ToolContext, ToolDispatcher, ToolResult};

/// Every tool that runs off the lock, alphabetical.
///
/// Deliberately **not** on this list:
///
/// * `copy_region` and `paste_region` use the clipboard, which an off-lock
///   run does not have.
/// * `render_preview`, `audition_effect` and `render_final` are not opted
///   in. `render_preview` and `audition_effect` stage their output in the
///   preview caches under unique names (#535), so the shared
///   `.{node}.partial` name that used to be a reason is gone. The renderer is
///   not the open question either: a render takes a `render::RenderPermit`,
///   not anything the context holds (ADR 0011). What is open is `rederive::materialize`,
///   which `render_preview` and `render_final` call before they render: it
///   opens a second store and writes `derived/` files for a node whose audio
///   a sweep removed, from what an off-lock run would hold as a staged
///   handle. Follow-up: one reviewed decision each.
/// * `batch_apply` and `apply_recipe` build nested dispatchers and report
///   `progress`; they would need a commit per step.
/// * `compact_session`, `storage_report`, `fork_node`, `revert_to`,
///   `name_node` and `apply_diff` read or rewrite the history itself.
/// * `split_by_speaker` needs the speaker model's turns and appends nodes.
/// * Metadata tools (`set_track_gain`, `mute_track`, ...), `generate_tone` and `generate_noise`,
///   `export_*`, `import_labels`, `label`, `cut_range`, `trim`, `gain` and
///   MCP tools are fast, or have not been reviewed for a re-run on a newer
///   head. Possible follow-ups, one reviewed decision each.
///
/// `transcribe` is on it (#384). The model run takes a minute for a few
/// minutes of speech and reads only the head: one track's audio (the
/// `track` argument, which the re-run guard reads) or one file. It appends
/// one node, or none when no speech was found. A lost race re-runs it, and
/// the re-run finds the same audio in the inference cache the first run
/// filled, so it costs a hash and an append. It reports `progress` and reads
/// the cancel switch; see [`ALLOWED`].
///
/// `diarize` is on it (#168). The model run takes a third of the audio's
/// length and reads only the head: one track's audio (the `track` argument,
/// which the re-run guard reads) or one file. It appends no node, so a lost
/// race changes nothing it answered, and the re-run hits the inference cache
/// the first run filled. It reports `progress` and reads the cancel switch;
/// see [`ALLOWED`].
///
/// `separate_stems` is on it (#385). A run takes about half the audio's length
/// and writes the four stems to `stem-cache/` (an entry made beside its name and
/// renamed only when whole). It reads only the head, for one track's audio (the
/// `track` argument, which the re-run guard reads) or one file, and it appends
/// no node, so `Store::commit` publishes its one run whatever the head did and
/// it is never run again. It reports `progress` and reads the cancel switch; see
/// [`ALLOWED`]. It is *not* read-only (`READ_ONLY` in `read_only_tools.rs`): it
/// writes hundreds of megabytes, so Plan first holds it.
///
/// `measure` is on it (#763). It renders the head to a temporary file and
/// reads it back, which takes as long as the audio is long, and it reads only
/// the head and appends nothing, so it is never run again. It does not call
/// `materialize` (the reason `render_preview` is not on this list): a sweep
/// keeps the audio the head names.
///
/// `select_region` and `duck_under_speech` are on it (#570). With
/// `voice_tracks` both decode and scan every clip of the voice tracks, which
/// takes as long as the voice is long, and they read only the head.
/// `select_region` appends nothing, so it is never run again.
/// `duck_under_speech` appends one node that writes the music track's
/// automation, and names every track it reads (`music_track`,
/// `voice_tracks`), so a user's edit to the clips of one of them refuses its
/// re-run. `select_region` reports its selection on the `progress` sink,
/// which takes no lock; see [`ALLOWED`].
/// The #770 generators are staged: synthesis, hashing and WAV publication can
/// take seconds, and click-track tempo detection scans a source track. They
/// read only the head, write content-addressed files and append one node; a
/// re-run has no external side effect. The click source is named `track`, so
/// the existing re-run guard refuses a changed source after a concurrent edit.
const OFF_LOCK: [&str; 51] = [
    "align_to_beat",
    "analyze_track",
    "change_speed",
    "click_removal",
    "compressor",
    "de_esser",
    "diarize",
    "distortion",
    "duck_under_speech",
    "echo",
    "eq",
    "fade",
    "generate_chirp",
    "generate_click_track",
    "generate_dtmf",
    "high_pass_filter",
    "insert_silence",
    "invert",
    "leveler",
    "limiter",
    "load",
    "low_pass_filter",
    "measure",
    "mix_to_new_track",
    "mono_to_stereo",
    "noise_gate",
    "noise_reduction",
    "normalize",
    "normalize_loudness",
    "notch_filter",
    "paulstretch",
    "phaser",
    "pitch_shift",
    "plot_spectrum",
    "punch_in",
    "repeat_selection",
    "resample_track",
    "reverb",
    "reverse",
    "select_region",
    "separate_stems",
    "silence_finder",
    "silence_region",
    "stereo_to_mono",
    "stereo_widener",
    "time_stretch",
    "transcribe",
    "tremolo",
    "truncate_silence",
    "vocal_reduction",
    "wah_wah",
];

#[test]
fn the_off_lock_list_is_pinned() {
    let dispatcher = ToolDispatcher::default_dispatcher();
    let mut actual: Vec<String> = dispatcher
        .tool_names()
        .into_iter()
        .filter(|name| {
            dispatcher
                .get(name)
                .expect("registered")
                .runs_off_the_lock()
        })
        .collect();
    actual.sort();

    assert_eq!(
        actual,
        OFF_LOCK.to_vec(),
        "the set of tools that run without the store's lock changed.\n\
         A tool on this list is run on a staged store handle and run again on \
         a newer head if the user edits while it runs. That must be a reviewed \
         decision: if it is intended, update OFF_LOCK in this file, with the \
         reason, in the same change, and make sure \
         `every_off_lock_tool_avoids_what_a_staged_run_cannot_do` still holds."
    );
}

/// A tool that says nothing about it runs under the lock. This is the
/// property the whole design rests on, so it is checked against a bare
/// implementation rather than against a tool that happens not to
/// override it.
#[test]
fn a_tool_runs_under_the_lock_unless_it_says_otherwise() {
    struct Bare;
    impl Tool for Bare {
        fn name(&self) -> &'static str {
            "bare"
        }
        fn schema(&self) -> Value {
            anthropic_tool("bare", "fixture", object_schema(&[]))
        }
        fn invoke(&self, _args: Value, _ctx: &mut ToolContext) -> tools::Result<ToolResult> {
            Ok(ToolResult::Ok(Value::Null))
        }
    }
    assert!(!Bare.runs_off_the_lock());
}

/// What a staged run cannot do, as the text it would be written with.
/// Method calls are matched with their dot and parenthesis, so a variable
/// called `preset_label` is not taken for `set_label`.
///
/// Only code is matched: comments and the inside of string and character
/// literals are blanked first (see [`code_of`]), so a tool's description
/// may talk about the clipboard.
const FORBIDDEN: &[(&str, &str)] = &[
    (
        "clipboard",
        "the clipboard is a local empty one in an off-lock run",
    ),
    (
        "Clipboard",
        "the clipboard is a local empty one in an off-lock run",
    ),
    (
        "ToolDispatcher",
        "a nested dispatcher runs its tools under this one's context",
    ),
    (
        "default_dispatcher",
        "a nested dispatcher runs its tools under this one's context",
    ),
    (
        "ToolContext {",
        "taking the context apart, or building one, reaches the clipboard without naming it",
    ),
    (
        "ToolContext{",
        "taking the context apart, or building one, reaches the clipboard without naming it",
    ),
    (
        "Store::open",
        "a second handle on the store bypasses staging",
    ),
    (
        "Store as",
        "an alias for the store hides `Store::open` from this scan",
    ),
    (
        "Store::{",
        "renaming the store inside a `use` group hides `Store::open` from this scan",
    ),
    (
        "Store>::",
        "a qualified path on the store hides `Store::open` from this scan",
    ),
    (
        "rederive",
        "re-deriving opens a second store and builds a nested dispatcher",
    ),
    (
        "materialize",
        "materializing opens a second store and builds a nested dispatcher",
    ),
    ("recipe::", "a recipe runs a nested dispatcher"),
    (
        "reclaim::",
        "a sweep deletes files a staged run depends on",
    ),
    (".set_head(", "a staged store refuses to move the head"),
    (".set_label(", "a staged store refuses to rewrite a node"),
    (".remove_node(", "a staged store refuses to delete history"),
    (
        ".detach_parent(",
        "a staged store refuses to rewrite history",
    ),
    (
        ".append_branches(",
        "a staged store refuses to write branches",
    ),
    (".fork(", "forking moves the head"),
    (".revert_to(", "reverting is a history operation"),
    (".list_nodes(", "scanning every node is a history operation"),
    (
        "progress::",
        "what a run reports belongs to the call, and a run that loses the race reported for nothing",
    ),
    (
        "std::process",
        "a tool that spawns work outside the call cannot be re-run safely",
    ),
];

/// The parts of the crate a tool that runs off the lock may reach with a
/// `crate::` path, or with the `super::` path that is the same module
/// (a tool's file is in `src/tool/`, so `super::` there is `crate::tool`
/// and `super::super::` is the crate root). Anything else is a module nobody has read for what a
/// staged run cannot do, which is how a helper in another file (the
/// `rederive` module opens a second `Store` and builds a dispatcher)
/// would get past a scan of the tool's own source. A path may start with
/// any entry; one that starts with none is reported. Widening this list is
/// a reviewed decision like widening `OFF_LOCK`: read the module first.
const REACHABLE: &[&str] = &[
    "tool::util",
    // Sliding stretch: only `destructive_edit_then` and the sync-lock helpers.
    "tool::ramp",
    // ADR 0004 (#715): the one time-edit function. Read for this entry: it
    // imports only `session` types and pure `tool::util` helpers, and reads
    // no file, opens no store and builds no dispatcher.
    "tool::time_edit",
    "tool::speech_detect",
    "tool::local_model",
    "tool::ducking",
    "tool::generated_audio",
    "util::range_resolver",
    // #1388: the typed card a tool's own `Tool::view` builds from its result
    // (`ToolView`, `SpectrumPoint`, `SetupModel`, `SetupProblem`, `tagged`,
    // `setup_card`; the setup types were renamed and widened to three models
    // in #1398). Read for this entry: it imports only `serde`, `serde_json`
    // and `crate::ToolResult`, opens no store, reads no file and builds no
    // dispatcher.
    "view",
    // ADR 0013 §9 row 9 (#1188): the heavy-job permit `transcribe`, `diarize`
    // and `separate_stems` take before their model runs. Read for this entry:
    // it imports only `std` and `tracing`, opens no store, builds no
    // dispatcher, spawns nothing and reports no progress itself (the tool's
    // own strip does, through a callback); it reads `/proc` and
    // `/sys/fs/cgroup` for free memory, and on the desktop it does nothing.
    // Owner-approved on a card, 2026-12-21.
    "ml_permit",
    // #1188: the memory budget decoded audio and edit results draw on, and
    // the result-size check every tool that grows audio calls before it
    // allocates. Read for these entries: they import only `std`,
    // `audio_decoder` and each other, open no store, build no dispatcher,
    // spawn nothing and report no progress; they count bytes under a mutex
    // and, with no server configured, do nothing but check the 24 h ceiling.
    // `output_size` also asks the write gate in scope (`write_gate::admit`)
    // for the result's size on disk, as the dispatcher does before every
    // tool that writes: on the server a leaf mutex and at most one statvfs
    // every 10 s, with no side effects.
    // Owner-approved on a card, 2026-12-22.
    "audio_budget",
    "output_size",
    // #1264: the name rule `load` and `mix_to_new_track` check a track name
    // with. Read for this entry: it imports nothing (only `std` items in
    // scope), opens no store, reads no file, builds no dispatcher and spawns
    // nothing; it only measures and trims a string. Owner-approved on a card,
    // 2026-12-22.
    "names",
    // #1357: the one call every render goes through, which waits for the
    // render permit (ADR 0011) so renders run one at a time; `measure` and
    // `mix_to_new_track` render through it. Read for this entry (only this
    // function, not the rest of `render`): it takes the permit, a counter
    // under a process-wide mutex and condvar that never waits on a store
    // or a dispatcher, and calls `audio_engine::render_state_to_wav`; it
    // opens no store, builds no dispatcher, spawns nothing and reports no
    // progress. Owner-approved on a card, 2026-12-23.
    "render::render_to_wav",
    "line",
    "counters::bump",
    // #1372: whether this thread holds an edit slot charged to an edit
    // meter, which `flatten_track_file` asks so that a copy the call already
    // pays for is not charged render minutes as well. Read for this entry
    // (only this function, not the rest of `edit_slot`): it reads two
    // thread-local `Cell<bool>`s and returns; it takes no lock, waits for
    // nothing, opens no store, builds no dispatcher, spawns nothing and
    // reports no progress. AWAITING THE OWNER'S OK (card, 2026-12-23).
    "edit_slot::paid_by_editing_time",
    "schema",
    // Only these three items of `provenance` (#1313): the module also stores
    // and loads clipboard blobs for `copy_region` and `paste_region`, which an
    // off-lock run must not reach. `audio_hash` and `legacy_sample_hash` are
    // re-exports of `session::audio_store` (see [`FROM_OTHER_CRATES`]);
    // `model_inputs` builds a JSON value and is scanned (see
    // [`OUTSIDE_TOOL`]). `dispatcher` was on this list and no off-lock tool
    // reaches it outside its tests, so it came off.
    "provenance::audio_hash",
    "provenance::legacy_sample_hash",
    "provenance::model_inputs",
];

/// Spellings of a [`FORBIDDEN`] token that one file may use, as
/// `(file, spelling, why it is safe there)`. The spelling is blanked from
/// that file's code before the scan, so every other use of the token in it
/// is still found, and so is the same spelling in any other file.
///
/// `progress::` is forbidden because what a run reports belongs to the
/// call: a run that loses the race and is thrown away would have reported
/// for nothing, and `begin` and `cancelled` are one process-wide switch.
///
/// An off-lock tool reports no `progress` unless this list allows it, and
/// each entry says why:
///
/// * `report` hands the event to the process-wide sink and takes no lock.
/// * A run that loses the race and is run again does not show its windows
///   twice: the first run filled the inference cache, so the re-run is a hit,
///   decodes nothing and reports nothing.
/// * `begin` and `cancelled` are the one process-wide switch. A call that
///   starts a run clears a stale cancel and reads the switch between windows,
///   which is how `batch_apply` uses it between files.
const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "select_region.rs",
        "crate::progress::report(",
        "select_region appends nothing, so `Store::commit` publishes its one run whatever the \
         head did and it is never run again: the selection it reports is the call's own answer, \
         reported once. `report` hands the event to the process-wide sink and takes no lock.",
    ),
    (
        "local_model.rs",
        "crate::progress::report(",
        "the progress strip `diarize` and `separate_stems` share. `report` takes no lock. A \
         diarization that loses the race is run again on the new head, and the re-run is a hit \
         in the inference cache the first run filled, so the steps are not reported twice; \
         `separate_stems` appends no node, so a lost race changes nothing it answered and it \
         is never run again, and a second call for the same audio is a hit in the stem cache \
         the first run filled. A hit reports nothing. The closing `done` comes from a guard \
         that exists only if a step was shown, so a strip is never left up. `begin` and \
         `cancelled` stay in the two tools, listed below.",
    ),
    (
        "diarize.rs",
        "crate::progress::begin(",
        "clears a Cancel pressed before this run began, once, at the start of the model run \
         (a cache hit never reaches it), as `transcribe` does.",
    ),
    (
        "diarize.rs",
        "crate::progress::cancelled(",
        "read before every window and every voiceprint to stop the run, which then appends \
         nothing. It only reads the switch, and the one the window's Cancel button sets.",
    ),
    (
        "separate_stems.rs",
        "crate::progress::begin(",
        "clears a Cancel pressed before this run began, once, at the start of the model run \
         (a cache hit never reaches it), as `transcribe` does.",
    ),
    (
        "separate_stems.rs",
        "crate::progress::cancelled(",
        "read before every segment of the network to stop the run, which then leaves no cache \
         entry and appends nothing. It only reads the switch, and the one the window's Cancel \
         button sets.",
    ),
    (
        "transcribe.rs",
        "crate::progress::report(",
        "`report` takes no lock. A transcription that loses the race is run again on the new \
         head, and the re-run is a hit in the inference cache the first run filled, so the \
         windows are not reported twice; a hit reports nothing. The closing `done` comes from a \
         guard that exists only if a window was shown, so a strip is never left up.",
    ),
    (
        "transcribe.rs",
        "crate::progress::begin(",
        "clears a Cancel pressed before this run began, once, at the start of the model run \
         (a cache hit never reaches it), as `batch_apply` does before its first file. A Cancel \
         pressed during a run that is then discarded is not carried to the re-run, which is a \
         cache hit and ends at once.",
    ),
    (
        "transcribe.rs",
        "crate::progress::cancelled(",
        "read between windows and between decoder steps to stop the run, which then appends \
         nothing. It only reads the switch, and the one the window's Cancel button sets.",
    ),
    (
        "measure.rs",
        "crate::progress::begin(",
        "clears a Cancel pressed before this call began, once, before the render. `measure` \
         appends nothing, so a lost race changes nothing and it is never run again: a Cancel \
         pressed during a call is the call's own.",
    ),
    (
        "measure.rs",
        "crate::progress::cancelled(",
        "read after the render and between the chunks of the pass over it, to stop with a \
         message that nothing was changed. It only reads the switch the window's Cancel button \
         sets.",
    ),
];

/// What may be named at the crate root: the tool traits and results, and
/// `Range`, which `util::range_resolver` (above) re-exports.
const ROOT_ITEMS: &[&str] = &["Tool", "ToolContext", "ToolResult", "Result", "Range"];

/// The file each tool on [`OFF_LOCK`] lives in, under `src/tool/`, where it
/// is not the tool's name.
const FILE_OF: &[(&str, &str)] = &[("duck_under_speech", "ducking.rs")];

fn file_of(tool: &str) -> String {
    FILE_OF
        .iter()
        .find(|(name, _)| *name == tool)
        .map_or_else(|| format!("{tool}.rs"), |(_, file)| (*file).to_string())
}

/// The files under `src/tool/` that the tools on [`OFF_LOCK`] share, and
/// reach through [`REACHABLE`]: an edit to one reaches all of them, so each
/// is scanned like a tool's own file. `ducking.rs` is `duck_under_speech`'s
/// file, which `select_region` also reaches; it is listed so that it is
/// still scanned should `duck_under_speech` leave the list.
const SHARED_FILES: &[&str] = &[
    "util.rs",
    "speech_detect.rs",
    "ducking.rs",
    "generated_audio.rs",
    "local_model.rs",
    "time_edit.rs",
    // `tool::ramp` is on [`REACHABLE`] (`pitch_shift`, `time_stretch`), so its
    // file is scanned like the others (#1313).
    "ramp.rs",
];

/// Where each [`REACHABLE`] entry that is not under `src/tool/` lives, as
/// `(entry, file under src/, item)` (#1313). The scan reads that file like
/// a tool's: the whole file when `item` is `None`, or only the named
/// function's body. Without this the scan trusted these modules from
/// their comments, and on 2026-12-22 `output_size` started calling
/// `write_gate::admit` with no test noticing.
const OUTSIDE_TOOL: &[(&str, &str, Option<&str>)] = &[
    ("util::range_resolver", "util/range_resolver.rs", None),
    ("view", "view.rs", None),
    ("ml_permit", "ml_permit.rs", None),
    ("audio_budget", "audio_budget.rs", None),
    ("output_size", "output_size.rs", None),
    ("names", "names.rs", None),
    ("schema", "schema.rs", None),
    ("render::render_to_wav", "render.rs", Some("render_to_wav")),
    (
        "edit_slot::paid_by_editing_time",
        "edit_slot.rs",
        Some("paid_by_editing_time"),
    ),
    ("line", "line.rs", None),
    ("counters::bump", "counters.rs", None),
    (
        "provenance::model_inputs",
        "provenance.rs",
        Some("model_inputs"),
    ),
];

/// Paths an [`OUTSIDE_TOOL`] file may take to a module that is not on
/// [`REACHABLE`], as `(file, spelling, why it is safe there)`. The spelling
/// is blanked from that file before the scan, as [`ALLOWED`] does for a
/// tool's file, so any other path out of the module is still reported.
const CALLS_OUT: &[(&str, &str, &str)] = &[
    (
        "output_size.rs",
        "crate::write_gate::admit(",
        "asks the write gate in scope for the result's size on disk, as the dispatcher does \
         before every tool that writes. On the server that is a leaf mutex and at most one \
         statvfs every 10 s, with no side effects; on the desktop there is no gate. \
         Owner-approved on a card, 2026-12-22 (#1313).",
    ),
    (
        "counters.rs",
        "crate::edit_slot::BUSY",
        "`budget_refusal` compares a refusal's text with this constant string to name its \
         counter; it reads no state of `edit_slot`, takes no slot and calls nothing there.",
    ),
];

/// [`REACHABLE`] entries that are re-exports of another crate's items, so
/// this crate holds no source of theirs to scan, as `(entry, why)`.
const FROM_OTHER_CRATES: &[(&str, &str)] = &[
    (
        "provenance::audio_hash",
        "`session::audio_store::audio_hash`: hashes a buffer's rate, channels and samples",
    ),
    (
        "provenance::legacy_sample_hash",
        "`session::audio_store::legacy_sample_hash`: hashes a buffer's samples",
    ),
];

/// `source` with every line outside the body of `fn item` emptied, lines
/// kept, so the scan reports the file's own line numbers.
fn only_item(source: &str, item: &str) -> String {
    let blanked = blank_literals(source);
    let decl = format!("fn {item}(");
    let at = blanked
        .match_indices(&decl)
        .find(|(i, _)| !blanked[..*i].ends_with(|c: char| is_ident_char(c)))
        .map(|(i, _)| i)
        .unwrap_or_else(|| panic!("no `fn {item}` in the source: moved or renamed?"));
    let open = at + blanked[at..].find('{').expect("a function body");
    let close = closing_brace(&blanked, open).expect("the body closes");
    let (first, last) = (
        blanked[..at].matches('\n').count(),
        blanked[..close].matches('\n').count(),
    );
    source
        .lines()
        .enumerate()
        .map(|(i, line)| {
            if (first..=last).contains(&i) {
                line
            } else {
                ""
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The source the scan reads for an [`OUTSIDE_TOOL`] entry.
fn outside_source(file: &str, item: Option<&str>) -> String {
    let path: PathBuf = [env!("CARGO_MANIFEST_DIR"), "src", file].iter().collect();
    let source = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("{file} is not under src/, so it cannot be scanned"));
    let source = match item {
        Some(item) => only_item(&source, item),
        None => source,
    };
    CALLS_OUT
        .iter()
        .filter(|(f, _, _)| *f == file)
        .fold(source, |text, (_, spelling, why)| {
            assert!(
                text.contains(spelling),
                "{file} no longer says {spelling}, so the allowance is stale ({why})"
            );
            text.replace(spelling, &" ".repeat(spelling.len()))
        })
}

fn source_of(file: &str) -> String {
    let path: PathBuf = [env!("CARGO_MANIFEST_DIR"), "src", "tool", file]
        .iter()
        .collect();
    assert!(
        path.is_file(),
        "{file} is not under src/tool/, so it cannot be scanned. \
         A tool that lives elsewhere needs this test taught where."
    );
    std::fs::read_to_string(&path).expect("readable source")
}

/// `source` with comments and the inside of string and character literals
/// replaced by spaces, newlines kept: what is left is the code, and braces
/// that are code. Handles line and nested block comments, strings with
/// escapes, raw strings with any number of hashes, character literals, and
/// lifetimes (which look like the start of one).
fn blank_literals(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut out = String::with_capacity(source.len());
    let blank = |c: char| if c == '\n' { '\n' } else { ' ' };
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        // Line comment.
        if c == '/' && next == Some('/') {
            while i < chars.len() && chars[i] != '\n' {
                out.push(' ');
                i += 1;
            }
            continue;
        }
        // Block comment, which nests.
        if c == '/' && next == Some('*') {
            let mut depth = 0;
            while i < chars.len() {
                if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                    depth += 1;
                    out.push_str("  ");
                    i += 2;
                } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    out.push_str("  ");
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    out.push(blank(chars[i]));
                    i += 1;
                }
            }
            continue;
        }
        // Raw string: r"..", r#".."#, br"..", with the closing quote
        // followed by as many hashes as opened it.
        let prev_is_ident = i > 0 && is_ident(chars[i - 1]);
        if !prev_is_ident && (c == 'r' || (c == 'b' && next == Some('r'))) {
            let mut j = i + usize::from(c == 'b') + 1;
            let mut hashes = 0;
            while chars.get(j) == Some(&'#') {
                hashes += 1;
                j += 1;
            }
            if chars.get(j) == Some(&'"') {
                // Keep the opening as it is, blank the rest through the close.
                out.extend(chars[i..=j].iter().map(|&ch| blank(ch)));
                i = j + 1;
                while i < chars.len() {
                    let closes =
                        chars[i] == '"' && (1..=hashes).all(|k| chars.get(i + k) == Some(&'#'));
                    if closes {
                        out.push_str(&" ".repeat(hashes + 1));
                        i += hashes + 1;
                        break;
                    }
                    out.push(blank(chars[i]));
                    i += 1;
                }
                continue;
            }
        }
        // String.
        if c == '"' {
            out.push(' ');
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    out.push(' ');
                    i += 1;
                }
                out.push(blank(chars[i]));
                i += 1;
            }
            out.push(' ');
            i += 1;
            continue;
        }
        // Character literal, or a lifetime: `'x'` and `'\n'` are the
        // first; `'a` with no closing quote after one character is the
        // second and is left alone.
        if c == '\'' {
            let literal_end = match (next, chars.get(i + 2)) {
                // After the backslash and the character it escapes, up to
                // the closing quote: `'\n'`, `'\''`, `'\\'`, `'\u{41}'`.
                (Some('\\'), _) => (i + 3..chars.len()).find(|&k| chars[k] == '\''),
                (Some(_), Some('\'')) => Some(i + 2),
                _ => None,
            };
            if let Some(end) = literal_end {
                out.extend(chars[i..=end].iter().map(|&ch| blank(ch)));
                i = end + 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Whether a line opens an item that exists only in tests.
fn is_cfg_test(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("#[cfg(test)]")
        || line.starts_with("#[cfg(all(test")
        || line.starts_with("#[cfg(any(test")
}

/// The lines of a source file that are code a tool runs: with their
/// numbers, comments and the inside of literals blanked, and every item
/// marked `#[cfg(test)]` left out — that item only: a module of tests, a
/// test-only `use` or function, up to where it ends, and then the scan goes
/// on. (A scan that stopped at the first `#[cfg(test)]` stopped looking at
/// anything after it.)
fn code_of(source: &str) -> Vec<(usize, String)> {
    let blanked = blank_literals(source);
    let mut out = Vec::new();
    // Inside a test-only item: how deep in braces, brackets and
    // parentheses, and whether its body has opened.
    let mut skipping: Option<(i32, i32, bool)> = None;
    for (i, blanked_line) in blanked.lines().enumerate() {
        if skipping.is_none() && is_cfg_test(blanked_line) {
            skipping = Some((0, 0, false));
        }
        if let Some((braces, nest, opened)) = skipping.as_mut() {
            for c in blanked_line.chars() {
                match c {
                    '{' => {
                        *braces += 1;
                        *opened = true;
                    }
                    '}' => *braces -= 1,
                    '(' | '[' => *nest += 1,
                    ')' | ']' => *nest -= 1,
                    // `#[cfg(test)] use x;` ends at its semicolon, if it
                    // is not one inside a type like `[u8; 4]`.
                    ';' if !*opened && *nest == 0 => *opened = true,
                    _ => {}
                }
            }
            if *opened && *braces <= 0 {
                skipping = None;
            }
            continue;
        }
        out.push((i + 1, blanked_line.to_string()));
    }
    out
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The code lines of a file as one text, so that a path or an item that
/// rustfmt wraps onto the next line is still one thing, with the line each
/// offset in it came from.
struct Code<'a> {
    lines: &'a [(usize, String)],
    text: String,
    /// The offset in `text` where each of `lines` starts.
    starts: Vec<usize>,
}

impl<'a> Code<'a> {
    fn new(lines: &'a [(usize, String)]) -> Self {
        let mut text = String::new();
        let mut starts = Vec::with_capacity(lines.len());
        for (_, line) in lines {
            starts.push(text.len());
            text.push_str(line);
            text.push('\n');
        }
        Self {
            lines,
            text,
            starts,
        }
    }

    /// The number and the text of the line `offset` is on.
    fn locate(&self, offset: usize) -> (usize, &str) {
        let at = self.starts.partition_point(|&s| s <= offset).max(1) - 1;
        let (n, line) = &self.lines[at];
        (*n, line.trim())
    }
}

/// The offset of the `}` that closes the `{` at `open` in `text`.
fn closing_brace(text: &str, open: usize) -> Option<usize> {
    let mut depth = 0;
    for (i, c) in text[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(open + i);
                }
            }
            _ => {}
        }
    }
    None
}

/// `inner` (the inside of a `{ }` group) cut at the commas that are not
/// inside a group of their own.
fn split_group(inner: &str) -> Vec<&str> {
    let (mut parts, mut depth, mut from) = (Vec::new(), 0, 0);
    for (i, c) in inner.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&inner[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&inner[from..]);
    parts
}

/// The paths a use-tree names, one each, groups spelled out:
/// `{Tool, tool::{util, batch}}` is `Tool`, `tool::util` and `tool::batch`.
/// A rename (`util::edit as e`) is read as what it renames.
fn expand_tree(tree: &str) -> Vec<String> {
    let tree = tree.trim();
    let Some(open) = tree.find('{') else {
        return tree
            .split_whitespace()
            .next()
            .map(|path| vec![path.to_string()])
            .unwrap_or_default();
    };
    let close = closing_brace(tree, open).unwrap_or(tree.len());
    let prefix = tree[..open].trim();
    let inner = tree.get(open + 1..close).unwrap_or_default();
    split_group(inner)
        .into_iter()
        .flat_map(expand_tree)
        .map(|path| format!("{prefix}{path}"))
        .collect()
}

/// Every `crate::` and `super::` path in `text`, as the offset it starts
/// at and the paths it names, from the crate root and with groups spelled
/// out: `crate::{Tool, tool::util}` is `Tool` and `tool::util`.
///
/// A tool lives in `src/tool/`, so in its file `super` is `crate::tool`
/// and `super::super` is the crate root; a path that climbs higher has no
/// root, and is kept as one nobody vetted. (`super` inside an inline
/// module is read the same way, which can only report more.)
fn module_paths(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut found: Vec<(usize, &str)> = Vec::new();
    for (at, _) in text.match_indices("crate::") {
        if !text[..at].chars().next_back().is_some_and(is_ident_char) {
            found.push((at, "crate::"));
        }
    }
    for (at, _) in text.match_indices("super::") {
        // The start of a chain: not the middle of `super::super::`, and
        // not the end of a longer word. After `self::` is fine.
        let before = &text[..at];
        if !before.ends_with("super::") && !before.chars().next_back().is_some_and(is_ident_char) {
            found.push((at, "super::"));
        }
    }
    for (at, keyword) in found {
        let mut rest = &text[at + keyword.len()..];
        let mut prefix = String::new();
        if keyword == "super::" {
            let mut climbed = 1;
            while let Some(more) = rest.strip_prefix("super::") {
                climbed += 1;
                rest = more;
            }
            prefix = match climbed {
                1 => "tool::".to_string(),
                2 => String::new(),
                _ => "above-the-crate-root::".to_string(),
            };
        }
        // The path, and a group after it if it ends in `::` (or is empty).
        let mut end = rest
            .find(|c: char| !(is_ident_char(c) || c == ':'))
            .unwrap_or(rest.len());
        if rest[end..].starts_with('{') && (end == 0 || rest[..end].ends_with("::")) {
            end = closing_brace(rest, end).map_or(rest.len(), |close| close + 1);
        }
        for path in expand_tree(&rest[..end]) {
            out.push((at, format!("{prefix}{path}")));
        }
        // `crate::*` and `super::*` name no path: the glob is the item.
        if rest[..end].is_empty() {
            out.push((at, format!("{prefix}*")));
        }
    }
    out.sort();
    out
}

/// Whether a path from the crate root stays inside [`REACHABLE`] and
/// [`ROOT_ITEMS`].
fn reachable(path: &str) -> bool {
    // An item at the crate root, with or without a path below it
    // (`ToolResult::Error`).
    let first = path.split("::").next().unwrap_or_default();
    ROOT_ITEMS.contains(&first)
        || REACHABLE
            .iter()
            .any(|ok| path == *ok || path.starts_with(&format!("{ok}::")))
}

/// Where each `type` item that names the store starts. A `type` item is an
/// alias, so `type S = session::Store;` hides `S::open(p)`, which has no
/// `Store::open` in it, from the token scan.
fn store_aliases(text: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for (at, _) in text.match_indices("type") {
        let before = text[..at].chars().next_back();
        let after = text[at + 4..].chars().next();
        // The keyword: not `subtype`, `type_name` or `r#type`.
        if before.is_some_and(|c| is_ident_char(c) || c == '#')
            || !after.is_some_and(char::is_whitespace)
        {
            continue;
        }
        // Up to the `;` that ends the item, not one inside `[T; 4]`.
        let mut depth = 0;
        let mut end = text.len();
        for (i, c) in text[at..].char_indices() {
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth -= 1,
                ';' if depth <= 0 => {
                    end = at + i;
                    break;
                }
                _ => {}
            }
        }
        let item = &text[at..end];
        let names_store = item.match_indices("Store").any(|(i, _)| {
            let word_before = item[..i].chars().next_back();
            let word_after = item[i + "Store".len()..].chars().next();
            !word_before.is_some_and(is_ident_char) && !word_after.is_some_and(is_ident_char)
        });
        if names_store {
            out.push(at);
        }
    }
    out
}

/// `source` with the spellings [`ALLOWED`] in `file` blanked out, lines
/// kept.
fn without_allowed(file: &str, source: &str) -> String {
    ALLOWED
        .iter()
        .filter(|(f, _, _)| *f == file)
        .fold(source.to_string(), |text, (_, spelling, _)| {
            text.replace(spelling, &" ".repeat(spelling.len()))
        })
}

fn offences_in(file: &str, source: &str) -> Vec<String> {
    let lines = code_of(&without_allowed(file, source));
    let mut found: Vec<(usize, String)> = Vec::new();
    for (n, line) in &lines {
        for &(token, why) in FORBIDDEN {
            if line.contains(token) {
                found.push((
                    *n,
                    format!("{file}:{n}: `{token}` ({why}): {}", line.trim()),
                ));
            }
        }
    }

    // What spans lines: paths, and the items that alias the store.
    let code = Code::new(&lines);
    for (at, path) in module_paths(&code.text) {
        if !reachable(&path) {
            let (n, line) = code.locate(at);
            found.push((
                n,
                format!(
                    "{file}:{n}: `{path}` (from the crate root) is a module this scan has not been \
                     taught to trust (REACHABLE): {line}"
                ),
            ));
        }
    }
    for at in store_aliases(&code.text) {
        let (n, line) = code.locate(at);
        found.push((
            n,
            format!(
                "{file}:{n}: `type` (an alias for the store hides `Store::open` from this \
                 scan): {line}"
            ),
        ));
    }

    // In the order of the file, whichever pass found them.
    found.sort_by_key(|(n, _)| *n);
    found.into_iter().map(|(_, text)| text).collect()
}

fn offences(file: &str) -> Vec<String> {
    offences_in(file, &source_of(file))
}

/// The opt-in is a claim that the tool does only what a staged handle
/// allows. This reads each opted-in tool's source for the things it
/// cannot. It is a guard against the obvious mistake — a tool that is
/// opted in and then grows a clipboard read — not a proof; the
/// behavioural tests in `off_lock_dispatch.rs` are the proof for the tools
/// they run.
///
/// What it reads is text, so it does not guard against a tool written to
/// get past it. The spellings that need no such effort are found and
/// tested (`the_scan_finds_the_spellings_that_hide_a_second_store`): an
/// alias (`use ... as`, `type S = Store;`), a qualified path
/// (`<Store>::open`), a rename in a `use` group, `super::` paths, and a
/// `use crate::{...}` that rustfmt wraps onto several lines. What it does
/// not see, because telling them from ordinary code needs the compiler:
/// whitespace or a line break inside a path (`Store :: open`), and a path
/// put together by a macro (`paste!`). Reaching a second store through
/// either is a decision someone made, and review is the guard for it.
#[test]
fn every_off_lock_tool_avoids_what_a_staged_run_cannot_do() {
    let mut files: Vec<String> = OFF_LOCK.iter().map(|name| file_of(name)).collect();
    // The helpers they share: an edit to one reaches all of them.
    files.extend(SHARED_FILES.iter().map(|f| f.to_string()));
    files.sort();
    files.dedup();
    let mut problems = Vec::new();
    for file in &files {
        problems.extend(offences(file));
    }
    assert!(
        problems.is_empty(),
        "a tool that runs off the store lock does something a staged run cannot:\n  {}\n\n\
         Either take the tool off OFF_LOCK (and its `runs_off_the_lock`), or remove \
         the call.",
        problems.join("\n  ")
    );
}

/// The modules a tool reaches outside `src/tool/` are read like its own
/// file (#1313): an edit to one reaches every tool on [`OFF_LOCK`] that
/// calls it.
#[test]
fn every_reachable_module_outside_the_tools_avoids_the_same_things() {
    let mut problems = Vec::new();
    for (_, file, item) in OUTSIDE_TOOL {
        problems.extend(offences_in(
            file.rsplit('/').next().unwrap_or(file),
            &outside_source(file, *item),
        ));
    }
    assert!(
        problems.is_empty(),
        "a module that tools running off the store lock reach does something a staged run \
         cannot:\n  {}\n\nEither narrow its REACHABLE entry to the items the tools use, or \
         remove the call.",
        problems.join("\n  ")
    );
}

/// No [`REACHABLE`] entry goes unread: each is a `tool::` module (its file
/// is scanned with the tools: [`SHARED_FILES`]), or is in [`OUTSIDE_TOOL`]
/// or [`FROM_OTHER_CRATES`].
#[test]
fn every_reachable_entry_is_scanned() {
    for entry in REACHABLE {
        if let Some(module) = entry.strip_prefix("tool::") {
            let file = format!("{module}.rs");
            assert!(
                SHARED_FILES.contains(&file.as_str()),
                "REACHABLE has `{entry}` but SHARED_FILES has no {file}"
            );
            continue;
        }
        assert!(
            OUTSIDE_TOOL.iter().any(|(e, _, _)| e == entry)
                || FROM_OTHER_CRATES.iter().any(|(e, _)| e == entry),
            "REACHABLE has `{entry}`, which nothing scans: add it to OUTSIDE_TOOL"
        );
    }
}

#[test]
fn only_item_keeps_one_function_body_and_the_line_numbers() {
    let source = "fn a() { ctx.clipboard; }\n/// fn b( in docs\nfn b() {\n    let x = 1;\n}\n\
                  fn ab() { ctx.clipboard; }\n";
    let kept = only_item(source, "b");
    assert_eq!(
        kept.lines().collect::<Vec<_>>(),
        vec!["", "", "fn b() {", "    let x = 1;", "}"]
    );
    assert!(offences_in("x.rs", &kept).is_empty());
    assert_eq!(offences_in("x.rs", &only_item(source, "ab")).len(), 1);
}

/// The line of each offence the scan finds in `source`, one entry per
/// offence.
fn found(source: &str) -> Vec<usize> {
    offences_in("fixture.rs", source)
        .iter()
        .map(|o| {
            o.split(':')
                .nth(1)
                .and_then(|n| n.parse().ok())
                .expect("a line number")
        })
        .collect()
}

/// The scan only means something if it can fail.
#[test]
fn the_scan_finds_what_it_looks_for() {
    // A call, and the same words in a comment, a doc comment, a string and
    // a raw string, which are not calls.
    let source = "fn f() {\n    // ctx.clipboard in a comment\n    /// ctx.clipboard in docs\n    \
                  let a = \"ctx.clipboard\";\n    let b = r#\"ctx.clipboard\"#;\n    \
                  ctx.store.set_head(x);\n}\n";
    assert_eq!(found(source), vec![6]);

    // A test module is left out, and so is a test-only function and a
    // test-only `use`, with braces in strings and characters not counted.
    let source =
        "fn f() {}\n#[cfg(test)]\nmod tests {\n    fn g() { ctx.clipboard; let s = \"}\"; \
                  let c = '{'; }\n    fn h() { ctx.clipboard; }\n}\n";
    assert!(found(source).is_empty(), "{:?}", found(source));
    let source =
        "#[cfg(test)]\nuse tools::default_dispatcher;\nfn f() { ctx.store.set_head(x); }\n";
    assert_eq!(found(source), vec![3]);
    let source =
        "#[cfg(test)]\nfn t(a: [u8; 4]) {\n    ctx.clipboard;\n}\nfn f() { ctx.store.set_head(x); }\n";
    assert_eq!(found(source), vec![5]);

    // What comes after a test module is still code. This is the case a scan
    // that stopped at the first `#[cfg(test)]` missed.
    let source = "fn f() {}\n#[cfg(test)]\nmod tests {\n    fn g() {}\n}\n\
                  fn later(ctx: &mut ToolContext) {\n    ctx.store.set_head(x);\n}\n\
                  #[cfg(test)]\nmod more {\n    fn h() { ctx.clipboard; }\n}\n";
    assert_eq!(found(source), vec![7]);

    // Ways round the plain spellings.
    assert_eq!(
        found("use session::Store as S;\nfn f() { S::open(p); }\n"),
        vec![1]
    );
    assert_eq!(
        found("fn f(ctx: &mut ToolContext) {\n    let ToolContext { store, .. } = ctx;\n}\n"),
        vec![2],
        "destructuring the context"
    );
    assert_eq!(
        found("fn f() {\n    crate::rederive::materialize(s, id);\n}\n"),
        vec![2, 2, 2],
        "the helper module, its function, and a path nobody vetted"
    );
    assert_eq!(found("fn f() { recipe::apply(x); }\n"), vec![1]);
    assert_eq!(found("fn f() { reclaim::sweep(x); }\n"), vec![1]);

    // `crate::` paths: the vetted ones pass, anything else is reported.
    assert!(found(
        "use crate::{Tool, ToolContext, ToolResult};\nuse crate::tool::util::edit;\n\
         use crate::schema::anthropic_tool;\nuse crate::util::range_resolver::resolve;\n\
         use crate::provenance::model_inputs;\n"
    )
    .is_empty());
    assert_eq!(found("use crate::batch::run;\n"), vec![1]);
    assert_eq!(found("use crate::{Tool, Shared};\n"), vec![1]);
    assert_eq!(found("use crate::tool::batch::run;\n"), vec![1]);
}

/// An allowance in [`ALLOWED`] is one spelling in one file. The same call in
/// another file, another `progress` call in the same file, and the same
/// function reached another way are all still found.
#[test]
fn an_allowance_is_one_spelling_in_one_file() {
    let report = "fn f() {\n    crate::progress::report(json!({}));\n}\n";
    assert!(offences_in("select_region.rs", report).is_empty());
    assert_eq!(
        offences_in("echo.rs", report).len(),
        2,
        "the token and the path"
    );

    for other in [
        "fn f() {\n    crate::progress::begin();\n}\n",
        "fn f() {\n    if crate::progress::cancelled() {}\n}\n",
        "use crate::progress;\nfn f() {\n    progress::report(json!({}));\n}\n",
        "use crate::progress::report;\nfn f() {\n    report(json!({}));\n}\n",
    ] {
        assert!(
            !offences_in("select_region.rs", other).is_empty(),
            "not the allowed spelling: {other}"
        );
    }

    // Every allowance names a file the scan reads, and a token it forbids.
    for (file, spelling, why) in ALLOWED {
        assert!(
            OFF_LOCK.iter().any(|name| file_of(name) == *file) || SHARED_FILES.contains(file),
            "{file} is not scanned ({why})"
        );
        assert!(
            FORBIDDEN.iter().any(|(token, _)| spelling.contains(token)),
            "{spelling} contains no forbidden token, so allowing it does nothing ({why})"
        );
        assert!(
            source_of(file).contains(spelling),
            "{file} no longer says {spelling}, so the allowance is stale ({why})"
        );
    }
}

/// The scan reads text, so a second `Store` reached by a spelling it does
/// not search for gets through. These are the spellings that take no
/// effort to write, and one that rustfmt produces on its own.
#[test]
fn the_scan_finds_the_spellings_that_hide_a_second_store() {
    // An alias: `S::open` never contains `Store::open`. The line is the
    // alias's, wherever its type is written.
    assert_eq!(
        found("type S = session::Store;\nfn f() { S::open(p); }\n"),
        vec![1]
    );
    assert_eq!(found("pub type S =\n    session::Store;\n"), vec![1]);
    assert_eq!(found("type S = Box<Store>;\n"), vec![1]);
    // A qualified path, and a rename inside a `use` group.
    assert_eq!(found("fn f() { <session::Store>::open(p); }\n"), vec![1]);
    assert_eq!(found("fn f() { <Store>::open(p); }\n"), vec![1]);
    assert_eq!(found("use session::Store::{self as S};\n"), vec![1]);
    // What is not an alias for the store: other types, associated types,
    // a function that takes a store, and `type` inside a longer word.
    assert!(found(
        "type Output = Foo;\ntrait T { type Item; }\nimpl T for U { type Item = u8; }\n\
         fn f(s: &session::Store, type_name: &str) { let subtype = 1; }\n"
    )
    .is_empty());
    // A comment or a string may say anything.
    assert!(found("// type S = Store;\nlet a = \"type S = Store;\";\n").is_empty());

    // `super` in a tool's file is `crate::tool`, and `super::super` is the
    // crate root: the same paths as `crate::`, held to the same list.
    assert!(found(
        "use super::util::edit;\nuse super::{util, util::edit};\n\
         use super::super::schema::anthropic_tool;\nuse super::super::{Tool, ToolResult};\n"
    )
    .is_empty());
    assert_eq!(found("use super::batch::run;\n"), vec![1]);
    assert_eq!(found("fn f() { super::batch::run(x); }\n"), vec![1]);
    assert_eq!(found("use super::super::batch::run;\n"), vec![1]);
    assert_eq!(found("use self::super::batch::run;\n"), vec![1]);
    assert_eq!(found("use super::{util, batch};\n"), vec![1]);
    assert_eq!(found("use super::*;\n"), vec![1]);
    assert_eq!(
        found("use super::super::super::batch::run;\n"),
        vec![1],
        "above the crate root is not a path anyone vetted"
    );
    assert!(found("fn f() { my_super::batch::run(x); let unsuper = 1; }\n").is_empty());

    // A group that rustfmt wraps. Its items are on lines of their own, and
    // each is checked as a path of its own.
    assert!(found("use crate::{\n    Tool,\n    ToolContext,\n};\n").is_empty());
    assert_eq!(
        found("use crate::{\n    Tool,\n    batch::run,\n};\n"),
        vec![1]
    );
    assert_eq!(found("use super::{\n    util,\n    batch,\n};\n"), vec![1]);
    assert!(found("use crate::{tool::util::edit, Tool};\n").is_empty());
}

/// Integer arguments of tools that run off the lock that are **not** tracks,
/// as `(tool, argument, what it is)`.
///
/// The re-run guard reads a track from an argument whose name contains
/// `track` and nothing else, so an integer argument with any other name is
/// either not a track, and is listed here with what it is, or is a track in
/// a place the guard does not look. Keyed by tool as well as by argument,
/// so a second tool that adds a `times` is read again, not waved through.
const NOT_TRACKS: &[(&str, &str, &str)] = &[
    (
        "paulstretch",
        "seed",
        "the seed of the random phases (the track is `track`)",
    ),
    (
        "diarize",
        "max_speakers",
        "an upper bound on how many people speak (the track is `track`)",
    ),
    (
        "diarize",
        "min_speakers",
        "a lower bound on how many people speak (the track is `track`)",
    ),
    (
        "diarize",
        "num_speakers",
        "how many people speak, when the user said (the track is `track`)",
    ),
    (
        "measure",
        "max_clip_times",
        "how many clip times the result lists (0-50)",
    ),
    (
        "generate_click_track",
        "bars",
        "the number of bars to synthesize, not a track position",
    ),
    (
        "generate_click_track",
        "beats_per_bar",
        "the number of beats in a bar, not a track position",
    ),
    (
        "phaser",
        "stages",
        "the number of all-pass stages in the filter chain (2-12)",
    ),
    (
        "repeat_selection",
        "times",
        "how many extra copies of the selection to append",
    ),
    (
        "resample_track",
        "target_sample_rate",
        "a sample rate in Hz (the track to resample is `track`)",
    ),
    (
        "select_region",
        "occurrence",
        "which match of `text` in the transcript, 1-based",
    ),
    (
        "select_region",
        "speech_passage",
        "which passage of speech, 1-based or negative from the end (the tracks are `voice_tracks`)",
    ),
    (
        "select_region",
        "from_beat",
        "a beat in the tempo map, 1-based",
    ),
    (
        "select_region",
        "to_beat",
        "a beat in the tempo map, 1-based",
    ),
];

/// A property found in a tool's `input_schema`, at any depth.
struct Prop {
    /// Where it sits, `segments[].track`.
    path: String,
    /// Its own name, `track`.
    name: String,
    /// How many `properties` maps were crossed to reach it. 1 is an
    /// argument of the call itself, which is all `addressed_tracks` reads.
    depth: usize,
    spec: Value,
}

/// Everything under a schema keyword that holds a schema (`items`, `oneOf`,
/// `additionalProperties`, ...) is walked; the keywords that hold values,
/// not schemas, are not.
const VALUE_KEYWORDS: &[&str] = &["enum", "const", "default", "examples", "required"];

/// Every property in `node`, nested ones too, and the `$ref`s, which this
/// guard does not follow and so cannot read through.
fn walk_schema(
    node: &Value,
    path: &str,
    depth: usize,
    props: &mut Vec<Prop>,
    refs: &mut Vec<String>,
) {
    match node {
        Value::Array(schemas) => {
            for schema in schemas {
                walk_schema(schema, path, depth, props, refs);
            }
        }
        Value::Object(map) => {
            for (key, value) in map {
                if key == "properties" {
                    for (name, spec) in value.as_object().into_iter().flatten() {
                        let at = if path.is_empty() {
                            name.clone()
                        } else {
                            format!("{path}.{name}")
                        };
                        props.push(Prop {
                            path: at.clone(),
                            name: name.clone(),
                            depth: depth + 1,
                            spec: spec.clone(),
                        });
                        walk_schema(spec, &at, depth + 1, props, refs);
                    }
                } else if key == "$ref" {
                    refs.push(path.to_string());
                } else if !VALUE_KEYWORDS.contains(&key.as_str()) {
                    let below = if key == "items" {
                        format!("{path}[]")
                    } else {
                        path.to_string()
                    };
                    walk_schema(value, &below, depth, props, refs);
                }
            }
        }
        _ => {}
    }
}

/// Whether `spec`'s `type` is `want`, or lists it.
fn has_type(spec: &Value, want: &str) -> bool {
    match &spec["type"] {
        Value::String(t) => t == want,
        Value::Array(ts) => ts.iter().any(|t| t == want),
        _ => false,
    }
}

/// Whether any of `schemas` (one schema, or a list of them) satisfies `f`.
fn any_schema(schemas: &Value, f: fn(&Value) -> bool) -> bool {
    match schemas {
        Value::Array(list) => list.iter().any(f),
        one => f(one),
    }
}

/// Whether an argument can carry a whole number: it is one, or a list of
/// them, or one of several shapes is.
fn holds_integers(spec: &Value) -> bool {
    has_type(spec, "integer")
        || spec
            .get("items")
            .is_some_and(|i| any_schema(i, holds_integers))
        || ["anyOf", "oneOf", "allOf"]
            .iter()
            .any(|k| spec.get(*k).is_some_and(|s| any_schema(s, holds_integers)))
}

/// A whole number or a list of them: the two shapes `addressed_tracks`
/// reads.
fn reads_as_positions(spec: &Value) -> bool {
    has_type(spec, "integer")
        || (has_type(spec, "array") && spec.get("items").is_some_and(|i| has_type(i, "integer")))
}

/// What is wrong, for the re-run guard, with the way `tool` takes its
/// arguments. `input_schema` is the tool's `input_schema`.
///
/// 1. An argument with `track` in its name must be a whole number or a list
///    of them (what `addressed_tracks` reads), and must be an argument of
///    the call itself: `addressed_tracks` does not look inside an object or
///    a list of objects, so `segments: [{track}]` would be re-run on a
///    session it no longer describes, with no error.
/// 2. An integer argument with any other name must be listed in
///    [`NOT_TRACKS`], with what it is. Otherwise a track called `source` or
///    `index` would be invisible to the guard in the same way. This holds
///    at any depth.
/// 3. An argument with no `type`, or a `$ref`, cannot be read at all.
fn track_problems(tool: &str, input_schema: &Value) -> Vec<String> {
    let (mut props, mut refs) = (Vec::new(), Vec::new());
    walk_schema(input_schema, "", 0, &mut props, &mut refs);

    let mut problems: Vec<String> = refs
        .iter()
        .map(|at| {
            format!("{tool}: `$ref` at `{at}`, which this guard does not follow, so it cannot tell whether a track is behind it")
        })
        .collect();
    for Prop {
        path,
        name,
        depth,
        spec,
    } in &props
    {
        if name.contains("track") {
            if *depth != 1 {
                problems.push(format!(
                    "{tool}: `{path}` names a track inside another argument, where \
                     `addressed_tracks` does not look"
                ));
            }
            if !reads_as_positions(spec) {
                problems.push(format!(
                    "{tool}: `{path}` is {spec}, which `addressed_tracks` does not read"
                ));
            }
        } else if holds_integers(spec)
            && !NOT_TRACKS
                .iter()
                .any(|(t, a, _)| (*t, *a) == (tool, path.as_str()))
        {
            problems.push(format!(
                "{tool}: `{path}` is a whole number whose name does not contain `track`. If it \
                 is a track, rename it; if not, add (\"{tool}\", \"{path}\") to NOT_TRACKS with \
                 what it is"
            ));
        }
        let combinator = ["$ref", "anyOf", "oneOf", "allOf"]
            .iter()
            .any(|k| spec.get(*k).is_some());
        if spec.get("type").is_none() && !combinator {
            problems.push(format!(
                "{tool}: `{path}` has no `type`, so the guard cannot tell whether it holds a track"
            ));
        }
    }
    problems
}

/// The guard in `Shared::dispatch` (a re-run must mean what the first run
/// meant) finds the tracks a call names by reading its arguments:
/// `tools::shared::addressed_tracks` takes every top-level argument with
/// `track` in its name that holds a whole number or a list of them. A tool
/// that names a track some other way — an object, a string, a list of
/// objects, an integer with another name — would be re-run on a session its
/// arguments no longer describe, with no error, so every tool that runs off
/// the lock is checked, at every depth of its schema, to name its tracks
/// the way the guard reads them (see [`track_problems`]).
#[test]
fn every_off_lock_tool_names_its_tracks_where_the_dispatch_guard_looks() {
    let dispatcher = ToolDispatcher::default_dispatcher();
    let mut problems = Vec::new();
    for name in OFF_LOCK {
        let schema = dispatcher.get(name).expect("registered").schema();
        problems.extend(track_problems(name, &schema["input_schema"]));
    }
    assert!(
        problems.is_empty(),
        "an off-lock tool names a track in a way the re-run guard cannot see:\n  {}\n\n\
         Name it with an integer (or a list of integers) in a top-level argument whose name \
         contains `track`, or teach `tools::shared::addressed_tracks` the new shape.",
        problems.join("\n  ")
    );

    // And the tools that take a track at all do: a vacuous pass would be
    // an empty list of tools or of arguments.
    let top_level = |name: &str| -> Vec<String> {
        let schema = dispatcher.get(name).unwrap().schema();
        let (mut props, mut refs) = (Vec::new(), Vec::new());
        walk_schema(&schema["input_schema"], "", 0, &mut props, &mut refs);
        props
            .into_iter()
            .filter(|p| p.depth == 1)
            .map(|p| p.name)
            .collect()
    };
    let named: Vec<&str> = OFF_LOCK
        .iter()
        .copied()
        .filter(|name| top_level(name).iter().any(|k| k.contains("track")))
        .collect();
    assert!(
        named.len() >= 35 && named.contains(&"time_stretch") && named.contains(&"mix_to_new_track"),
        "{named:?}"
    );

    // Every allowlisted argument is still there, on a tool that is still
    // off the lock, and still a whole number: an entry that matches nothing
    // would wave a future property of that name through.
    for (tool, arg, what) in NOT_TRACKS {
        assert!(
            OFF_LOCK.contains(tool),
            "{tool} is not off the lock ({what})"
        );
        let schema = dispatcher.get(tool).expect("registered").schema();
        let (mut props, mut refs) = (Vec::new(), Vec::new());
        walk_schema(&schema["input_schema"], "", 0, &mut props, &mut refs);
        assert!(
            props
                .iter()
                .any(|p| p.path == *arg && holds_integers(&p.spec)),
            "NOT_TRACKS lists {tool}.{arg} ({what}), which is not a whole number of that tool"
        );
    }
}

/// The track guard only means something if it can fail. These are the
/// shapes it exists for, as schemas of their own so that no real tool has to
/// carry one.
#[test]
fn the_track_guard_finds_what_it_looks_for() {
    use serde_json::json;
    let problems_of = |tool: &str, schema: Value| track_problems(tool, &schema);

    // What the real tools do passes: a whole number, a list of them, under
    // any name that has `track` in it, at the top; other arguments that are
    // not whole numbers.
    assert!(problems_of(
        "echo",
        json!({ "type": "object", "properties": {
            "track": { "type": "integer" },
            "source_track": { "type": "integer" },
            "track_indices": { "type": "array", "items": { "type": "integer" } },
            "gain_db": { "type": "number" },
            "kind": { "type": "string" },
            "range": { "type": "object", "properties": {
                "start_sec": { "type": "number" } } },
        } })
    )
    .is_empty());

    // The reviewer's case: a track inside a list of objects, and inside an
    // object. Both used to pass.
    let nested = problems_of(
        "echo",
        json!({ "type": "object", "properties": {
            "track": { "type": "integer" },
            "segments": { "type": "array", "items": { "type": "object", "properties": {
                "track": { "type": "integer" } } } },
            "region": { "type": "object", "properties": {
                "source_track": { "type": "integer" } } },
        } }),
    );
    assert_eq!(nested.len(), 2, "{nested:?}");
    for at in ["segments[].track", "region.source_track"] {
        assert!(nested.iter().any(|p| p.contains(at)), "{at}: {nested:?}");
    }

    // Nested under a combinator, too.
    let combined = problems_of(
        "echo",
        json!({ "type": "object", "properties": {
            "where": { "anyOf": [{ "type": "object", "properties": {
                "track": { "type": "integer" } } }] },
        } }),
    );
    assert_eq!(combined.len(), 1, "{combined:?}");

    // Wrong type at the top: reported as before.
    assert_eq!(
        problems_of(
            "echo",
            json!({ "properties": { "track": { "type": "string" } } })
        )
        .len(),
        1
    );
    assert_eq!(
        problems_of(
            "echo",
            json!({ "properties": { "track_name": { "type": "string" } } })
        )
        .len(),
        1
    );

    // A whole number that is not named for a track: top level, nested, in a
    // list, and in a union.
    for spec in [
        json!({ "type": "integer" }),
        json!({ "type": ["integer", "null"] }),
        json!({ "type": "array", "items": { "type": "integer" } }),
        json!({ "anyOf": [{ "type": "integer" }, { "type": "null" }] }),
    ] {
        let sneaky = problems_of("echo", json!({ "properties": { "source": spec.clone() } }));
        assert_eq!(sneaky.len(), 1, "{spec}: {sneaky:?}");
    }
    let deep = problems_of(
        "echo",
        json!({ "properties": { "segments": { "type": "array", "items": {
            "type": "object", "properties": { "index": { "type": "integer" } } } } } }),
    );
    assert_eq!(deep.len(), 1, "{deep:?}");
    assert!(deep[0].contains("segments[].index"), "{deep:?}");

    // The allowlist is per tool: `stages` is the phaser's, not everyone's,
    // and only at the top.
    let stages = json!({ "properties": { "stages": { "type": "integer" } } });
    assert!(problems_of("phaser", stages.clone()).is_empty());
    assert_eq!(problems_of("echo", stages).len(), 1);
    let nested_stages = json!({ "properties": { "extra": { "type": "object", "properties": {
        "stages": { "type": "integer" } } } } });
    assert_eq!(problems_of("phaser", nested_stages).len(), 1);

    // What cannot be read: no type, a reference.
    assert_eq!(
        problems_of("echo", json!({ "properties": { "source": {} } })).len(),
        1
    );
    assert_eq!(
        problems_of(
            "echo",
            json!({ "properties": { "source": { "$ref": "#/definitions/T" } } })
        )
        .len(),
        1,
        "the reference itself; the definition behind it is not read"
    );
}
