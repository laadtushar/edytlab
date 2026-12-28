//! The Skills editor and the capabilities menu: list, read, write and delete
//! the skill files in `~/.edytlab/skills`, and list what the agent can use.
//!
//! The skill commands read and write files in the user's home directory, and
//! the writes reload the whole library from disk. They take none of the turn
//! locks (only the leaf `skills_dir` and `skills` mutexes, each for an
//! instant); [`list_capabilities`] also takes the dispatcher lock, which a
//! running tool can hold, so every body here runs where it may block.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{lock_std, CommandError};
use crate::host::Host;
use crate::state::Workspace;

/// One skill entry returned by `list_skills` and `list_capabilities`.
/// `trigger` is a short, human-friendly summary (`"always"`,
/// `"keywords: mix, sidechain"`, `"regex"`) so the menu can show
/// users when a skill fires without re-implementing the parser on the
/// TS side.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SkillSummary {
    /// The skill's id: its file name without `.md`.
    pub name: String,
    /// The frontmatter's `description`.
    pub description: String,
    /// When it fires, summarised for the menu.
    pub trigger: String,
    /// `false` when the frontmatter says `enabled: false`.
    pub enabled: bool,
    /// Set only on a file the library could not read: why, without the
    /// file's path. Such a row has no description or trigger and is not a
    /// skill the agent sees (#1368).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub unreadable: Option<String>,
}

/// The skills in the library, refreshed from disk first so new and removed
/// files show without a restart. A reload that fails keeps the library loaded
/// before and is only logged: the list is never an error.
pub fn list_skills(ws: &Workspace, _host: &dyn Host) -> Result<Vec<SkillSummary>, CommandError> {
    if let Err(e) = ws.reload_skills_from_disk() {
        tracing::warn!(error = ?e, "skill reload from disk failed; returning cached library");
    }
    let mut rows = read_skill_summaries(ws);
    rows.extend(read_unreadable_skills(ws));
    Ok(rows)
}

/// The files the loaded library skipped, as [`SkillSummary`] rows with
/// `unreadable` set, so the editor can name each one and say why (#1368).
fn read_unreadable_skills(state: &Workspace) -> Vec<SkillSummary> {
    let handle = state.skills_handle();
    let lib = handle.lock().expect("skill library mutex poisoned");
    lib.skipped()
        .iter()
        .map(|s| SkillSummary {
            name: s.name.clone(),
            description: String::new(),
            trigger: String::new(),
            enabled: false,
            unreadable: Some(s.reason.clone()),
        })
        .collect()
}

/// The loaded library as [`SkillSummary`] rows, without reloading it.
pub fn read_skill_summaries(state: &Workspace) -> Vec<SkillSummary> {
    let handle = state.skills_handle();
    let lib = handle.lock().expect("skill library mutex poisoned");
    lib.skills()
        .iter()
        .map(|s| SkillSummary {
            name: s.name.clone(),
            description: s.description.clone(),
            trigger: trigger_summary(&s.trigger),
            enabled: s.enabled,
            unreadable: None,
        })
        .collect()
}

fn trigger_summary(t: &skills::Trigger) -> String {
    match t {
        skills::Trigger::Always => "always".into(),
        skills::Trigger::Keywords(words) => {
            let preview: Vec<&str> = words.iter().take(4).map(String::as_str).collect();
            let suffix = if words.len() > 4 { ", …" } else { "" };
            format!("keywords: {}{suffix}", preview.join(", "))
        }
        skills::Trigger::Regex(_) => "regex".into(),
    }
}

/// Round-trip shape for the skill editor. Mirrors the on-disk
/// frontmatter + body verbatim so the UI can edit either side. `name`
/// is the canonical id (always the filename stem); the loader rejects
/// a frontmatter `name` that doesn't match, so we keep it implicit on
/// write and let the user rename via the dedicated UI affordance.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SkillContent {
    /// The skill's id: its file name without `.md`.
    pub name: String,
    /// The frontmatter's `description`.
    pub description: String,
    /// `"always"` | `"keywords"` | `"regex"`.
    #[cfg_attr(feature = "ts", ts(type = "\"always\" | \"keywords\" | \"regex\""))]
    pub trigger: String,
    /// The words a `keywords` trigger fires on.
    #[serde(default)]
    pub keywords: Vec<String>,
    /// The expression a `regex` trigger fires on.
    #[serde(default)]
    pub pattern: String,
    /// Whether the skill may fire; absent means `true`.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// The markdown after the frontmatter.
    pub body: String,
}

fn default_true() -> bool {
    true
}

/// The skill `name`, read from its file for the editor.
pub fn read_skill(
    ws: &Workspace,
    _host: &dyn Host,
    name: String,
) -> Result<SkillContent, CommandError> {
    // Before any join (#266). `upsert_skill` and `delete_skill` have
    // always validated; this one did not, and the asymmetry was the
    // defect — `Path::join` with an *absolute* argument discards the
    // base entirely, so `name = "/etc/hosts"` resolved to
    // `/etc/hosts.md`, well outside the skills directory.
    let dir = skills_dir(ws)?;
    let path = skill_path(&dir, &name)?;
    if !path.exists() {
        // The name, not `path.display()`: echoing the resolved absolute
        // path back across the IPC boundary told the caller where the
        // skills directory lives, and confirmed the existence of
        // whatever they aimed at.
        return Err(CommandError::InvalidPath(format!(
            "skill `{name}` not found"
        )));
    }
    let raw = std::fs::read_to_string(&path)?;
    let parsed = parse_skill_file(&raw)?;
    Ok(SkillContent {
        name,
        description: parsed.description,
        trigger: parsed.trigger,
        keywords: parsed.keywords,
        pattern: parsed.pattern,
        enabled: parsed.enabled,
        body: parsed.body,
    })
}

/// Write the skill `name` from the editor's `content`, then reload the
/// library. `name` must equal `content.name`, and the content must be a
/// trigger the loader accepts.
pub fn upsert_skill(
    ws: &Workspace,
    _host: &dyn Host,
    name: String,
    content: SkillContent,
) -> Result<(), CommandError> {
    if name != content.name {
        return Err(CommandError::InvalidSkill(format!(
            "name parameter `{name}` does not match content.name `{}`",
            content.name
        )));
    }
    validate_skill_content(&content)?;
    let dir = skills_dir(ws)?;
    std::fs::create_dir_all(&dir)?;
    let path = skill_path(&dir, &name)?;
    let serialised = serialise_skill_file(&content);

    // Atomic write — tempfile in the same dir, then persist.
    let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
    tmp.write_all(serialised.as_bytes())?;
    tmp.flush()?;
    tmp.persist(&path).map_err(|e| CommandError::Io(e.error))?;

    if let Err(e) = ws.reload_skills_from_disk() {
        // Save succeeded; surface the reload failure so the editor
        // can show the user that the on-disk file looks malformed.
        return Err(CommandError::InvalidSkill(format!(
            "saved but reload failed: {e}"
        )));
    }
    Ok(())
}

/// Delete the skill `name`'s file, if there is one, then reload the library.
pub fn delete_skill(ws: &Workspace, _host: &dyn Host, name: String) -> Result<(), CommandError> {
    let dir = skills_dir(ws)?;
    let path = skill_path(&dir, &name)?;
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    if let Err(e) = ws.reload_skills_from_disk() {
        return Err(CommandError::InvalidSkill(format!(
            "skill `{name}` deleted but reload failed: {e}"
        )));
    }
    Ok(())
}

/// One tool descriptor in the capabilities listing.
///
/// `name` is the canonical tool name (matches the value used in
/// `agent://tool-call` events). `description` is the model-facing
/// description from the Anthropic tool schema, surfaced verbatim so
/// the user sees the same hint the model does. `category` is one of
/// `audio`, `session`, `analysis` — derived from a small name-prefix
/// map so the popover can group tools without the dispatcher having
/// to grow a category field.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CapabilityDescriptor {
    /// The identifier the rest of the system uses for this capability —
    /// what a disabled-list entry has to contain to actually match.
    ///
    /// Separate from `name` because the two differ for MCP tools, and
    /// conflating them made the menu's checkboxes inert: it persisted the
    /// `<server>::<tool>` display name while the tool blacklist is
    /// matched against the dispatcher's mangled `<server>__<tool>` wire
    /// name, so nothing a user disabled was ever filtered.
    pub id: String,
    /// What the user reads. For MCP tools this is the unmangled
    /// `<server>::<tool>`; the wire name is an implementation detail of
    /// the 64-character Anthropic limit and means nothing to a person.
    pub name: String,
    /// The model-facing description, verbatim.
    pub description: String,
    /// The menu group: a tool's category, a skill's trigger summary, or an
    /// MCP tool's server.
    pub category: String,
}

/// What the `+` capabilities menu renders.
///
/// `tools` is the live set of registered built-in tools. The other
/// three arrays are placeholders so the menu can declare future
/// surfaces ("Skills", "Agents", "MCP servers") with empty state
/// today. Shipping them as part of the response keeps the TS shape
/// stable when we wire real implementations in later.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Capabilities {
    /// The registered built-in tools, sorted by name.
    pub tools: Vec<CapabilityDescriptor>,
    /// The skills in the library.
    pub skills: Vec<CapabilityDescriptor>,
    /// Always empty for now.
    pub agents: Vec<CapabilityDescriptor>,
    /// The tools the running MCP servers list.
    pub mcp_servers: Vec<CapabilityDescriptor>,
}

/// Map a tool name to a coarse UI category. Centralised here (and not
/// on the `Tool` trait) so adding a tool does not require touching the
/// trait; new prefixes fall back to "audio" which is what every
/// edit-y tool already lives under.
fn category_for(name: &str) -> &'static str {
    match name {
        "load" | "render_preview" | "render_final" | "add_track" | "remove_track"
        | "reorder_tracks" => "session",
        "transcribe" | "diarize" | "separate_stems" | "analyze_track" | "measure" => "analysis",
        "fork_node" | "apply_diff" | "compare_nodes" | "revert_to" | "name_node" => "history",
        "label" | "find_markers" | "add_markers" | "edit_markers" | "delete_markers"
        | "edit_at_markers" => "annotation",
        _ => "audio",
    }
}

/// What the `+` capabilities menu lists: the registered tools, the skills and
/// the remote MCP tools. Refreshes the skill library from disk first, as
/// [`list_skills`] does, so the two surfaces show the same skills.
pub fn list_capabilities(ws: &Workspace, _host: &dyn Host) -> Result<Capabilities, CommandError> {
    let state = ws;
    // Refresh the skill library before snapshotting, the same way
    // `list_skills` does. Keeps both surfaces consistent — the `+`
    // menu can't show a different skill set than Settings → Skills
    // just because the cached library is older.
    if let Err(e) = state.reload_skills_from_disk() {
        tracing::warn!(error = ?e, "skill reload from disk failed in list_capabilities");
    }
    let dispatcher = lock_std(&state.dispatcher, "dispatcher")?;
    let schemas = dispatcher.tool_schemas();
    let mut tools: Vec<CapabilityDescriptor> = schemas
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|s| {
                    let name = s.get("name")?.as_str()?.to_string();
                    let description = s
                        .get("description")
                        .and_then(|d| d.as_str())
                        .unwrap_or_default()
                        .to_string();
                    let category = category_for(&name).to_string();
                    Some(CapabilityDescriptor {
                        // A built-in tool's dispatcher name is both its
                        // identifier and its label.
                        id: name.clone(),
                        name,
                        description,
                        category,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    // Stable alphabetical order so the menu doesn't reshuffle between
    // launches just because `HashMap` iteration is unspecified.
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    drop(dispatcher);

    // The capabilities menu uses a single `CapabilityDescriptor`
    // shape across all groups. Skills carry a trigger summary as
    // their category so the popover can show users when the skill
    // fires without growing the shape with a new field.
    let skills: Vec<CapabilityDescriptor> = read_skill_summaries(state)
        .into_iter()
        .map(|s| CapabilityDescriptor {
            id: s.name.clone(),
            name: s.name,
            description: s.description,
            category: s.trigger,
        })
        .collect();

    // Remote MCP tools are real capabilities the model can call, so
    // they belong in the menu alongside the built-ins. They are listed
    // under their unmangled `<server>::<tool>` display name — the
    // mangled wire name is an implementation detail of the 64-char
    // Anthropic limit and means nothing to the user.
    let mcp_servers: Vec<CapabilityDescriptor> = state
        .mcp
        .remote_tools()
        .into_iter()
        .map(|t| CapabilityDescriptor {
            id: t.wire_name,
            name: t.display_name,
            description: t.description,
            category: t.server,
        })
        .collect();

    Ok(Capabilities {
        tools,
        skills,
        agents: Vec::new(),
        mcp_servers,
    })
}

fn skills_dir(state: &Workspace) -> Result<PathBuf, CommandError> {
    let dir = state
        .skills_dir
        .lock()
        .map_err(|_| CommandError::Poisoned("skills_dir"))?
        .clone();
    if dir.as_os_str().is_empty() {
        return Err(CommandError::NoSkillsDir);
    }
    Ok(dir)
}

/// Filename-safe identifier: ASCII alphanumeric, dash, underscore.
/// Refusing other characters keeps paths well-behaved on every
/// filesystem and avoids `..`-style escapes since `/` and `\` aren't
/// in the allowed set.
fn validate_skill_name(name: &str) -> Result<(), CommandError> {
    if name.is_empty() || name.len() > 64 {
        return Err(CommandError::InvalidSkill(
            "skill name must be 1-64 characters".into(),
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(CommandError::InvalidSkill(
            "skill name may only contain ASCII letters, digits, dash, or underscore".into(),
        ));
    }
    Ok(())
}

/// Resolve `<dir>/<name>.md`, refusing any name that is not a plain
/// filename-safe identifier.
///
/// The validation and the join belong together (#266). Keeping them
/// apart meant every call site had to remember the rule, and the two
/// read commands did not: `read_skill` and `read_agent_profile` joined
/// straight from the IPC parameter while their write and delete
/// siblings validated. `Path::join` with an *absolute* argument
/// discards the base entirely, so `"/etc/hosts"` resolved to
/// `/etc/hosts.md` rather than to anything under `dir`.
pub fn skill_path(dir: &Path, name: &str) -> Result<PathBuf, CommandError> {
    validate_skill_name(name)?;
    Ok(dir.join(format!("{name}.md")))
}

fn validate_skill_content(content: &SkillContent) -> Result<(), CommandError> {
    match content.trigger.as_str() {
        "always" => {}
        "keywords" => {
            if content.keywords.is_empty() {
                return Err(CommandError::InvalidSkill(
                    "trigger=keywords requires at least one keyword".into(),
                ));
            }
        }
        "regex" => {
            if content.pattern.trim().is_empty() {
                return Err(CommandError::InvalidSkill(
                    "trigger=regex requires a non-empty pattern".into(),
                ));
            }
            // Cheap syntactic validation so the editor surfaces bad
            // regexes immediately rather than at next agent turn.
            regex::Regex::new(&content.pattern).map_err(|e| {
                CommandError::InvalidSkill(format!("regex pattern is invalid: {e}"))
            })?;
        }
        other => {
            return Err(CommandError::InvalidSkill(format!(
                "unknown trigger `{other}` (expected always|keywords|regex)"
            )))
        }
    }
    Ok(())
}

/// Serialise a `SkillContent` back to the on-disk markdown format.
/// The schema mirrors what `crates/skills` parses; we deliberately
/// omit empty optional fields so files written from the editor look
/// the same as files a user would hand-write.
fn serialise_skill_file(c: &SkillContent) -> String {
    let mut out = String::from("---\n");
    out.push_str(&format!(
        "description: {}\n",
        quote_if_needed(&c.description)
    ));
    out.push_str(&format!("trigger: {}\n", c.trigger));
    if c.trigger == "keywords" && !c.keywords.is_empty() {
        let inner: Vec<String> = c
            .keywords
            .iter()
            .map(|k| quote_if_needed(k.trim()))
            .collect();
        out.push_str(&format!("keywords: [{}]\n", inner.join(", ")));
    }
    if c.trigger == "regex" && !c.pattern.is_empty() {
        out.push_str(&format!("pattern: {}\n", quote_if_needed(&c.pattern)));
    }
    if !c.enabled {
        out.push_str("enabled: false\n");
    }
    out.push_str("---\n");
    out.push_str(&c.body);
    if !c.body.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Quote a scalar when it contains characters the loader would parse
/// specially (`:`, `,`, `[`, `]`, leading/trailing whitespace). The
/// loader accepts both quoted and unquoted forms, so quoting is a
/// safety convenience.
pub fn quote_if_needed(s: &str) -> String {
    let trimmed = s.trim();
    let needs = trimmed != s
        || trimmed.is_empty()
        || trimmed.contains([':', ',', '[', ']', '#'])
        || trimmed.starts_with('"')
        || trimmed.starts_with('\'');
    if needs {
        let escaped = trimmed.replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        trimmed.to_string()
    }
}

/// Loosely parse a skill file into the editor's flat shape. Mirrors
/// the loader rules in `crates/skills` but keeps the legible fallback
/// strings the UI wants (e.g. `enabled` defaults to `true`).
fn parse_skill_file(raw: &str) -> Result<ParsedSkillFile, CommandError> {
    let body_start = raw
        .strip_prefix("---\n")
        .or_else(|| raw.strip_prefix("---\r\n"))
        .ok_or_else(|| CommandError::InvalidSkill("missing frontmatter delimiters".into()))?;
    let end = body_start.find("\n---").ok_or_else(|| {
        CommandError::InvalidSkill("missing frontmatter closing delimiter".into())
    })?;
    let fm = &body_start[..end];
    let body = body_start[end + "\n---".len()..]
        .trim_start_matches('\r')
        .trim_start_matches('\n')
        .to_string();

    let mut out = ParsedSkillFile {
        description: String::new(),
        trigger: "always".into(),
        keywords: Vec::new(),
        pattern: String::new(),
        enabled: true,
        body,
    };
    for line in fm.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (k, v) = match line.split_once(':') {
            Some(kv) => kv,
            None => continue,
        };
        let k = k.trim();
        let v = strip_quotes(v.trim());
        match k {
            "description" => out.description = v.to_string(),
            "trigger" => out.trigger = v.to_string(),
            "pattern" => out.pattern = v.to_string(),
            "enabled" => out.enabled = v == "true",
            "keywords" => {
                if let Some(arr) = v.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                    out.keywords = split_array_items(arr);
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

struct ParsedSkillFile {
    description: String,
    trigger: String,
    keywords: Vec<String>,
    pattern: String,
    enabled: bool,
    body: String,
}

/// `s` trimmed, without one pair of matching outer `"` or `'` quotes.
pub fn strip_quotes(s: &str) -> &str {
    let s = s.trim();
    if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

/// Quote-aware split of an inline-array body (the part between the
/// outer `[` and `]`). Commas inside `"…"` or `'…'` literals are
/// preserved so a keyword like `"two,three"` survives the round trip.
/// Each returned item is `strip_quotes`-d and trimmed; empty items
/// are dropped.
pub fn split_array_items(inner: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    for ch in inner.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quote.is_some() {
            // Preserve the backslash so `strip_quotes` sees the
            // original `\"` sequence; the consumer can de-escape if
            // it cares.
            current.push(ch);
            escaped = true;
            continue;
        }
        match in_quote {
            Some(q) if ch == q => {
                current.push(ch);
                in_quote = None;
            }
            Some(_) => current.push(ch),
            None => {
                if ch == '"' || ch == '\'' {
                    in_quote = Some(ch);
                    current.push(ch);
                } else if ch == ',' {
                    let item = strip_quotes(current.trim()).to_string();
                    if !item.is_empty() {
                        out.push(item);
                    }
                    current.clear();
                } else {
                    current.push(ch);
                }
            }
        }
    }
    let item = strip_quotes(current.trim()).to_string();
    if !item.is_empty() {
        out.push(item);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::test_support::CollectingHost;

    /// A workspace whose skills directory is an empty temporary folder.
    fn with_skills_dir() -> (tempfile::TempDir, Workspace) {
        let dir = tempfile::tempdir().expect("tempdir");
        let ws = Workspace::new();
        ws.install_skill_library(dir.path().to_path_buf());
        (dir, ws)
    }

    fn content(name: &str) -> SkillContent {
        SkillContent {
            name: name.into(),
            description: "Mix: a, b".into(),
            trigger: "keywords".into(),
            keywords: vec!["mix".into(), "two,three".into()],
            pattern: String::new(),
            enabled: true,
            body: "Do the thing.".into(),
        }
    }

    #[test]
    fn a_skill_written_is_listed_read_back_and_deleted() {
        let (dir, ws) = with_skills_dir();
        let host = CollectingHost::default();
        upsert_skill(&ws, &host, "mixer".into(), content("mixer")).expect("upsert");
        assert!(dir.path().join("mixer.md").exists());

        let listed = list_skills(&ws, &host).expect("list");
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!(listed[0].name, "mixer");
        assert!(
            listed[0].trigger.starts_with("keywords: mix"),
            "{}",
            listed[0].trigger
        );

        let read = read_skill(&ws, &host, "mixer".into()).expect("read");
        assert_eq!(read.description, "Mix: a, b");
        assert_eq!(read.keywords, ["mix", "two,three"]);
        assert_eq!(read.body, "Do the thing.\n");

        delete_skill(&ws, &host, "mixer".into()).expect("delete");
        assert!(list_skills(&ws, &host).expect("list").is_empty());
    }

    #[test]
    fn a_file_broken_by_hand_is_listed_as_unreadable_with_why() {
        let (dir, ws) = with_skills_dir();
        let host = CollectingHost::default();
        upsert_skill(&ws, &host, "mixer".into(), content("mixer")).expect("upsert");
        std::fs::write(dir.path().join("my notes.md"), "no frontmatter").unwrap();

        let listed = list_skills(&ws, &host).expect("list");
        let names: Vec<_> = listed
            .iter()
            .map(|s| (s.name.as_str(), s.unreadable.as_deref()))
            .collect();
        assert_eq!(
            names,
            [
                ("mixer", None),
                ("my notes", Some("missing `---` frontmatter delimiters"))
            ]
        );
        // The agent's capability list does not offer it.
        assert!(read_skill_summaries(&ws)
            .iter()
            .all(|s| s.name != "my notes"));
        // Only the broken row says `unreadable` on the wire.
        let wire = serde_json::to_value(&listed).unwrap();
        assert!(wire[0].get("unreadable").is_none(), "{wire}");
        assert!(!wire[1]["unreadable"]
            .as_str()
            .unwrap()
            .contains(&*dir.path().to_string_lossy()));
        // A stem outside the skill-name rule is listed but cannot be
        // deleted here; the editor offers no Delete for it (`DELETABLE_NAME`
        // in SkillsEditor.tsx mirrors this rule).
        assert!(delete_skill(&ws, &host, "my notes".into()).is_err());
        assert!(dir.path().join("my notes.md").exists());
        std::fs::write(dir.path().join("my-notes.md"), "no frontmatter").unwrap();
        delete_skill(&ws, &host, "my-notes".into()).expect("a valid stem deletes");
        assert!(!dir.path().join("my-notes.md").exists());
    }

    #[test]
    fn a_name_that_is_not_the_contents_name_is_refused() {
        let (_dir, ws) = with_skills_dir();
        let err = upsert_skill(&ws, &CollectingHost::default(), "a".into(), content("b"))
            .expect_err("mismatch");
        assert!(matches!(err, CommandError::InvalidSkill(_)), "{err}");
    }

    #[test]
    fn a_missing_skill_names_itself_not_its_path() {
        let (dir, ws) = with_skills_dir();
        let err = read_skill(&ws, &CollectingHost::default(), "nope".into()).expect_err("missing");
        let text = err.to_string();
        assert!(text.contains("`nope`"), "{text}");
        assert!(!text.contains(&*dir.path().to_string_lossy()), "{text}");
    }

    #[test]
    fn no_skills_directory_is_its_own_error() {
        let err = read_skill(&Workspace::new(), &CollectingHost::default(), "a".into())
            .expect_err("no dir");
        assert!(matches!(err, CommandError::NoSkillsDir), "{err}");
    }

    #[test]
    fn a_bad_regex_is_refused_before_anything_is_written() {
        let (dir, ws) = with_skills_dir();
        let mut c = content("re");
        c.trigger = "regex".into();
        c.pattern = "(".into();
        let err = upsert_skill(&ws, &CollectingHost::default(), "re".into(), c).expect_err("regex");
        assert!(
            err.to_string().contains("regex pattern is invalid"),
            "{err}"
        );
        assert!(!dir.path().join("re.md").exists());
    }

    /// The names `upsert_skill` and `delete_skill` always rejected, and
    /// `read_skill` did not until #266.
    ///
    /// `/etc/hosts` is the one that matters most and is the least
    /// obvious: `Path::join` with an absolute argument *discards the
    /// base*, so this never resolved under the skills directory at all.
    /// `..` traversal is the familiar case; both are refused by the
    /// same character rule, since `/` and `\\` are not in the allowed
    /// set.
    #[test]
    fn skill_path_refuses_names_that_escape_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "../x",
            "../../Documents/notes",
            "/etc/hosts",
            "..\\x",
            "a/b",
            "",
        ] {
            assert!(
                skill_path(dir.path(), name).is_err(),
                "skill_path accepted `{name}`, which does not resolve \
                 inside the skills directory"
            );
        }
    }

    /// The rejection has to be the *escape*, not the join — an ordinary
    /// name must still resolve, and resolve inside the directory.
    #[test]
    fn a_valid_name_resolves_inside_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = skill_path(dir.path(), "my-skill_2").expect("valid name");
        assert_eq!(path, dir.path().join("my-skill_2.md"));
        assert!(path.starts_with(dir.path()));
    }

    /// Why the helper exists rather than a convention to call the
    /// validator first: without it, the join silently leaves the base.
    #[test]
    fn an_unvalidated_join_would_leave_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        let unchecked = dir.path().join(format!("{}.md", "/etc/hosts"));
        assert!(
            !unchecked.starts_with(dir.path()),
            "this test encodes the reason for skill_path; if an absolute \
             join now stays under the base, the helper's rationale has \
             changed"
        );
    }

    #[test]
    fn split_array_items_basic() {
        assert_eq!(
            split_array_items("a, b, c"),
            vec!["a".to_string(), "b".into(), "c".into()]
        );
    }

    #[test]
    fn split_array_items_preserves_quoted_commas() {
        assert_eq!(
            split_array_items("one, \"two,three\", four"),
            vec!["one".to_string(), "two,three".into(), "four".into()]
        );
    }

    #[test]
    fn split_array_items_drops_empties() {
        assert_eq!(split_array_items(",,  a , ,"), vec!["a".to_string()]);
    }

    #[test]
    fn list_capabilities_returns_built_in_tools() {
        let state = Workspace::new();
        let dispatcher = state.dispatcher.lock().unwrap();
        let schemas = dispatcher.tool_schemas();
        drop(dispatcher);

        // Sanity: the dispatcher exposes at least the tools the user
        // sees on day one — `load`, `gain`, and `render_preview` are
        // load-bearing for the rest of the chat-UI work.
        let names: Vec<&str> = schemas
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|s| s.get("name").and_then(|v| v.as_str()))
            .collect();
        assert!(names.contains(&"load"), "missing load tool");
        assert!(names.contains(&"gain"), "missing gain tool");
        assert!(
            names.contains(&"render_preview"),
            "missing render_preview tool"
        );

        // Category map covers the names we explicitly group.
        assert_eq!(super::category_for("load"), "session");
        assert_eq!(super::category_for("reorder_tracks"), "session");
        assert_eq!(super::category_for("transcribe"), "analysis");
        assert_eq!(super::category_for("diarize"), "analysis");
        assert_eq!(super::category_for("fork_node"), "history");
        assert_eq!(super::category_for("label"), "annotation");
        // Anything unmapped lands in `audio` so new tools render without
        // a code change to `category_for`.
        assert_eq!(super::category_for("some_future_tool"), "audio");
    }

    #[test]
    fn list_capabilities_lists_the_tools_sorted_and_the_skills() {
        let (_dir, ws) = with_skills_dir();
        let host = CollectingHost::default();
        upsert_skill(&ws, &host, "mixer".into(), content("mixer")).expect("upsert");
        let caps = list_capabilities(&ws, &host).expect("caps");
        let names: Vec<&str> = caps.tools.iter().map(|t| t.name.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted);
        assert!(names.contains(&"load"));
        assert_eq!(caps.skills.len(), 1);
        assert_eq!(caps.skills[0].id, "mixer");
        assert!(caps.agents.is_empty());
    }

    /// The registry reads the frontend's JSON as Tauri does: `content` is the
    /// editor's shape, and the reply is the body's result.
    #[tokio::test]
    async fn the_registry_reaches_the_skill_bodies_as_tauri_does() {
        use std::sync::Arc;

        use serde_json::{json, Value};

        use crate::registry::call;

        let (_dir, ws) = with_skills_dir();
        let host: Arc<dyn Host> = Arc::new(CollectingHost::default());
        let saved = call(
            "upsert_skill",
            ws.clone(),
            Arc::clone(&host),
            json!({"name": "mixer", "content": {
                "name": "mixer", "description": "d", "trigger": "always", "body": "b"
            }}),
        )
        .await
        .expect("upsert_skill");
        assert_eq!(saved, Value::Null);

        let read = call(
            "read_skill",
            ws.clone(),
            Arc::clone(&host),
            json!({"name": "mixer"}),
        )
        .await
        .expect("read_skill");
        assert_eq!(read["enabled"], json!(true), "an absent `enabled` is true");
        assert_eq!(read["trigger"], json!("always"));

        let caps = call(
            "list_capabilities",
            ws.clone(),
            Arc::clone(&host),
            Value::Null,
        )
        .await
        .expect("list_capabilities");
        assert_eq!(caps["skills"][0]["id"], json!("mixer"));
        assert!(
            caps["mcp_servers"].is_array(),
            "snake case, as the window reads it"
        );

        call(
            "delete_skill",
            ws.clone(),
            Arc::clone(&host),
            json!({"name": "mixer"}),
        )
        .await
        .expect("delete_skill");
        let listed = call("list_skills", ws, host, json!({}))
            .await
            .expect("list_skills");
        assert_eq!(listed, json!([]));
    }
}
