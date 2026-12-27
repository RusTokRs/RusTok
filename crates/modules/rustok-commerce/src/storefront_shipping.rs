use sea_orm::DatabaseConnection;
use serde_json::Value;
use std::collections::BTreeSet;
use uuid::Uuid;

use crate::{
    CommerceResult,
    dto::{
        CartResponse, CartShippingOptionSummary, CartShippingSelectionInput, ShippingOptionResponse,
    },
};
use rustok_api::PortErrorKind;
use rustok_api::{HostRuntimeContext, PortContext, PortError};
use rustok_fulfillment_ports::{
    ListShippingOptionProjectionsRequest, ReadShippingOptionProjectionRequest,
    ShippingOptionReadPort,
};

pub(crate) const DEFAULT_SHIPPING_PROFILE_SLUG: &str = "default";
const STOREFRONT_SHIPPING_ENRICHMENT_BOUNDARY: &str = "commerce_storefront_shipping_enrichment";

struct StorefrontShippingDiagnosticError;

impl std::fmt::Debug for StorefrontShippingDiagnosticError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("redacted")
    }
}

fn uuid_shape(value: Uuid) -> &'static str {
    if value.is_nil() { "nil" } else { "non_nil" }
}

fn optional_text_shape(value: Option<&str>) -> &'static str {
    match value {
        None => "absent",
        Some("") => "empty",
        Some(_) => "present",
    }
}

pub fn normalize_shipping_profile_slug(value: &str) -> Option<String> {
    let normalized = value.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

pub fn shipping_profile_slug_from_product_metadata(metadata: &Value) -> String {
    metadata
        .get("shipping_profile")
        .and_then(|profile| profile.get("slug"))
        .and_then(Value::as_str)
        .and_then(normalize_shipping_profile_slug)
        .or_else(|| {
            metadata
                .get("shipping_profile_slug")
                .and_then(Value::as_str)
                .and_then(normalize_shipping_profile_slug)
        })
        .unwrap_or_else(|| DEFAULT_SHIPPING_PROFILE_SLUG.to_string())
}

pub fn product_shipping_profile_slug(
    product_shipping_profile_slug: Option<&str>,
    product_metadata: &Value,
) -> String {
    product_shipping_profile_slug
        .and_then(normalize_shipping_profile_slug)
        .unwrap_or_else(|| shipping_profile_slug_from_product_metadata(product_metadata))
}

pub fn effective_shipping_profile_slug(
    product_default_shipping_profile_slug: Option<&str>,
    product_metadata: &Value,
    variant_shipping_profile_slug: Option<&str>,
) -> String {
    variant_shipping_profile_slug
        .and_then(normalize_shipping_profile_slug)
        .unwrap_or_else(|| {
            product_shipping_profile_slug(product_default_shipping_profile_slug, product_metadata)
        })
}

pub(crate) enum StorefrontShippingSelectionValidationError {
    MissingDeliveryGroup {
        shipping_option_id: Uuid,
        shipping_profile_slug: String,
    },
    Owner {
        shipping_option_id: Uuid,
        error: PortError,
    },
    Inactive {
        shipping_option_id: Uuid,
    },
    CurrencyMismatch {
        shipping_option_id: Uuid,
        option_currency_code: String,
        expected_currency_code: String,
    },
    ChannelUnavailable {
        shipping_option_id: Uuid,
    },
    ProfileIncompatible {
        shipping_option_id: Uuid,
        shipping_profile_slug: String,
    },
}

impl std::fmt::Debug for StorefrontShippingSelectionValidationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match self {
            Self::MissingDeliveryGroup { .. } => "missing_delivery_group",
            Self::Owner { .. } => "owner",
            Self::Inactive { .. } => "inactive",
            Self::CurrencyMismatch { .. } => "currency_mismatch",
            Self::ChannelUnavailable { .. } => "channel_unavailable",
            Self::ProfileIncompatible { .. } => "profile_incompatible",
        };
        formatter
            .debug_struct("StorefrontShippingSelectionValidationError")
            .field("kind", &kind)
            .finish()
    }
}

pub(crate) async fn validate_storefront_shipping_option_selection(
    cart: &CartResponse,
    selection: &CartShippingSelectionInput,
    currency_code: &str,
    public_channel_slug: Option<&str>,
    requested_locale: Option<&str>,
    tenant_default_locale: Option<&str>,
    owner_context: PortContext,
    shipping_option_read_port: &dyn ShippingOptionReadPort,
) -> Result<ShippingOptionResponse, StorefrontShippingSelectionValidationError> {
    let Some(shipping_option_id) = selection.selected_shipping_option_id else {
        return Err(
            StorefrontShippingSelectionValidationError::MissingDeliveryGroup {
                shipping_option_id: Uuid::nil(),
                shipping_profile_slug: selection.shipping_profile_slug.clone(),
            },
        );
    };

    let normalized_profile =
        normalize_shipping_profile_slug(selection.shipping_profile_slug.as_str())
            .unwrap_or_else(|| DEFAULT_SHIPPING_PROFILE_SLUG.to_string());

    if !cart.delivery_groups.iter().any(|group| {
        group.shipping_profile_slug == normalized_profile && group.seller_id == selection.seller_id
    }) {
        return Err(
            StorefrontShippingSelectionValidationError::MissingDeliveryGroup {
                shipping_option_id,
                shipping_profile_slug: selection.shipping_profile_slug.clone(),
            },
        );
    }

    let option = shipping_option_read_port
        .read_shipping_option_projection(
            owner_context,
            ReadShippingOptionProjectionRequest {
                shipping_option_id,
                requested_locale: requested_locale.map(str::to_owned),
                tenant_default_locale: tenant_default_locale.map(str::to_owned),
            },
        )
        .await
        .map_err(|error| StorefrontShippingSelectionValidationError::Owner {
            shipping_option_id,
            error,
        })?;

    if !option.active {
        return Err(StorefrontShippingSelectionValidationError::Inactive { shipping_option_id });
    }
    if !option.currency_code.eq_ignore_ascii_case(currency_code) {
        return Err(
            StorefrontShippingSelectionValidationError::CurrencyMismatch {
                shipping_option_id,
                option_currency_code: option.currency_code.clone(),
                expected_currency_code: currency_code.to_string(),
            },
        );
    }
    if !crate::storefront_channel::is_metadata_visible_for_public_channel(
        &option.metadata,
        public_channel_slug,
    ) {
        return Err(
            StorefrontShippingSelectionValidationError::ChannelUnavailable { shipping_option_id },
        );
    }

    let required_profiles = BTreeSet::from([normalized_profile.clone()]);
    if !is_shipping_option_compatible_with_profiles(&option, &required_profiles) {
        return Err(
            StorefrontShippingSelectionValidationError::ProfileIncompatible {
                shipping_option_id,
                shipping_profile_slug: selection.shipping_profile_slug.clone(),
            },
        );
    }

    Ok(option)
}

pub fn is_shipping_option_compatible_with_profiles(
    option: &ShippingOptionResponse,
    required_profiles: &BTreeSet<String>,
) -> bool {
    if required_profiles.is_empty() {
        return true;
    }

    let Some(allowed_profiles) = allowed_shipping_profile_slugs_from_option(option) else {
        return true;
    };

    required_profiles
        .iter()
        .all(|profile_slug| allowed_profiles.contains(profile_slug))
}

fn allowed_shipping_profile_slugs_from_option(
    option: &ShippingOptionResponse,
) -> Option<BTreeSet<String>> {
    option
        .allowed_shipping_profile_slugs
        .as_ref()
        .and_then(|values| {
            if values.is_empty() {
                None
            } else {
                Some(
                    values
                        .iter()
                        .filter_map(|value| normalize_shipping_profile_slug(value))
                        .collect(),
                )
            }
        })
        .or_else(|| extract_allowed_shipping_profile_slugs_from_metadata(&option.metadata))
}

pub async fn load_cart_shipping_profile_slugs(
    _db: &DatabaseConnection,
    _tenant_id: Uuid,
    cart: &CartResponse,
) -> CommerceResult<BTreeSet<String>> {
    Ok(cart
        .line_items
        .iter()
        .filter_map(|item| {
            item.shipping_profile_slug
                .as_deref()
                .and_then(normalize_shipping_profile_slug)
        })
        .collect())
}

pub fn map_shipping_option_summary(option: &ShippingOptionResponse) -> CartShippingOptionSummary {
    CartShippingOptionSummary {
        id: option.id,
        name: option.name.clone(),
        currency_code: option.currency_code.clone(),
        amount: option.amount,
        provider_id: option.provider_id.clone(),
        active: option.active,
        metadata: option.metadata.clone(),
    }
}

pub fn enrich_cart_delivery_groups_from_options(
    mut cart: CartResponse,
    mut options: Vec<ShippingOptionResponse>,
    public_channel_slug: Option<&str>,
) -> CartResponse {
    options.retain(|option| {
        option
            .currency_code
            .eq_ignore_ascii_case(&cart.currency_code)
    });
    options.retain(|option| {
        crate::storefront_channel::is_metadata_visible_for_public_channel(
            &option.metadata,
            public_channel_slug,
        )
    });

    for delivery_group in &mut cart.delivery_groups {
        let required_profiles = BTreeSet::from([delivery_group.shipping_profile_slug.clone()]);
        delivery_group.available_shipping_options = options
            .iter()
            .filter(|option| {
                is_shipping_option_compatible_with_profiles(option, &required_profiles)
            })
            .map(map_shipping_option_summary)
            .collect();
        if delivery_group.selected_shipping_option_id.is_none()
            && let Some(selected_id) = cart.selected_shipping_option_id
            && delivery_group
                .available_shipping_options
                .iter()
                .any(|opt| opt.id == selected_id)
        {
            delivery_group.selected_shipping_option_id = Some(selected_id);
        }
    }
    cart.selected_shipping_option_id = if cart.delivery_groups.len() == 1 {
        cart.delivery_groups[0].selected_shipping_option_id
    } else {
        None
    };

    cart
}

/// Observe response options from the host-selected ports, never from the page's Channel.
pub(crate) async fn read_native_cart_shipping_options(
    host: &HostRuntimeContext,
    mut context: PortContext,
    cart: &CartResponse,
    tenant_default_locale: &str,
) -> Result<(Option<String>, Vec<ShippingOptionResponse>), PortError> {
    let owner = crate::storefront_channel::selected_channel_admission_from_host(host);
    let channel =
        crate::storefront_channel::resolve_cart_channel_with_port(owner.as_deref(), &context, cart)
            .await?;
    let shipping = crate::graphql_runtime::selected_shipping_option_read_from_host(host);
    let requested_locale = context.locale.clone();
    context.channel = channel.clone();
    let options = shipping
        .shipping_option_read_port()
        .list_shipping_option_projections(
            context,
            ListShippingOptionProjectionsRequest {
                requested_locale: Some(requested_locale),
                tenant_default_locale: Some(tenant_default_locale.to_owned()),
            },
        )
        .await?;
    Ok((channel, options))
}

pub async fn enrich_cart_delivery_groups_typed(
    reader: &dyn ShippingOptionReadPort,
    tenant_id: Uuid,
    cart: CartResponse,
    public_channel_slug: Option<&str>,
    requested_locale: Option<&str>,
    tenant_default_locale: Option<&str>,
) -> Result<CartResponse, PortError> {
    let mut context = PortContext::new(
        tenant_id.to_string(),
        rustok_api::PortActor::service("rustok-commerce.storefront-shipping"),
        requested_locale.unwrap_or("en"),
        format!("storefront-shipping:enrich:{}", cart.id),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    context.channel = public_channel_slug.map(str::to_owned);
    let options = reader
        .list_shipping_option_projections(
            context,
            ListShippingOptionProjectionsRequest {
                requested_locale: requested_locale.map(str::to_owned),
                tenant_default_locale: tenant_default_locale.map(str::to_owned),
            },
        )
        .await?;
    Ok(enrich_cart_delivery_groups_from_options(
        cart,
        options,
        public_channel_slug,
    ))
}

pub async fn enrich_cart_delivery_groups(
    reader: &dyn ShippingOptionReadPort,
    tenant_id: Uuid,
    cart: CartResponse,
    public_channel_slug: Option<&str>,
    requested_locale: Option<&str>,
    tenant_default_locale: Option<&str>,
) -> CommerceResult<CartResponse> {
    let cart_id = cart.id;
    enrich_cart_delivery_groups_typed(
        reader,
        tenant_id,
        cart,
        public_channel_slug,
        requested_locale,
        tenant_default_locale,
    )
    .await
    .map_err(|error| {
        log_cart_delivery_group_enrichment_error(
            &error,
            tenant_id,
            cart_id,
            public_channel_slug,
            requested_locale,
            tenant_default_locale,
        );
        crate::CommerceError::Validation(
            "Cart shipping details are temporarily unavailable".to_string(),
        )
    })
}

fn log_cart_delivery_group_enrichment_error(
    error: &PortError,
    tenant_id: Uuid,
    cart_id: Uuid,
    public_channel_slug: Option<&str>,
    requested_locale: Option<&str>,
    tenant_default_locale: Option<&str>,
) {
    let (owner_code, owner_kind) = match error.kind {
        PortErrorKind::Validation => ("fulfillment.validation", "validation"),
        PortErrorKind::NotFound => ("fulfillment.shipping_option_not_found", "not_found"),
        PortErrorKind::Conflict => ("fulfillment.invalid_transition", "conflict"),
        PortErrorKind::Forbidden => ("fulfillment.forbidden", "forbidden"),
        PortErrorKind::Unavailable => ("fulfillment.database_unavailable", "unavailable"),
        PortErrorKind::Timeout => ("fulfillment.deadline_exceeded", "timeout"),
        PortErrorKind::InvariantViolation => {
            ("fulfillment.invalid_projection", "invariant_violation")
        }
    };
    let owner_retryable = error.retryable;
    let technical = matches!(
        error.kind,
        PortErrorKind::Unavailable | PortErrorKind::Timeout | PortErrorKind::InvariantViolation
    );
    let tenant_id_shape = uuid_shape(tenant_id);
    let cart_id_shape = uuid_shape(cart_id);
    let public_channel_slug_shape = optional_text_shape(public_channel_slug);
    let requested_locale_shape = optional_text_shape(requested_locale);
    let tenant_default_locale_shape = optional_text_shape(tenant_default_locale);
    let error = StorefrontShippingDiagnosticError;

    if technical {
        tracing::error!(
            error = ?error,
            owner = "rustok_fulfillment",
            tenant_id_shape,
            cart_id_shape,
            public_channel_slug_shape,
            requested_locale_shape,
            tenant_default_locale_shape,
            operation = "list_shipping_options",
            owner_code,
            owner_kind,
            owner_retryable,
            boundary = STOREFRONT_SHIPPING_ENRICHMENT_BOUNDARY,
            "storefront cart shipping enrichment owner read failed"
        );
    } else {
        tracing::warn!(
            error = ?error,
            owner = "rustok_fulfillment",
            tenant_id_shape,
            cart_id_shape,
            public_channel_slug_shape,
            requested_locale_shape,
            tenant_default_locale_shape,
            operation = "list_shipping_options",
            owner_code,
            owner_kind,
            owner_retryable,
            boundary = STOREFRONT_SHIPPING_ENRICHMENT_BOUNDARY,
            "storefront cart shipping enrichment owner read was rejected"
        );
    }
}

fn extract_allowed_shipping_profile_slugs_from_metadata(
    metadata: &Value,
) -> Option<BTreeSet<String>> {
    let profiles = metadata.get("shipping_profiles")?;
    let Some(profiles) = profiles.as_object() else {
        return Some(BTreeSet::new());
    };
    let Some(values) = profiles.get("allowed_slugs") else {
        return Some(BTreeSet::new());
    };
    let Some(values) = values.as_array() else {
        return Some(BTreeSet::new());
    };
    if values.is_empty() {
        return None;
    }

    let mut normalized = BTreeSet::new();
    for value in values {
        let Some(value) = value.as_str() else {
            return Some(BTreeSet::new());
        };
        let Some(value) = normalize_shipping_profile_slug(value) else {
            return Some(BTreeSet::new());
        };
        normalized.insert(value);
    }

    Some(normalized)
}

#[cfg(test)]
mod tests {
    use super::{
        StorefrontShippingSelectionValidationError, effective_shipping_profile_slug,
        is_shipping_option_compatible_with_profiles,
    };
    use crate::dto::ShippingOptionResponse;
    use chrono::Utc;
    use rust_decimal::Decimal;
    use rustok_api::PortError;
    use std::collections::BTreeSet;
    use uuid::Uuid;

    #[test]
    fn shipping_option_compatibility_uses_typed_allowed_profiles() {
        let option = ShippingOptionResponse {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            name: "Bulky Freight".to_string(),
            currency_code: "EUR".to_string(),
            amount: Decimal::new(2999, 2),
            provider_id: "manual".to_string(),
            active: true,
            allowed_shipping_profile_slugs: Some(vec![" bulky ".to_string()]),
            metadata: serde_json::json!({}),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            requested_locale: Some("en".to_string()),
            effective_locale: Some("en".to_string()),
            available_locales: vec!["en".to_string()],
            translation_revision: "rev-1".to_string(),
            translations: vec![
                rustok_fulfillment_ports::ShippingOptionTranslationResponse {
                    locale: "en".to_string(),
                    name: "Bulky Freight".to_string(),
                },
            ],
        };
        let required_profiles = BTreeSet::from([String::from("bulky")]);

        assert!(is_shipping_option_compatible_with_profiles(
            &option,
            &required_profiles,
        ));
    }

    #[test]
    fn malformed_shipping_profile_metadata_fails_closed() {
        let option = ShippingOptionResponse {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            name: "Standard".to_string(),
            currency_code: "USD".to_string(),
            amount: Decimal::new(999, 2),
            provider_id: "manual".to_string(),
            active: true,
            allowed_shipping_profile_slugs: None,
            metadata: serde_json::json!({
                "shipping_profiles": "legacy scalar"
            }),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            requested_locale: Some("en".to_string()),
            effective_locale: Some("en".to_string()),
            available_locales: vec!["en".to_string()],
            translation_revision: "rev-1".to_string(),
            translations: vec![
                rustok_fulfillment_ports::ShippingOptionTranslationResponse {
                    locale: "en".to_string(),
                    name: "Standard".to_string(),
                },
            ],
        };
        let required_profiles = BTreeSet::from([String::from("default")]);

        assert!(!is_shipping_option_compatible_with_profiles(
            &option,
            &required_profiles,
        ));
    }

    #[test]
    fn empty_shipping_profile_allow_list_is_unrestricted() {
        let mut option = ShippingOptionResponse {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            name: "Standard".to_string(),
            currency_code: "USD".to_string(),
            amount: Decimal::new(999, 2),
            provider_id: "manual".to_string(),
            active: true,
            allowed_shipping_profile_slugs: None,
            metadata: serde_json::json!({
                "shipping_profiles": {
                    "allowed_slugs": []
                }
            }),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            requested_locale: Some("en".to_string()),
            effective_locale: Some("en".to_string()),
            available_locales: vec!["en".to_string()],
            translation_revision: "rev-1".to_string(),
            translations: vec![
                rustok_fulfillment_ports::ShippingOptionTranslationResponse {
                    locale: "en".to_string(),
                    name: "Standard".to_string(),
                },
            ],
        };
        let required_profiles = BTreeSet::from([String::from("default")]);

        assert!(is_shipping_option_compatible_with_profiles(
            &option,
            &required_profiles,
        ));

        option.allowed_shipping_profile_slugs = Some(Vec::new());
        option.metadata = serde_json::json!({});
        assert!(is_shipping_option_compatible_with_profiles(
            &option,
            &required_profiles,
        ));
    }

    #[test]
    fn selection_validation_error_debug_is_redacted() {
        let error = StorefrontShippingSelectionValidationError::Owner {
            shipping_option_id: Uuid::new_v4(),
            error: PortError::validation(
                "fulfillment.internal_validation",
                "internal owner detail must stay diagnostic-only",
            ),
        };

        let debug = format!("{error:?}");
        assert_eq!(
            debug,
            "StorefrontShippingSelectionValidationError { kind: \"owner\" }"
        );
        assert!(!debug.contains("fulfillment.internal_validation"));
        assert!(!debug.contains("internal owner detail"));
    }

    #[test]
    fn effective_shipping_profile_prefers_variant_then_product_then_default() {
        let product_metadata = serde_json::json!({
            "shipping_profile": { "slug": "bulky" }
        });

        assert_eq!(
            effective_shipping_profile_slug(Some("cold-chain"), &product_metadata, Some("frozen")),
            "frozen"
        );
        assert_eq!(
            effective_shipping_profile_slug(Some("cold-chain"), &product_metadata, None),
            "cold-chain"
        );
        assert_eq!(
            effective_shipping_profile_slug(None, &product_metadata, None),
            "bulky"
        );
        assert_eq!(
            effective_shipping_profile_slug(None, &serde_json::json!({}), None),
            "default"
        );
    }
}
