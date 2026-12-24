mod brand_media;
mod catalog_channel;
mod category_image_admin;
mod checkout_reconciliation;
#[cfg(feature = "marketplace-financial")]
mod marketplace_financial;
mod mutations;
mod product_catalog;
mod product_media;
#[path = "safe_query.rs"]
mod query;
mod types;

use async_graphql::{Context, ErrorExtensions, FieldError, MergedObject, Result};
use rustok_api::Permission;
use rustok_api::{
    AuthContext, RequestContext, TenantContext, graphql::GraphQLError, has_any_effective_permission,
};

use crate::storefront_channel::public_channel_identity_available;

#[cfg(feature = "marketplace-financial")]
pub use marketplace_financial::{
    MarketplaceFinancialOperationGql, MarketplaceFinancialSweepFailureGql,
    MarketplaceFinancialSweepGql, MarketplacePaidEventGql,
};
pub use mutations::CommerceMutation;
pub use types::*;

const COMMERCE_GRAPHQL_CHANNEL_OWNER: &str = "rustok_commerce.storefront_channel";
const COMMERCE_GRAPHQL_CHANNEL_BOUNDARY: &str = "commerce_graphql_channel_admission";
const COMMERCE_GRAPHQL_CHANNEL_OPERATION: &str = "require_storefront_channel_enabled";

#[derive(Clone, Copy)]
struct CommerceGraphqlChannelDiagnosticContext {
    tenant_id_shape: &'static str,
    channel_id_shape: &'static str,
    channel_slug_shape: &'static str,
}

impl From<&RequestContext> for CommerceGraphqlChannelDiagnosticContext {
    fn from(context: &RequestContext) -> Self {
        Self {
            tenant_id_shape: uuid_shape(context.tenant_id),
            channel_id_shape: optional_uuid_shape(context.channel_id),
            channel_slug_shape: optional_text_shape(context.channel_slug.as_deref()),
        }
    }
}

struct CommerceGraphqlChannelDiagnosticError;

impl std::fmt::Debug for CommerceGraphqlChannelDiagnosticError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("redacted")
    }
}

fn uuid_shape(value: uuid::Uuid) -> &'static str {
    if value.is_nil() { "nil" } else { "non_nil" }
}

fn optional_uuid_shape(value: Option<uuid::Uuid>) -> &'static str {
    match value {
        None => "absent",
        Some(value) if value.is_nil() => "present_nil",
        Some(_) => "present_non_nil",
    }
}

fn optional_text_shape(value: Option<&str>) -> &'static str {
    match value {
        None => "absent",
        Some("") => "empty",
        Some(_) => "present",
    }
}

#[cfg(feature = "marketplace-financial")]
#[derive(MergedObject, Default)]
pub struct CommerceQueryRoot(
    query::CommerceQuery,
    checkout_reconciliation::CheckoutReconciliationQuery,
    product_catalog::ProductCatalogQuery,
    marketplace_financial::MarketplaceFinancialQuery,
);

#[cfg(not(feature = "marketplace-financial"))]
#[derive(MergedObject, Default)]
pub struct CommerceQueryRoot(
    query::CommerceQuery,
    checkout_reconciliation::CheckoutReconciliationQuery,
    product_catalog::ProductCatalogQuery,
);

pub type CommerceQuery = CommerceQueryRoot;

#[cfg(feature = "marketplace-financial")]
#[allow(non_upper_case_globals)]
pub const CommerceQuery: CommerceQueryRoot = CommerceQueryRoot(
    query::CommerceQuery,
    checkout_reconciliation::CheckoutReconciliationQuery,
    product_catalog::ProductCatalogQuery,
    marketplace_financial::MarketplaceFinancialQuery,
);

#[cfg(not(feature = "marketplace-financial"))]
#[allow(non_upper_case_globals)]
pub const CommerceQuery: CommerceQueryRoot = CommerceQueryRoot(
    query::CommerceQuery,
    checkout_reconciliation::CheckoutReconciliationQuery,
    product_catalog::ProductCatalogQuery,
);

pub(crate) const MODULE_SLUG: &str = "commerce";
pub(crate) const PRODUCT_MODULE_SLUG: &str = "product";

pub(crate) fn map_product_query_input_error(
    error: rustok_product_ports::ProductQueryInputError,
    operation: &'static str,
) -> async_graphql::Error {
    let public = rustok_product_ports::ProductPublicError::query_input();
    tracing::error!(
        validation_length = error.0.chars().count(),
        operation,
        public_code = public.code,
        correlation_id = %public.correlation_id,
        boundary = "commerce_graphql_product",
        "Product catalog input did not pass its portable contract"
    );

    async_graphql::Error::new(public.message).extend_with(|_, extensions| {
        extensions.set("code", public.code);
        extensions.set("retryable", public.retryable);
        extensions.set("correlation_id", public.correlation_id.to_string());
    })
}

pub(crate) fn current_tenant_scope(
    ctx: &Context<'_>,
    requested_tenant_id: Option<uuid::Uuid>,
    operation: &str,
) -> Result<uuid::Uuid> {
    let tenant = ctx.data::<TenantContext>().map_err(|_| {
        <FieldError as GraphQLError>::permission_denied("Tenant context is required")
    })?;
    if tenant.id.is_nil() {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "Tenant context has invalid nil ID",
        ));
    }
    if let Some(requested) = requested_tenant_id {
        if requested.is_nil() || requested != tenant.id {
            let message = format!("{operation} must use the current tenant");
            return Err(<FieldError as GraphQLError>::permission_denied(&message));
        }
    }
    Ok(tenant.id)
}

pub(crate) fn require_commerce_permission(
    ctx: &Context<'_>,
    permissions: &[Permission],
    message: &str,
) -> Result<AuthContext> {
    let auth = ctx
        .data::<AuthContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?
        .clone();
    let tenant = ctx.data::<TenantContext>().map_err(|_| {
        <FieldError as GraphQLError>::permission_denied("Tenant context is required")
    })?;

    if auth.tenant_id.is_nil() || auth.user_id.is_nil() {
        return Err(<FieldError as GraphQLError>::unauthenticated());
    }
    if tenant.id.is_nil() || auth.tenant_id != tenant.id {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "Authenticated actor is not bound to the current tenant",
        ));
    }
    if !has_any_effective_permission(&auth.permissions, permissions) {
        return Err(<FieldError as GraphQLError>::permission_denied(message));
    }

    Ok(auth)
}

pub(crate) fn product_mutation_actor(ctx: &Context<'_>) -> Result<(uuid::Uuid, uuid::Uuid)> {
    let auth = ctx
        .data::<AuthContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
    let tenant = ctx.data::<TenantContext>().map_err(|_| {
        <FieldError as GraphQLError>::permission_denied("Tenant context is required")
    })?;

    if auth.tenant_id.is_nil() || auth.user_id.is_nil() {
        return Err(<FieldError as GraphQLError>::unauthenticated());
    }
    if tenant.id.is_nil() || tenant.id != auth.tenant_id {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "Authenticated actor is not bound to the current tenant",
        ));
    }

    Ok((tenant.id, auth.user_id))
}

pub(crate) fn product_query_tenant(
    ctx: &Context<'_>,
    requested_tenant_id: uuid::Uuid,
) -> Result<uuid::Uuid> {
    let tenant = ctx.data::<TenantContext>().map_err(|_| {
        <FieldError as GraphQLError>::permission_denied("Tenant context is required")
    })?;
    if tenant.id.is_nil() || requested_tenant_id.is_nil() || requested_tenant_id != tenant.id {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "Product reads must use the current tenant",
        ));
    }
    Ok(tenant.id)
}

/// Cart GraphQL and native buyer transports share the same tenant/channel admission.
/// This check is independent of any host-rendered availability flag.
pub(crate) async fn require_storefront_cart_enabled(ctx: &Context<'_>) -> Result<()> {
    let tenant = ctx.data::<TenantContext>()?;
    let request = ctx.data::<RequestContext>()?;
    let host = ctx
        .data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
        .map(|inputs| inputs.host());
    crate::admit_storefront_cart_request(host, tenant.id, request)
        .await
        .map_err(|error| match error.kind {
            rustok_api::PortErrorKind::Forbidden => {
                async_graphql::Error::new("Cart is not available in this storefront scope")
                    .extend_with(|_, ext| ext.set("code", "MODULE_NOT_ENABLED"))
            }
            _ => <FieldError as GraphQLError>::internal_error(
                "Cart availability could not be verified",
            ),
        })
}

pub(crate) async fn require_storefront_channel_enabled(ctx: &Context<'_>) -> Result<()> {
    let Some(request_context) = ctx.data_opt::<RequestContext>() else {
        return Ok(());
    };

    let diagnostic_context = CommerceGraphqlChannelDiagnosticContext::from(request_context);
    let host = ctx
        .data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
        .map(|inputs| inputs.host());
    let tenant_id = ctx
        .data_opt::<TenantContext>()
        .map_or(request_context.tenant_id, |tenant| tenant.id);
    let enabled = public_channel_identity_available(host, tenant_id, request_context)
        .await
        .map_err(|_error| {
            let error = CommerceGraphqlChannelDiagnosticError;
            tracing::error!(
                error = ?error,
                owner = COMMERCE_GRAPHQL_CHANNEL_OWNER,
                tenant_id_shape = diagnostic_context.tenant_id_shape,
                channel_id_shape = diagnostic_context.channel_id_shape,
                channel_slug_shape = diagnostic_context.channel_slug_shape,
                operation = COMMERCE_GRAPHQL_CHANNEL_OPERATION,
                error_kind = "storage",
                public_code = "COMMERCE_AVAILABILITY_UNAVAILABLE",
                retryable = true,
                boundary = COMMERCE_GRAPHQL_CHANNEL_BOUNDARY,
                "commerce GraphQL channel identity check failed"
            );
            <FieldError as GraphQLError>::internal_error(
                "Commerce availability could not be verified",
            )
        })?;

    if !enabled {
        tracing::warn!(
            owner = COMMERCE_GRAPHQL_CHANNEL_OWNER,
            tenant_id_shape = diagnostic_context.tenant_id_shape,
            channel_id_shape = diagnostic_context.channel_id_shape,
            channel_slug_shape = diagnostic_context.channel_slug_shape,
            operation = COMMERCE_GRAPHQL_CHANNEL_OPERATION,
            error_kind = "channel_unavailable",
            public_code = "MODULE_NOT_ENABLED",
            retryable = false,
            boundary = COMMERCE_GRAPHQL_CHANNEL_BOUNDARY,
            "commerce GraphQL request channel is unavailable"
        );
        return Err(
            async_graphql::Error::new("The current storefront channel is unavailable")
                .extend_with(|_, ext| ext.set("code", "MODULE_NOT_ENABLED")),
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::current_tenant_scope;
    use async_graphql::{EmptyMutation, EmptySubscription, Object, Schema};
    use rustok_api::TenantContext;
    use uuid::Uuid;

    struct Query;

    #[Object]
    impl Query {
        async fn tenant(
            &self,
            ctx: &async_graphql::Context<'_>,
            requested: Option<Uuid>,
        ) -> async_graphql::Result<Uuid> {
            current_tenant_scope(ctx, requested, "test")
        }

        async fn storefront_channel(
            &self,
            ctx: &async_graphql::Context<'_>,
        ) -> async_graphql::Result<bool> {
            super::require_storefront_channel_enabled(ctx).await?;
            Ok(true)
        }
    }

    struct ChannelOwner(Uuid, Uuid);

    #[async_trait::async_trait]
    impl rustok_channel_ports::ActiveChannelSelectionPort for ChannelOwner {
        async fn resolve_active_selection(
            &self,
            context: rustok_api::PortContext,
            selector: rustok_channel_ports::ChannelSelection,
        ) -> std::result::Result<rustok_channel_ports::ActiveChannelSelection, rustok_api::PortError>
        {
            assert_eq!(context.tenant_id, self.0.to_string());
            if selector
                != (rustok_channel_ports::ChannelSelection::IdAndSlug {
                    id: self.1,
                    slug: "web".into(),
                })
            {
                return Err(rustok_api::PortError::not_found(
                    "channel.inactive",
                    "Channel not found",
                ));
            }
            Ok(rustok_channel_ports::ActiveChannelSelection {
                tenant_id: self.0,
                id: self.1,
                slug: "web".into(),
            })
        }
    }

    #[tokio::test]
    async fn storefront_channel_graphql_uses_the_host_port_without_channel_tables() {
        use rustok_api::{HostRuntimeContext, RequestContext, graphql::GraphqlRuntimeInputs};

        let tenant_id = Uuid::new_v4();
        let channel_id = Uuid::new_v4();
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let provider: std::sync::Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort> =
            std::sync::Arc::new(ChannelOwner(tenant_id, channel_id));
        let host = HostRuntimeContext::new(db).with_shared_value(provider);
        let schema = Schema::build(Query, EmptyMutation, EmptySubscription)
            .data(GraphqlRuntimeInputs::new(host))
            .finish();

        for (id, slug, expected) in [
            (Some(channel_id), Some("web"), true),
            (Some(channel_id), Some("other"), false),
            (None, Some("web"), false),
            (None, None, true),
        ] {
            let request = RequestContext {
                tenant_id,
                user_id: None,
                channel_id: id,
                channel_slug: slug.map(str::to_owned),
                channel_resolution_source: None,
                locale: "en".into(),
                correlation_id: "commerce-graphql-channel-test".into(),
            };
            let response = schema
                .execute(async_graphql::Request::new("{ storefrontChannel }").data(request))
                .await;
            assert_eq!(
                response.errors.is_empty(),
                expected,
                "{:?}",
                response.errors
            );
            if !expected {
                assert_eq!(
                    response.errors[0].extensions.as_ref().unwrap().get("code"),
                    Some(&async_graphql::Value::from("MODULE_NOT_ENABLED")),
                );
            }
        }
    }

    #[tokio::test]
    async fn tenant_scope_rejects_cross_tenant_override() {
        let current = Uuid::new_v4();
        let schema = Schema::build(Query, EmptyMutation, EmptySubscription)
            .data(TenantContext {
                id: current,
                name: "Tenant".to_string(),
                slug: "tenant".to_string(),
                domain: None,
                settings: serde_json::json!({}),
                default_locale: "en".to_string(),
                is_active: true,
            })
            .finish();
        let response = schema
            .execute(format!("{{ tenant(requested: \"{}\") }}", Uuid::new_v4()))
            .await;
        assert!(!response.errors.is_empty());
    }

    #[tokio::test]
    async fn tenant_scope_rejects_nil_requested_tenant() {
        let current = Uuid::new_v4();
        let schema = Schema::build(Query, EmptyMutation, EmptySubscription)
            .data(TenantContext {
                id: current,
                name: "Tenant".to_string(),
                slug: "tenant".to_string(),
                domain: None,
                settings: serde_json::json!({}),
                default_locale: "en".to_string(),
                is_active: true,
            })
            .finish();
        let response = schema
            .execute(format!("{{ tenant(requested: \"{}\") }}", Uuid::nil()))
            .await;
        assert!(!response.errors.is_empty());
    }

    #[tokio::test]
    async fn tenant_scope_rejects_nil_current_tenant() {
        let schema = Schema::build(Query, EmptyMutation, EmptySubscription)
            .data(TenantContext {
                id: Uuid::nil(),
                name: "Tenant".to_string(),
                slug: "tenant".to_string(),
                domain: None,
                settings: serde_json::json!({}),
                default_locale: "en".to_string(),
                is_active: true,
            })
            .finish();
        let response = schema.execute("{ tenant(requested: null) }").await;
        assert!(!response.errors.is_empty());
    }
}
