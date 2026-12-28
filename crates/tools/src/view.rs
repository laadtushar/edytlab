//! What the window draws for a tool call: a chart, a player, a setup card
//! (#1388).
//!
//! These used to live in `ai`, and the agent loop found them by reading the
//! result: any `Ok` whose JSON was tagged `"type": "spectrum"` or
//! `"audition"`, and any error starting with a transcribe marker, became a
//! card, whichever tool returned it. Now each tool says what its own result
//! looks like ([`crate::Tool::view`]) and which of its fields only the window
//! needs ([`crate::Tool::view_only_fields`]), so the knowledge sits beside the
//! code that writes the result.

/// One point of a magnitude spectrum: frequency in hertz, magnitude in
/// dBFS.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SpectrumPoint {
    pub hz: f32,
    pub db: f32,
}

/// What is wrong with the setup transcription needs: the four problems the
/// user fixes (`crate::tool::transcribe` words each, starts its error with a
/// marker, and reads that marker back in its own `Tool::view`). The window
/// draws a card for each, under the tool's badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum SpeechProblem {
    /// The speech model is not downloaded: Settings → Account → Download.
    ModelNotDownloaded,
    /// There is no usable ONNX Runtime library: a build from source.
    RuntimeUnavailable,
    /// The downloaded model will not load: Remove it and download it again.
    ModelDamaged,
    /// `WHISPER_MODEL_PATH` names something that is not the model.
    ModelPathInvalid,
}

/// The presentable projection of a tool result.
///
/// Tool results are JSON aimed at the model. A couple of them also
/// describe something worth *showing* — a curve to plot, audio to play
/// — and this is that part and only that part; forwarding whole results
/// to the UI would ship transcripts and analysis dumps to a frontend
/// with no use for them.
///
/// A tool opts in by implementing [`crate::Tool::view`]: the view comes from
/// the tool that made the result, never from what the result's text says, so
/// a tool cannot draw a card that belongs to another (an MCP server's result
/// tagged `"type": "audition"` gets no player).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolView {
    /// `plot_spectrum` — an FFT magnitude curve, ordered by frequency.
    Spectrum {
        points: Vec<SpectrumPoint>,
        #[serde(default)]
        summary: Option<String>,
    },
    /// `audition_effect` — an excerpt WAV to play (#258).
    ///
    /// The tool renders the session as it *would* sound with an effect
    /// added, and appends nothing. Before this variant existed the
    /// render happened and then its absolute path was printed into the
    /// chat transcript as JSON, so hearing the audition meant leaving
    /// the app and opening the file in another player — which is the
    /// whole workflow #166 set out to remove.
    ///
    /// The path travels here rather than in the model's copy of the
    /// result for the same reason the spectrum's points do: a filesystem
    /// path is something the UI can open and the model can only recite.
    Audition {
        /// Absolute path to the rendered excerpt.
        path: String,
        /// The effect being auditioned, and where.
        kind: String,
        /// The track, when the audition is on one. Absent for the master
        /// bus and for a bus, which have no index; `target` says where.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<usize>,
        /// Where the effect was heard, in words: "track 1", "the master
        /// bus" or `bus "Drums"`. This is what the player shows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        start_sec: f64,
        end_sec: f64,
        #[serde(default)]
        summary: Option<String>,
    },
    /// A tool's error that is the user's to fix: the speech model or the ONNX
    /// Runtime transcription needs (#384).
    ///
    /// Unlike the two above this is made from a failed call's error text,
    /// which begins with a marker `transcribe` defines and reads back itself
    /// (`crate::tool::transcribe::MARKERS`); the window never sees that text,
    /// only this variant, and switches on it.
    SpeechSetup { problem: SpeechProblem },
}

/// The view a tool's own `Ok` result describes, when its `type` tag is
/// `tag`: how `plot_spectrum` and `audition_effect` implement
/// [`crate::Tool::view`]. Their results stay one document for both readers;
/// the tag is checked before the parse, so a result without it is not cloned.
pub(crate) fn tagged(result: &crate::ToolResult, tag: &str) -> Option<ToolView> {
    match result {
        crate::ToolResult::Ok(value)
            if value.get("type").and_then(serde_json::Value::as_str) == Some(tag) =>
        {
            serde_json::from_value(value.clone()).ok()
        }
        _ => None,
    }
}
