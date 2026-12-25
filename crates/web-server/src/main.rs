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
//! before anything is served (#1188), and each user's audio minutes a day
//! are charged to the usage ledger (#1189). The models and the ONNX Runtime
//! are the operator's: `--models-dir` and `--onnxruntime`, both checked at
//! launch.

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
use web_server::registry::{
    DataRoot, Limits, DEFAULT_MAX_WORKSPACES, DEFAULT_QUOTA_BYTES, IDLE_TTL,
};
use web_server::secrets::{MasterKeys, Secrets, SecretsBackend};
use web_server::supabase::{read_secret_key_file, Supabase};
use web_server::usage::{
    Budgets, UsageLedger, DEFAULT_DIARIZE_MINUTES, DEFAULT_DOWNLOAD_GIB, DEFAULT_EDIT_MINUTES,
    DEFAULT_IMPORT_MINUTES, DEFAULT_RENDER_MINUTES, DEFAULT_STEMS_MINUTES,
    DEFAULT_TRANSCRIBE_MINUTES,
};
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
    /// the CSP's `connect-src`. `--supabase-url`'s origin joins it without
    /// being named here.
    #[arg(long = "connect-src")]
    connect_src: Vec<String>,
    /// An origin the page may frame, the bot-check page
    /// (`https://check.<domain>`); repeatable. It becomes the CSP's
    /// `frame-src`, and may not be this server's own `--origin`.
    #[arg(long = "frame-src")]
    frame_src: Vec<String>,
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
    /// Live workspaces this process holds at most. Idle ones cost under a
    /// MiB each (`docs/saas-evaluation.md`); heavy jobs are capped on their
    /// own, so this bounds memory only loosely.
    #[arg(long, default_value_t = DEFAULT_MAX_WORKSPACES)]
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
    /// Minutes one user's renders may work a day (UTC): render time, not
    /// minutes of audio rendered (#1376); 0 for no limit. A render that
    /// runs out partway is stopped.
    #[arg(long, default_value_t = DEFAULT_RENDER_MINUTES)]
    render_minutes_per_day: u32,
    /// Minutes of audio one user may split into stems a day (UTC); 0 for no
    /// limit.
    #[arg(long, default_value_t = DEFAULT_STEMS_MINUTES)]
    stems_minutes_per_day: u32,
    /// Minutes of audio one user may transcribe a day (UTC); 0 for no limit.
    #[arg(long, default_value_t = DEFAULT_TRANSCRIBE_MINUTES)]
    transcribe_minutes_per_day: u32,
    /// Minutes of audio one user may split by speaker a day (UTC); 0 for no
    /// limit.
    #[arg(long, default_value_t = DEFAULT_DIARIZE_MINUTES)]
    diarize_minutes_per_day: u32,
    /// Minutes one user's uploads may spend importing a day (UTC), the time
    /// they hold the one import slot; 0 for no limit.
    #[arg(long, default_value_t = DEFAULT_IMPORT_MINUTES)]
    import_minutes_per_day: u32,
    /// Minutes one user's agent tools may spend working on audio a day
    /// (UTC), the time they hold an edit slot (#1340); 0 for no limit.
    #[arg(long, default_value_t = DEFAULT_EDIT_MINUTES)]
    edit_minutes_per_day: u32,
    /// GiB one user may download a day (UTC): whole-project archives and
    /// export files together (#1389); 0 for no limit.
    #[arg(long, default_value_t = DEFAULT_DOWNLOAD_GIB)]
    download_gib_per_day: u32,
    /// GB the whole server may send as downloads a day (UTC), all users
    /// together (#1389); 0 for no limit.
    #[arg(long, default_value_t = web_server::archive::DEFAULT_SERVER_GB_PER_DAY)]
    server_download_gb_per_day: u32,
    /// Agent tool calls that may work on audio at once across all users
    /// (#1340). By default one fewer than the cores the process may use,
    /// at least one, so commands, uploads and renders keep a core.
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..))]
    edit_slots: Option<u16>,
    /// The longest an agent tool call waits for an edit slot, in seconds,
    /// before it is refused with "the server is busy".
    #[arg(long, default_value_t = tools::edit_slot::DEFAULT_MAX_WAIT.as_secs())]
    edit_max_wait_secs: u64,
    /// The browser build to serve at `/` (the output folder of
    /// `VITE_EDYTLAB_TRANSPORT=http vite build`: `index.html` and `assets/`).
    #[arg(long)]
    web_root: Option<PathBuf>,
    /// The key file that seals users' API keys (#1185): outside the data
    /// volume, owner-only, one `<key-id> <base64 of 32 bytes>` per line, the
    /// first one used for new wraps. Without it, dev mode keeps keys in
    /// clear in each user's `cfg/secrets.dev.json`.
    #[arg(long)]
    secrets_key_file: Option<PathBuf>,
    /// Rewrap every user's data key with the key file's first key, then
    /// exit: the step between adding a new key and removing the old one.
    #[arg(long, requires_all = ["secrets_key_file", "data_root"])]
    rewrap_secrets: bool,
    /// The folder holding the models the tools may use, laid out as the
    /// desktop keeps them (`<models>/whisper-base/...`, each file checked
    /// against its pinned SHA-256). Without it every model tool answers that
    /// it is not available on this server.
    #[arg(long)]
    models_dir: Option<PathBuf>,
    /// The folder of files the program ships with: the project templates
    /// (`templates/`) and the third-party notices, laid out as the desktop's
    /// resource folder. Read only; never where users write. Without it,
    /// templates and notices answer that this server has none.
    #[arg(long)]
    resources_dir: Option<PathBuf>,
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
    /// Model jobs that may wait for their turn at once; one more is refused
    /// at once with "the server is busy".
    #[arg(long, default_value_t = tools::ml_permit::DEFAULT_MAX_WAITING)]
    ml_max_waiting: usize,
    /// Start model jobs whatever memory is free (a developer's machine). By
    /// default stem separation needs 4 GiB free, transcription 1 GiB and
    /// diarization 512 MiB.
    #[arg(long)]
    no_ml_memory_floor: bool,
    /// The memory, in MiB, that decoded audio may hold at once across every
    /// upload and model job (#1188); past it they are refused as busy. By
    /// default the machine's memory less the 4 GiB stem separation needs and
    /// 2 GiB for the rest of the process, and never under 2 GiB.
    #[arg(long)]
    audio_memory_mib: Option<u64>,
    /// The share of that memory, in percent, one user may hold while another
    /// user holds any (#1309). A user alone may use all of it; 100 turns the
    /// share off (first come, first served).
    #[arg(long, default_value_t = tools::audio_budget::DEFAULT_USER_PERCENT,
          value_parser = clap::value_parser!(u8).range(1..=100))]
    audio_memory_user_percent: u8,
    /// A file holding the Supabase project's secret key (`sb_secret_...`),
    /// which account deletion needs to delete the user at Supabase. A file,
    /// so the key is not in the process list or shell history. It must be
    /// readable by its owner only (chmod 600) and outside `--data-root`.
    #[arg(long)]
    supabase_secret_key_file: Option<PathBuf>,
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
    /// The longest track, in minutes, an edit may make (insert silence,
    /// repeat, slow down, paste, generate); longer results are refused before
    /// they are allocated. The desktop's ceiling is 24 hours.
    #[arg(long, default_value_t = DEFAULT_MAX_TRACK_MINUTES)]
    max_track_minutes: u32,
    /// Every agent talks to a stand-in that does what the message says
    /// (`/tool <name> <json>`, `/sleep <ms>`) instead of a provider: for the
    /// browser suite. Only a build with the `stand-in-model` feature has it.
    #[cfg(feature = "stand-in-model")]
    #[arg(long)]
    stand_in_model: bool,
    /// Minutes between the usage-count lines in the log (#1358): totals
    /// since start under fixed names, never user data; 0 logs none.
    #[arg(long, default_value_t = web_server::counters::DEFAULT_MINUTES)]
    counters_minutes: u64,
}

/// `--max-track-minutes` unless set: an hour of 48 kHz stereo is 1.3 GiB as
/// samples, and an edit holds its input and its result, so two such edits fit
/// the memory budget of a 12 GB server beside an upload.
const DEFAULT_MAX_TRACK_MINUTES: u32 = 60;

/// The track ceiling (`tools::output_size`) from `--max-track-minutes`.
fn configure_track_ceiling(args: &Args) -> Result<(), String> {
    let seconds = f64::from(args.max_track_minutes) * 60.0;
    if args.max_track_minutes == 0 || seconds > tools::output_size::DESKTOP_MAX_SECONDS {
        return Err(format!(
            "--max-track-minutes must be between 1 and {}; got {}",
            tools::output_size::DESKTOP_MAX_SECONDS / 60.0,
            args.max_track_minutes
        ));
    }
    // Server mode: the limits, and reads confined to each project.
    tools::output_size::configure(seconds);
    eprintln!(
        "edytlab-server: an edit may make a track up to {} long",
        web_server::usage::minutes(f64::from(args.max_track_minutes))
    );
    Ok(())
}

/// `--rewrap-secrets`: reports each user rewrapped or not opened, and exits
/// 1 if any was not.
fn rewrap(args: &Args) -> ExitCode {
    let (Some(file), Some(root)) = (&args.secrets_key_file, &args.data_root) else {
        return refuse("--rewrap-secrets needs --secrets-key-file and --data-root");
    };
    let keys = match MasterKeys::load(file, Some(root)) {
        Ok(keys) => keys,
        Err(e) => return refuse(&e.to_string()),
    };
    let report = match web_server::secrets::rewrap_all(&keys, root) {
        Ok(report) => report,
        Err(e) => return refuse(&format!("{}: {e}", root.display())),
    };
    for user in &report.rewrapped {
        eprintln!(
            "edytlab-server: rewrapped {user} with key {}",
            keys.primary_id()
        );
    }
    for (user, why) in &report.failed {
        eprintln!("edytlab-server: {user}: {why}");
    }
    eprintln!(
        "edytlab-server: {} rewrapped, {} already on key {}, {} not opened",
        report.rewrapped.len(),
        report.current,
        keys.primary_id(),
        report.failed.len()
    );
    if report.failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Hand every user's host the operator's folders, or say why the server
/// cannot start: a folder named on the command line must exist.
fn configure_dirs(args: &Args) -> Result<(), String> {
    if let Some(dir) = &args.resources_dir {
        if !dir.is_dir() {
            return Err(format!("--resources-dir {}: not a folder", dir.display()));
        }
    }
    web_server::host::set_dirs(app_core::host::HostDirs {
        resources: args.resources_dir.clone(),
        models: args.models_dir.clone(),
    });
    Ok(())
}

/// Sets the process's audio budget (#1188) from `--audio-memory-mib`, or
/// from the machine's memory; refuses to start with neither (security pass).
fn configure_audio_budget(args: &Args) -> Result<(), String> {
    use tools::audio_budget;
    use tools::ml_permit::{self, MemorySource};
    let total = ml_permit::total_bytes_and_source();
    let limit = audio_budget::server_limit(
        args.audio_memory_mib,
        total.map(|(bytes, _)| bytes),
        ml_permit::MemoryFloor::MEASURED.stems,
    )?;
    audio_budget::configure_shared(limit, args.audio_memory_user_percent);
    let mib = |bytes: u64| bytes / (1024 * 1024);
    // Say where the figure came from, so an operator can see a container
    // limit that was missed (a cgroup v2 parent's, or no memory controller
    // mounted, cannot be seen from inside).
    let source = match (args.audio_memory_mib, total) {
        (Some(_), _) => "set by --audio-memory-mib".to_string(),
        (None, Some((bytes, MemorySource::Machine))) => format!(
            "from {} ({} MiB); in a container, pass --audio-memory-mib, \
             since a limit set outside it may not be visible",
            MemorySource::Machine.what(),
            mib(bytes)
        ),
        (None, Some((bytes, source))) => format!("from {} ({} MiB)", source.what(), mib(bytes)),
        (None, None) => unreachable!("server_limit refuses with neither"),
    };
    eprintln!(
        "edytlab-server: decoded audio may hold {} MiB at once, {source}; \
         one user at most {}% of it while another user holds any",
        mib(limit),
        args.audio_memory_user_percent
    );
    Ok(())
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
        max_waiting: args.ml_max_waiting,
        memory_floor: if args.no_ml_memory_floor {
            None
        } else {
            Some(tools::ml_permit::MemoryFloor::MEASURED)
        },
        ..tools::ml_permit::ServerLimits::default()
    };
    tools::ml_permit::configure_server(limits);
    configure_edit_slots(args);
    // The ceiling only reads its flag, so a wrong one is named even on a
    // machine whose memory cannot be read (macOS, Windows), where the budget
    // below refuses to start without --audio-memory-mib.
    configure_track_ceiling(args)?;
    configure_audio_budget(args)?;
    if !tools::ml_permit::stems_possible() {
        eprintln!(
            "edytlab-server: this machine has less memory than stem separation needs (4 GiB), \
             so it is off and not offered"
        );
    }
    Ok(())
}

/// The edit slots every agent tool that works on audio takes in turn
/// (#1340): `--edit-slots`, else one fewer than the cores this process may
/// use (std reads the cgroup's CPU quota on Linux).
fn configure_edit_slots(args: &Args) {
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let places = args
        .edit_slots
        .map_or_else(|| tools::edit_slot::places_for(cores), usize::from);
    tools::edit_slot::configure_server(tools::edit_slot::EditSlots::new(
        places,
        tools::edit_slot::DEFAULT_MAX_WAITING,
        Duration::from_secs(args.edit_max_wait_secs),
    ));
    eprintln!(
        "edytlab-server: agent tools work on audio {places} at a time ({cores} cores); \
         the rest wait their turn"
    );
}

/// A day's budget in seconds from a minutes flag; 0 means no limit.
fn per_day(minutes: u32) -> Option<f64> {
    (minutes > 0).then(|| f64::from(minutes) * 60.0)
}

fn refuse(why: &str) -> ExitCode {
    eprintln!("edytlab-server: {why}");
    ExitCode::from(2)
}

#[tokio::main]
async fn main() -> ExitCode {
    private_files();
    // Every log line, and a panic's message, has its user ids replaced by
    // per-process tags (#1361). The tags' key is made first, so a failing
    // random source stops here rather than inside the log writer.
    if web_server::log_scrub::init().is_err() {
        return refuse("the system's random source failed, so the log's key could not be made");
    }
    web_server::log_scrub::scrub_panics();
    tracing_subscriber::fmt()
        .with_writer(web_server::log_scrub::ScrubbingWriter::stderr())
        .with_max_level(tracing::Level::INFO)
        .init();
    let args = Args::parse();
    open_file_limit();
    if args.rewrap_secrets {
        return rewrap(&args);
    }
    let backend = match web_server::secrets::backend_for(
        args.dev_user.is_some(),
        args.secrets_key_file.as_deref(),
        args.data_root.as_deref(),
    ) {
        Ok(backend) => backend,
        Err(why) => return refuse(&why),
    };
    if matches!(backend, Some(SecretsBackend::DevPlain)) {
        eprintln!(
            "edytlab-server: no --secrets-key-file, so users' API keys are kept in clear (dev mode only)"
        );
    }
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
    if let Err(why) = configure_dirs(&args) {
        return refuse(&why);
    }
    #[cfg(feature = "stand-in-model")]
    if args.stand_in_model {
        eprintln!("edytlab-server: every agent talks to the stand-in model, not a provider");
        web_server::stand_in_model::turn_on();
    }
    let supabase = match (supabase, &args.supabase_secret_key_file) {
        (Some(supabase), Some(file)) => {
            match read_secret_key_file(file, args.data_root.as_deref()) {
                Ok(key) => Some(supabase.with_secret_key(key)),
                Err(e) => return refuse(&e),
            }
        }
        (None, Some(_)) => return refuse("--supabase-secret-key-file needs --supabase-url"),
        (supabase, None) => {
            if supabase.is_some() {
                eprintln!(
                    "edytlab-server: no --supabase-secret-key-file, so accounts cannot be deleted"
                );
            }
            supabase
        }
    }
    .map(Arc::new);
    let data = args.data_root.clone().map(DataRoot::new);
    // Held until the process ends. First, because what follows (finishing
    // deletions, clearing half-sent uploads) assumes no other server runs
    // on this root.
    let _root_lock = match data.as_ref().map(DataRoot::lock).transpose() {
        Ok(lock) => lock,
        Err(e) => return refuse(&e.to_string()),
    };
    // Locks go under the data root: the per-user data folder they would use
    // is read-only in the container, and each open warned (#1409).
    if let Some(data) = &data {
        session::live::set_lock_dir(data.locks_dir());
    }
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
        ..Limits::default()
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
            let root = web_server::registry::DataRoot::new(root);
            let dir = root.staging_dir();
            if let Err(e) = web_server::registry::make_private_dir(&dir) {
                return refuse(&format!("{}: {e}", dir.display()));
            }
            // A server stopped mid-upload left its partial files (#1353).
            // None of this server's can be running before it listens, and
            // the data root is locked, so none of another's either.
            match web_server::files::clear_staging(&dir) {
                Ok(0) => {}
                Ok(n) => eprintln!(
                    "edytlab-server: cleared what stopped uploads left in staging ({n} entries)"
                ),
                Err(e) => return refuse(&format!("cannot clear {}: {e}", dir.display())),
            }
            // Before any workspace exists, so no export of this server's is
            // writing one, and after the data root's lock above (#1353), so no
            // other server's is either.
            match web_server::files::clear_export_staging(&root) {
                0 => {}
                n => eprintln!(
                    "edytlab-server: removed what stopped exports left in projects ({n} file(s))"
                ),
            }
            Some(dir)
        }
        None => None,
    };
    let budgets = Budgets {
        render: per_day(args.render_minutes_per_day),
        stems: per_day(args.stems_minutes_per_day),
        transcribe: per_day(args.transcribe_minutes_per_day),
        diarize: per_day(args.diarize_minutes_per_day),
        import: per_day(args.import_minutes_per_day),
        edit: per_day(args.edit_minutes_per_day),
        download: (args.download_gib_per_day > 0)
            .then(|| f64::from(args.download_gib_per_day) * web_server::usage::GIB),
    };
    // The flag kept its name when it changed meaning (#1376), so the log
    // says which one this server counts.
    match budgets.render {
        Some(secs) => eprintln!(
            "edytlab-server: each user may render for {} a day (render time, not audio length)",
            web_server::usage::minutes(secs / 60.0)
        ),
        None => eprintln!("edytlab-server: render time is not limited"),
    }
    let usage = Arc::new(UsageLedger::new(budgets, data.clone()));
    let mut registry = WorkspaceRegistry::new(limits, data)
        .with_usage(Arc::clone(&usage))
        .with_admission(admission.clone());
    if let Some(dir) = args.bundled_skills {
        registry = registry.with_bundled_skills(dir);
    }
    if let Some(backend) = backend {
        registry = registry.with_secrets(Arc::new(Secrets::new(backend)));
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
    let _deletions = admission.spawn_sweeper(Duration::from_secs(60 * 60));
    // A deletion a stopped process left owing its Supabase user finishes
    // now and is retried each hour while Supabase cannot be reached.
    let _sign_ins = web_server::account::spawn_sign_in_sweeper(
        Arc::clone(&admission),
        supabase.clone(),
        Duration::from_secs(60 * 60),
    );
    let counters_started = std::time::Instant::now();
    let registry_for_counts = Arc::clone(&registry);
    let mut state = AppState::new(registry);
    state.dev_user = dev_user;
    state.supabase = supabase;
    state.origin = args.origin.clone();
    state.proxy_hops = args.proxy_hops;
    state.limits = Arc::new(RateLimits::new(args.rate_burst, args.rate_per_minute));
    let _refused_logger = web_server::auth::RefusedSignIns::spawn_logger(
        &state.refused_sign_ins,
        Duration::from_secs(10),
    );
    state.usage = usage;
    state.downloads = Arc::new(web_server::archive::Downloads::new(
        (args.server_download_gb_per_day > 0)
            .then(|| u64::from(args.server_download_gb_per_day) * 1_000_000_000),
        web_server::archive::MAX_DOWNLOAD_TIME,
    ));
    if let Some(dir) = staging {
        state.uploads_dir = dir;
    }
    state.security = match web_server::security::Headers::for_server(
        &args.connect_src,
        args.supabase_url.as_deref(),
        &args.frame_src,
        args.origin.as_deref(),
    ) {
        Ok(headers) => headers,
        Err(e) => return refuse(&e),
    };
    if let Some(root) = args.web_root {
        if !root.join("index.html").is_file() {
            return refuse(&format!(
                "--web-root {}: no index.html there; build the web app into it first",
                root.display()
            ));
        }
        state.web_root = Some(root);
    }
    let _counters = (args.counters_minutes > 0).then(|| {
        web_server::counters::spawn_logger(
            web_server::counters::Gauges {
                registry: registry_for_counts,
                sessions: state.sessions.clone(),
                started: counters_started,
            },
            Duration::from_secs(args.counters_minutes.saturating_mul(60)),
        )
    });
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

/// Raise the process's soft open-file limit as far as the system allows,
/// and say what it is (`web_server::open_files`). A render here refuses to
/// hold more sources it cannot park than its budget: every upload is
/// stored as a file a render can park (`audio_engine::open_sources`).
fn open_file_limit() {
    audio_engine::open_sources::refuse_unseekable_past_budget();
    #[cfg(unix)]
    let limits = web_server::open_files::raise().ok();
    #[cfg(not(unix))]
    let limits = None;
    eprintln!("{}", web_server::open_files::startup_line(limits));
}

/// Everything the server creates is readable and writable by its own user
/// only: users' folders, projects, uploads and exports alike. Set before
/// anything opens a file, and in the process itself because a distroless
/// container has no shell or init to set it (ADR 0013 §7.4, a single
/// writer). Folders the server makes private on purpose stay so either way.
fn private_files() {
    #[cfg(unix)]
    // SAFETY: `umask` only sets the process's file creation mask and cannot
    // fail; no other thread is creating files yet.
    unsafe {
        libc::umask(0o077);
    }
}
