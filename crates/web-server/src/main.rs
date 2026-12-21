//! `edytlab-server`: serve the app core's commands to a browser (ADR 0013).
//!
//! Real sign-in (Supabase Auth, §9 row 10) is not built, so the server starts
//! only in dev mode: `--dev-user <name>` signs anyone who calls
//! `POST /auth/dev-login` in as that user, and is refused on any address but
//! loopback. A refusal at launch goes to stderr with exit status 2.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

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
    /// An origin the page may connect to besides this server, such as the
    /// Supabase project (`https://<ref>.supabase.co`); repeatable. It joins
    /// the CSP's `connect-src`.
    #[arg(long = "connect-src")]
    connect_src: Vec<String>,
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
    let mut state = AppState::new(Workspace::new(), user);
    state.dev_login = true;
    state.security = match web_server::security::Headers::new(&args.connect_src) {
        Ok(headers) => headers,
        Err(e) => return refuse(&format!("--connect-src: {e}")),
    };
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
