//! `edytlab-server`: serve the app core's commands to a browser (ADR 0013).
//!
//! Real sign-in (Supabase Auth, §9 row 10) is not built, so the server starts
//! only in dev mode: `--dev-user <name>` signs anyone who calls
//! `POST /auth/dev-login` in as that user, and is refused on any address but
//! loopback. A refusal at launch goes to stderr with exit status 2.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use web_server::registry::{DataRoot, Limits, DEFAULT_QUOTA_BYTES, IDLE_TTL};
use web_server::secrets::{MasterKeys, Secrets, SecretsBackend};
use web_server::{router, AppState, WorkspaceRegistry};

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
    /// The app's bundled skills (`apps/desktop/src-tauri/resources/skills`),
    /// synced into each user's folder when their workspace is made.
    #[arg(long)]
    bundled_skills: Option<PathBuf>,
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

fn refuse(why: &str) -> ExitCode {
    eprintln!("edytlab-server: {why}");
    ExitCode::from(2)
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse();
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
    let Some(user) = args.dev_user else {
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
    let limits = Limits {
        idle_ttl: Duration::from_secs(args.idle_minutes.saturating_mul(60)),
        max_workspaces_per_process: args.max_workspaces,
        quota_bytes: Some(args.quota_bytes),
    };
    let mut registry = WorkspaceRegistry::new(limits, args.data_root.map(DataRoot::new));
    if let Some(dir) = args.bundled_skills {
        registry = registry.with_bundled_skills(dir);
    }
    if let Some(backend) = backend {
        registry = registry.with_secrets(Arc::new(Secrets::new(backend)));
    }
    let registry = Arc::new(registry);
    if let Some(dir) = args.project {
        let opened = registry.open(&user, &dir, |ws| {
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
    state.dev_user = Some(user);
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
