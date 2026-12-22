//! `edytlab-server`: serve the app core's commands to a browser (ADR 0013).
//!
//! It signs users in one of two ways. `--supabase-url <project> --origin
//! <site>` verifies Supabase Auth access tokens (§9 row 10); the server
//! speaks plain HTTP, so a deployment puts TLS in front of it, as the
//! session cookie is `Secure`. `--dev-user <name>` signs anyone who calls
//! `POST /auth/dev-login` in as that user, and is refused on any address but
//! loopback. A refusal at launch goes to stderr with exit status 2.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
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
}

fn refuse(why: &str) -> ExitCode {
    eprintln!("edytlab-server: {why}");
    ExitCode::from(2)
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse();
    let dev_user =
        match (args.dev_user, &args.supabase_url) {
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
        Ok(supabase) => supabase.map(Arc::new),
        Err(e) => return refuse(&e.to_string()),
    };
    let limits = Limits {
        idle_ttl: Duration::from_secs(args.idle_minutes.saturating_mul(60)),
        max_workspaces_per_process: args.max_workspaces,
        quota_bytes: Some(args.quota_bytes),
    };
    let mut registry = WorkspaceRegistry::new(limits, args.data_root.map(DataRoot::new));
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
