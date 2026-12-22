//! The one place a path argument is resolved before dispatch (ADR 0010,
//! section 3). Reads land under the project root or a `--import-dir`; writes
//! under `<project>/exports/` or a `--export-dir`, and never in the audio
//! store's own folders.
//!
//! A path is canonicalised, so `..` and a symlink out are judged by where
//! they land and never by how they are spelled (the lesson of #653 and
//! `FolderId`), and a result outside every root is refused.
//!
//! `edytlab-mcp` re-exports this module as `mcp_server::paths`. The refusal
//! texts still name its `--import-dir` and `--export-dir` flags; a second host
//! that words them differently changes them then.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// `(tool, argument)` pairs that name a file the tool reads. A table and not a
/// scan of argument names at run time; `crates/mcp-server/tests/tiers.rs` walks the schemas of
/// the served tools and fails when a string argument that looks like a path is
/// missing from here.
pub const READ_PATH_ARGS: [(&str, &str); 5] = [
    ("analyze_track", "path"),
    ("diarize", "path"),
    ("load", "path"),
    ("punch_in", "take_path"),
    ("separate_stems", "path"),
];

/// `(tool, argument)` pairs that name a file the tool writes. No tool in the
/// `read` or `edit` tiers writes a caller's file; these are the `full` tier's.
pub const WRITE_PATH_ARGS: [(&str, &str); 3] = [
    ("render_final", "out_path"),
    ("export_transcript", "out_path"),
    ("export_recipe", "out_path"),
];

/// `(tool, argument)` pairs that name a folder the tool writes files in.
/// `export_multiple` joins its `output_dir` to the project folder itself and
/// refuses an absolute path or a `..`, so the resolved folder is handed back
/// relative to the project, and one outside the project (an `--export-dir`
/// elsewhere) is refused for it.
pub const WRITE_DIR_ARGS: [(&str, &str); 1] = [("export_multiple", "output_dir")];

/// Folders of the project that belong to the audio store (ADR 0008) and the
/// history: never a place to write a caller's file.
const STORE_FOLDERS: [&str; 3] = [".audiograph", "derived", "generated"];

/// The roots a read may land in.
#[derive(Debug, Clone)]
pub struct Roots {
    project: PathBuf,
    roots: Vec<PathBuf>,
    /// Where a write may land: `<project>/exports` and each `--export-dir`.
    write_roots: Vec<PathBuf>,
}

impl Roots {
    /// `project` and each of `import_dirs` must exist; they are canonicalised
    /// here so a later comparison is between real paths.
    pub fn new(
        project: &Path,
        import_dirs: &[PathBuf],
        export_dirs: &[PathBuf],
    ) -> Result<Self, String> {
        let canon = |p: &Path, what: &str| {
            p.canonicalize()
                .map_err(|e| format!("{what} {} cannot be read: {e}", p.display()))
        };
        let project = canon(project, "the project folder")?;
        let mut roots = vec![project.clone()];
        for dir in import_dirs {
            roots.push(canon(dir, "the --import-dir")?);
        }
        let mut write_roots = vec![project.join("exports")];
        for dir in export_dirs {
            write_roots.push(canon(dir, "the --export-dir")?);
        }
        Ok(Self {
            project,
            roots,
            write_roots,
        })
    }

    /// The project folder, canonical.
    pub fn project(&self) -> &Path {
        &self.project
    }

    /// Resolve a path to read: a relative one is joined to the project root,
    /// then the real path must sit under a root.
    pub fn resolve_read(&self, path: &str) -> Result<PathBuf, String> {
        let joined = self.project.join(path);
        let real = joined.canonicalize().map_err(|e| {
            format!(
                "{path}: cannot be read ({e}). Reads are limited to the project folder and any \
                 --import-dir the server was started with."
            )
        })?;
        if self.roots.iter().any(|root| real.starts_with(root)) {
            Ok(real)
        } else {
            Err(format!(
                "{path}: outside the project folder and the --import-dir roots, so this server \
                 does not read it. Put the file in the project, or start the server with \
                 --import-dir <folder>."
            ))
        }
    }

    /// Resolve a path to write: a relative one is joined to the project
    /// root. The file may not exist, so the deepest folder that does is
    /// canonicalised and the rest must be plain names (no `..`); the result
    /// must sit under `<project>/exports` or an `--export-dir`, and not in the
    /// project's store folders.
    pub fn resolve_write(&self, path: &str) -> Result<PathBuf, String> {
        use std::path::Component;
        let refuse = |why: &str| {
            format!(
                "{path}: {why}. Writes are limited to the project's exports/ folder and any \
                 --export-dir the server was started with."
            )
        };
        let joined = self.project.join(path);
        let mut existing = joined.as_path();
        let mut tail: Vec<&std::ffi::OsStr> = Vec::new();
        while !existing.exists() {
            let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) else {
                return Err(refuse("has no folder to write in"));
            };
            tail.push(name);
            existing = parent;
        }
        // A `..` in the part that does not exist yet would climb out after
        // the check; `file_name` is `None` for it, so the loop above already
        // stopped, but a `..` inside the existing part is judged by where
        // canonicalising lands.
        if joined
            .components()
            .any(|c| matches!(c, Component::ParentDir))
            && !tail.is_empty()
        {
            return Err(refuse("has a `..` in a part that does not exist yet"));
        }
        let mut real = existing
            .canonicalize()
            .map_err(|e| refuse(&format!("cannot be resolved ({e})")))?;
        for name in tail.iter().rev() {
            real.push(name);
        }
        let in_store = STORE_FOLDERS
            .iter()
            .any(|folder| real.starts_with(self.project.join(folder)));
        if in_store {
            return Err(refuse(
                "is in a folder that belongs to the project's audio store",
            ));
        }
        if self.write_roots.iter().any(|root| real.starts_with(root)) {
            Ok(real)
        } else {
            Err(refuse("is outside the allowed export folders"))
        }
    }

    /// Rewrite every path argument of `tool` in `args` to its resolved
    /// absolute path, or refuse with the reason for the model to read. A
    /// write's folder is created (it is inside an allowed root by then), as
    /// the tools expect it to exist.
    pub fn resolve_args(&self, tool: &str, args: &mut Value) -> Result<(), String> {
        for (_, arg) in READ_PATH_ARGS.iter().filter(|(t, _)| *t == tool) {
            if let Some(text) = args.get(*arg).and_then(Value::as_str) {
                let resolved = self.resolve_read(text)?;
                args[*arg] = Value::String(resolved.to_string_lossy().into_owned());
            }
        }
        for (_, arg) in WRITE_PATH_ARGS.iter().filter(|(t, _)| *t == tool) {
            if let Some(text) = args.get(*arg).and_then(Value::as_str) {
                let resolved = self.resolve_write(text)?;
                if let Some(parent) = resolved.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("{text}: its folder could not be created ({e})"))?;
                }
                args[*arg] = Value::String(resolved.to_string_lossy().into_owned());
            }
        }
        for (_, arg) in WRITE_DIR_ARGS.iter().filter(|(t, _)| *t == tool) {
            if let Some(text) = args.get(*arg).and_then(Value::as_str) {
                let resolved = self.resolve_write(text)?;
                let relative = resolved.strip_prefix(&self.project).map_err(|_| {
                    format!(
                        "{text}: {tool} writes only inside the project folder, so use a folder \
                         under exports/"
                    )
                })?;
                args[*arg] = Value::String(relative.to_string_lossy().into_owned());
            }
        }
        Ok(())
    }
}
