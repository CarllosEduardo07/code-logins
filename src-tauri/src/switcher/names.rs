//! Which emails and names an account may be registered under.

use super::error::SwitchError;
use super::manage::MAX_ALIAS_CHARS;

/// Longest email accepted, in bytes. It is part of the names of the account's
/// files, and a file name ends at 255 with our own parts around it.
const MAX_EMAIL_BYTES: usize = 180;

/// Refuse an email that can't be part of a file name on every system. It can
/// come from a form, from Claude Code's settings or from the network.
pub(super) fn check_email(email: &str) -> Result<(), SwitchError> {
    let refused = |c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c);
    if email.contains(refused) || email.contains("..") {
        return Err(SwitchError::InvalidInput(
            "this email has characters that can't be used here".to_string(),
        ));
    }
    if email.len() > MAX_EMAIL_BYTES {
        return Err(SwitchError::InvalidInput(format!(
            "an email can be at most {MAX_EMAIL_BYTES} characters"
        )));
    }
    Ok(())
}

/// Refuse a name that is too long or holds control characters. It is only ever
/// shown, never part of a path, so "Work / Personal" is fine.
pub fn check_alias(alias: Option<&str>) -> Result<(), SwitchError> {
    let alias = alias.unwrap_or_default().trim();
    if alias.chars().count() > MAX_ALIAS_CHARS {
        return Err(SwitchError::InvalidInput(format!(
            "an alias can be at most {MAX_ALIAS_CHARS} characters"
        )));
    }
    if alias.contains(char::is_control) {
        return Err(SwitchError::InvalidInput(
            "an alias can't have line breaks or control characters".to_string(),
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(super) const REFUSED_EMAILS: [&str; 8] = [
    "../../evil@example.com",
    "a/b@example.com",
    r"a\b@example.com",
    "a:stream@example.com",
    "a*b?@example.com",
    "a\n@example.com",
    "a\0@example.com",
    "a..b@example.com",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_addresses_pass_and_unsafe_ones_do_not() {
        for email in [
            "first.last+tag@example.com",
            "o'neil_1@sub-domain.example.co.uk",
            "josé@exämple.com",
            "setup-token-4@token.local",
            "",
        ] {
            assert!(check_email(email).is_ok(), "{email}");
        }
        for email in REFUSED_EMAILS {
            assert!(check_email(email).is_err(), "{email:?}");
        }
        assert!(check_email(&"a".repeat(MAX_EMAIL_BYTES)).is_ok());
        assert!(check_email(&"a".repeat(MAX_EMAIL_BYTES + 1)).is_err());
    }

    #[test]
    fn a_name_may_hold_a_slash_but_no_control_character() {
        assert!(check_alias(None).is_ok());
        assert!(check_alias(Some("Work / Personal: 1")).is_ok());
        assert!(check_alias(Some("two\nlines")).is_err());
        assert!(check_alias(Some(&"a".repeat(MAX_ALIAS_CHARS + 1))).is_err());
    }
}
