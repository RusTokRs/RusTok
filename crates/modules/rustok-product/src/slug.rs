//! Product slug normalization shared with historical data migrations.

use unicode_normalization::UnicodeNormalization;

pub fn slugify(text: &str) -> String {
    const MAX_LENGTH: usize = 255;
    const RESERVED_NAMES: &[&str] = &["admin", "api", "null", "undefined", "new", "edit", "delete"];

    let normalized: String = text.nfc().collect();

    let slug: String = normalized
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '-' || *c == ' ' || *c == '_')
        .map(|c| if c == ' ' || c == '_' { '-' } else { c })
        .collect();

    let slug = slug
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");

    let slug: String = slug.chars().take(MAX_LENGTH).collect();
    let slug = slug.trim_matches('-').to_owned();

    let slug = if RESERVED_NAMES.contains(&slug.as_str()) {
        format!("{}-1", slug)
    } else {
        slug
    };

    if slug.is_empty() {
        "untitled".to_string()
    } else {
        slug
    }
}
