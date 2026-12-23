/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! Canonical identity input validation owned by `rustok-auth`.
//!
//! All transports and host services must run identity input through these
//! helpers so that email canonicalization, display-name bounds, and password
//! policy cannot drift between REST, GraphQL, native adapters, bootstrap, and
//! operator tooling. Before this module existed, email handling was fragmented
//! across at least three incompatible conventions (trim+lowercase,
//! lowercase-only, and case-insensitive comparison) and passwords were only
//! checked for emptiness.

use crate::error::{AuthError, Result};

/// Maximum email length in characters for the persisted identity column.
/// The shared syntax validator additionally enforces the 254-byte address
/// limit and the 64-byte local-part limit.
pub const MAX_EMAIL_LENGTH_CHARS: usize = 254;

/// Maximum display-name length in characters (matches `users.name`
/// `varchar(255)`).
pub const MAX_DISPLAY_NAME_CHARS: usize = 255;

/// Normalize an optional exact role slug for user-directory filtering.
pub fn normalize_user_role_filter(raw: &str) -> Result<Option<String>> {
    let slug = raw.trim();
    if slug.is_empty() {
        return Ok(None);
    }
    if slug.len() > 64
        || !slug
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return Err(AuthError::Validation(
            "Role filter must be a slug of up to 64 letters, digits, hyphens or underscores".into(),
        ));
    }
    Ok(Some(slug.to_ascii_lowercase()))
}

/// User directory searches are literal substrings, not user-controlled LIKE
/// patterns. The pipe escape is explicit so %, _ and | keep their meaning.
pub fn literal_user_search_pattern(search: &str) -> String {
    let mut pattern = String::with_capacity(search.len() + 2);
    pattern.push('%');
    for ch in search.chars() {
        if matches!(ch, '|' | '%' | '_') {
            pattern.push('|');
        }
        pattern.push(ch);
    }
    pattern.push('%');
    pattern
}

/// Prepare a literal invitation email substring for SQL LIKE with the pipe escape.
/// Unlike an email command, a fragment needs neither a local part nor a domain.
pub fn invite_email_search_pattern(raw: &str) -> Result<Option<String>> {
    let fragment = raw.trim();
    if fragment.is_empty() {
        return Ok(None);
    }
    let too_long = || {
        AuthError::Validation(format!(
            "Email search must be at most {MAX_EMAIL_LENGTH_CHARS} characters"
        ))
    };
    // At most four UTF-8 bytes per scalar. Bound work before case conversion.
    if fragment.len() > MAX_EMAIL_LENGTH_CHARS * 4 {
        return Err(too_long());
    }
    if fragment
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(AuthError::Validation(
            "Email search must be a single fragment".into(),
        ));
    }
    let fragment = fragment.to_lowercase();
    if fragment.chars().count() > MAX_EMAIL_LENGTH_CHARS {
        return Err(too_long());
    }
    Ok(Some(literal_user_search_pattern(&fragment)))
}

/// Canonicalize and validate an account email address.
///
/// Trims surrounding whitespace, lowercases the whole address (the storage
/// convention for identity emails in this system), and rejects empty,
/// whitespace/control-bearing, oversized, or structurally invalid values.
pub fn normalize_email(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AuthError::Validation("Email must not be empty".to_string()));
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(AuthError::Validation(
            "Email must not contain whitespace or control characters".to_string(),
        ));
    }
    // Reject grossly oversized input before allocating its lowercase form.
    if trimmed.len() > MAX_EMAIL_LENGTH_CHARS * 4 {
        return Err(AuthError::Validation(format!(
            "Email must be at most {MAX_EMAIL_LENGTH_CHARS} characters"
        )));
    }
    let normalized = trimmed.to_lowercase();
    if normalized.chars().count() > MAX_EMAIL_LENGTH_CHARS {
        return Err(AuthError::Validation(format!(
            "Email must be at most {MAX_EMAIL_LENGTH_CHARS} characters"
        )));
    }
    if !rustok_core::utils::is_valid_email(&normalized) {
        return Err(AuthError::Validation("Invalid email format".to_string()));
    }
    Ok(normalized)
}

/// Canonicalize and validate an optional display name.
///
/// Trims surrounding whitespace and maps blank input to `None` so callers
/// never persist empty names. Rejects control characters and values longer
/// than the persisted column.
pub fn normalize_display_name(raw: Option<&str>) -> Result<Option<String>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err(AuthError::Validation(
            "Name must not contain control characters".to_string(),
        ));
    }
    if trimmed.chars().count() > MAX_DISPLAY_NAME_CHARS {
        return Err(AuthError::Validation(format!(
            "Name must be at most {MAX_DISPLAY_NAME_CHARS} characters"
        )));
    }
    Ok(Some(trimmed.to_string()))
}

#[cfg(test)]
#[test]
fn invitation_email_fragment_is_case_normalized_bounded_and_literal() {
    assert_eq!(invite_email_search_pattern("   ").unwrap(), None);
    assert_eq!(
        invite_email_search_pattern("  Team_Ops%|  ")
            .unwrap()
            .as_deref(),
        Some("%team|_ops|%||%")
    );
    assert_eq!(
        invite_email_search_pattern("Éx").unwrap().as_deref(),
        Some("%éx%")
    );
    assert!(invite_email_search_pattern("team ops").is_err());
    assert!(invite_email_search_pattern("team\0ops").is_err());
    assert!(invite_email_search_pattern(&"x".repeat(MAX_EMAIL_LENGTH_CHARS + 1)).is_err());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_role_filter_preserves_a_custom_slug_and_rejects_invalid_values() {
        assert_eq!(
            super::normalize_user_role_filter(" Warehouse_EDITOR-2 ")
                .unwrap()
                .as_deref(),
            Some("warehouse_editor-2"),
        );
        assert_eq!(super::normalize_user_role_filter(" ").unwrap(), None);
        assert!(super::normalize_user_role_filter("warehouse editor").is_err());
        assert!(super::normalize_user_role_filter(&"a".repeat(65)).is_err());
    }

    #[test]
    fn normalize_email_trims_and_lowercases() {
        assert_eq!(
            normalize_email("  User@Example.COM ").expect("valid email"),
            "user@example.com"
        );
    }

    #[test]
    fn normalize_email_rejects_invalid_shapes() {
        for invalid in [
            "",
            "   ",
            "not-an-email",
            "user@localhost",
            "user@@example.com",
            "user name@example.com",
            "user@exam ple.com",
            "@example.com",
            "user@",
            ".user@example.com",
            "user.@example.com",
            "user..name@example.com",
            "user@.",
            "user@.example.com",
            "user@example.com.",
            "user@example..com",
            "user@-example.com",
            "user@example-.com",
        ] {
            assert!(
                matches!(normalize_email(invalid), Err(AuthError::Validation(_))),
                "email {invalid:?} must be rejected"
            );
        }
    }

    #[test]
    fn normalize_email_rejects_oversized_local_part_and_address() {
        let long_local = format!("{}@example.com", "a".repeat(65));
        assert!(normalize_email(&long_local).is_err());
        let long_address = format!("a@{}.com", "b".repeat(300));
        assert!(normalize_email(&long_address).is_err());
        let long_label = format!("user@{}.com", "a".repeat(64));
        assert!(normalize_email(&long_label).is_err());
        let max_label = format!("user@{}.com", "a".repeat(63));
        assert_eq!(normalize_email(&max_label).unwrap(), max_label);
    }

    #[test]
    fn normalize_display_name_trims_and_maps_blank_to_none() {
        assert_eq!(normalize_display_name(None).expect("ok"), None);
        assert_eq!(normalize_display_name(Some("   ")).expect("ok"), None);
        assert_eq!(
            normalize_display_name(Some("  Ada Lovelace ")).expect("ok"),
            Some("Ada Lovelace".to_string())
        );
    }

    #[test]
    fn normalize_display_name_rejects_control_and_oversized() {
        assert!(normalize_display_name(Some("Ada\u{0007}")).is_err());
        assert!(normalize_display_name(Some(&"a".repeat(MAX_DISPLAY_NAME_CHARS + 1))).is_err());
        assert!(normalize_display_name(Some(&"a".repeat(MAX_DISPLAY_NAME_CHARS))).is_ok());
    }
}
