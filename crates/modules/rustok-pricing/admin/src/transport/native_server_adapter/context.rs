#![allow(unused_imports, clippy::empty_line_after_outer_attr)]
use leptos::prelude::*;
use rustok_api::HostRuntimeContext;
use rustok_ui_core::normalize_optional_ui_text;
use uuid::Uuid;

use crate::core::{parse_optional_currency_code, text_or_none};

pub(crate) fn parse_required_currency_code(currency_code: String) -> Result<String, ServerFnError> {
    parse_optional_currency_code(Some(currency_code))
        .map_err(|error| ServerFnError::new(error.to_string()))?
        .ok_or_else(|| ServerFnError::new("currency_code must be a 3-letter code"))
}

#[cfg(feature = "ssr")]
pub(crate) fn parse_decimal(
    value: &str,
    field_name: &str,
) -> Result<rust_decimal::Decimal, ServerFnError> {
    <rust_decimal::Decimal as std::str::FromStr>::from_str(value.trim())
        .map_err(|_| ServerFnError::new(format!("Invalid {field_name}")))
}

#[cfg(feature = "ssr")]
pub(crate) fn parse_optional_decimal(
    value: &str,
    field_name: &str,
) -> Result<Option<rust_decimal::Decimal>, ServerFnError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(parse_decimal(trimmed, field_name)?))
    }
}

#[cfg(feature = "ssr")]
pub(crate) fn parse_optional_quantity(
    value: &str,
    field_name: &str,
) -> Result<Option<i32>, ServerFnError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    let parsed = trimmed
        .parse::<i32>()
        .map_err(|_| ServerFnError::new(format!("Invalid {field_name}")))?;
    if parsed <= 0 {
        return Err(ServerFnError::new(format!(
            "{field_name} must be greater than zero"
        )));
    }

    Ok(Some(parsed))
}

#[cfg(feature = "ssr")]
pub(crate) fn parse_optional_uuid(
    value: &str,
    field_name: &str,
) -> Result<Option<Uuid>, ServerFnError> {
    let Some(value) = text_or_none(value.to_string()) else {
        return Ok(None);
    };

    let parsed = Uuid::parse_str(value.as_str())
        .map_err(|_| ServerFnError::new(format!("Invalid {field_name}")))?;

    if parsed.is_nil() {
        return Err(ServerFnError::new(format!("Invalid {field_name}")));
    }

    Ok(Some(parsed))
}

#[cfg(feature = "ssr")]
pub(crate) fn resolve_requested_locale(
    requested: Option<String>,
    request_context_locale: Option<&str>,
    tenant_default_locale: &str,
) -> String {
    normalize_optional_ui_text(requested)
        .or_else(|| {
            request_context_locale
                .and_then(|value| normalize_optional_ui_text(Some(value.to_string())))
        })
        .or_else(|| normalize_optional_ui_text(Some(tenant_default_locale.to_string())))
        .unwrap_or_default()
}

#[cfg(feature = "ssr")]
pub(crate) fn ensure_permission(
    permissions: &[rustok_api::Permission],
    required: &[rustok_api::Permission],
    message: &str,
) -> Result<(), ServerFnError> {
    if !rustok_api::has_any_effective_permission(permissions, required) {
        return Err(ServerFnError::new(format!("Permission denied: {message}")));
    }

    Ok(())
}

#[cfg(feature = "ssr")]
pub(crate) fn parse_product_id(value: &str) -> Result<Uuid, ServerFnError> {
    Uuid::parse_str(value.trim()).map_err(|_| ServerFnError::new("Invalid product_id"))
}

#[cfg(feature = "ssr")]
pub(crate) fn selected_pricing_read_port(
    host: &HostRuntimeContext,
) -> Result<std::sync::Arc<dyn rustok_pricing_ports::PricingReadPort>, ServerFnError> {
    // Only the host's optional capability is authoritative. Do not revive a
    // deselected owner from a bare legacy Arc or from Product's native bindings.
    host.shared_get::<Option<std::sync::Arc<dyn rustok_pricing_ports::PricingReadPort>>>()
        .flatten()
        .ok_or_else(|| ServerFnError::new("Selected Pricing read capability is unavailable"))
}

#[cfg(feature = "ssr")]
pub(crate) fn selected_pricing_write_port(
    host: &HostRuntimeContext,
) -> Result<std::sync::Arc<dyn rustok_pricing_ports::PricingWritePort>, ServerFnError> {
    host.shared_get::<Option<std::sync::Arc<dyn rustok_pricing_ports::PricingWritePort>>>()
        .flatten()
        .ok_or_else(|| ServerFnError::new("Selected Pricing write capability is unavailable"))
}

/// A native request is one command invocation. This key admits the existing
/// write port; it is not a promise of durable replay across HTTP attempts.
#[cfg(feature = "ssr")]
pub(crate) fn pricing_admin_write_context(
    tenant: &rustok_api::TenantContext,
    auth: &rustok_api::AuthContext,
    request: &rustok_api::RequestContext,
    channel_slug: Option<String>,
) -> Result<rustok_api::PortContext, ServerFnError> {
    let locale = resolve_requested_locale(None, Some(&request.locale), &tenant.default_locale);
    let mut context = pricing_admin_read_context(tenant, auth, request, &locale)?
        .with_idempotency_key(format!("pricing-admin:{}", Uuid::new_v4()))
        .with_deadline(PRICING_ADMIN_WRITE_DEADLINE);
    // These commands address explicitly scoped rows/lists. No route scope inheritance.
    context.channel = channel_slug;
    Ok(context)
}

#[cfg(feature = "ssr")]
const PRICING_ADMIN_WRITE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Bound the wait even for a selected non-native writer. A lost response may
/// have committed; this legacy UI does not retain the invocation key across requests,
/// so it must refresh rather than automatically issue a new command.
#[cfg(feature = "ssr")]
pub(crate) async fn pricing_admin_write_call<T>(
    future: impl std::future::Future<Output = Result<T, rustok_api::PortError>>,
) -> Result<T, ServerFnError> {
    let result = tokio::time::timeout(PRICING_ADMIN_WRITE_DEADLINE, future).await;
    match result {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(ServerFnError::new(
            rustok_pricing_ports::map_pricing_port_error(&error).to_string(),
        )),
        Err(_) => Err(ServerFnError::new(
            "Pricing command outcome is unknown; refresh before retrying",
        )),
    }
}

#[cfg(feature = "ssr")]
pub(crate) fn pricing_admin_read_context(
    tenant: &rustok_api::TenantContext,
    auth: &rustok_api::AuthContext,
    request: &rustok_api::RequestContext,
    locale: &str,
) -> Result<rustok_api::PortContext, ServerFnError> {
    if tenant.id.is_nil()
        || auth.user_id.is_nil()
        || auth.tenant_id != tenant.id
        || request.tenant_id != tenant.id
        || request
            .user_id
            .is_some_and(|user_id| user_id != auth.user_id)
    {
        return Err(ServerFnError::new("Pricing request context is unavailable"));
    }
    let mut context = rustok_api::PortContext::new(
        tenant.id.to_string(),
        rustok_api::PortActor::user(auth.user_id.to_string()),
        locale,
        request.correlation_id.clone(),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    context.channel = request.channel_slug.clone();
    context.claims = auth.scopes.clone();
    context
        .claims
        .extend(auth.permissions.iter().map(ToString::to_string));
    Ok(context)
}

/// Verify the selected owner echoed the requested cohort and scope; an
/// inconsistent provider must not bind another Product's prices to this page.
#[cfg(feature = "ssr")]
pub(crate) fn validate_admin_quote_snapshot(
    product_id: Uuid,
    variant_ids: &[Uuid],
    requested: &rustok_pricing_ports::PriceResolutionContext,
    snapshot: &rustok_pricing_ports::ResolvedProductPricesSnapshot,
) -> Result<(), ServerFnError> {
    use std::collections::BTreeSet;
    let expected: BTreeSet<_> = variant_ids.iter().copied().collect();
    let actual: BTreeSet<_> = snapshot.items.iter().map(|item| item.variant_id).collect();
    let resolved = &snapshot.context;
    let scope_matches = resolved.currency_code == requested.currency_code
        && resolved.region_id == requested.region_id
        && resolved.price_list_id == requested.price_list_id
        && resolved.quantity == Some(requested.quantity.unwrap_or(1))
        && requested
            .channel_id
            .is_none_or(|id| resolved.channel_id == Some(id))
        && requested
            .channel_slug
            .as_ref()
            .is_none_or(|slug| resolved.channel_slug.as_ref() == Some(slug));
    if expected.len() != variant_ids.len()
        || expected.iter().any(Uuid::is_nil)
        || actual != expected
        || snapshot.items.len() != expected.len()
        || snapshot
            .items
            .iter()
            .any(|item| item.product_id != product_id)
        || !scope_matches
    {
        return Err(ServerFnError::new("Pricing quote is inconsistent"));
    }
    Ok(())
}

#[cfg(all(test, feature = "ssr"))]
mod selected_product_tests {
    use super::{selected_pricing_read_port, selected_pricing_write_port};
    #[test]
    fn missing_selected_pricing_read_binding_does_not_construct_owner() {
        let host = rustok_api::HostRuntimeContext::new(sea_orm::DatabaseConnection::default())
            .with_shared_value(rustok_test_utils::mock_transactional_event_bus());
        assert!(selected_pricing_read_port(&host).is_err());
        let host = host
            .with_shared_value(None::<std::sync::Arc<dyn rustok_pricing_ports::PricingReadPort>>);
        assert!(selected_pricing_read_port(&host).is_err());
    }
    #[test]
    fn selected_admin_quote_rejects_divergent_cohort_and_scope() {
        use rustok_pricing_ports::{
            PriceResolutionContext, ProductPriceResolutionSnapshot, ResolvedProductPricesSnapshot,
        };
        let product_id = uuid::Uuid::new_v4();
        let variant_id = uuid::Uuid::new_v4();
        let requested = PriceResolutionContext {
            currency_code: "USD".into(),
            region_id: None,
            price_list_id: None,
            channel_id: None,
            channel_slug: None,
            quantity: Some(1),
        };
        let mut snapshot = ResolvedProductPricesSnapshot {
            context: requested.clone(),
            resolved_at: Default::default(),
            items: vec![ProductPriceResolutionSnapshot {
                product_id,
                variant_id,
                price: None,
            }],
        };
        let validate = |snapshot: &ResolvedProductPricesSnapshot| {
            super::validate_admin_quote_snapshot(product_id, &[variant_id], &requested, snapshot)
        };
        assert!(validate(&snapshot).is_ok());
        snapshot.items[0].product_id = uuid::Uuid::new_v4();
        assert!(validate(&snapshot).is_err());
        snapshot.items[0].product_id = product_id;
        snapshot.items.push(snapshot.items[0].clone());
        assert!(validate(&snapshot).is_err());
        snapshot.items.pop();
        snapshot.context.currency_code = "EUR".into();
        assert!(validate(&snapshot).is_err());
    }

    #[test]
    fn missing_selected_pricing_writer_is_unavailable_even_with_event_bus() {
        let host = rustok_api::HostRuntimeContext::new(sea_orm::DatabaseConnection::default())
            .with_shared_value(rustok_test_utils::mock_transactional_event_bus());
        assert!(selected_pricing_write_port(&host).is_err());
        let host = host
            .with_shared_value(None::<std::sync::Arc<dyn rustok_pricing_ports::PricingWritePort>>);
        assert!(selected_pricing_write_port(&host).is_err());
    }
}
