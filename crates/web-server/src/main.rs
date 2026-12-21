//! `edytlab-server`: serve the app core's commands to a browser (ADR 0013).
//!
//! Real sign-in (Supabase Auth, §9 row 10) is not built, so the server starts
//! only in dev mode: `--dev-user <name>` signs anyone who calls
//! `POST /auth/dev-login` in as that user, and is refused on any address but
//! loopback. A refusal at launch goes to stderr with exit status 2.
//!
//! Heavy model jobs (transcription, speaker diarization, stem separation) run
//! one at a time under `tools::ml_permit`'s server limits, configured here
//! before anything is served (#1188). The models and the ONNX Runtime are the
//! operator's: `--models-dir` and `--onnxruntime`, both checked at launch.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use app_core::state::Workspace;
use clap::Parser;
use web_server::{router, AppState};

/// Serve edytlab's commands over HTTP.
#[derive(Parser)]
#[command(name = "edytlab-server", version)]
struct Args {
    /// Dev mode: the one user, signed in by `POST /auth/dev-login`. Required
    /// until real sign-in exists.
    #[arg(long)]
    dev_user: Option<String>,
    /// The address to listen on; loopback only in dev mode.
    #[arg(long, default_value = "127.0.0.1:8787")]
    bind: SocketAddr,
    /// A project folder to open at start, so the commands that read a
    /// session have one (`open_project` is not served yet).
    #[arg(long)]
    project: Option<PathBuf>,
    /// The folder holding the models the tools may use, laid out as the
    /// desktop keeps them (`<models>/whisper-base/...`, each file checked
    /// against its pinned SHA-256). Without it every model tool answers that
    /// it is not available on this server.
    #[arg(long)]
    models_dir: Option<PathBuf>,
    /// The ONNX Runtime library (`libonnxruntime.so`, version 1.23.2) the
    /// models run on. Loaded at launch, so a wrong path stops the server
    /// rather than every model call. Without it the usual places are tried
    /// (`ORT_DYLIB_PATH`, next to the executable).
    #[arg(long)]
    onnxruntime: Option<PathBuf>,
    /// The longest a model job waits for its turn, in minutes, before it is
    /// refused with "the server is busy".
    #[arg(long, default_value_t = 10)]
    ml_max_wait_minutes: u64,
    /// The longest a model job may be expected to run, in minutes; longer
    /// audio is refused (stems on 15 minutes of audio at the default).
    #[arg(long, default_value_t = 10)]
    ml_max_job_minutes: u64,
    /// Start model jobs whatever memory is free (a developer's machine). By
    /// default stem separation needs 4 GiB free, transcription 1 GiB and
    /// diarization 512 MiB.
    #[arg(long)]
    no_ml_memory_floor: bool,
}

/// Configure where the models come from and how heavy jobs run, or say why
/// the server cannot start.
fn configure_ml(args: &Args) -> Result<(), String> {
    if let Some(dir) = &args.models_dir {
        if !dir.is_dir() {
            return Err(format!("--models-dir {}: not a folder", dir.display()));
        }
        ml_pipeline::models::set_models_dir(dir.clone());
    }
    if let Some(lib) = &args.onnxruntime {
        ml_pipeline::runtime::ensure_with(std::slice::from_ref(lib))
            .map_err(|e| format!("--onnxruntime {}: {e}", lib.display()))?;
    }
    let limits = tools::ml_permit::ServerLimits {
        max_wait: Duration::from_secs(args.ml_max_wait_minutes.saturating_mul(60)),
        max_job: Duration::from_secs(args.ml_max_job_minutes.saturating_mul(60)),
        memory_floor: if args.no_ml_memory_floor {
            None
        } else {
            Some(tools::ml_permit::MemoryFloor::MEASURED)
        },
        ..tools::ml_permit::ServerLimits::default()
    };
    tools::ml_permit::configure_server(limits);
    if !tools::ml_permit::stems_possible() {
        eprintln!(
            "edytlab-server: this machine has less memory than stem separation needs (4 GiB), \
             so it is off"
        );
    }
    Ok(())
}

fn refuse(why: &str) -> ExitCode {
    eprintln!("edytlab-server: {why}");
    ExitCode::from(2)
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse();
    let Some(user) = args.dev_user.clone() else {
        return refuse(
            "sign-in is not built yet (ADR 0013 §9 row 10); start with --dev-user <name> on a \
             loopback address",
        );
    };
    if !args.bind.ip().is_loopback() {
        return refuse(&format!(
            "--dev-user signs anyone in, so it binds loopback only, not {}",
            args.bind
        ));
    }
    if let Err(why) = configure_ml(&args) {
        return refuse(&why);
    }
    let mut state = AppState::new(Workspace::new(), user);
    state.dev_login = true;
    if let Some(dir) = args.project {
        if let Err(e) =
            app_core::open_project::open_project_with(&state.workspace, dir.clone(), |_, _| {})
        {
            return refuse(&format!("{}: {e}", dir.display()));
        }
        app_core::host::grant_project_read(&*state.host, &dir);
    }
    let listener = match tokio::net::TcpListener::bind(args.bind).await {
        Ok(listener) => listener,
        Err(e) => return refuse(&format!("cannot listen on {}: {e}", args.bind)),
    };
    eprintln!("edytlab-server: listening on http://{}", args.bind);
    match axum::serve(listener, router(state)).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("edytlab-server: {e}");
            ExitCode::FAILURE
        }
    }
}
