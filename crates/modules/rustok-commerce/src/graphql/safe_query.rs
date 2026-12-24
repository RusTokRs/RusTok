#[path = "safe_query/query_error_boundary.rs"]
mod query_error_boundary;

pub(crate) const MODULE_SLUG: &str = super::MODULE_SLUG;
pub(crate) const PRODUCT_MODULE_SLUG: &str = super::PRODUCT_MODULE_SLUG;

pub(crate) mod types {
    pub(crate) use super::super::types::*;
}

pub(crate) fn current_tenant_scope(
    ctx: &::async_graphql::Context<'_>,
    requested_tenant_id: Option<uuid::Uuid>,
    operation: &str,
) -> Result<uuid::Uuid, query_error_boundary::BoundaryError> {
    super::current_tenant_scope(ctx, requested_tenant_id, operation).map_err(Into::into)
}

pub(crate) fn product_query_tenant(
    ctx: &::async_graphql::Context<'_>,
    requested_tenant_id: uuid::Uuid,
) -> Result<uuid::Uuid, query_error_boundary::BoundaryError> {
    super::product_query_tenant(ctx, requested_tenant_id).map_err(Into::into)
}

pub(crate) fn require_commerce_permission(
    ctx: &::async_graphql::Context<'_>,
    permissions: &[::rustok_api::Permission],
    message: &str,
) -> Result<::rustok_api::AuthContext, query_error_boundary::BoundaryError> {
    super::require_commerce_permission(ctx, permissions, message).map_err(Into::into)
}

pub(crate) async fn require_catalog_channel_enabled(
    ctx: &::async_graphql::Context<'_>,
) -> Result<(), query_error_boundary::BoundaryError> {
    super::catalog_channel::require_catalog_channel_enabled(ctx)
        .await
        .map_err(Into::into)
}

pub(crate) async fn require_storefront_channel_enabled(
    ctx: &::async_graphql::Context<'_>,
) -> Result<(), query_error_boundary::BoundaryError> {
    super::require_storefront_channel_enabled(ctx)
        .await
        .map_err(Into::into)
}

pub(crate) async fn require_pricing_storefront_channel_enabled(
    ctx: &::async_graphql::Context<'_>,
) -> Result<(), query_error_boundary::BoundaryError> {
    if ctx
        .data_opt::<::rustok_api::graphql::GraphqlRuntimeInputs>()
        .is_some()
    {
        require_catalog_channel_enabled(ctx).await
    } else {
        // Detached schemas retain the explicit local fixture admission.
        require_storefront_channel_enabled(ctx).await
    }
}

pub(crate) async fn require_storefront_cart_enabled(
    ctx: &::async_graphql::Context<'_>,
) -> Result<(), query_error_boundary::BoundaryError> {
    super::require_storefront_cart_enabled(ctx)
        .await
        .map_err(Into::into)
}

#[path = "safe_query/source.rs"]
mod source;

pub use source::CommerceQuery;

pub(super) async fn resolve_cart_shipping_channel(
    ctx: &::async_graphql::Context<'_>,
    tenant_id: uuid::Uuid,
    cart: &crate::dto::CartResponse,
) -> ::async_graphql::Result<Option<String>> {
    source::resolve_cart_shipping_channel(ctx, tenant_id, cart)
        .await
        .map_err(Into::into)
}

/// Typed GraphQL product error mapper owned by the query boundary, mirroring the
/// root GraphQL facade mapper: the public envelope stays static and bounded.
pub(crate) fn map_product_query_input_error(
    error: rustok_product_ports::ProductQueryInputError,
    operation: &'static str,
) -> ::async_graphql::Error {
    super::map_product_query_input_error(error, operation)
}
