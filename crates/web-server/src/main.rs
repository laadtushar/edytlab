//! `edytlab-server`: serve the app core's commands to a browser (ADR 0013).
//!
//! It signs users in one of two ways. `--supabase-url <project> --origin
//! <site>` verifies Supabase Auth access tokens (§9 row 10); the server
//! speaks plain HTTP, so a deployment puts TLS in front of it, as the
//! session cookie is `Secure`. `--dev-user <name>` signs anyone who calls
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
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use web_server::admission::{
    Admission, AdmissionSettings, DEFAULT_DISK_HIGH_WATER, DEFAULT_MAX_ACCOUNTS,
};
use web_server::limits::{RateLimits, DEFAULT_BURST, DEFAULT_PER_MINUTE};
use web_server::registry::{DataRoot, Limits, DEFAULT_QUOTA_BYTES, IDLE_TTL};
use web_server::supabase::Supabase;
use web_server::{router, AppState, WorkspaceRegistry};

/// Serve edytlab's commands over HTTP.
#[derive(Parser)]
#[command(name = "edytlab-server", version)]
struct Args {
    /// Dev mode: the one user, signed in by `POST /auth/dev-login`. Not
    /// with `--supabase-url`.
    #[arg(long)]
    dev_user: Option<String>,
    /// The address to listen on; loopback only in dev mode.
    #[arg(long, default_value = "127.0.0.1:8787")]
    bind: SocketAddr,
    /// A project folder to open at start, so the commands that read a
    /// session have one (`open_project` is not served yet).
    #[arg(long)]
    project: Option<PathBuf>,
    /// An origin the page may connect to besides this server, such as the
    /// Supabase project (`https://<ref>.supabase.co`); repeatable. It joins
    /// the CSP's `connect-src`.
    #[arg(long = "connect-src")]
    connect_src: Vec<String>,
    /// Where users' folders live (`<data-root>/u/<user>/`); the storage
    /// quota counts nothing without it.
    #[arg(long)]
    data_root: Option<PathBuf>,
    /// Bytes one user's folder may hold before commands that write are
    /// refused.
    #[arg(long, default_value_t = DEFAULT_QUOTA_BYTES)]
    quota_bytes: u64,
    /// Minutes a workspace may sit unused before it is evicted.
    #[arg(long, default_value_t = IDLE_TTL.as_secs() / 60)]
    idle_minutes: u64,
    /// Live workspaces this process holds at most.
    #[arg(long, default_value_t = 1)]
    max_workspaces: usize,
    /// Requests one user may send at once before the rate applies.
    #[arg(long, default_value_t = DEFAULT_BURST)]
    rate_burst: u32,
    /// Requests a minute one user's allowance refills by.
    #[arg(long, default_value_t = DEFAULT_PER_MINUTE)]
    rate_per_minute: u32,
    /// Sign-in through Supabase Auth: the project's URL, such as
    /// `https://abcd.supabase.co`. Browsers trade its access tokens for a
    /// session at `POST /auth/session`.
    #[arg(long)]
    supabase_url: Option<String>,
    /// The site's own origin, such as `https://app.example.com`: a request
    /// that changes something from any other origin is refused. Required
    /// with `--supabase-url`.
    #[arg(long)]
    origin: Option<String>,
    /// The app's bundled skills (`apps/desktop/src-tauri/resources/skills`),
    /// synced into each user's folder when their workspace is made.
    #[arg(long)]
    bundled_skills: Option<PathBuf>,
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
    /// Accounts the server holds at most; past it new users join a
    /// waitlist. Needs `--data-root`.
    #[arg(long, default_value_t = DEFAULT_MAX_ACCOUNTS)]
    max_accounts: usize,
    /// Percent of the data volume past which no account is made and
    /// commands that write are refused server-wide; 100 turns it off.
    #[arg(long, default_value_t = DEFAULT_DISK_HIGH_WATER,
          value_parser = clap::value_parser!(u8).range(1..=100))]
    disk_high_water: u8,
    /// Reverse proxies in front of the server that each append the address
    /// they saw to `X-Forwarded-For` (1 for nginx or Caddy, 2 for Cloudflare
    /// then nginx); the per-address sign-in limit reads the client from
    /// there. Firewall the port so only the proxy reaches it.
    #[arg(long, default_value_t = 0)]
    proxy_hops: usize,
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
    let dev_user =
        match (args.dev_user.clone(), &args.supabase_url) {
            (Some(_), Some(_)) => {
                return refuse("--dev-user and --supabase-url are two ways to sign in; pick one")
            }
            (None, None) => return refuse(
                "start with --supabase-url <project> --origin <site>, or --dev-user <name> on a \
                 loopback address",
            ),
            (Some(user), None) => {
                if !args.bind.ip().is_loopback() {
                    return refuse(&format!(
                        "--dev-user signs anyone in, so it binds loopback only, not {}",
                        args.bind
                    ));
                }
                Some(user)
            }
            (None, Some(_)) => {
                if args.origin.is_none() {
                    return refuse(
                        "--supabase-url needs --origin, the site's own origin, so a page on \
                     another site cannot sign a browser in or change anything",
                    );
                }
                if args.project.is_some() {
                    return refuse("--project opens a project for --dev-user only");
                }
                if args.data_root.is_none() {
                    return refuse(
                        "--supabase-url signs in many users, so it needs --data-root for \
                         their folders",
                    );
                }
                None
            }
        };
    let supabase = match args.supabase_url.as_deref().map(Supabase::new).transpose() {
        Ok(supabase) => supabase,
        Err(e) => return refuse(&e.to_string()),
    };
    if let Err(why) = configure_ml(&args) {
        return refuse(&why);
    }
    let supabase = supabase.map(Arc::new);
    let data = args.data_root.clone().map(DataRoot::new);
    let admission = match &data {
        Some(data) => {
            let settings = AdmissionSettings {
                max_accounts: args.max_accounts,
                disk_high_water: args.disk_high_water,
            };
            match Admission::load(data.clone(), settings) {
                Ok(admission) => Arc::new(admission),
                Err(e) => return refuse(&format!("cannot read the accounts: {e}")),
            }
        }
        None => Arc::new(Admission::open()),
    };
    let limits = Limits {
        idle_ttl: Duration::from_secs(args.idle_minutes.saturating_mul(60)),
        max_workspaces_per_process: args.max_workspaces,
        quota_bytes: Some(args.quota_bytes),
    };
    if let (Some(root), Some(dir), Some(user)) = (&args.data_root, &args.project, &dev_user) {
        // The agent's tools reach only `<data-root>/u/<user>/p/<name>` (#1191), so a
        // project anywhere else would open and then refuse every file.
        let projects = DataRoot::new(root)
            .user_dir(user)
            .join(tools::confine::PROJECTS_DIR);
        let inside = match (dir.canonicalize(), projects.canonicalize()) {
            (Ok(dir), Ok(projects)) => dir.parent() == Some(projects.as_path()),
            _ => false,
        };
        if !inside {
            return refuse(&format!(
                "--project must be a folder in {} when --data-root is set, not {}",
                projects.display(),
                dir.display()
            ));
        }
    }
    // Uploads stage beside the users' folders, private to this server, so a
    // half-sent file is never in a folder another local user can read.
    let staging = match &args.data_root {
        Some(root) => {
            let dir = root.join("staging");
            if let Err(e) = web_server::registry::make_private_dir(&dir) {
                return refuse(&format!("{}: {e}", dir.display()));
            }
            Some(dir)
        }
        None => None,
    };
    let mut registry = WorkspaceRegistry::new(limits, data).with_admission(admission.clone());
    if let Some(dir) = args.bundled_skills {
        registry = registry.with_bundled_skills(dir);
    }
    let registry = Arc::new(registry);
    if let (Some(dir), Some(user)) = (args.project, &dev_user) {
        let opened = registry.open(user, &dir, |ws| {
            app_core::open_project::open_project_with(ws, dir.clone(), |_, _| {}).map(drop)
        });
        match opened {
            Ok(Ok(_lease)) => {}
            Ok(Err(e)) => return refuse(&format!("{}: {e}", dir.display())),
            Err(e) => return refuse(&format!("{}: {e}", dir.display())),
        }
    }
    let _sweeper = registry.spawn_sweeper(Duration::from_secs(60));
    let mut state = AppState::new(registry);
    state.dev_user = dev_user;
    state.supabase = supabase;
    state.origin = args.origin;
    state.proxy_hops = args.proxy_hops;
    state.limits = Arc::new(RateLimits::new(args.rate_burst, args.rate_per_minute));
    if let Some(dir) = staging {
        state.uploads_dir = dir;
    }
    state.security = match web_server::security::Headers::new(&args.connect_src) {
        Ok(headers) => headers,
        Err(e) => return refuse(&format!("--connect-src: {e}")),
    };
    let listener = match tokio::net::TcpListener::bind(args.bind).await {
        Ok(listener) => listener,
        Err(e) => return refuse(&format!("cannot listen on {}: {e}", args.bind)),
    };
    eprintln!("edytlab-server: listening on http://{}", args.bind);
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    match axum::serve(listener, app).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("edytlab-server: {e}");
            ExitCode::FAILURE
        }
    }
}
