//! Prompts: the skills in the user's skills folder (ADR 0010, "Prompts").
//!
//! The server carries no skill text. Each list and get loads the folder
//! with [`skills::SkillLibrary::load_from`], as the window's agent does, so
//! a skill the user edits or adds is served at once and the bundled ones
//! (installed there by the app, `bundled_skills.rs`) are served as the app
//! last wrote them. A folder that is absent (the window never ran) serves no
//! prompts. A skill the user has switched off (`enabled: false`) is not
//! served, as the agent does not apply it.

use std::path::{Path, PathBuf};

use rmcp::model::{ContentBlock, Prompt, PromptMessage, Role};
use skills::SkillLibrary;

/// `~/.edytlab/skills/`, where the window keeps them. The home folder is
/// the platform's (`HOME`, `USERPROFILE`), as the window's.
pub fn default_dir() -> Option<PathBuf> {
    std::env::home_dir().map(|h| h.join(".edytlab").join("skills"))
}

fn load(dir: Option<&Path>) -> Option<SkillLibrary> {
    let dir = dir?;
    match SkillLibrary::load_from(dir) {
        Ok(library) => Some(library),
        Err(e) => {
            eprintln!("edytlab-mcp: the skills folder could not be read: {e}");
            None
        }
    }
}

/// One prompt per enabled skill, by name.
pub fn list(dir: Option<&Path>) -> Vec<Prompt> {
    let Some(library) = load(dir) else {
        return Vec::new();
    };
    library
        .skills()
        .iter()
        .filter(|s| s.enabled)
        .map(|s| Prompt::new(s.name.clone(), Some(s.description.clone()), None))
        .collect()
}

/// The skill `name` as one user message holding its text, and its
/// description; `None` for a name no enabled skill has.
pub fn get(dir: Option<&Path>, name: &str) -> Option<(String, PromptMessage)> {
    let library = load(dir)?;
    let skill = library
        .skills()
        .iter()
        .find(|s| s.enabled && s.name == name)?;
    Some((
        skill.description.clone(),
        PromptMessage::new(Role::User, ContentBlock::text(skill.body.clone())),
    ))
}
