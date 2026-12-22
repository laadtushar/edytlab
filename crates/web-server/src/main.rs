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
    /// The app's bundled skills (`apps/desktop/src-tauri/resources/skills`),
    /// synced into each user's folder when their workspace is made.
    #[arg(long)]
    bundled_skills: Option<PathBuf>,
}

fn refuse(why: &str) -> ExitCode {
    eprintln!("edytlab-server: {why}");
    ExitCode::from(2)
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse();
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
    if let (Some(root), Some(dir)) = (&args.data_root, &args.project) {
        // The agent's tools reach only `<data-root>/u/<user>/p/<name>` (#1191), so a
        // project anywhere else would open and then refuse every file.
        let projects = DataRoot::new(root)
            .user_dir(&user)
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
    let mut registry = WorkspaceRegistry::new(limits, args.data_root.map(DataRoot::new));
    if let Some(dir) = args.bundled_skills {
        registry = registry.with_bundled_skills(dir);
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
    match axum::serve(listener, router(state)).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("edytlab-server: {e}");
            ExitCode::FAILURE
        }
    }
}
