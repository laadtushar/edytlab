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
///
/// `transcribe` is served only by the web server (`tiers::WEB_EXTRA`); the entry is inert in
/// `edytlab-mcp`, which does not serve it.
pub const READ_PATH_ARGS: [(&str, &str); 6] = [
    ("analyze_track", "path"),
    ("diarize", "path"),
    ("load", "path"),
    ("punch_in", "take_path"),
    ("separate_stems", "path"),
    ("transcribe", "path"),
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

/// Whether `path` is spelled as a folder: it ends in a separator of either platform, or in a
/// `.` component. A file argument spelled that way is refused before it is resolved, because
/// the platforms disagree about it: Linux will not resolve `take.wav/` (`ENOTDIR`), while
/// macOS resolves it to `take.wav` itself, so a check that canonicalises would pass on one
/// and fail on the other (found by the macOS leg of PR 1265).
pub fn spelled_as_folder(path: &str) -> bool {
    path.ends_with(['/', '\\']) || path.ends_with("/.") || path.ends_with("\\.")
}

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
        if spelled_as_folder(path) {
            return Err(format!("{path}: names a folder, not a file"));
        }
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
                if spelled_as_folder(text) {
                    return Err(format!("{text}: names a folder, not a file"));
                }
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

/// The folder of a user's folder that holds their projects, one folder each (ADR 0013 §4).
pub const PROJECTS_DIR: &str = "p";

/// What a dispatcher holds to confine every call it runs (ADR 0013 §7, mechanism 2): on the
/// server, each workspace's dispatcher has one, so the agent's tools reach only that user's
/// files. The desktop, the CLI and `edytlab-mcp` set none and run as before (the MCP server
/// resolves its arguments itself, before dispatch).
///
/// It holds no project. Every call is judged against the project of the store the call runs
/// on, read at the call, so opening another project moves the roots with it and nothing can
/// go stale. That project must itself be one of the user's projects, `<jail>/p/<name>`: a store
/// opened anywhere else gets every path argument refused.
#[derive(Debug, Clone)]
pub struct Guard {
    jail: PathBuf,
    read_dirs: Vec<PathBuf>,
}

impl Guard {
    /// A guard for a user whose folder is `jail`, which must exist. `read_subdirs` are more
    /// folders of the jail a read may land in (the user's staged uploads), named relative to
    /// it by plain names; one that does not exist yet is skipped until it does.
    pub fn new(jail: &Path, read_subdirs: &[&str]) -> Result<Self, String> {
        let jail = jail
            .canonicalize()
            .map_err(|e| format!("the user's folder {} cannot be read: {e}", jail.display()))?;
        let mut read_dirs = Vec::new();
        for sub in read_subdirs {
            let plain = !sub.is_empty()
                && Path::new(sub)
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)));
            if !plain {
                return Err(format!("{sub}: not a folder name inside the user's folder"));
            }
            read_dirs.push(jail.join(sub));
        }
        Ok(Self { jail, read_dirs })
    }

    /// The user's folder, canonical.
    pub fn jail(&self) -> &Path {
        &self.jail
    }

    /// The roots of a call on the store whose project is `project`: the project and each
    /// read folder that exists, all inside the jail.
    ///
    /// The project must be exactly `<jail>/p/<name>` (ADR 0013 §4's layout): not the jail
    /// itself, and not a folder elsewhere in it, so a project can never hold the user's
    /// `cfg/` (settings, `mcp.json`, secrets) or `uploads/` as its own files.
    fn roots(&self, project: &Path) -> Result<Roots, String> {
        const OUTSIDE: &str =
            "this project is not in your folder, so no file can be read or written for it";
        let project = project.canonicalize().map_err(|_| OUTSIDE.to_string())?;
        let in_projects = project.parent() == Some(self.jail.join(PROJECTS_DIR).as_path())
            && project.file_name().is_some();
        if !in_projects {
            return Err(OUTSIDE.to_string());
        }
        let mut read_dirs = Vec::new();
        for dir in &self.read_dirs {
            match dir.canonicalize() {
                Ok(real) if real.starts_with(&self.jail) => read_dirs.push(real),
                // A symlink planted to point a read folder out of the jail.
                Ok(_) => return Err(OUTSIDE.to_string()),
                Err(_) => {} // not made yet: nothing to read there
            }
        }
        Roots::new(&project, &read_dirs, &[])
    }

    /// Resolve every path argument of `tool` in `args` in place ([`Roots::resolve_args`]),
    /// or the reason for the model to read. `project` is the project of the store the call
    /// runs on, unless a replay is in progress ([`replaying`]): then it is the project the
    /// replay rebuilds.
    pub fn resolve(&self, tool: &str, args: &mut Value, project: &Path) -> Result<(), String> {
        let project = REPLAYING
            .with(|r| r.borrow().clone())
            .unwrap_or_else(|| project.to_path_buf());
        self.roots(&project)?.resolve_args(tool, args)
    }
}

thread_local! {
    static CURRENT: std::cell::RefCell<Option<std::sync::Arc<Guard>>> =
        const { std::cell::RefCell::new(None) };
    static REPLAYING: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` with `guard` as this thread's guard: a dispatcher that has none of its own (one a
/// tool builds to run others, as `rederive` does) confines its calls with it. The dispatcher
/// that has a guard runs each tool inside this, so a nested call cannot step outside what
/// the outer one was allowed (the shape of #238's `allowed_tools`, carried the way
/// `progress::scoped` carries a workspace's progress).
///
/// Nests, and the guard before is restored afterwards, also on a panic. Thread-local, so
/// sound only while a tool runs the tools it runs on its own thread: `batch_apply`,
/// `apply_recipe` and `rederive` do, and the server registers neither of the first two.
pub fn scoped<R>(guard: &std::sync::Arc<Guard>, f: impl FnOnce() -> R) -> R {
    let previous = CURRENT.with(|c| c.borrow_mut().replace(std::sync::Arc::clone(guard)));
    let _restore = Restore(Some(previous));
    f()
}

/// The guard of the innermost [`scoped`] call on this thread, if any.
pub fn current() -> Option<std::sync::Arc<Guard>> {
    CURRENT.with(|c| c.borrow().clone())
}

struct Restore(Option<Option<std::sync::Arc<Guard>>>);

impl Drop for Restore {
    fn drop(&mut self) {
        if let Some(previous) = self.0.take() {
            CURRENT.with(|c| *c.borrow_mut() = previous);
        }
    }
}

/// Run `f`, a replay of `project`'s recorded history into a scratch project
/// (`rederive::replay`), with the guard judging paths against `project`, not the scratch
/// folder, which is outside every user's folder. Paths the history recorded were resolved
/// when they were recorded; this checks them again, against the project they belong to.
pub fn replaying<R>(project: &Path, f: impl FnOnce() -> R) -> R {
    struct Back(Option<PathBuf>);
    impl Drop for Back {
        fn drop(&mut self) {
            let previous = self.0.take();
            REPLAYING.with(|r| *r.borrow_mut() = previous);
        }
    }
    let previous = REPLAYING.with(|r| r.borrow_mut().replace(project.to_path_buf()));
    let _back = Back(previous);
    f()
}
