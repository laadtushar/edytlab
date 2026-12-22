//! The rule for a name a person or the agent gives something: a track, a
//! bus, a project. A name is only a label and never reaches a path, but
//! every later answer and event carries it back to the window, so it is
//! kept to one short line (#1264).

/// The longest track, bus or project name kept, in characters: the web's
/// rule for a new project's name (`web_server::projects`).
pub const MAX_NAME_CHARS: usize = 120;

/// `value` if it is at most `max` characters long with no control
/// characters; otherwise the error, naming `what` ("the track name").
pub fn checked_line(what: &str, value: &str, max: usize) -> Result<String, String> {
    if value.chars().count() > max {
        return Err(format!("{what} is longer than {max} characters"));
    }
    if value.chars().any(char::is_control) {
        return Err(format!("{what} cannot hold control characters"));
    }
    Ok(value.to_string())
}

/// `value` trimmed, if what is left is 1 to [`MAX_NAME_CHARS`] characters
/// with no control characters; otherwise the error, naming `what`.
pub fn checked_name(what: &str, value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(format!("{what} cannot be empty"));
    }
    checked_line(what, value, MAX_NAME_CHARS)
}

/// `value` exactly as given, if it is not blank and is at most
/// [`MAX_NAME_CHARS`] characters with no control characters, spaces
/// included. For a name that is matched by its exact spelling later (a
/// bus, a speaker), so it is checked without being trimmed.
pub fn checked_exact(what: &str, value: &str) -> Result<String, String> {
    if value.trim().is_empty() {
        return Err(format!("{what} cannot be empty"));
    }
    checked_line(what, value, MAX_NAME_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exact_name_counts_and_checks_its_spaces_too() {
        assert_eq!(checked_exact("n", " Reverb ").unwrap(), " Reverb ");
        assert!(checked_exact("n", "Reverb\n").is_err());
        assert!(checked_exact("n", "\tReverb").is_err());
        assert!(checked_exact("n", &format!("x{}", " ".repeat(MAX_NAME_CHARS))).is_err());
        assert!(checked_exact("n", "   ").is_err());
    }

    #[test]
    fn a_name_is_trimmed_and_unicode_passes() {
        assert_eq!(
            checked_name("the track name", "  Vocals — ディレイ  ").unwrap(),
            "Vocals — ディレイ"
        );
        assert!(checked_name("the track name", &"é".repeat(MAX_NAME_CHARS)).is_ok());
    }

    #[test]
    fn a_name_over_the_cap_is_refused() {
        let err = checked_name("the track name", &"x".repeat(MAX_NAME_CHARS + 1)).unwrap_err();
        assert_eq!(err, "the track name is longer than 120 characters");
    }

    #[test]
    fn control_characters_are_refused() {
        for bad in ["a\u{0}b", "line\nbreak", "tab\there", "esc\u{1b}[31m"] {
            let err = checked_name("the track name", bad).unwrap_err();
            assert_eq!(
                err, "the track name cannot hold control characters",
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_blank_name_is_refused() {
        assert_eq!(
            checked_name("the bus name", " \t ").unwrap_err(),
            "the bus name cannot be empty"
        );
    }
}
