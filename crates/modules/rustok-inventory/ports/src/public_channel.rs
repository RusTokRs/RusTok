//! Pure Inventory location metadata visibility policy. Owner stock queries
//! still supply the authoritative metadata and the admitted channel.
use serde_json::Value;
use std::collections::BTreeSet;

pub fn normalize_public_channel_slug(channel_slug: Option<&str>) -> Option<String> {
    channel_slug
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .map(|slug| slug.to_ascii_lowercase())
}

/// Best-effort extraction for display/legacy callers, not a visibility decision.
/// Use `is_metadata_visible_for_public_channel` for admission.
pub fn extract_allowed_channel_slugs(metadata: &Value) -> Vec<String> {
    let Some(values) = metadata
        .as_object()
        .and_then(|object| object.get("channel_visibility"))
        .and_then(|value| value.as_object())
        .and_then(|object| object.get("allowed_channel_slugs"))
        .and_then(|value| value.as_array())
    else {
        return Vec::new();
    };

    let mut normalized = BTreeSet::new();
    for value in values {
        if let Some(raw_slug) = value.as_str()
            && let Some(slug) = normalize_public_channel_slug(Some(raw_slug))
                .filter(|slug| slug.as_str() == raw_slug)
        {
            normalized.insert(slug);
        }
    }

    normalized.into_iter().collect()
}

pub fn is_allowlist_visible_for_public_channel(
    allowed_channel_slugs: &[String],
    public_channel_slug: Option<&str>,
) -> bool {
    if allowed_channel_slugs.is_empty() {
        return true;
    }

    let Some(public_channel_slug) = normalize_public_channel_slug(public_channel_slug) else {
        return false;
    };

    allowed_channel_slugs
        .iter()
        .any(|slug| slug == &public_channel_slug)
}

pub fn is_metadata_visible_for_public_channel(
    metadata: &Value,
    public_channel_slug: Option<&str>,
) -> bool {
    let Some(object) = metadata.as_object() else {
        return false;
    };
    let Some(visibility) = object.get("channel_visibility") else {
        return true;
    };
    let Some(visibility) = visibility.as_object() else {
        return false;
    };
    // The location owner also treats an omitted allowlist in a valid settings
    // object as unrestricted. A malformed explicit value is never unrestricted.
    let Some(values) = visibility.get("allowed_channel_slugs") else {
        return true;
    };
    let Some(values) = values.as_array() else {
        return false;
    };
    let mut seen = BTreeSet::new();
    for value in values {
        let Some(raw) = value.as_str() else {
            return false;
        };
        if raw.contains('\0')
            || normalize_public_channel_slug(Some(raw)).as_deref() != Some(raw)
            || !seen.insert(raw)
        {
            return false;
        }
    }
    // Validate the entire array before matching: a valid first entry must not
    // hide an invalid later one. This also prevents duplicate/blank entries
    // from becoming a weaker restriction through lossy extraction.
    if seen.is_empty() {
        return true;
    }
    normalize_public_channel_slug(public_channel_slug)
        .is_some_and(|slug| seen.contains(slug.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalize_public_channel_slug_trims_and_lowercases() {
        assert_eq!(
            normalize_public_channel_slug(Some(" Web-Store ")).as_deref(),
            Some("web-store")
        );
        assert_eq!(normalize_public_channel_slug(Some("   ")), None);
        assert_eq!(normalize_public_channel_slug(None), None);
    }

    #[test]
    fn extract_allowed_channel_slugs_normalizes_and_deduplicates() {
        let metadata = serde_json::json!({
            "channel_visibility": {
                "allowed_channel_slugs": [" Web ", "mobile", "web", "", null]
            }
        });

        assert_eq!(
            extract_allowed_channel_slugs(&metadata),
            vec!["mobile".to_string(), "web".to_string()]
        );
    }

    #[test]
    fn allowlist_visibility_requires_matching_public_channel() {
        let allowlist = vec!["web".to_string()];

        assert!(is_allowlist_visible_for_public_channel(
            &allowlist,
            Some("web")
        ));
        assert!(!is_allowlist_visible_for_public_channel(
            &allowlist,
            Some("mobile")
        ));
        assert!(!is_allowlist_visible_for_public_channel(&allowlist, None));
    }

    #[test]
    fn empty_allowlist_is_visible_for_every_public_channel() {
        assert!(is_allowlist_visible_for_public_channel(&[], Some("web")));
        assert!(is_allowlist_visible_for_public_channel(&[], None));
    }

    #[test]
    fn metadata_visibility_uses_canonical_allowlist_and_normalized_request() {
        let metadata = serde_json::json!({
            "channel_visibility": {
                "allowed_channel_slugs": ["web"]
            }
        });

        assert!(is_metadata_visible_for_public_channel(
            &metadata,
            Some(" web ")
        ));
        assert!(!is_metadata_visible_for_public_channel(
            &metadata,
            Some("mobile")
        ));
        assert!(!is_metadata_visible_for_public_channel(&metadata, None));
    }

    #[test]
    fn malformed_nonempty_channel_allowlists_fail_closed() {
        let invalid_values = serde_json::json!({
            "channel_visibility": { "allowed_channel_slugs": ["", 42, null] }
        });
        let noncanonical_values = serde_json::json!({
            "channel_visibility": { "allowed_channel_slugs": ["WEB"] }
        });
        let wrong_shape = serde_json::json!({
            "channel_visibility": { "allowed_channel_slugs": "web" }
        });
        let null_values = serde_json::json!({
            "channel_visibility": { "allowed_channel_slugs": null }
        });
        let valid_values = serde_json::json!({
            "channel_visibility": { "allowed_channel_slugs": ["web"] }
        });

        for metadata in [
            &invalid_values,
            &noncanonical_values,
            &wrong_shape,
            &null_values,
        ] {
            assert!(!is_metadata_visible_for_public_channel(
                metadata,
                Some("web")
            ));
            assert!(!is_metadata_visible_for_public_channel(metadata, None));
        }
        assert!(is_metadata_visible_for_public_channel(
            &valid_values,
            Some("web")
        ));
        assert!(!is_metadata_visible_for_public_channel(
            &valid_values,
            Some("mobile")
        ));
        assert!(is_metadata_visible_for_public_channel(
            &serde_json::json!({ "channel_visibility": { "allowed_channel_slugs": [] } }),
            None,
        ));
        assert!(is_metadata_visible_for_public_channel(
            &serde_json::json!({}),
            Some("web")
        ));
    }

    #[test]
    fn a_matching_first_slug_never_hides_later_invalid_or_duplicate_entries() {
        for metadata in [
            serde_json::json!({"channel_visibility":{"allowed_channel_slugs":["web","web"]}}),
            serde_json::json!({"channel_visibility":{"allowed_channel_slugs":["web",""]}}),
            serde_json::json!({"channel_visibility":{"allowed_channel_slugs":["web"," WEB "]}}),
            serde_json::json!({"channel_visibility":{"allowed_channel_slugs":["web","bad\0slug"]}}),
            serde_json::json!({"channel_visibility":null}),
        ] {
            assert!(!is_metadata_visible_for_public_channel(
                &metadata,
                Some("web")
            ));
        }
        assert!(is_metadata_visible_for_public_channel(
            &serde_json::json!({"channel_visibility":{}}),
            None
        ));
    }
}
