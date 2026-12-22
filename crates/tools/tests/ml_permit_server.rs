//! `separate_stems` under a server's heavy-job limits (`tools::ml_permit`,
//! ADR 0013 §9 row 9, #1188): the tool asks for a permit before its model
//! runs, a refusal is the answer the agent gets, and a model the server has
//! not set up is the operator's to fix, not a Settings row's.
//!
//! A process configures its limits once, so this file is its own test binary
//! and every test in it runs under the same limits: one job at a time, ten
//! seconds of estimated compute a job (stems on up to 15 s of audio) and no
//! memory floor (the test cannot choose how much memory the runner has free;
//! `ml_permit`'s own tests check the floor with a fake).

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use audio_decoder::DecodedAudio;
use ml_demucs::{Control, Separated};
use serde_json::json;
use tools::ml_permit::{self, MlJob, MlMeter, OverAllowance, ServerLimits};
use tools::tool::diarize::{DiarizeFailure, DiarizeTool, Heard, SpeakerModel, Stage};
use tools::tool::separate_stems::{ModelRef, SeparateStemsTool, StemFailure, StemModel};
use tools::tool::transcribe::{
    Audio, ModelRef as SpeechModel, ModelSource, SpeechError, SpeechToText, Spoken, TranscribeTool,
};

#[path = "support/harness.rs"]
mod harness;
use harness::TurnSession;

const RATE: u32 = 8_000;

fn server() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        assert!(ml_permit::configure_server(ServerLimits {
            max_job: Duration::from_secs(10),
            memory_floor: None,
            ..ServerLimits::default()
        }));
    });
}

/// A model that records each run and writes nothing (its `Err` is the
/// test's point, or it is never reached).
struct Fake {
    runs: AtomicUsize,
    located: Mutex<Result<ModelRef, StemFailure>>,
}

impl Fake {
    fn new(located: Result<ModelRef, StemFailure>) -> Arc<Self> {
        Arc::new(Self {
            runs: AtomicUsize::new(0),
            located: Mutex::new(located),
        })
    }
}

impl StemModel for Fake {
    fn locate(&self) -> Result<ModelRef, StemFailure> {
        self.located.lock().unwrap().clone()
    }

    fn separate(
        &self,
        _model: &ModelRef,
        _audio: DecodedAudio,
        _dest: &Path,
        _control: &Control<'_>,
    ) -> Result<Separated, StemFailure> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        Err(StemFailure::Failed("the fake ran".to_string()))
    }
}

fn model() -> ModelRef {
    ModelRef {
        folder: "/models/fake".into(),
        fingerprint: "fake".to_string(),
        downloaded: true,
    }
}

fn session_with(fake: Arc<Fake>, seconds: f32) -> (TurnSession, String) {
    let p = TurnSession::with_tool("separate_stems", Box::new(SeparateStemsTool::with(fake)));
    let path = p.dir.path().join("a.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for n in 0..(seconds * RATE as f32) as usize {
        w.write_sample(((n % 40) as i16 - 20) * 500).unwrap();
    }
    w.finalize().unwrap();
    (p, path.to_string_lossy().into_owned())
}

#[test]
fn audio_past_the_servers_limit_is_refused_before_the_model_runs() {
    server();
    let fake = Fake::new(Ok(model()));
    let (mut p, path) = session_with(Arc::clone(&fake), 20.0);
    let text = p.err("separate_stems", json!({ "path": path }));
    assert_eq!(fake.runs.load(Ordering::SeqCst), 0, "the model never ran");
    assert!(text.contains("takes up to 15 seconds of audio"), "{text}");
    // The decode stopped at the limit (#1217), so the length is not known.
    assert!(text.contains("this audio is longer"), "{text}");
    assert!(text.contains("shorter section"), "{text}");
}

/// A WAV of `seconds` of a quiet saw at [`RATE`] in `dir`.
fn wav(dir: &Path, seconds: f32) -> String {
    let path = dir.join("long.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for n in 0..(seconds * RATE as f32) as usize {
        w.write_sample(((n % 40) as i16 - 20) * 500).unwrap();
    }
    w.finalize().unwrap();
    path.to_string_lossy().into_owned()
}

/// A speech model that must never run.
struct NoSpeech;

impl SpeechToText for NoSpeech {
    fn locate(&self) -> Result<SpeechModel, SpeechError> {
        Ok(SpeechModel {
            folder: "/models/fake".into(),
            fingerprint: "fake".to_string(),
            source: ModelSource::Downloaded,
            model_id: "fake".to_string(),
            model_version: "1".to_string(),
        })
    }
    fn transcribe(
        &self,
        _model: &SpeechModel,
        _audio: Audio<'_>,
        _language: Option<&str>,
        _on_window: &dyn Fn(usize, usize),
        _cancel: &dyn Fn() -> bool,
    ) -> Result<Spoken, SpeechError> {
        panic!("the speech model ran on audio past the server's limit")
    }
}

/// A speaker model that must never run.
struct NoSpeakers;

impl SpeakerModel for NoSpeakers {
    fn locate(&self) -> Result<ModelRef, DiarizeFailure> {
        Ok(model())
    }
    fn diarize(
        &self,
        _model: &ModelRef,
        _audio: &[f32],
        _bounds: (Option<usize>, Option<usize>, Option<usize>),
        _on_progress: &dyn Fn(Stage, usize, usize),
        _cancel: &(dyn Fn() -> bool + Sync),
    ) -> Result<Heard, DiarizeFailure> {
        panic!("the speaker model ran on audio past the server's limit")
    }
}

// At this binary's 10 s a job: transcription takes up to 163 s of audio and
// diarization 45 s. Each file is twice that.

#[test]
fn transcription_past_the_servers_limit_is_turned_down_while_decoding() {
    server();
    let mut p = TurnSession::with_tool(
        "transcribe",
        Box::new(TranscribeTool::with(Arc::new(NoSpeech))),
    );
    let path = wav(p.dir.path(), 330.0);
    // Transcription writes into the open session, so it needs one.
    p.load(Path::new(&path));
    let text = p.err("transcribe", json!({ "path": path }));
    assert!(text.contains("takes up to 2 minutes"), "{text}");
    assert!(text.contains("this audio is longer"), "{text}");
    assert!(text.contains("Nothing was changed"), "{text}");
}

#[test]
fn diarization_past_the_servers_limit_is_turned_down_while_decoding() {
    server();
    let mut p =
        TurnSession::with_tool("diarize", Box::new(DiarizeTool::with(Arc::new(NoSpeakers))));
    let path = wav(p.dir.path(), 90.0);
    let text = p.err("diarize", json!({ "path": path }));
    assert!(text.contains("takes up to 45 seconds"), "{text}");
    assert!(text.contains("this audio is longer"), "{text}");
}

#[test]
fn audio_inside_the_limit_gets_its_turn_and_runs() {
    server();
    let fake = Fake::new(Ok(model()));
    let (mut p, path) = session_with(Arc::clone(&fake), 5.0);
    let text = p.err("separate_stems", json!({ "path": path }));
    assert_eq!(fake.runs.load(Ordering::SeqCst), 1);
    assert!(text.contains("the fake ran"), "{text}");
}

#[test]
fn a_missing_model_on_a_server_is_the_operators_to_fix() {
    server();
    assert!(ml_permit::models_are_the_operators());
    let fake = Fake::new(Err(StemFailure::ModelNotDownloaded));
    let (mut p, path) = session_with(Arc::clone(&fake), 1.0);
    let text = p.err("separate_stems", json!({ "path": path }));
    assert!(text.contains("not available on this server"), "{text}");
    assert!(!text.contains("Settings"), "{text}");
    assert!(!text.contains("Download"), "{text}");
}

#[test]
fn with_no_memory_floor_stems_stay_possible() {
    server();
    assert!(ml_permit::stems_possible());
}

/// One user's allowance, as the server keeps it.
struct Allowance {
    allowance: Duration,
    used: Mutex<Duration>,
    charges: AtomicUsize,
}

impl MlMeter for Allowance {
    fn charge(&self, _job: MlJob, audio: Duration) -> Result<(), OverAllowance> {
        let mut used = self.used.lock().unwrap();
        if *used + audio > self.allowance {
            return Err(OverAllowance {
                used: *used,
                allowance: self.allowance,
            });
        }
        *used += audio;
        self.charges.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn refund(&self, _job: MlJob, audio: Duration, _at: std::time::SystemTime) {
        let mut used = self.used.lock().unwrap();
        *used = used.saturating_sub(audio);
    }
}

fn allowance(secs: u64) -> Arc<Allowance> {
    Arc::new(Allowance {
        allowance: Duration::from_secs(secs),
        used: Mutex::new(Duration::ZERO),
        charges: AtomicUsize::new(0),
    })
}

#[test]
fn the_dispatchers_meter_is_charged_and_a_failed_run_is_mostly_refunded() {
    server();
    let fake = Fake::new(Ok(model()));
    let (mut p, path) = session_with(Arc::clone(&fake), 5.0);
    let day = allowance(60);
    p.dispatcher
        .set_ml_meter(Arc::clone(&day) as Arc<dyn MlMeter>);
    let text = p.err("separate_stems", json!({ "path": path }));
    assert!(text.contains("the fake ran"), "{text}");
    assert_eq!(
        day.charges.load(Ordering::SeqCst),
        1,
        "charged before the run"
    );
    assert_eq!(
        *day.used.lock().unwrap(),
        Duration::from_secs(1),
        "refunded but the second a started job keeps: it failed at once"
    );
}

#[test]
fn audio_past_the_users_allowance_is_refused_before_the_model_runs() {
    server();
    let fake = Fake::new(Ok(model()));
    let (mut p, path) = session_with(Arc::clone(&fake), 5.0);
    let day = allowance(3);
    p.dispatcher
        .set_ml_meter(Arc::clone(&day) as Arc<dyn MlMeter>);
    let text = p.err("separate_stems", json!({ "path": path }));
    assert_eq!(fake.runs.load(Ordering::SeqCst), 0);
    assert!(text.contains("a day for each person"), "{text}");
    assert!(text.contains("midnight UTC"), "{text}");
}
