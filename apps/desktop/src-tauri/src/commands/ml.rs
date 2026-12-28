//! The ONNX Runtime status and the speech, speaker and stem model downloads (#383).

use std::path::PathBuf;

use serde::Serialize;
use tauri::{AppHandle, Runtime, State};

use super::*;

// ---------------------------------------------------------------------------
// ml_runtime_status
// ---------------------------------------------------------------------------

/// Where the ONNX Runtime library that loaded came from, as the window
/// phrases it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MlRuntimeSource {
    /// The installer put it there: the app bundle's `Contents/Frameworks`,
    /// Tauri's resource directory on Linux, or beside the exe on Windows.
    Bundled,
    /// The file `ORT_DYLIB_PATH` names.
    Environment,
    /// Beside the executable on macOS or Linux, where a development build
    /// or the user left it. Not something an installer put there.
    Executable,
}

/// What `ml_runtime_status` answers: the ONNX Runtime library the app
/// found, or why it has none.
///
/// All four are answers, not failures of the command: "this build carries
/// no runtime" is the state of a development build, and of every release
/// up to v0.6.1, before the installers carried it (#383), and the window
/// shows it as a line of text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MlRuntimeStatusDto {
    /// A library was found, checked and loaded.
    Found {
        /// The version the library itself reports, such as `1.23.2`.
        version: String,
        path: String,
        source: MlRuntimeSource,
    },
    /// No library exists at any place the loader looks. `searched` lists
    /// them, in order.
    Missing { searched: Vec<String> },
    /// A library was found, but this macOS is older than its minimum, so
    /// it was not opened.
    UnsupportedOs { needs: String, running: String },
    /// A library was found and could not be loaded, or the load failed
    /// for a reason that names no file.
    LoadFailed {
        path: Option<String>,
        reason: String,
    },
}

/// [`MlRuntimeStatusDto`] for what `ml_pipeline::runtime::info` returned.
fn ml_runtime_status_dto(
    answer: ml_pipeline::Result<ml_pipeline::runtime::RuntimeInfo>,
) -> MlRuntimeStatusDto {
    use ml_pipeline::runtime::Origin;
    use ml_pipeline::Error;

    match answer {
        Ok(info) => MlRuntimeStatusDto::Found {
            source: if info.bundled() {
                MlRuntimeSource::Bundled
            } else if info.origin == Origin::Environment {
                MlRuntimeSource::Environment
            } else {
                MlRuntimeSource::Executable
            },
            version: info.version,
            path: info.path.display().to_string(),
        },
        Err(Error::MissingRuntime { searched }) => MlRuntimeStatusDto::Missing {
            searched: searched.iter().map(|p| p.display().to_string()).collect(),
        },
        Err(Error::RuntimeUnsupported { needs, running }) => {
            MlRuntimeStatusDto::UnsupportedOs { needs, running }
        }
        Err(Error::RuntimeLoad { path, reason }) => MlRuntimeStatusDto::LoadFailed {
            path: Some(path.display().to_string()),
            reason,
        },
        // `runtime::info` returns no other kind; a new one is shown, not hidden.
        Err(other) => MlRuntimeStatusDto::LoadFailed {
            path: None,
            reason: other.to_string(),
        },
    }
}

/// Which ONNX Runtime library the app found, and its version (#383).
///
/// Loads it if it has not been: this is `ml_pipeline::runtime::info`, which
/// opens the library by absolute path, makes the checks `ort` makes and
/// hands it to `ort` once, so a missing, unsupported or broken library is an
/// answer here and never a panic or a hang. That is file and library work,
/// so it runs on the blocking pool, not on an async worker. It takes none
/// of the store or dispatcher locks.
///
/// Nothing here says a model runs: a library that loads is not a model
/// loaded. `transcribe` loads the speech model when it is asked, and stem
/// separation is not shipped (#384, #385).
#[tauri::command]
pub async fn ml_runtime_status() -> CmdResult<MlRuntimeStatusDto> {
    let status = tauri::async_runtime::spawn_blocking(ml_runtime_status_now)
        .await
        .map_err(|e| CommandError::TaskFailed(e.to_string()))?;
    Ok(status)
}

/// [`ml_runtime_status`]'s answer, worked out on the calling thread, which
/// it blocks while the library loads. The command runs it on the blocking
/// pool; `edytlab-desktop --ml-runtime-status` runs it before any window
/// exists (`crate::print_ml_runtime_status`).
pub fn ml_runtime_status_now() -> MlRuntimeStatusDto {
    ml_runtime_status_dto(ml_pipeline::runtime::info())
}

// ---------------------------------------------------------------------------
// The speech model download (#383)
// ---------------------------------------------------------------------------

/// The event a model's changes of state arrive on: the same
/// [`MlModelStatusDto`] `ml_model_status` answers with, on every start,
/// progress report (at most one per 100 ms), end, cancel and removal.
pub const ML_MODEL_PROGRESS_EVENT: &str = "ml-model-progress";

/// The state of a downloadable model, as the window reads it.
///
/// `state` is `not_downloaded`, `downloading` (with `received` and `total`
/// bytes), `ready` or `failed` (with the `reason`). A model that is `ready`
/// is on disk and verified; it is not running, and nothing in this build
/// runs it yet (#384).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MlModelStatusDto {
    /// The model id, such as `whisper-base`.
    pub model: String,
    #[serde(flatten)]
    pub state: MlModelStateDto,
    /// Bytes of the model on disk now: all of it when ready, the partial
    /// files' after a cancel or a failure, the bytes received while it
    /// downloads.
    pub bytes: u64,
    /// Bytes of the whole model, as pinned in `models.json`.
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum MlModelStateDto {
    NotDownloaded,
    Downloading { received: u64, total: u64 },
    Ready,
    Failed { reason: String },
}

impl From<&ml_pipeline::ModelStatus> for MlModelStatusDto {
    fn from(status: &ml_pipeline::ModelStatus) -> Self {
        use ml_pipeline::ModelState;
        Self {
            model: status.model.clone(),
            state: match &status.state {
                ModelState::NotDownloaded => MlModelStateDto::NotDownloaded,
                ModelState::Downloading { received, total } => MlModelStateDto::Downloading {
                    received: *received,
                    total: *total,
                },
                ModelState::Ready => MlModelStateDto::Ready,
                ModelState::Failed { reason } => MlModelStateDto::Failed {
                    reason: reason.clone(),
                },
            },
            bytes: status.bytes,
            size: status.size,
        }
    }
}

/// The model downloads, held in Tauri's managed state (`lib.rs` manages
/// one at launch). It holds no store, dispatcher or agent lock and
/// is not part of [`Workspace`]: a download must not be able to wait for, or
/// make anything wait for, the session.
pub struct MlModels {
    downloads: Option<ml_pipeline::ModelDownloads>,
    /// The ids `download_ml_model` will start; `None` is every model of the
    /// catalog (a test's own catalog).
    offered: Option<Vec<String>>,
}

/// The models of `models.json` that Settings offers a Download button for,
/// and so the only ones `download_ml_model` starts. A model can be pinned in
/// the manifest before the app offers it, but its host must also be named
/// on the privacy page first. `speaker-diarization` (#168, two files from two
/// Hugging Face repositories, the host the speech model already uses) is
/// offered by its own Settings row, and its privacy copy says so. So is
/// `htdemucs` (#385, two files from one Hugging Face repository, the same
/// host): the Stem model row.
pub const OFFERED_ML_MODELS: &[&str] = &["whisper-base", "speaker-diarization", "htdemucs"];

impl MlModels {
    /// The shipped catalog (`models.json`), kept under `models_dir`, of which
    /// only [`OFFERED_ML_MODELS`] can be downloaded.
    /// `on_change` hears every state change; it must not block.
    pub fn new(
        models_dir: PathBuf,
        on_change: impl Fn(&MlModelStatusDto) + Send + Sync + 'static,
    ) -> Self {
        Self::with_offered(
            models_dir,
            ml_pipeline::Catalog::built_in().clone(),
            Some(OFFERED_ML_MODELS),
            on_change,
        )
    }

    /// As [`Self::new`], for a catalog of the caller's (the tests'), every
    /// model of which can be downloaded.
    pub fn with_catalog(
        models_dir: PathBuf,
        catalog: ml_pipeline::Catalog,
        on_change: impl Fn(&MlModelStatusDto) + Send + Sync + 'static,
    ) -> Self {
        Self::with_offered(models_dir, catalog, None, on_change)
    }

    /// As [`Self::with_catalog`], with only `offered` (`None`: all) startable.
    pub fn with_offered(
        models_dir: PathBuf,
        catalog: ml_pipeline::Catalog,
        offered: Option<&[&str]>,
        on_change: impl Fn(&MlModelStatusDto) + Send + Sync + 'static,
    ) -> Self {
        Self {
            downloads: Some(ml_pipeline::ModelDownloads::new(
                models_dir,
                catalog,
                move |status: &ml_pipeline::ModelStatus| on_change(&MlModelStatusDto::from(status)),
            )),
            offered: offered.map(|ids| ids.iter().map(|id| (*id).to_string()).collect()),
        }
    }

    /// For an app with no data folder: every model command says so.
    pub fn unavailable() -> Self {
        Self {
            downloads: None,
            offered: None,
        }
    }

    fn downloads(&self) -> Result<ml_pipeline::ModelDownloads, CommandError> {
        self.downloads.clone().ok_or(CommandError::NoModelsFolder)
    }

    /// Whether `model` may be downloaded from the window.
    fn check_offered(&self, model: &str) -> Result<(), CommandError> {
        match &self.offered {
            Some(ids) if !ids.iter().any(|id| id == model) => {
                Err(CommandError::ModelNotOffered(model.to_string()))
            }
            _ => Ok(()),
        }
    }
}

/// The [`MlModels`] `lib.rs` manages: models kept in `models_dir`
/// (`<app data>/models`), state changes sent to the window on
/// [`ML_MODEL_PROGRESS_EVENT`]. Starts nothing: creating this reads no disk
/// and makes no request.
pub fn ml_models_for_app<R: Runtime>(
    handle: AppHandle<R>,
    models_dir: Option<PathBuf>,
) -> MlModels {
    if let Some(dir) = &models_dir {
        // Read-only: where a tool will look for a model (#384). Registering
        // a folder reads no disk and downloads nothing.
        ml_pipeline::models::set_models_dir(dir.clone());
    }
    ml_models_with_catalog_for_app(
        handle,
        models_dir,
        ml_pipeline::Catalog::built_in().clone(),
        Some(OFFERED_ML_MODELS),
    )
}

/// [`ml_models_for_app`] for a catalog of the caller's: the tests serve
/// theirs from a local server. `offered` is the ids that can be downloaded
/// (`None`: all of them).
pub fn ml_models_with_catalog_for_app<R: Runtime>(
    handle: AppHandle<R>,
    models_dir: Option<PathBuf>,
    catalog: ml_pipeline::Catalog,
    offered: Option<&[&str]>,
) -> MlModels {
    match models_dir {
        Some(dir) => {
            let host = crate::host::TauriHost::new(handle);
            MlModels::with_offered(dir, catalog, offered, move |status| {
                app_core::host::emit(&host, ML_MODEL_PROGRESS_EVENT, status);
            })
        }
        None => MlModels::unavailable(),
    }
}

/// Where a downloadable model is: not downloaded, downloading (bytes
/// received of the total), ready, or failed with a reason (#383).
///
/// Reads the disk, and hashes the files when they are all there, so it runs
/// on the blocking pool. Makes no network request and takes none of the
/// store, dispatcher or agent locks. An unknown `model` is an error.
#[tauri::command]
pub async fn ml_model_status(
    models: State<'_, MlModels>,
    model: String,
) -> CmdResult<MlModelStatusDto> {
    let downloads = models.downloads()?;
    let status = tauri::async_runtime::spawn_blocking(move || downloads.status(&model))
        .await
        .map_err(|e| CommandError::TaskFailed(e.to_string()))?
        .map_err(CommandError::from)?;
    Ok(MlModelStatusDto::from(&status))
}

/// Start downloading a model, on a thread of its own, and answer at once
/// with `downloading`. Progress and the end arrive on
/// [`ML_MODEL_PROGRESS_EVENT`] (#383).
///
/// **The only way a model is downloaded.** The Settings row calls it when
/// the user presses Download; no tool, agent path or launch code does
/// (`ml-pipeline/tests/only_the_user_downloads.rs` reads the source and
/// fails if one could). It waits for nothing and holds no store,
/// dispatcher or agent lock, so a download never stalls a turn or the
/// window. The request goes to huggingface.co and carries no audio. A
/// partial file from an earlier attempt is resumed; one already running is
/// left alone.
#[tauri::command]
pub async fn download_ml_model(
    models: State<'_, MlModels>,
    model: String,
) -> CmdResult<MlModelStatusDto> {
    let downloads = models.downloads()?;
    // Only what Settings offers: a model pinned in `models.json` ahead of its
    // card and its privacy copy is not started from the window.
    models.check_offered(&model)?;
    let status = downloads
        .start_download(&model)
        .map_err(CommandError::from)?;
    Ok(MlModelStatusDto::from(&status))
}

/// Stop a running download. It ends at its next chunk, keeps the partial
/// file so the next Download resumes it, and the event says `not_downloaded`
/// when it has. Does nothing when no download is running.
#[tauri::command]
pub async fn cancel_ml_model_download(
    models: State<'_, MlModels>,
    model: String,
) -> CmdResult<MlModelStatusDto> {
    let downloads = models.downloads()?;
    let status = tauri::async_runtime::spawn_blocking(move || downloads.cancel(&model))
        .await
        .map_err(|e| CommandError::TaskFailed(e.to_string()))?
        .map_err(CommandError::from)?;
    Ok(MlModelStatusDto::from(&status))
}

/// Delete a model's own files from the models folder: the ones `models.json`
/// lists, their partial files and the folders that leaves empty. Anything
/// else there stays, and so does every other model. Refused while the model
/// is downloading; cancel first.
#[tauri::command]
pub async fn remove_ml_model(
    models: State<'_, MlModels>,
    model: String,
) -> CmdResult<MlModelStatusDto> {
    let downloads = models.downloads()?;
    let status = tauri::async_runtime::spawn_blocking(move || downloads.remove(&model))
        .await
        .map_err(|e| CommandError::TaskFailed(e.to_string()))?
        .map_err(CommandError::from)?;
    Ok(MlModelStatusDto::from(&status))
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- ml_runtime_status (#383) ------------------------------------------

    fn runtime_json(
        answer: ml_pipeline::Result<ml_pipeline::runtime::RuntimeInfo>,
    ) -> serde_json::Value {
        serde_json::to_value(ml_runtime_status_dto(answer)).expect("serialises")
    }

    fn found(
        origin: ml_pipeline::runtime::Origin,
    ) -> ml_pipeline::Result<ml_pipeline::runtime::RuntimeInfo> {
        Ok(ml_pipeline::runtime::RuntimeInfo {
            path: std::path::PathBuf::from("/opt/edytlab/lib/libonnxruntime.so"),
            version: "1.23.2".to_string(),
            origin,
        })
    }

    /// The window reads these by name, so the wire shape is the contract:
    /// `mlRuntimeStatus` in `tauri-bridge.ts` types it.
    #[test]
    fn a_found_runtime_is_reported_with_its_version_path_and_source() {
        use ml_pipeline::runtime::Origin;

        assert_eq!(
            runtime_json(found(Origin::Bundle)),
            serde_json::json!({
                "state": "found",
                "version": "1.23.2",
                "path": "/opt/edytlab/lib/libonnxruntime.so",
                "source": "bundled",
            })
        );
        assert_eq!(
            runtime_json(found(Origin::Environment))["source"],
            "environment"
        );
        // Beside the executable is the installer's only on Windows.
        let expected = if cfg!(windows) {
            "bundled"
        } else {
            "executable"
        };
        assert_eq!(runtime_json(found(Origin::Executable))["source"], expected);
    }

    #[test]
    fn a_runtime_that_is_not_there_lists_where_it_looked() {
        let answer = Err(ml_pipeline::Error::MissingRuntime {
            searched: vec![
                std::path::PathBuf::from("/usr/lib/edytlab/libonnxruntime.so"),
                std::path::PathBuf::from("/usr/bin/libonnxruntime.so"),
            ],
        });
        assert_eq!(
            runtime_json(answer),
            serde_json::json!({
                "state": "missing",
                "searched": [
                    "/usr/lib/edytlab/libonnxruntime.so",
                    "/usr/bin/libonnxruntime.so",
                ],
            })
        );
    }

    #[test]
    fn a_macos_that_is_too_old_is_reported_with_both_versions() {
        let answer = Err(ml_pipeline::Error::RuntimeUnsupported {
            needs: "13.4".to_string(),
            running: "12.6.1".to_string(),
        });
        assert_eq!(
            runtime_json(answer),
            serde_json::json!({
                "state": "unsupportedOs",
                "needs": "13.4",
                "running": "12.6.1",
            })
        );
    }

    #[test]
    fn a_runtime_that_fails_to_load_is_reported_with_the_file_and_the_reason() {
        let answer = Err(ml_pipeline::Error::RuntimeLoad {
            path: std::path::PathBuf::from("/opt/edytlab/lib/libonnxruntime.so"),
            reason: "it has no OrtGetApiBase entry point".to_string(),
        });
        assert_eq!(
            runtime_json(answer),
            serde_json::json!({
                "state": "loadFailed",
                "path": "/opt/edytlab/lib/libonnxruntime.so",
                "reason": "it has no OrtGetApiBase entry point",
            })
        );
        // An error that names no file is still shown, with no path.
        let other = runtime_json(Err(ml_pipeline::Error::Cancelled));
        assert_eq!(other["state"], "loadFailed");
        assert_eq!(other["path"], serde_json::Value::Null);
        assert!(other["reason"].as_str().is_some_and(|r| !r.is_empty()));
    }

    // -- ml_model_status and friends (#383) --------------------------------

    fn model_json(state: ml_pipeline::ModelState, bytes: u64) -> serde_json::Value {
        let status = ml_pipeline::ModelStatus {
            model: "whisper-base".to_string(),
            state,
            bytes,
            size: 138_644_904,
        };
        serde_json::to_value(MlModelStatusDto::from(&status)).expect("serialises")
    }

    /// The window reads these by name: `MlModelStatus` in `tauri-bridge.ts`
    /// types them, and `e2e/backend.ts` answers in the same shape.
    #[test]
    fn a_model_status_is_a_flat_object_tagged_by_state() {
        use ml_pipeline::ModelState;

        assert_eq!(
            model_json(ModelState::NotDownloaded, 0),
            serde_json::json!({
                "model": "whisper-base",
                "state": "not_downloaded",
                "bytes": 0,
                "size": 138_644_904,
            })
        );
        assert_eq!(
            model_json(
                ModelState::Downloading {
                    received: 5_000_000,
                    total: 138_644_904,
                },
                5_000_000
            ),
            serde_json::json!({
                "model": "whisper-base",
                "state": "downloading",
                "received": 5_000_000,
                "total": 138_644_904,
                "bytes": 5_000_000,
                "size": 138_644_904,
            })
        );
        assert_eq!(
            model_json(ModelState::Ready, 138_644_904),
            serde_json::json!({
                "model": "whisper-base",
                "state": "ready",
                "bytes": 138_644_904,
                "size": 138_644_904,
            })
        );
        assert_eq!(
            model_json(
                ModelState::Failed {
                    reason: "downloading https://huggingface.co/x failed (HTTP 503)".to_string(),
                },
                2_000_000
            ),
            serde_json::json!({
                "model": "whisper-base",
                "state": "failed",
                "reason": "downloading https://huggingface.co/x failed (HTTP 503)",
                "bytes": 2_000_000,
                "size": 138_644_904,
            })
        );
    }

    /// With no models folder every model command says why, in words the
    /// row can show, instead of failing to find a managed state.
    #[test]
    fn an_app_without_a_data_folder_answers_in_words() {
        let models = MlModels::unavailable();
        let err = models.downloads().expect_err("nowhere to keep a model");
        assert!(err.to_string().contains("no data folder"), "{err}");
    }

    /// The shipped app downloads the models Settings has a row for
    /// (`whisper-base`, `speaker-diarization`, #168, and `htdemucs`, #385) and
    /// nothing else, even a model that is pinned in `models.json`.
    #[test]
    fn the_shipped_app_downloads_only_the_models_settings_offers() {
        let dir = tempfile::tempdir().expect("tempdir");
        let models = MlModels::new(dir.path().join("models"), |_| {});
        assert_eq!(
            OFFERED_ML_MODELS,
            ["whisper-base", "speaker-diarization", "htdemucs"]
        );
        for id in OFFERED_ML_MODELS {
            models.check_offered(id).expect("offered");
            // Offered means pinned: the allow-list names no id the catalog lacks.
            assert!(ml_pipeline::Catalog::built_in().get(id).is_some(), "{id}");
        }
        for id in [
            "../whisper-base",
            "speaker-diarization/",
            "htdemucs_ft",
            "htdemucs/",
            "whisper-tiny",
            "",
        ] {
            let err = models.check_offered(id).expect_err(id);
            assert!(err.to_string().contains("not offered"), "{id}: {err}");
        }
        assert!(!dir.path().join("models").exists());
    }

    /// Ids come from the window; one that is not in the catalog is refused
    /// by name and no folder is made from it.
    #[test]
    fn an_unknown_model_id_is_an_error_naming_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let models = MlModels::new(dir.path().join("models"), |_| {});
        let err = models
            .downloads()
            .expect("available")
            .status("../whisper-base")
            .expect_err("not in the catalog");
        assert!(CommandError::from(err)
            .to_string()
            .contains("../whisper-base"));
        assert!(!dir.path().join("models").exists());
    }
}
