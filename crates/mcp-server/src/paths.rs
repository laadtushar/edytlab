//! The one place a path argument is resolved before dispatch (ADR 0010,
//! section 3). Stage 1 resolves reads only: the project root plus the roots
//! named with `--import-dir`.
//!
//! A path is canonicalised, so `..` and a symlink out are judged by where
//! they land and never by how they are spelled (the lesson of #653 and
//! `FolderId`), and a result outside every root is refused.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// `(tool, argument)` pairs that name a file the tool reads. A table and not a
/// scan of argument names at run time; `tests/tiers.rs` walks the schemas of
/// the served tools and fails when a string argument that looks like a path is
/// missing from here.
pub const READ_PATH_ARGS: [(&str, &str); 2] = [("analyze_track", "path"), ("diarize", "path")];

/// The roots a read may land in.
#[derive(Debug, Clone)]
pub struct Roots {
    project: PathBuf,
    roots: Vec<PathBuf>,
}

impl Roots {
    /// `project` and each of `import_dirs` must exist; they are canonicalised
    /// here so a later comparison is between real paths.
    pub fn new(project: &Path, import_dirs: &[PathBuf]) -> Result<Self, String> {
        let canon = |p: &Path, what: &str| {
            p.canonicalize()
                .map_err(|e| format!("{what} {} cannot be read: {e}", p.display()))
        };
        let project = canon(project, "the project folder")?;
        let mut roots = vec![project.clone()];
        for dir in import_dirs {
            roots.push(canon(dir, "the --import-dir")?);
        }
        Ok(Self { project, roots })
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

    /// Rewrite every path argument of `tool` in `args` to its resolved
    /// absolute path, or refuse with the reason for the model to read.
    pub fn resolve_args(&self, tool: &str, args: &mut Value) -> Result<(), String> {
        for (_, arg) in READ_PATH_ARGS.iter().filter(|(t, _)| *t == tool) {
            let Some(value) = args.get_mut(*arg) else {
                continue;
            };
            let Some(text) = value.as_str() else {
                continue;
            };
            let resolved = self.resolve_read(text)?;
            *value = Value::String(resolved.to_string_lossy().into_owned());
        }
        Ok(())
    }
}
