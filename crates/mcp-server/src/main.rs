//! `edytlab-mcp`: serve one edytlab project's tools over stdio MCP.
//!
//! Nothing but MCP messages goes to stdout; the server exits when stdin
//! closes. A refusal at launch is written to stderr with exit status 2.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use mcp_server::{EdytlabServer, Mode};
use rmcp::{transport::stdio, ServiceExt};

/// Printed once to stderr when an `edit` or `full` server starts.
const OLDER_WINDOWS_NOTE: &str = "edytlab-mcp: edit/full mode: the project lock only protects \
against edytlab windows from the release that adds it (v0.10.0 or later); close any older \
edytlab window that has this project open.";

/// Serve an edytlab project to an MCP client over stdio.
#[derive(Parser)]
#[command(name = "edytlab-mcp", version)]
struct Args {
    /// The project folder to serve. The window holds `default-project` from
    /// launch, so there is no default.
    #[arg(long)]
    project: PathBuf,
    /// What the client may do: `edit` (the default) adds the edits that stay
    /// inside the project, each an undoable node, and holds the project's
    /// lock, so it is refused while the window has the project open; `read`
    /// works beside the window and changes nothing; `full` adds exports (only
    /// into `<project>/exports` or an `--export-dir`) and `revert_to` and
    /// `compact_session`, and holds the lock like `edit`.
    #[arg(long, default_value = "edit")]
    mode: String,
    /// A folder besides the project that `analyze_track`, `diarize`, `load`
    /// and `punch_in` may read audio from. Repeatable.
    #[arg(long = "import-dir")]
    import_dirs: Vec<PathBuf>,
    /// A folder besides `<project>/exports` that a `full` tool may write a
    /// named file in. Repeatable.
    #[arg(long = "export-dir")]
    export_dirs: Vec<PathBuf>,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let mode = match args.mode.parse::<Mode>() {
        Ok(mode) => mode,
        Err(why) => {
            eprintln!("edytlab-mcp: {why}");
            return ExitCode::from(2);
        }
    };
    let server = match EdytlabServer::new(mode, args.project, &args.import_dirs, &args.export_dirs)
    {
        Ok(server) => server,
        Err(why) => {
            eprintln!("edytlab-mcp: {why}");
            return ExitCode::from(2);
        }
    };
    if mode.writes() {
        // ADR 0010, question 5 (decided 2026-12-18): say once what the lock
        // does not cover. Stderr only; stdout is MCP's.
        eprintln!("{OLDER_WINDOWS_NOTE}");
    }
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
