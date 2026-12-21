//! The registry a server calls commands through holds the desktop's commands
//! and no others, and a command whose body moved takes the same arguments on
//! both sides (ADR 0013, §2 and §9 row 1).
//!
//! The desktop reaches a command through `generate_handler!` in `lib.rs`; a
//! hosted server looks it up in `app_core::registry`. A command added to one
//! list and not the other would work on one side only, so the names are
//! compared here. For a command whose body is in `app_core::commands`, the
//! registry reads the arguments by the names it lists, and the frontend sends
//! the names the desktop's `#[tauri::command]` takes; if they differed, the
//! same `invoke` call would work on the desktop and fail on the web. So those
//! are compared too, and the desktop command must hand them to that body.
//!
//! The source is read rather than the macro's output because
//! `generate_handler!` leaves no list to ask at run time.

use std::collections::BTreeSet;
use std::path::PathBuf;

use app_core::registry::{self, Body};

fn src() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")
}

/// The names in `generate_handler![..]` in `lib.rs`, in order.
fn handler_names() -> Vec<String> {
    let lib = std::fs::read_to_string(src().join("lib.rs")).expect("lib.rs");
    let start = lib
        .find("generate_handler![")
        .expect("lib.rs has a generate_handler! list")
        + "generate_handler![".len();
    let end = start + lib[start..].find(']').expect("the list ends");
    lib[start..end]
        .split(',')
        .map(|n| n.trim().rsplit("::").next().unwrap_or_default().to_owned())
        .filter(|n| !n.is_empty())
        .collect()
}

/// Every `.rs` file under `src/commands/`, as one string each.
fn command_sources() -> Vec<String> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(src().join("commands")).expect("commands") {
        let path = entry.expect("entry").path();
        if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(
                std::fs::read_to_string(&path)
                    .expect("read")
                    .replace("\r\n", "\n"),
            );
        }
    }
    out
}

/// The parameter list and the body of the `#[tauri::command]` named `name`.
fn command(sources: &[String], name: &str) -> Option<(String, String)> {
    for src in sources {
        let mut rest = src.as_str();
        while let Some(at) = rest.find("#[tauri::command") {
            let after = &rest[at..];
            let sig = after.find("fn ").expect("a command is a fn");
            let named = after[sig..].strip_prefix(&format!("fn {name}"));
            if let Some(named) = named.filter(|n| n.starts_with('(') || n.starts_with('<')) {
                // Past any generics: `fn name<R: Runtime>(`.
                let open =
                    after.len() - named.len() + named.find('(').expect("a parameter list") + 1;
                let close = open + closing(&after[open..]);
                let body_end = after.find("\n}\n").unwrap_or(after.len());
                return Some((
                    after[open..close].to_owned(),
                    after[close..body_end].to_owned(),
                ));
            }
            rest = &after[sig..];
        }
    }
    None
}

/// Where the parameter list that starts at `text` (just after its `(`) ends.
fn closing(text: &str) -> usize {
    let mut depth = 0i32;
    for (i, c) in text.char_indices() {
        match c {
            '(' | '<' | '[' => depth += 1,
            ')' if depth == 0 => return i,
            ')' | '>' | ']' => depth -= 1,
            _ => {}
        }
    }
    panic!("a parameter list does not end")
}

/// The names of the parameters the frontend sends: every one but what Tauri
/// injects (the state, the app handle, the window).
fn sent_params(params: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    for c in params.chars().chain(std::iter::once(',')) {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                if let Some((name, ty)) = current.split_once(':') {
                    let injected = ["State<", "AppHandle", "Window"]
                        .iter()
                        .any(|t| ty.contains(t));
                    if !injected {
                        out.push(name.trim().trim_start_matches("mut ").to_owned());
                    }
                }
                current.clear();
                continue;
            }
            _ => {}
        }
        current.push(c);
    }
    out
}

#[test]
fn the_registry_holds_the_desktops_commands_and_no_others() {
    let handlers = handler_names();
    assert!(
        handlers.len() > 100,
        "found only {} names in generate_handler!; the scan is broken",
        handlers.len()
    );
    let desktop: BTreeSet<&str> = handlers.iter().map(String::as_str).collect();
    assert_eq!(
        desktop.len(),
        handlers.len(),
        "generate_handler! names a command twice"
    );
    let registry: BTreeSet<&str> = registry::commands().iter().map(|c| c.name).collect();

    let only_desktop: Vec<_> = desktop.difference(&registry).collect();
    let only_registry: Vec<_> = registry.difference(&desktop).collect();
    assert!(
        only_desktop.is_empty() && only_registry.is_empty(),
        "generate_handler! and app_core::registry differ. Only in generate_handler!: \
         {only_desktop:?} (add each to `COMMANDS` in crates/app-core/src/registry.rs, \
         `not_moved!` until its body moves). Only in the registry: {only_registry:?}."
    );
}

#[test]
fn a_moved_command_takes_the_same_arguments_on_both_sides() {
    let sources = command_sources();
    let mut moved = 0;
    for c in registry::commands() {
        if !matches!(c.body, Body::Blocking(_)) {
            continue;
        }
        moved += 1;
        let (params, body) = command(&sources, c.name)
            .unwrap_or_else(|| panic!("no #[tauri::command] named `{}`", c.name));
        let desktop = sent_params(&params);
        assert_eq!(
            desktop, c.args,
            "`{}` takes {desktop:?} on the desktop and {:?} in the registry; the \
             frontend sends one set of names",
            c.name, c.args
        );
        let compact: String = body.split_whitespace().collect();
        assert!(
            compact.contains(&format!("{}(state,&host", c.name)),
            "the desktop's `{}` does not hand its arguments to the body in \
             app_core::commands: {body}",
            c.name
        );
    }
    assert!(moved > 0, "no moved command found; the scan is broken");
}

/// The parser has to see through generics, or every `State<'_, Workspace>`
/// would split in two.
#[test]
fn the_parameter_scan_skips_what_tauri_injects() {
    assert_eq!(
        sent_params(
            "\n    app: AppHandle,\n    state: State<'_, Workspace>,\n    id: String,\n    \
             name: Option<String>,\n    pair: (f64, f64),\n"
        ),
        ["id", "name", "pair"]
    );
    assert!(sent_params("state: State<'_, Workspace>").is_empty());
}
