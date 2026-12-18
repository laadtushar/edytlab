//! `edytlab-mcp`: serve one edytlab project's tools over stdio MCP.
//!
//! Nothing but MCP messages goes to stdout; the server exits when stdin
//! closes. A refusal at launch is written to stderr with exit status 2.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use mcp_server::{EdytlabServer, Mode};
use rmcp::{transport::stdio, ServiceExt};

/// Serve an edytlab project to an MCP client over stdio.
#[derive(Parser)]
#[command(name = "edytlab-mcp", version)]
struct Args {
    /// The project folder to serve. The window holds `default-project` from
    /// launch, so there is no default.
    #[arg(long)]
    project: PathBuf,
    /// What the client may do. Until the edit tier lands (ADR 0010, stage 2)
    /// this flag is required and `read` is the only value.
    #[arg(long)]
    mode: Option<String>,
    /// A folder besides the project that `analyze_track` and `diarize` may
    /// read audio from. Repeatable.
    #[arg(long = "import-dir")]
    import_dirs: Vec<PathBuf>,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let mode = match args.mode.as_deref() {
        None => {
            eprintln!(
                "edytlab-mcp: --mode is required. Only `--mode read` exists so far: the edit \
                 tier needs the lock that keeps the window and this server from writing one \
                 project at once (ADR 0010, stage 2)."
            );
            return ExitCode::from(2);
        }
        Some(text) => match text.parse::<Mode>() {
            Ok(mode) => mode,
            Err(why) => {
                eprintln!("edytlab-mcp: {why}");
                return ExitCode::from(2);
            }
        },
    };
    let server = match EdytlabServer::new(mode, args.project, &args.import_dirs) {
        Ok(server) => server,
        Err(why) => {
            eprintln!("edytlab-mcp: {why}");
            return ExitCode::from(2);
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("edytlab-mcp: cannot start the runtime: {e}");
            return ExitCode::from(1);
        }
    };
    let served = runtime.block_on(async {
        let running = server.serve(stdio()).await?;
        running.waiting().await?;
        Ok::<(), Box<dyn std::error::Error>>(())
    });
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("edytlab-mcp: {e}");
            ExitCode::from(1)
        }
    }
}
