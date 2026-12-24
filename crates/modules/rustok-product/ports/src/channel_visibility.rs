//! Canonical Product visibility policy for owner and portable consumers.
use std::collections::BTreeSet;

use serde_json::Value as JsonValue;
use thiserror::Error;

pub const MAX_PRODUCT_SALES_CHANNEL_VISIBILITY_SLUGS: usize = 1024;
pub const MAX_PRODUCT_SALES_CHANNEL_VISIBILITY_SLUG_BYTES: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProductChannelVisibility {
    Unrestricted,
    Restricted(Vec<String>),
}

impl ProductChannelVisibility {
    pub fn is_unrestricted(&self) -> bool {
        matches!(self, Self::Unrestricted)
    }

    /// Stable opaque witness stored by the Product owner. It is deliberately not an Index field.
    pub fn freshness_key(&self) -> String {
        match self {
            Self::Unrestricted => "all".to_owned(),
            Self::Restricted(slugs) => {
                let serialized = match serde_json::to_string(slugs) {
                    Ok(s) => s,
                    Err(_) => "[]".to_owned(),
                };
                format!("restricted:{serialized}")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProductChannelVisibilityError {
    #[error("Product channel visibility is invalid")]
    Invalid,
    #[error("Product channel visibility contains too many slugs")]
    TooManySlugs,
    #[error("Product channel visibility slug is too long")]
    SlugTooLong,
}

pub fn canonical_channel_slug(raw: &str) -> Result<String, ProductChannelVisibilityError> {
    let normalized = raw.trim().to_ascii_lowercase();
    if normalized.is_empty() || normalized.contains('\0') {
        return Err(ProductChannelVisibilityError::Invalid);
    }
    if normalized.len() > MAX_PRODUCT_SALES_CHANNEL_VISIBILITY_SLUG_BYTES {
        return Err(ProductChannelVisibilityError::SlugTooLong);
    }
    Ok(normalized)
}

/// Normalize authored visibility without dropping malformed elements. An explicit
/// empty array is the only authored list that may become unrestricted.
pub fn normalize_product_visibility(
    metadata: &mut JsonValue,
) -> Result<(), ProductChannelVisibilityError> {
    let object = metadata
        .as_object_mut()
        .ok_or(ProductChannelVisibilityError::Invalid)?;
    let Some(visibility) = object.get_mut("channel_visibility") else {
        return Ok(());
    };
    let values = visibility
        .as_object_mut()
        .and_then(|object| object.get_mut("allowed_channel_slugs"))
        .ok_or(ProductChannelVisibilityError::Invalid)?;
    let slugs = values
        .as_array()
        .ok_or(ProductChannelVisibilityError::Invalid)?;
    if slugs.len() > MAX_PRODUCT_SALES_CHANNEL_VISIBILITY_SLUGS {
        return Err(ProductChannelVisibilityError::TooManySlugs);
    }
    let canonical = slugs
        .iter()
        .map(|value| {
            canonical_channel_slug(
                value
                    .as_str()
                    .ok_or(ProductChannelVisibilityError::Invalid)?,
            )
        })
        .collect::<Result<BTreeSet<_>, _>>()?;
    *values = JsonValue::Array(canonical.into_iter().map(JsonValue::String).collect());
    Ok(())
}

pub fn decode_product_visibility(
    metadata: &JsonValue,
) -> Result<ProductChannelVisibility, ProductChannelVisibilityError> {
    let object = metadata
        .as_object()
        .ok_or(ProductChannelVisibilityError::Invalid)?;
    let Some(channel_visibility) = object.get("channel_visibility") else {
        return Ok(ProductChannelVisibility::Unrestricted);
    };
    let channel_visibility = channel_visibility
        .as_object()
        .ok_or(ProductChannelVisibilityError::Invalid)?;
    let allowed_channel_slugs = channel_visibility
        .get("allowed_channel_slugs")
        .ok_or(ProductChannelVisibilityError::Invalid)?
        .as_array()
        .ok_or(ProductChannelVisibilityError::Invalid)?;
    if allowed_channel_slugs.is_empty() {
        return Ok(ProductChannelVisibility::Unrestricted);
    }
    if allowed_channel_slugs.len() > MAX_PRODUCT_SALES_CHANNEL_VISIBILITY_SLUGS {
        return Err(ProductChannelVisibilityError::TooManySlugs);
    }

    let mut canonical = BTreeSet::new();
    for value in allowed_channel_slugs {
        let raw = value
            .as_str()
            .ok_or(ProductChannelVisibilityError::Invalid)?;
        let normalized = canonical_channel_slug(raw)?;
        if normalized != raw || !canonical.insert(normalized) {
            return Err(ProductChannelVisibilityError::Invalid);
        }
    }

    Ok(ProductChannelVisibility::Restricted(
        canonical.into_iter().collect(),
    ))
}

pub fn normalize_public_channel_slug(channel_slug: Option<&str>) -> Option<String> {
    channel_slug
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .map(|slug| slug.to_ascii_lowercase())
}

pub fn extract_allowed_channel_slugs(metadata: &JsonValue) -> Vec<String> {
    let Some(values) = metadata
        .as_object()
        .and_then(|object| object.get("channel_visibility"))
        .and_then(|value| value.as_object())
        .and_then(|object| object.get("allowed_channel_slugs"))
        .and_then(|value| value.as_array())
    else {
        return Vec::new();
    };

    let mut normalized = std::collections::BTreeSet::new();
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
    metadata: &JsonValue,
    public_channel_slug: Option<&str>,
) -> bool {
    match decode_product_visibility(metadata) {
        Ok(ProductChannelVisibility::Unrestricted) => true,
        Ok(ProductChannelVisibility::Restricted(slugs)) => {
            is_allowlist_visible_for_public_channel(&slugs, public_channel_slug)
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_key_is_canonical_and_distinguishes_unrestricted() {
        assert_eq!(
            decode_product_visibility(&serde_json::json!({}))
                .unwrap()
                .freshness_key(),
            "all"
        );
        assert_eq!(
            decode_product_visibility(&serde_json::json!({
                "channel_visibility": {"allowed_channel_slugs": ["alpha", "beta"]}
            }))
            .unwrap()
            .freshness_key(),
            "restricted:[\"alpha\",\"beta\"]"
        );
    }

    #[test]
    fn write_normalization_preserves_valid_restrictions_and_rejects_invalid_lists() {
        let mut metadata = serde_json::json!({
            "channel_visibility": {
                "allowed_channel_slugs": [" Beta ", "alpha", "BETA"],
                "source": "operator"
            }
        });
        normalize_product_visibility(&mut metadata).unwrap();
        assert_eq!(
            metadata,
            serde_json::json!({
                "channel_visibility": {"allowed_channel_slugs": ["alpha", "beta"], "source": "operator"}
            })
        );
        assert!(matches!(
            decode_product_visibility(&metadata),
            Ok(ProductChannelVisibility::Restricted(_))
        ));
        for mut invalid in [
            serde_json::json!({"channel_visibility": null}),
            serde_json::json!({"channel_visibility": {}}),
            serde_json::json!({"channel_visibility": {"allowed_channel_slugs": ["web", null]}}),
            serde_json::json!({"channel_visibility": {"allowed_channel_slugs": [" "]}}),
            serde_json::json!({"channel_visibility": {"allowed_channel_slugs": ["x".repeat(101)]}}),
            serde_json::json!({"channel_visibility": {"allowed_channel_slugs": vec!["web"; MAX_PRODUCT_SALES_CHANNEL_VISIBILITY_SLUGS + 1]}}),
        ] {
            let before = invalid.clone();
            assert!(normalize_product_visibility(&mut invalid).is_err());
            assert_eq!(invalid, before);
        }
    }

    #[test]
    fn visibility_rejects_noncanonical_duplicate_and_oversized_slugs() {
        for metadata in [
            serde_json::json!({"channel_visibility": {"allowed_channel_slugs": [" Alpha "]}}),
            serde_json::json!({"channel_visibility": {"allowed_channel_slugs": ["alpha", "alpha"]}}),
            serde_json::json!({"channel_visibility": {"allowed_channel_slugs": ["x".repeat(101)]}}),
        ] {
            assert!(decode_product_visibility(&metadata).is_err());
        }
    }
}
