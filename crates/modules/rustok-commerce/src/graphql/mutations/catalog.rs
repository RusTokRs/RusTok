use async_graphql::{Context, ErrorExtensions, MaybeUndefined, Object, Result};
use rustok_api::graphql::require_module_enabled;
use rustok_api::{
    AuthContext, Patch, Permission, PortActor, PortContext, PortError, PortErrorKind,
    RequestContext, TenantContext,
};
use std::time::Duration;
use uuid::Uuid;

use rustok_product_bundles_ports::scoped_caller_idempotency_key as scoped_bundle_caller_key;
use rustok_product_ports::{ProductCatalogSchemaWritePort, scoped_caller_idempotency_key};
use rustok_product_relations_ports::scoped_caller_idempotency_key as scoped_relation_caller_key;

use super::super::{
    PRODUCT_MODULE_SLUG as MODULE_SLUG, product_mutation_actor, require_commerce_permission,
    types::*,
};
use super::helpers::*;

const PRODUCT_COMMAND_DEADLINE: Duration = Duration::from_secs(2);
const MAX_PRODUCT_GRAPHQL_IDEMPOTENCY_KEY_LENGTH: usize = 191;

#[derive(Default)]
pub struct CommerceCatalogMutation;

fn invalid_catalog_input(error: impl std::fmt::Debug) -> async_graphql::Error {
    tracing::warn!(
        error = ?error,
        operation = "product_catalog_mutation",
        "invalid product catalog mutation input"
    );
    async_graphql::Error::new("Invalid product catalog input")
        .extend_with(|_, extensions| extensions.set("code", "INVALID_PRODUCT_CATALOG_INPUT"))
}

fn invalid_product_idempotency_key(message: impl Into<String>) -> async_graphql::Error {
    async_graphql::Error::new(message.into())
        .extend_with(|_, extensions| extensions.set("code", "BAD_USER_INPUT"))
}

pub(crate) fn product_command_port(
    ctx: &Context<'_>,
    context: &PortContext,
    operation: &'static str,
) -> Result<std::sync::Arc<dyn rustok_product_ports::ProductCatalogCommandPort>> {
    let db = ctx.data::<sea_orm::DatabaseConnection>()?;
    let event_bus = ctx.data::<rustok_core::events::TransactionalEventBus>()?;
    crate::graphql_runtime::selected_product_command_port(ctx, db.clone(), event_bus.clone())
        .ok_or_else(|| {
            product_command_port_error(
                context,
                PortError::unavailable(
                    "product.command_port_unavailable",
                    "Product command provider is unavailable",
                ),
                operation,
            )
        })
}

fn product_command_context(
    ctx: &Context<'_>,
    actor: (Uuid, Uuid),
    product_id: Option<Uuid>,
    idempotency_key: String,
    operation: &'static str,
) -> Result<PortContext> {
    let (tenant_id, user_id) = actor;
    let caller_key = idempotency_key.trim();
    if caller_key.is_empty() {
        return Err(invalid_product_idempotency_key(
            "Product mutation idempotency key must not be empty",
        ));
    }
    if caller_key.len() > MAX_PRODUCT_GRAPHQL_IDEMPOTENCY_KEY_LENGTH {
        return Err(invalid_product_idempotency_key(format!(
            "Product mutation idempotency key must contain at most {MAX_PRODUCT_GRAPHQL_IDEMPOTENCY_KEY_LENGTH} bytes"
        )));
    }

    let tenant = ctx.data::<TenantContext>()?;
    let auth = ctx.data::<AuthContext>()?;
    let request_context = ctx.data_opt::<RequestContext>();
    let locale = request_context
        .map(|request| request.locale.clone())
        .unwrap_or_else(|| tenant.default_locale.clone());

    let scoped_key =
        scoped_caller_idempotency_key(tenant_id, user_id, operation, product_id, caller_key);

    let mut context = PortContext::new(
        tenant_id.to_string(),
        PortActor::user(user_id.to_string()),
        locale,
        scoped_key.clone(),
    )
    .with_idempotency_key(scoped_key)
    .with_deadline(PRODUCT_COMMAND_DEADLINE);
    for permission in &auth.permissions {
        context = context.with_claim(permission.to_string());
    }
    if let Some(channel) = request_context
        .and_then(|request| request.channel_slug.as_deref())
        .map(str::trim)
        .filter(|channel| !channel.is_empty())
    {
        context = context.with_channel(channel);
    }
    Ok(context)
}

fn product_schema_write_context(
    ctx: &Context<'_>,
    actor: (Uuid, Uuid),
    product_id: Option<Uuid>,
    idempotency_key: String,
    operation: &'static str,
) -> Result<PortContext> {
    product_command_context(ctx, actor, product_id, idempotency_key, operation)
}

fn product_command_error_outcome(error: &PortError) -> &'static str {
    if rustok_product_ports::product_catalog_command_error_is_terminal(error) {
        "rejected"
    } else {
        "unknown"
    }
}

pub(crate) fn product_command_port_error(
    context: &PortContext,
    error: PortError,
    operation: &'static str,
) -> async_graphql::Error {
    let (message, code) = match (&error.kind, error.code.as_str()) {
        (PortErrorKind::Unavailable | PortErrorKind::Timeout, _) => (
            "Product data is temporarily unavailable",
            "PRODUCT_TEMPORARILY_UNAVAILABLE",
        ),
        (PortErrorKind::NotFound, "product.dependency_not_found") => (
            "Referenced product resource was not found",
            "PRODUCT_DEPENDENCY_NOT_FOUND",
        ),
        (PortErrorKind::Conflict, "product.conflict") => (
            "Product request conflicts with the current state",
            "PRODUCT_CONFLICT",
        ),
        (PortErrorKind::NotFound, "product.variant_not_found") => {
            ("Product variant was not found", "PRODUCT_VARIANT_NOT_FOUND")
        }
        (PortErrorKind::NotFound, "product.image_not_found") => {
            ("Product image was not found", "PRODUCT_IMAGE_NOT_FOUND")
        }
        (PortErrorKind::NotFound, _) => ("Product was not found", "PRODUCT_NOT_FOUND"),
        (PortErrorKind::Conflict, "product.cannot_delete_only_variant") => (
            "Cannot delete the only variant of a product",
            "CANNOT_DELETE_ONLY_VARIANT",
        ),
        (PortErrorKind::Conflict, "product.duplicate_handle") => (
            "Product handle conflicts with an existing product",
            "DUPLICATE_HANDLE",
        ),
        (PortErrorKind::Conflict, "product.duplicate_sku") => (
            "Product SKU conflicts with an existing product",
            "DUPLICATE_SKU",
        ),
        (PortErrorKind::Conflict, "product.lifecycle_conflict") => (
            "Published products must be archived before removal",
            "CANNOT_DELETE_PUBLISHED",
        ),
        (PortErrorKind::Conflict, "product.revision_conflict") => (
            "Product was modified by another editor; reload it and apply your changes again",
            "PRODUCT_REVISION_CONFLICT",
        ),
        (PortErrorKind::Conflict, "product.variant_axes_preview_required") => (
            "Preview the exact axes proposal before applying it",
            "PRODUCT_VARIANT_AXES_PREVIEW_REQUIRED",
        ),
        (PortErrorKind::Conflict, "product.variant_axes_stale") => (
            "Product axes or assignments changed; preview the proposal again",
            "PRODUCT_VARIANT_AXES_STALE",
        ),
        (PortErrorKind::Conflict, "product.variant_axes_conflict") => (
            "Resolve the missing assignments and duplicate combinations reported by preview",
            "PRODUCT_VARIANT_AXES_CONFLICT",
        ),
        (PortErrorKind::Conflict, "product.variant_axes_limit_exceeded") => (
            "Atomic reconfiguration supports at most 256 variants, 32 axes and 256 options per axis; no changes were made",
            "PRODUCT_VARIANT_AXES_LIMIT_EXCEEDED",
        ),
        (PortErrorKind::Validation, "product.revision_required") => (
            "Product update requires the revision of the document that was read",
            "PRODUCT_REVISION_REQUIRED",
        ),
        (PortErrorKind::Validation, "product.no_variants") => {
            ("Product requires at least one variant", "NO_VARIANTS")
        }
        (PortErrorKind::Validation, _) => ("Product request is invalid", "PRODUCT_VALIDATION"),
        (PortErrorKind::Forbidden, _) => ("Product access is denied", "PRODUCT_ACCESS_DENIED"),
        (PortErrorKind::Conflict | PortErrorKind::InvariantViolation, _) => (
            "Product operation could not be completed safely",
            "PRODUCT_OPERATION_FAILED",
        ),
    };

    let deletion_failure = rustok_product::error::inventory_deletion_public_failure(&error)
        .or_else(|| rustok_product::error::inventory_quantity_public_failure(&error));
    let (message, code) = if let Some((message, code, _)) = deletion_failure {
        (message, code)
    } else {
        (message, code)
    };

    tracing::error!(
        operation,
        owner_code_length = error.code.chars().count(),
        retryable = error.retryable,
        correlation_id = %context.correlation_id,
        tenant_id_length = context.tenant_id.chars().count(),
        public_code = code,
        "Product GraphQL owner command failed"
    );

    // Only this owner-defined code carries bounded UUID/closed-reason diagnostics.
    // Other owner text remains redacted by the exhaustive mapping above.
    let message = if error.kind == PortErrorKind::Conflict
        && error.code == "product.variant_axis_policy_conflict"
    {
        error.message.as_str()
    } else {
        message
    };
    let code = if error.code == "product.variant_axis_policy_conflict"
        && error.kind == PortErrorKind::Conflict
    {
        "PRODUCT_VARIANT_AXIS_POLICY_CONFLICT"
    } else {
        code
    };
    async_graphql::Error::new(message).extend_with(|_, extensions| {
        extensions.set("code", code);
        extensions.set(
            "retryable",
            if deletion_failure.is_some() {
                false
            } else {
                error.retryable
            },
        );
        extensions.set(
            "outcome",
            if operation == "preview_variant_axes" {
                "unknown" // A read must never finalize an earlier uncertain mutation.
            } else {
                product_command_error_outcome(&error)
            },
        );
        extensions.set("correlation_id", context.correlation_id.clone());
    })
}

fn product_schema_write_port(
    ctx: &Context<'_>,
    context: &PortContext,
) -> Result<std::sync::Arc<dyn ProductCatalogSchemaWritePort>> {
    let db = ctx.data::<sea_orm::DatabaseConnection>()?;
    let events = ctx.data::<rustok_core::events::TransactionalEventBus>()?;
    crate::graphql_runtime::selected_product_schema_write_port(ctx, db.clone(), events.clone())
        .ok_or_else(|| {
            tracing::error!(
                correlation_id = %context.correlation_id,
                tenant_id = %context.tenant_id,
                code = "product.schema_write_port_unavailable",
                "Product GraphQL schema-write capability is unavailable"
            );
            async_graphql::Error::new("Product data is temporarily unavailable").extend_with(
                |_, extensions| {
                    extensions.set("code", "PRODUCT_TEMPORARILY_UNAVAILABLE");
                    extensions.set("retryable", true);
                    extensions.set("correlation_id", context.correlation_id.clone());
                },
            )
        })
}

/// Validates one GraphQL idempotency key for a scoped catalog write command.
fn validate_scoped_idempotency_key<'a>(idempotency_key: &'a str, subject: &str) -> Result<&'a str> {
    let caller_key = idempotency_key.trim();
    if caller_key.is_empty() {
        return Err(invalid_product_idempotency_key(format!(
            "{subject} mutation idempotency key must not be empty"
        )));
    }
    if caller_key.len() > MAX_PRODUCT_GRAPHQL_IDEMPOTENCY_KEY_LENGTH {
        return Err(invalid_product_idempotency_key(format!(
            "{subject} mutation idempotency key must contain at most {MAX_PRODUCT_GRAPHQL_IDEMPOTENCY_KEY_LENGTH} bytes"
        )));
    }
    Ok(caller_key)
}

/// Owner family of a scoped catalog write command, used for bounded public error copy.
#[derive(Clone, Copy)]
enum CatalogWriteDomain {
    Relation,
    Bundle,
}

impl CatalogWriteDomain {
    fn code_prefix(self) -> &'static str {
        match self {
            Self::Relation => "PRODUCT_RELATION",
            Self::Bundle => "PRODUCT_BUNDLE",
        }
    }

    fn conflict_message(self) -> &'static str {
        match self {
            Self::Relation => "Product relation already exists",
            Self::Bundle => "Product bundle slug conflicts with an existing bundle",
        }
    }

    fn not_found_message(self) -> &'static str {
        match self {
            Self::Relation => "Product relation or its target product was not found",
            Self::Bundle => "Product bundle was not found",
        }
    }
}

fn catalog_write_command_error(
    domain: CatalogWriteDomain,
    operation: &'static str,
    error: PortError,
) -> async_graphql::Error {
    let prefix = domain.code_prefix();
    let (message, code) = match (&error.kind, error.code.as_str()) {
        (
            PortErrorKind::Unavailable | PortErrorKind::Timeout,
            "outbox.operation_receipt_in_progress",
        ) => (
            "The same catalog write is still being processed and can be retried".to_string(),
            "CATALOG_OPERATION_IN_PROGRESS".to_string(),
        ),
        (PortErrorKind::Unavailable | PortErrorKind::Timeout, _) => (
            "Catalog data is temporarily unavailable".to_string(),
            format!("{prefix}_TEMPORARILY_UNAVAILABLE"),
        ),
        (PortErrorKind::Validation, "outbox.operation_receipt_identity_invalid") => (
            "Idempotency key is invalid".to_string(),
            "BAD_USER_INPUT".to_string(),
        ),
        (PortErrorKind::Validation, _) => (
            "Catalog write request is invalid".to_string(),
            format!("{prefix}_VALIDATION"),
        ),
        (PortErrorKind::Conflict, "outbox.operation_receipt_conflict") => (
            "This idempotency key was already used with a different request".to_string(),
            "IDEMPOTENCY_KEY_CONFLICT".to_string(),
        ),
        (PortErrorKind::Conflict, _) => (
            domain.conflict_message().to_string(),
            format!("{prefix}_CONFLICT"),
        ),
        (PortErrorKind::NotFound, _) => (
            domain.not_found_message().to_string(),
            format!("{prefix}_NOT_FOUND"),
        ),
        (PortErrorKind::Forbidden, _) => (
            "Catalog write access is denied".to_string(),
            format!("{prefix}_ACCESS_DENIED"),
        ),
        (PortErrorKind::InvariantViolation, _) => (
            "Catalog write operation could not be completed safely".to_string(),
            format!("{prefix}_OPERATION_FAILED"),
        ),
    };

    tracing::error!(
        operation,
        internal_code = %error.code,
        retryable = error.retryable,
        public_code = %code,
        "Catalog GraphQL owner command failed"
    );

    async_graphql::Error::new(message).extend_with(|_, extensions| {
        extensions.set("code", code);
        extensions.set("retryable", error.retryable);
    })
}

fn relation_command_graphql_error(
    operation: &'static str,
    error: PortError,
) -> async_graphql::Error {
    catalog_write_command_error(CatalogWriteDomain::Relation, operation, error)
}

async fn selected_relation_write<T>(
    operation: &'static str,
    future: impl std::future::Future<Output = std::result::Result<T, PortError>>,
) -> Result<T> {
    tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .map_err(|_| {
            relation_command_graphql_error(
                operation,
                PortError::timeout(
                    "product_relation.command_timeout",
                    "Product relation command outcome is unknown; retry with the same identity",
                ),
            )
        })?
        .map_err(|error| relation_command_graphql_error(operation, error))
}

fn relation_write_context(
    ctx: &Context<'_>,
    tenant_id: Uuid,
    user_id: Uuid,
    key: String,
) -> PortContext {
    let request = ctx.data_opt::<rustok_api::RequestContext>();
    let mut context = PortContext::new(
        tenant_id.to_string(),
        PortActor::user(user_id.to_string()),
        request.map(|r| r.locale.as_str()).unwrap_or("en"),
        request
            .map(|r| r.correlation_id.clone())
            .unwrap_or_else(|| key.clone()),
    )
    .with_idempotency_key(key)
    .with_deadline(std::time::Duration::from_secs(5));
    context.channel = request.and_then(|r| r.channel_slug.clone());
    context.claims.push(Permission::PRODUCTS_UPDATE.to_string());
    context
}

fn bundle_command_graphql_error(operation: &'static str, error: PortError) -> async_graphql::Error {
    catalog_write_command_error(CatalogWriteDomain::Bundle, operation, error)
}

fn bundle_write_port(
    ctx: &Context<'_>,
    operation: &'static str,
) -> Result<std::sync::Arc<dyn rustok_product_bundles_ports::ProductBundlesWritePort>> {
    crate::graphql_runtime::selected_bundles_write_port(ctx).ok_or_else(|| {
        bundle_command_graphql_error(
            operation,
            PortError::unavailable(
                "product_bundle.write_provider_missing",
                "Product Bundles write provider is unavailable",
            ),
        )
    })
}

fn bundle_write_context(
    ctx: &Context<'_>,
    tenant_id: Uuid,
    user_id: Uuid,
    key: String,
    permission: Permission,
) -> PortContext {
    let mut context = relation_write_context(ctx, tenant_id, user_id, key);
    context.claims = vec![permission.to_string()];
    context
}

async fn selected_bundle_write<T>(
    operation: &'static str,
    future: impl std::future::Future<Output = std::result::Result<T, PortError>>,
) -> Result<T> {
    tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .map_err(|_| {
            bundle_command_graphql_error(
                operation,
                PortError::timeout(
                    "product_bundle.command_timeout",
                    "Product bundle command outcome is unknown; retry with the same identity",
                ),
            )
        })?
        .map_err(|error| bundle_command_graphql_error(operation, error))
}

fn bundle_write_mismatch(operation: &'static str) -> async_graphql::Error {
    bundle_command_graphql_error(
        operation,
        PortError::invariant_violation(
            "product_bundle.response_mismatch",
            "Product bundle write result is inconsistent",
        ),
    )
}

fn brand_write_error(error: PortError, replayable: bool) -> async_graphql::Error {
    let (code, message, logo) = match error.code.as_str() {
        "brand.logo_invalid" => (
            "BRAND_LOGO_INVALID",
            "Choose an available public image from Media in this store for the brand logo",
            true,
        ),
        "brand.logo_unavailable" => (
            "BRAND_LOGO_UNAVAILABLE",
            "The brand logo could not be checked. Try again when Media is available",
            true,
        ),
        _ => match error.kind {
            PortErrorKind::Validation => ("BRAND_VALIDATION", "Invalid Brand request", false),
            PortErrorKind::NotFound => ("BRAND_NOT_FOUND", "Brand was not found", false),
            PortErrorKind::Conflict => (
                "BRAND_CONFLICT",
                "Brand command conflicts with an existing operation",
                false,
            ),
            PortErrorKind::Forbidden => (
                "BRAND_ACCESS_DENIED",
                "Brand operation is not permitted",
                false,
            ),
            PortErrorKind::InvariantViolation => (
                "BRAND_OPERATION_FAILED",
                "Brand command result could not be verified",
                false,
            ),
            _ if !replayable => (
                "BRAND_TEMPORARILY_UNAVAILABLE",
                "Brand command could not be confirmed; refresh before trying again",
                false,
            ),
            _ => (
                "BRAND_TEMPORARILY_UNAVAILABLE",
                "Brand command could not be confirmed; retry with the same identity",
                false,
            ),
        },
    };
    async_graphql::Error::new(message).extend_with(|_, extensions| {
        extensions.set("code", code);
        extensions.set("retryable", replayable && error.retryable);
        if logo {
            extensions.set("field", "logoMediaId");
        }
    })
}
fn brand_write_port(
    ctx: &Context<'_>,
    replayable: bool,
) -> Result<std::sync::Arc<dyn rustok_brand_ports::BrandCatalogWritePort>> {
    crate::graphql_runtime::selected_brand_write_port(ctx).ok_or_else(|| {
        brand_write_error(
            PortError::unavailable(
                "brand.write_provider_missing",
                "Brand write provider is unavailable",
            ),
            replayable,
        )
    })
}
fn brand_write_context(
    ctx: &Context<'_>,
    tenant_id: Uuid,
    user_id: Uuid,
    operation: &'static str,
    subject: Option<Uuid>,
    caller_key: Option<String>,
) -> Result<PortContext> {
    let key = match caller_key {
        Some(key) => validate_scoped_idempotency_key(&key, "Brand")?.to_owned(),
        None => Uuid::new_v4().to_string(),
    };
    let key = rustok_brand_ports::scoped_caller_idempotency_key(
        tenant_id, user_id, operation, subject, &key,
    );
    let mut context = relation_write_context(ctx, tenant_id, user_id, key);
    context.claims = vec![Permission::PRODUCTS_MANAGE.to_string()];
    Ok(context)
}
async fn selected_brand_write<T>(
    future: impl std::future::Future<Output = std::result::Result<T, PortError>>,
    replayable: bool,
) -> Result<T> {
    tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .map_err(|_| {
            brand_write_error(
                PortError::timeout("brand.command_timeout", "Brand command outcome is unknown"),
                replayable,
            )
        })?
        .map_err(|error| brand_write_error(error, replayable))
}
fn brand_write_mismatch(replayable: bool) -> async_graphql::Error {
    brand_write_error(
        PortError::invariant_violation(
            "brand.response_mismatch",
            "Brand command result could not be verified",
        ),
        replayable,
    )
}

#[Object]
impl CommerceCatalogMutation {
    async fn create_product(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        input: CreateProductInput,
    ) -> Result<GqlProduct> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_CREATE],
            "Permission denied: products:create required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;

        let domain_input = convert_create_product_input(input)?;
        let port_context = product_command_context(
            ctx,
            (tenant_id, user_id),
            None,
            idempotency_key,
            "create_product",
        )?;
        let product = product_command_port(ctx, &port_context, "create_product")?
            .create_product(port_context.clone(), domain_input)
            .await
            .map_err(|error| product_command_port_error(&port_context, error, "create_product"))?;

        Ok(product.into())
    }

    async fn update_product(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        id: Uuid,
        input: UpdateProductInput,
    ) -> Result<GqlProduct> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;

        let domain_input = crate::dto::UpdateProductInput {
            attribute_values: convert_product_attribute_batches(input.attribute_values)?,
            translations: input.translations.map(|translations| {
                translations
                    .into_iter()
                    .map(|translation| crate::dto::ProductTranslationInput {
                        locale: translation.locale,
                        title: translation.title,
                        handle: translation.handle,
                        description: translation.description,
                        meta_title: translation.meta_title,
                        meta_description: translation.meta_description,
                    })
                    .collect()
            }),
            seller_id: graphql_patch(input.seller_id),
            vendor: graphql_patch(input.vendor),
            product_type: graphql_patch(input.product_type),
            shipping_profile_slug: graphql_patch(input.shipping_profile_slug),
            primary_category_id: graphql_patch(input.primary_category_id),
            tags: input.tags,
            metadata: input.custom_fields.map(|cf| cf.0),
            brands: input
                .brands
                .map(|brands| convert_product_brand_inputs(Some(brands))),
            status: input.status.map(Into::into),
            expected_revision: input.revision,
        };

        let port_context = product_command_context(
            ctx,
            (tenant_id, user_id),
            Some(id),
            idempotency_key,
            "update_product",
        )?;
        let product = product_command_port(ctx, &port_context, "update_product")?
            .update_product(port_context.clone(), id, domain_input)
            .await
            .map_err(|error| product_command_port_error(&port_context, error, "update_product"))?;

        Ok(product.into())
    }

    async fn set_product_variant_axes(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        product_id: Uuid,
        input: SetVariantAxesInputObject,
    ) -> Result<Vec<GqlVariantAxisConfig>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;

        let domain_input = input.into();
        let port_context = product_command_context(
            ctx,
            (tenant_id, user_id),
            Some(product_id),
            idempotency_key,
            "set_product_variant_axes",
        )?;
        let axes = product_command_port(ctx, &port_context, "set_product_variant_axes")?
            .set_variant_axes(port_context.clone(), product_id, domain_input)
            .await
            .map_err(|error| {
                product_command_port_error(&port_context, error, "set_product_variant_axes")
            })?;

        Ok(axes.into_iter().map(Into::into).collect())
    }

    async fn publish_product(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        id: Uuid,
    ) -> Result<GqlProduct> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;

        let port_context = product_command_context(
            ctx,
            (tenant_id, user_id),
            Some(id),
            idempotency_key,
            "publish_product",
        )?;
        let product = product_command_port(ctx, &port_context, "publish_product")?
            .publish_product(port_context.clone(), id)
            .await
            .map_err(|error| product_command_port_error(&port_context, error, "publish_product"))?;

        Ok(product.into())
    }

    async fn unpublish_product(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        id: Uuid,
    ) -> Result<GqlProduct> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;

        let port_context = product_command_context(
            ctx,
            (tenant_id, user_id),
            Some(id),
            idempotency_key,
            "unpublish_product",
        )?;
        let product = product_command_port(ctx, &port_context, "unpublish_product")?
            .unpublish_product(port_context.clone(), id)
            .await
            .map_err(|error| {
                product_command_port_error(&port_context, error, "unpublish_product")
            })?;

        Ok(product.into())
    }

    async fn archive_product(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        id: Uuid,
    ) -> Result<GqlProduct> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;

        let port_context = product_command_context(
            ctx,
            (tenant_id, user_id),
            Some(id),
            idempotency_key,
            "archive_product",
        )?;
        let product = product_command_port(ctx, &port_context, "archive_product")?
            .archive_product(port_context.clone(), id)
            .await
            .map_err(|error| product_command_port_error(&port_context, error, "archive_product"))?;

        Ok(product.into())
    }

    async fn delete_product(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        id: Uuid,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_DELETE],
            "Permission denied: products:delete required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;

        let port_context = product_command_context(
            ctx,
            (tenant_id, user_id),
            Some(id),
            idempotency_key,
            "delete_product",
        )?;
        product_command_port(ctx, &port_context, "delete_product")?
            .delete_product(port_context.clone(), id)
            .await
            .map_err(|error| product_command_port_error(&port_context, error, "delete_product"))?;

        Ok(true)
    }

    async fn create_product_variant(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        product_id: Uuid,
        input: CreateVariantInput,
    ) -> Result<GqlVariant> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;

        let domain_input = convert_create_variant_input(input)?;
        let port_context = product_command_context(
            ctx,
            (tenant_id, user_id),
            Some(product_id),
            idempotency_key,
            "create_product_variant",
        )?;
        let variant = product_command_port(ctx, &port_context, "create_product_variant")?
            .create_variant(port_context.clone(), product_id, domain_input)
            .await
            .map_err(|error| {
                product_command_port_error(&port_context, error, "create_product_variant")
            })?;

        Ok(variant.into())
    }

    async fn update_product_variant(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        id: Uuid,
        input: UpdateVariantInput,
    ) -> Result<GqlVariant> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;

        let domain_input = convert_update_variant_input(input)?;
        let port_context = product_command_context(
            ctx,
            (tenant_id, user_id),
            Some(id),
            idempotency_key,
            "update_product_variant",
        )?;
        let variant = product_command_port(ctx, &port_context, "update_product_variant")?
            .update_variant(port_context.clone(), id, domain_input)
            .await
            .map_err(|error| {
                product_command_port_error(&port_context, error, "update_product_variant")
            })?;

        Ok(variant.into())
    }

    async fn delete_product_variant(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        id: Uuid,
        expected_revision: String,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_DELETE],
            "Permission denied: products:delete required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;

        let port_context = product_command_context(
            ctx,
            (tenant_id, user_id),
            Some(id),
            idempotency_key,
            "delete_product_variant",
        )?;
        product_command_port(ctx, &port_context, "delete_product_variant")?
            .delete_variant(port_context.clone(), id, expected_revision)
            .await
            .map_err(|error| {
                product_command_port_error(&port_context, error, "delete_product_variant")
            })?;

        Ok(true)
    }

    async fn add_product_image(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        product_id: Uuid,
        input: AddProductImageInput,
    ) -> Result<GqlProductImage> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;

        let domain_input = convert_add_product_image_input(input)?;
        let port_context = product_command_context(
            ctx,
            (tenant_id, user_id),
            Some(product_id),
            idempotency_key,
            "add_product_image",
        )?;
        let image = product_command_port(ctx, &port_context, "add_product_image")?
            .add_product_image(port_context.clone(), product_id, domain_input)
            .await
            .map_err(|error| {
                product_command_port_error(&port_context, error, "add_product_image")
            })?;

        Ok(image.into())
    }

    async fn update_product_image(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        product_id: Uuid,
        id: Uuid,
        input: UpdateProductImageInput,
    ) -> Result<GqlProductImage> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;

        let domain_input = convert_update_product_image_input(input)?;
        let port_context = product_command_context(
            ctx,
            (tenant_id, user_id),
            Some(id),
            idempotency_key,
            "update_product_image",
        )?;
        let image = product_command_port(ctx, &port_context, "update_product_image")?
            .update_product_image(port_context.clone(), product_id, id, domain_input)
            .await
            .map_err(|error| {
                product_command_port_error(&port_context, error, "update_product_image")
            })?;

        Ok(image.into())
    }

    async fn delete_product_image(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        product_id: Uuid,
        id: Uuid,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_DELETE],
            "Permission denied: products:delete required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;

        let port_context = product_command_context(
            ctx,
            (tenant_id, user_id),
            Some(id),
            idempotency_key,
            "delete_product_image",
        )?;
        product_command_port(ctx, &port_context, "delete_product_image")?
            .delete_product_image(port_context.clone(), product_id, id)
            .await
            .map_err(|error| {
                product_command_port_error(&port_context, error, "delete_product_image")
            })?;

        Ok(true)
    }

    async fn reorder_product_images(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        product_id: Uuid,
        image_ids: Vec<Uuid>,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;

        let port_context = product_command_context(
            ctx,
            (tenant_id, user_id),
            Some(product_id),
            idempotency_key,
            "reorder_product_images",
        )?;
        product_command_port(ctx, &port_context, "reorder_product_images")?
            .reorder_product_images(port_context.clone(), product_id, image_ids)
            .await
            .map_err(|error| {
                product_command_port_error(&port_context, error, "reorder_product_images")
            })?;

        Ok(true)
    }

    async fn add_product_relation(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        input: AddProductRelationInput,
    ) -> Result<GqlProductRelation> {
        require_module_enabled(ctx, "product_relations").await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let caller_key = validate_scoped_idempotency_key(&idempotency_key, "Product relation")?;
        let operation = "add_product_relation";
        let scoped_key =
            scoped_relation_caller_key(tenant_id, user_id, operation, None, caller_key);
        let service =
            crate::graphql_runtime::selected_relations_write_port(ctx).ok_or_else(|| {
                relation_command_graphql_error(
                    operation,
                    PortError::unavailable(
                        "product_relation.write_provider_missing",
                        "Product Relations write provider is unavailable",
                    ),
                )
            })?;
        let domain_input = rustok_product_relations_ports::dto::CreateProductRelationInput {
            product_id: input.product_id,
            related_product_id: input.related_product_id,
            // Every GraphQL enum variant has one canonical domain counterpart. The fallible
            // direction is the reverse projection, where a stored custom relation type cannot be
            // represented by this enum.
            relation_type: input.relation_type.into(),
            position: input.position,
            metadata: input.metadata.map(|m| m.0),
        };
        let rel = selected_relation_write(
            operation,
            service.create_relation(
                relation_write_context(ctx, tenant_id, user_id, scoped_key),
                domain_input,
            ),
        )
        .await?;
        if rel.tenant_id != tenant_id
            || rel.product_id != input.product_id
            || rel.related_product_id != input.related_product_id
            || rel.id.is_nil()
            || rel.position < 0
            || rel.relation_type
                != rustok_product_relations_ports::RelationType::from(input.relation_type)
        {
            return Err(relation_command_graphql_error(
                operation,
                PortError::invariant_violation(
                    "product_relation.response_mismatch",
                    "Product relation write result is inconsistent",
                ),
            ));
        }
        rel.try_into()
            .map_err(|error| relation_command_graphql_error(operation, error))
    }

    async fn remove_product_relation(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        id: Uuid,
    ) -> Result<bool> {
        require_module_enabled(ctx, "product_relations").await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let caller_key = validate_scoped_idempotency_key(&idempotency_key, "Product relation")?;
        let operation = "remove_product_relation";
        let scoped_key =
            scoped_relation_caller_key(tenant_id, user_id, operation, Some(id), caller_key);
        let service =
            crate::graphql_runtime::selected_relations_write_port(ctx).ok_or_else(|| {
                relation_command_graphql_error(
                    operation,
                    PortError::unavailable(
                        "product_relation.write_provider_missing",
                        "Product Relations write provider is unavailable",
                    ),
                )
            })?;
        selected_relation_write(
            operation,
            service.delete_relation(
                relation_write_context(ctx, tenant_id, user_id, scoped_key),
                id,
            ),
        )
        .await?;
        Ok(true)
    }

    async fn reorder_product_relations(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        product_id: Uuid,
        relation_type: GqlRelationType,
        ordered_relation_ids: Vec<Uuid>,
    ) -> Result<Vec<GqlProductRelation>> {
        require_module_enabled(ctx, "product_relations").await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let caller_key = validate_scoped_idempotency_key(&idempotency_key, "Product relation")?;
        let operation = "reorder_product_relations";
        let scoped_key =
            scoped_relation_caller_key(tenant_id, user_id, operation, Some(product_id), caller_key);
        let service =
            crate::graphql_runtime::selected_relations_write_port(ctx).ok_or_else(|| {
                relation_command_graphql_error(
                    operation,
                    PortError::unavailable(
                        "product_relation.write_provider_missing",
                        "Product Relations write provider is unavailable",
                    ),
                )
            })?;
        let expected_order = ordered_relation_ids.clone();
        let domain_input = rustok_product_relations_ports::dto::ReorderProductRelationsInput {
            product_id,
            // GraphQL accepts only the canonical enum variants, so this ingress conversion is
            // total. Domain-to-GraphQL projection remains fallible for custom relation types.
            relation_type: relation_type.into(),
            ordered_relation_ids,
        };
        let reordered = selected_relation_write(
            operation,
            service.reorder_relations(
                relation_write_context(ctx, tenant_id, user_id, scoped_key),
                domain_input,
            ),
        )
        .await?;
        if reordered.len() != expected_order.len()
            || reordered
                .iter()
                .zip(&expected_order)
                .enumerate()
                .any(|(index, (item, expected))| {
                    item.tenant_id != tenant_id
                        || item.product_id != product_id
                        || item.relation_type
                            != rustok_product_relations_ports::RelationType::from(relation_type)
                        || item.id != *expected
                        || i32::try_from(index).ok() != Some(item.position)
                })
        {
            return Err(relation_command_graphql_error(
                operation,
                PortError::invariant_violation(
                    "product_relation.response_mismatch",
                    "Product relation reorder result is inconsistent",
                ),
            ));
        }
        reordered
            .into_iter()
            .map(TryInto::try_into)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|error| relation_command_graphql_error(operation, error))
    }

    async fn create_brand(
        &self,
        ctx: &Context<'_>,
        input: super::super::types::CreateBrandInputGql,
        idempotency_key: Option<String>,
    ) -> Result<super::super::types::GqlBrand> {
        require_module_enabled(ctx, "brand").await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, actor_id) = product_mutation_actor(ctx)?;
        let replayable = idempotency_key.is_some();
        let service = brand_write_port(ctx, replayable)?;
        let context = brand_write_context(
            ctx,
            tenant_id,
            actor_id,
            "create_brand",
            None,
            idempotency_key,
        )?;
        let expected_slug = input.slug.trim().to_lowercase();
        let created = selected_brand_write(
            service.create_brand(
                context,
                rustok_brand_ports::CreateBrandInput {
                    slug: input.slug,
                    logo_media_id: input.logo_media_id,
                    banner_media_id: input.banner_media_id,
                    website_url: input.website_url,
                    is_active: input.is_active,
                    metadata: input.metadata.map(|m| m.0),
                    translations: vec![rustok_brand_ports::BrandTranslationInput {
                        locale: "en".to_string(),
                        name: input.name,
                        description: input.description,
                    }],
                },
            ),
            replayable,
        )
        .await?;
        if !super::super::product_catalog::valid_brand_scope(&created, tenant_id)
            || created.slug != expected_slug
        {
            return Err(brand_write_mismatch(replayable));
        }
        Ok(created.into())
    }

    async fn update_brand(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        input: super::super::types::UpdateBrandInputGql,
        idempotency_key: Option<String>,
    ) -> Result<super::super::types::GqlBrand> {
        require_module_enabled(ctx, "brand").await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, actor_id) = product_mutation_actor(ctx)?;
        let replayable = idempotency_key.is_some();
        let service = brand_write_port(ctx, replayable)?;
        let context = brand_write_context(
            ctx,
            tenant_id,
            actor_id,
            "update_brand",
            Some(id),
            idempotency_key,
        )?;
        let translations = input.name.map(|name| {
            vec![rustok_brand_ports::BrandTranslationInput {
                locale: "en".to_string(),
                name,
                description: input.description.clone(),
            }]
        });
        let expected_slug = input.slug.as_deref().map(|slug| slug.trim().to_lowercase());
        let expected_active = input.is_active;
        let expected_logo = match &input.logo_media_id {
            MaybeUndefined::Undefined => None,
            MaybeUndefined::Null => Some(None),
            MaybeUndefined::Value(id) => Some(Some(*id)),
        };
        let updated = selected_brand_write(
            service.update_brand(
                context,
                id,
                rustok_brand_ports::UpdateBrandInput {
                    slug: input.slug,
                    logo_media_id: match input.logo_media_id {
                        MaybeUndefined::Undefined => None,
                        MaybeUndefined::Null => Some(None),
                        MaybeUndefined::Value(id) => Some(Some(id)),
                    },
                    banner_media_id: input.banner_media_id.map(Some),
                    website_url: input.website_url.map(Some),
                    is_active: input.is_active,
                    metadata: input.metadata.map(|m| m.0),
                    translations,
                },
            ),
            replayable,
        )
        .await?;
        if !super::super::product_catalog::valid_brand_scope(&updated, tenant_id)
            || updated.id != id
            || expected_slug.is_some_and(|slug| updated.slug != slug)
            || expected_active.is_some_and(|active| updated.is_active != active)
            || expected_logo.is_some_and(|logo| updated.logo_media_id != logo)
        {
            return Err(brand_write_mismatch(replayable));
        }
        Ok(updated.into())
    }

    async fn delete_brand(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        idempotency_key: Option<String>,
    ) -> Result<bool> {
        require_module_enabled(ctx, "brand").await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, actor_id) = product_mutation_actor(ctx)?;
        let replayable = idempotency_key.is_some();
        let service = brand_write_port(ctx, replayable)?;
        let context = brand_write_context(
            ctx,
            tenant_id,
            actor_id,
            "delete_brand",
            Some(id),
            idempotency_key,
        )?;
        selected_brand_write(service.delete_brand(context, id), replayable).await?;
        Ok(true)
    }

    async fn create_bundle(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        input: CreateBundleInputGql,
        locale: Option<String>,
    ) -> Result<GqlBundle> {
        require_module_enabled(ctx, "product_bundles").await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let caller_key = validate_scoped_idempotency_key(&idempotency_key, "Product bundle")?;
        let operation = "create_bundle";
        let scoped_key = scoped_bundle_caller_key(tenant_id, user_id, operation, None, caller_key);
        let service = bundle_write_port(ctx, operation)?;
        let expected_slug = input.slug.trim().to_lowercase();
        let expected_product = input.bundle_product_id;
        let bundle = selected_bundle_write(
            operation,
            service.create_bundle(
                bundle_write_context(
                    ctx,
                    tenant_id,
                    user_id,
                    scoped_key,
                    Permission::PRODUCTS_MANAGE,
                ),
                rustok_product_bundles_ports::dto::CreateBundleInput {
                    bundle_product_id: input.bundle_product_id,
                    slug: input.slug,
                    bundle_type: input.bundle_type,
                    status: input.status,
                    discount_type: input.discount_type,
                    discount_value: input.discount_value,
                    metadata: input.metadata.map(|j| j.0),
                    translations: vec![rustok_product_bundles_ports::dto::BundleTranslationInput {
                        locale: locale.unwrap_or_else(|| "en".to_string()),
                        name: input.name,
                        description: input.description,
                    }],
                    items: vec![],
                },
            ),
        )
        .await?;
        if !super::super::product_catalog::valid_bundle_scope(&bundle, tenant_id)
            || bundle.slug != expected_slug
            || bundle.bundle_product_id != expected_product
        {
            return Err(bundle_write_mismatch(operation));
        }
        Ok(bundle.into())
    }

    async fn update_bundle(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        id: Uuid,
        input: UpdateBundleInputGql,
        locale: Option<String>,
    ) -> Result<GqlBundle> {
        require_module_enabled(ctx, "product_bundles").await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let caller_key = validate_scoped_idempotency_key(&idempotency_key, "Product bundle")?;
        let operation = "update_bundle";
        let scoped_key =
            scoped_bundle_caller_key(tenant_id, user_id, operation, Some(id), caller_key);
        let service = bundle_write_port(ctx, operation)?;
        let translations = bundle_translation_updates(
            input.name,
            input.description,
            locale.unwrap_or_else(|| "en".to_string()),
        )?;
        let expected_slug = input.slug.as_ref().map(|slug| slug.trim().to_lowercase());
        let expected_owner = bundle_product_id_update(input.bundle_product_id.clone());
        let bundle = selected_bundle_write(
            operation,
            service.update_bundle(
                bundle_write_context(
                    ctx,
                    tenant_id,
                    user_id,
                    scoped_key,
                    Permission::PRODUCTS_UPDATE,
                ),
                id,
                rustok_product_bundles_ports::dto::UpdateBundleInput {
                    bundle_product_id: bundle_product_id_update(input.bundle_product_id),
                    slug: input.slug,
                    bundle_type: input.bundle_type,
                    status: input.status,
                    discount_type: input.discount_type,
                    discount_value: input.discount_value,
                    metadata: bundle_metadata_update(input.metadata),
                    translations,
                },
            ),
        )
        .await?;
        if !super::super::product_catalog::valid_bundle_scope(&bundle, tenant_id)
            || bundle.id != id
            || expected_slug.is_some_and(|slug| bundle.slug != slug)
            || expected_owner.is_some_and(|owner| bundle.bundle_product_id != owner)
        {
            return Err(bundle_write_mismatch(operation));
        }
        Ok(bundle.into())
    }

    async fn delete_bundle(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        id: Uuid,
    ) -> Result<bool> {
        require_module_enabled(ctx, "product_bundles").await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let caller_key = validate_scoped_idempotency_key(&idempotency_key, "Product bundle")?;
        let operation = "delete_bundle";
        let scoped_key =
            scoped_bundle_caller_key(tenant_id, user_id, operation, Some(id), caller_key);
        let service = bundle_write_port(ctx, operation)?;
        selected_bundle_write(
            operation,
            service.delete_bundle(
                bundle_write_context(
                    ctx,
                    tenant_id,
                    user_id,
                    scoped_key,
                    Permission::PRODUCTS_MANAGE,
                ),
                id,
            ),
        )
        .await?;
        Ok(true)
    }

    async fn add_bundle_item(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        bundle_id: Uuid,
        item: BundleItemInputGql,
    ) -> Result<GqlBundleItem> {
        require_module_enabled(ctx, "product_bundles").await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let caller_key = validate_scoped_idempotency_key(&idempotency_key, "Product bundle")?;
        let operation = "add_bundle_item";
        let scoped_key =
            scoped_bundle_caller_key(tenant_id, user_id, operation, Some(bundle_id), caller_key);
        let service = bundle_write_port(ctx, operation)?;
        let expected_product = item.product_id;
        let expected_variant = item.variant_id;
        let expected_quantity = item.quantity.unwrap_or(1);
        let created_item = selected_bundle_write(
            operation,
            service.add_bundle_item(
                bundle_write_context(
                    ctx,
                    tenant_id,
                    user_id,
                    scoped_key,
                    Permission::PRODUCTS_UPDATE,
                ),
                bundle_id,
                rustok_product_bundles_ports::dto::BundleItemInput {
                    product_id: item.product_id,
                    variant_id: item.variant_id,
                    quantity: item.quantity.unwrap_or(1),
                    is_optional: item.is_optional,
                    discount_rate: item.discount_rate,
                    position: item.position,
                },
            ),
        )
        .await?;
        if created_item.id.is_nil()
            || created_item.bundle_id != bundle_id
            || created_item.product_id != expected_product
            || created_item.variant_id != expected_variant
            || created_item.quantity != expected_quantity
            || created_item.position < 0
        {
            return Err(bundle_write_mismatch(operation));
        }
        Ok(created_item.into())
    }

    async fn remove_bundle_item(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        bundle_id: Uuid,
        item_id: Uuid,
    ) -> Result<bool> {
        require_module_enabled(ctx, "product_bundles").await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_UPDATE],
            "Permission denied: products:update required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let caller_key = validate_scoped_idempotency_key(&idempotency_key, "Product bundle")?;
        let operation = "remove_bundle_item";
        let scoped_key =
            scoped_bundle_caller_key(tenant_id, user_id, operation, Some(bundle_id), caller_key);
        let service = bundle_write_port(ctx, operation)?;
        selected_bundle_write(
            operation,
            service.remove_bundle_item(
                bundle_write_context(
                    ctx,
                    tenant_id,
                    user_id,
                    scoped_key,
                    Permission::PRODUCTS_UPDATE,
                ),
                bundle_id,
                item_id,
            ),
        )
        .await?;
        Ok(true)
    }

    async fn update_product_attribute_definition(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        input: UpdateAttributeDefinitionInputObject,
    ) -> Result<async_graphql::Json<rustok_product_ports::AttributeDefinitionResult>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let actor = product_mutation_actor(ctx)?;
        let input: rustok_product_ports::UpdateAttributeDefinitionInput = input.into();
        let mut context = product_schema_write_context(
            ctx,
            actor,
            None,
            idempotency_key,
            "update_attribute_definition",
        )?;
        context.locale = input.locale.clone();
        let result = product_schema_write_port(ctx, &context)?
            .update_attribute_definition(context.clone(), input)
            .await
            .map_err(|error| {
                product_command_port_error(&context, error, "update_attribute_definition")
            })?;
        Ok(async_graphql::Json(result))
    }

    async fn create_product_attribute(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        locale: String,
        input: CreateProductAttributeInput,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let validation = match input.validation {
            Some(value) => value.0,
            None => serde_json::Value::Object(Default::default()),
        };
        let domain_input = rustok_product_ports::CreateProductAttributeInput {
            code: input.code,
            value_type: parse_attribute_value_type(&input.value_type)?,
            scope: input.scope.unwrap_or_else(|| "product".to_string()),
            is_localized: input.is_localized,
            is_filterable: input.is_filterable,
            is_searchable: input.is_searchable,
            is_sortable: input.is_sortable,
            is_comparable: false,
            show_on_storefront: input.show_on_storefront,
            show_in_admin_grid: true,
            search_weight: 0,
            filter_display: None,
            facet_mode: None,
            position: 0,
            validation,
            default_value: None,
            metadata: serde_json::Value::Object(Default::default()),
            translations: vec![rustok_product_ports::AttributeTranslationInput {
                locale,
                label: input.label,
                help_text: input.help_text,
                facet_label: None,
                seo_label: None,
            }],
        };
        let port_context = product_schema_write_context(
            ctx,
            (tenant_id, user_id),
            None,
            idempotency_key,
            "create_attribute",
        )?;
        product_schema_write_port(ctx, &port_context)?
            .create_attribute(port_context.clone(), domain_input)
            .await
            .map_err(|error| {
                product_command_port_error(&port_context, error, "create_attribute")
            })?;
        Ok(true)
    }

    async fn create_product_attribute_option(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        locale: String,
        input: CreateProductAttributeOptionInput,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let domain_input = rustok_product_ports::CreateProductAttributeOptionInput {
            attribute_id: input.attribute_id,
            code: input.code,
            position: input.position,
            metadata: serde_json::Value::Object(Default::default()),
            translations: vec![rustok_product_ports::AttributeOptionTranslationInput {
                locale,
                label: input.label,
            }],
        };
        let port_context = product_schema_write_context(
            ctx,
            (tenant_id, user_id),
            None,
            idempotency_key,
            "create_attribute_option",
        )?;
        product_schema_write_port(ctx, &port_context)?
            .create_attribute_option(port_context.clone(), domain_input)
            .await
            .map_err(|error| {
                product_command_port_error(&port_context, error, "create_attribute_option")
            })?;
        Ok(true)
    }

    async fn set_product_category_image(
        &self,
        ctx: &Context<'_>,
        locale: String,
        category_id: Uuid,
        expected_revision: String,
        image_media_id: MaybeUndefined<Uuid>,
    ) -> Result<crate::graphql::category_image_admin::GqlProductCategoryImage> {
        crate::graphql::category_image_admin::write(
            ctx,
            &locale,
            category_id,
            &expected_revision,
            image_media_id,
        )
        .await
    }

    async fn create_catalog_category(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        locale: String,
        input: CreateCatalogCategoryInput,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let domain_input = rustok_product_ports::CreateCatalogCategoryInput {
            parent_id: input.parent_id,
            code: input.code,
            slug: input.slug,
            kind: parse_catalog_category_kind(&input.kind)?,
            position: 0,
            rule_config: rustok_product_ports::CreateCatalogCategoryInput::decode_rule_json(
                input.rule_json.as_deref(),
            )
            .map_err(invalid_catalog_input)?,
            metadata: serde_json::Value::Object(Default::default()),
            translations: vec![rustok_product_ports::CategoryTranslationInput {
                locale,
                name: input.name,
                description: input.description,
                meta_title: None,
                meta_description: None,
            }],
        };
        let port_context = product_schema_write_context(
            ctx,
            (tenant_id, user_id),
            None,
            idempotency_key,
            "create_category",
        )?;
        product_schema_write_port(ctx, &port_context)?
            .create_category(port_context.clone(), domain_input)
            .await
            .map_err(|error| product_command_port_error(&port_context, error, "create_category"))?;
        Ok(true)
    }

    /// Hard-delete an empty leaf after owner-side dependency and revision checks.
    async fn delete_catalog_category(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        input: DeleteCatalogCategoryInput,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let expected_owner_revision =
            parse_category_copy_owner_revision(&input.expected_owner_revision)?;
        let port_context = product_schema_write_context(
            ctx,
            (tenant_id, user_id),
            Some(input.category_id),
            idempotency_key,
            "delete_category",
        )?;
        let domain_input = rustok_product_ports::DeleteCatalogCategoryInput {
            category_id: input.category_id,
            expected_owner_revision,
            expected_parent_id: input.expected_parent_id,
            expected_position: input.expected_position,
        };
        product_schema_write_port(ctx, &port_context)?
            .delete_category(port_context.clone(), domain_input)
            .await
            .map_err(|error| product_command_port_error(&port_context, error, "delete_category"))
    }

    /// Replace both Product-owned SEO fields for one locale, including complete clear.
    async fn update_catalog_category_seo(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        input: UpdateCatalogCategorySeoInput,
    ) -> Result<GqlCatalogCategorySeoSnapshot> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let port_context = product_schema_write_context(
            ctx,
            (tenant_id, user_id),
            Some(input.category_id),
            idempotency_key,
            "update_category_seo",
        )?;
        let domain_input = rustok_product_ports::UpdateCatalogCategorySeoInput {
            category_id: input.category_id,
            locale: input.locale,
            expected_resource_revision: input.expected_resource_revision,
            meta_title: input.meta_title,
            meta_description: input.meta_description,
        };
        product_schema_write_port(ctx, &port_context)?
            .update_category_seo(port_context.clone(), domain_input)
            .await
            .map(Into::into)
            .map_err(|error| {
                product_command_port_error(&port_context, error, "update_category_seo")
            })
    }

    /// Replace one exact locale's canonical copy without changing hierarchy, image or SEO.
    async fn update_catalog_category_copy(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        input: UpdateCatalogCategoryCopyInput,
    ) -> Result<GqlCatalogCategoryCopySnapshot> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let expected_owner_revision =
            parse_category_copy_owner_revision(&input.expected_owner_revision)?;
        let port_context = product_schema_write_context(
            ctx,
            (tenant_id, user_id),
            Some(input.category_id),
            idempotency_key,
            "update_category_copy",
        )?;
        let domain_input = rustok_product_ports::UpdateCatalogCategoryCopyInput {
            category_id: input.category_id,
            locale: input.locale,
            expected_owner_revision,
            name: input.name,
            slug: input.slug,
            description: input.description,
        };
        product_schema_write_port(ctx, &port_context)?
            .update_category_copy(port_context.clone(), domain_input)
            .await
            .map(Into::into)
            .map_err(|error| {
                product_command_port_error(&port_context, error, "update_category_copy")
            })
    }

    /// Move a category under the Product schema-policy fence; return the saved placement.
    async fn move_catalog_category(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        input: MoveCatalogCategoryInput,
    ) -> Result<GqlCatalogCategoryPlacement> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let port_context = product_schema_write_context(
            ctx,
            (tenant_id, user_id),
            Some(input.category_id),
            idempotency_key,
            "move_category",
        )?;
        let domain_input = rustok_product_ports::MoveCatalogCategoryInput {
            category_id: input.category_id,
            expected_parent_id: input.expected_parent_id,
            expected_position: input.expected_position,
            expected_owner_revision: parse_category_copy_owner_revision(
                &input.expected_owner_revision,
            )?,
            expected_destination_parent_id: input.expected_destination_parent_id,
            expected_destination_sibling_ids: input.expected_destination_sibling_ids,
            parent_id: input.parent_id,
            position: input.position,
        };
        product_schema_write_port(ctx, &port_context)?
            .move_category(port_context.clone(), domain_input)
            .await
            .map(Into::into)
            .map_err(|error| product_command_port_error(&port_context, error, "move_category"))
    }

    async fn create_product_attribute_schema(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        locale: String,
        input: CreateProductAttributeSchemaInput,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let domain_input = rustok_product_ports::CreateProductAttributeSchemaInput {
            code: input.code,
            metadata: serde_json::Value::Object(Default::default()),
            translations: vec![rustok_product_ports::SchemaTranslationInput {
                locale,
                name: input.name,
                description: input.description,
            }],
        };
        let port_context = product_schema_write_context(
            ctx,
            (tenant_id, user_id),
            None,
            idempotency_key,
            "create_schema",
        )?;
        product_schema_write_port(ctx, &port_context)?
            .create_schema(port_context.clone(), domain_input)
            .await
            .map_err(|error| product_command_port_error(&port_context, error, "create_schema"))?;
        Ok(true)
    }

    async fn create_product_attribute_schema_group(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        locale: String,
        input: CreateProductAttributeSchemaGroupInput,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let domain_input = rustok_product_ports::CreateProductAttributeSchemaGroupInput {
            schema_id: input.schema_id,
            code: input.code,
            position: input.position,
            metadata: serde_json::Value::Object(Default::default()),
            translations: vec![rustok_product_ports::AttributeGroupTranslationInput {
                locale,
                label: input.label,
            }],
        };
        let port_context = product_schema_write_context(
            ctx,
            (tenant_id, user_id),
            None,
            idempotency_key,
            "create_schema_group",
        )?;
        product_schema_write_port(ctx, &port_context)?
            .create_schema_group(port_context.clone(), domain_input)
            .await
            .map_err(|error| {
                product_command_port_error(&port_context, error, "create_schema_group")
            })?;
        Ok(true)
    }

    async fn create_catalog_category_attribute_group(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        locale: String,
        input: CreateCategoryAttributeGroupInput,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let domain_input = rustok_product_ports::CreateCategoryAttributeGroupInput {
            category_id: input.category_id,
            code: input.code,
            position: input.position,
            metadata: serde_json::Value::Object(Default::default()),
            translations: vec![rustok_product_ports::AttributeGroupTranslationInput {
                locale,
                label: input.label,
            }],
        };
        let port_context = product_schema_write_context(
            ctx,
            (tenant_id, user_id),
            None,
            idempotency_key,
            "create_category_group",
        )?;
        product_schema_write_port(ctx, &port_context)?
            .create_category_group(port_context.clone(), domain_input)
            .await
            .map_err(|error| {
                product_command_port_error(&port_context, error, "create_category_group")
            })?;
        Ok(true)
    }

    async fn set_catalog_category_schema_mode(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        input: SetCategorySchemaModeInput,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let domain_input = rustok_product_ports::SetCategorySchemaModeInput {
            category_id: input.category_id,
            mode: parse_category_schema_mode(&input.mode)?,
            schema_id: input.schema_id,
            clone_from_category_id: input.clone_from_category_id,
        };
        let port_context = product_schema_write_context(
            ctx,
            (tenant_id, user_id),
            None,
            idempotency_key,
            "set_category_schema_mode",
        )?;
        product_schema_write_port(ctx, &port_context)?
            .set_category_schema_mode(port_context.clone(), domain_input)
            .await
            .map_err(|error| {
                product_command_port_error(&port_context, error, "set_category_schema_mode")
            })?;
        Ok(true)
    }

    async fn bind_product_attribute_schema_attribute(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        input: BindSchemaAttributeInput,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let validation_overrides = match input.validation_overrides {
            Some(value) => value.0,
            None => serde_json::Value::Object(Default::default()),
        };
        let domain_input = rustok_product_ports::BindSchemaAttributeInput {
            schema_id: input.schema_id,
            attribute_id: input.attribute_id,
            group_code: input.group_code,
            is_required: input.is_required,
            is_disabled: input.is_disabled,
            position: input.position,
            visibility_overrides: serde_json::Value::Object(Default::default()),
            validation_overrides,
            variant_axis_policy: input
                .variant_axis_policy
                .as_deref()
                .map(str::parse::<rustok_product_ports::VariantAxisPolicy>)
                .transpose()
                .map_err(invalid_catalog_input)?,
            default_variant_axis: input.default_variant_axis,
            metadata: serde_json::Value::Object(Default::default()),
        };
        let port_context = product_schema_write_context(
            ctx,
            (tenant_id, user_id),
            None,
            idempotency_key,
            "bind_schema_attribute",
        )?;
        product_schema_write_port(ctx, &port_context)?
            .bind_schema_attribute(port_context.clone(), domain_input)
            .await
            .map_err(|error| {
                product_command_port_error(&port_context, error, "bind_schema_attribute")
            })?;
        Ok(true)
    }

    async fn bind_catalog_category_attribute(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        input: BindCategoryAttributeInput,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let validation_overrides = match input.validation_overrides {
            Some(value) => value.0,
            None => serde_json::Value::Object(Default::default()),
        };
        let domain_input = rustok_product_ports::BindCategoryAttributeInput {
            category_id: input.category_id,
            attribute_id: input.attribute_id,
            group_code: input.group_code,
            binding_kind: parse_category_attribute_binding_kind(&input.binding_kind)?,
            is_required: input.is_required,
            is_disabled: input.is_disabled,
            position: input.position,
            visibility_overrides: serde_json::Value::Object(Default::default()),
            validation_overrides,
            variant_axis_policy: input
                .variant_axis_policy
                .as_deref()
                .map(str::parse::<rustok_product_ports::VariantAxisPolicy>)
                .transpose()
                .map_err(invalid_catalog_input)?,
            default_variant_axis: input.default_variant_axis,
            metadata: serde_json::Value::Object(Default::default()),
        };
        let port_context = product_schema_write_context(
            ctx,
            (tenant_id, user_id),
            None,
            idempotency_key,
            "bind_category_attribute",
        )?;
        product_schema_write_port(ctx, &port_context)?
            .bind_category_attribute(port_context.clone(), domain_input)
            .await
            .map_err(|error| {
                product_command_port_error(&port_context, error, "bind_category_attribute")
            })?;
        Ok(true)
    }

    async fn save_product_attribute_values(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        product_id: Uuid,
        locale: String,
        patches: Vec<ProductAttributeValuePatchInput>,
    ) -> Result<Vec<GqlProductAttributeValue>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let patches = patches
            .into_iter()
            .map(parse_product_attribute_value_patch)
            .collect::<Result<Vec<_>>>()?;
        let port_context = product_schema_write_context(
            ctx,
            (tenant_id, user_id),
            Some(product_id),
            idempotency_key,
            "save_product_attribute_values",
        )?;
        product_schema_write_port(ctx, &port_context)?
            .save_product_attribute_values(
                port_context.clone(),
                product_id,
                locale.trim().to_string(),
                patches,
            )
            .await
            .map_err(|error| {
                product_command_port_error(&port_context, error, "save_product_attribute_values")
            })
            .map(|items| items.into_iter().map(Into::into).collect())
    }

    async fn clear_detached_product_attribute_values(
        &self,
        ctx: &Context<'_>,
        idempotency_key: String,
        product_id: Uuid,
        locale: String,
        attribute_ids: Vec<Uuid>,
    ) -> Result<Vec<GqlProductAttributeValue>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_MANAGE],
            "Permission denied: products:manage required",
        )?;
        let (tenant_id, user_id) = product_mutation_actor(ctx)?;
        let port_context = product_schema_write_context(
            ctx,
            (tenant_id, user_id),
            Some(product_id),
            idempotency_key,
            "clear_detached_product_attribute_values",
        )?;
        product_schema_write_port(ctx, &port_context)?
            .clear_detached_product_attribute_values(
                port_context.clone(),
                product_id,
                locale.trim().to_string(),
                attribute_ids,
            )
            .await
            .map_err(|error| {
                product_command_port_error(
                    &port_context,
                    error,
                    "clear_detached_product_attribute_values",
                )
            })
            .map(|items| items.into_iter().map(Into::into).collect())
    }
}

/// Preserves GraphQL's omitted/null/value distinction for Bundle metadata updates.
///
/// The Bundle owner port uses `Option<Option<Value>>`: no outer value means keep, `Some(None)`
/// resets metadata to its default empty object, and `Some(Some(value))` stores a new object.
fn bundle_metadata_update(
    value: MaybeUndefined<async_graphql::Json<serde_json::Value>>,
) -> Option<Option<serde_json::Value>> {
    match graphql_patch(value) {
        Patch::Keep => None,
        Patch::Clear => Some(None),
        Patch::Set(metadata) => Some(Some(metadata.0)),
    }
}

/// Converts GraphQL's independent localized name/description patches into one owner patch.
fn bundle_translation_updates(
    name: MaybeUndefined<String>,
    description: MaybeUndefined<String>,
    locale: String,
) -> Result<Option<Vec<rustok_product_bundles_ports::dto::BundleTranslationUpdateInput>>> {
    let name = match graphql_patch(name) {
        Patch::Keep => None,
        Patch::Clear => {
            return Err(async_graphql::Error::new(
                "Bundle translation name cannot be null",
            ));
        }
        Patch::Set(name) => Some(name),
    };
    let description = match graphql_patch(description) {
        Patch::Keep => None,
        Patch::Clear => Some(None),
        Patch::Set(description) => Some(Some(description)),
    };
    if name.is_none() && description.is_none() {
        return Ok(None);
    }
    Ok(Some(vec![
        rustok_product_bundles_ports::dto::BundleTranslationUpdateInput {
            locale,
            name,
            description,
        },
    ]))
}

/// Preserves GraphQL's omitted/null/value distinction for Bundle ownership updates.
///
/// The Bundle owner port uses `Option<Option<Uuid>>`: no outer value means keep,
/// `Some(None)` means clear, and `Some(Some(id))` assigns an owner Product.
fn bundle_product_id_update(value: MaybeUndefined<Uuid>) -> Option<Option<Uuid>> {
    match graphql_patch(value) {
        Patch::Keep => None,
        Patch::Clear => Some(None),
        Patch::Set(product_id) => Some(Some(product_id)),
    }
}

pub(super) fn parse_product_attribute_value_patch(
    input: ProductAttributeValuePatchInput,
) -> Result<rustok_product_ports::ProductAttributeValuePatch> {
    use rustok_product_ports::ProductAttributeValuePatchValue as Value;

    let payload_count = [
        input.text.is_some(),
        input.integer.is_some(),
        input.decimal.is_some(),
        input.boolean.is_some(),
        input.date.is_some(),
        input.datetime.is_some(),
        input.option_id.is_some(),
        input.option_ids.is_some(),
        input.json.is_some(),
    ]
    .into_iter()
    .filter(|present| *present)
    .count();
    let expected_payload_count = usize::from(input.kind != ProductAttributeValueInputKind::Clear);
    if payload_count != expected_payload_count {
        return Err(async_graphql::Error::new(
            "attribute value patch must contain exactly the payload selected by kind",
        ));
    }

    let missing = || async_graphql::Error::new("attribute value payload does not match kind");
    let value = match input.kind {
        ProductAttributeValueInputKind::Clear => Value::Clear,
        ProductAttributeValueInputKind::Text => Value::Text(input.text.ok_or_else(missing)?),
        ProductAttributeValueInputKind::Integer => {
            Value::Integer(input.integer.ok_or_else(missing)?)
        }
        ProductAttributeValueInputKind::Decimal => Value::Decimal(
            input
                .decimal
                .ok_or_else(missing)?
                .parse()
                .map_err(|_| async_graphql::Error::new("invalid decimal value"))?,
        ),
        ProductAttributeValueInputKind::Boolean => {
            Value::Boolean(input.boolean.ok_or_else(missing)?)
        }
        ProductAttributeValueInputKind::Date => Value::Date(
            input
                .date
                .ok_or_else(missing)?
                .parse()
                .map_err(|_| async_graphql::Error::new("invalid ISO date value"))?,
        ),
        ProductAttributeValueInputKind::Datetime => Value::Datetime(
            chrono::DateTime::parse_from_rfc3339(&input.datetime.ok_or_else(missing)?)
                .map_err(|_| async_graphql::Error::new("invalid RFC3339 datetime value"))?
                .with_timezone(&chrono::Utc),
        ),
        ProductAttributeValueInputKind::Select => {
            Value::Select(input.option_id.ok_or_else(missing)?)
        }
        ProductAttributeValueInputKind::Multiselect => {
            Value::Multiselect(input.option_ids.ok_or_else(missing)?)
        }
        ProductAttributeValueInputKind::Json => Value::Json(input.json.ok_or_else(missing)?.0),
    };
    Ok(rustok_product_ports::ProductAttributeValuePatch {
        attribute_id: input.attribute_id,
        value,
    })
}

fn parse_attribute_value_type(value: &str) -> Result<rustok_product_ports::AttributeValueType> {
    rustok_product_ports::AttributeValueType::from_storage(value.trim())
        .map_err(invalid_catalog_input)
}

fn parse_category_copy_owner_revision(value: &str) -> Result<i64> {
    if value.is_empty() || value.len() > 19 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid_product_idempotency_key(
            "Invalid category owner revision",
        ));
    }
    value
        .parse::<i64>()
        .ok()
        .filter(|revision| *revision > 0)
        .ok_or_else(|| invalid_product_idempotency_key("Invalid category owner revision"))
}

#[cfg(test)]
mod category_copy_revision_tests {
    use super::parse_category_copy_owner_revision;

    #[test]
    fn category_copy_revision_preserves_full_positive_i64_range() {
        for revision in [1, 9_007_199_254_740_993, i64::MAX] {
            assert_eq!(
                parse_category_copy_owner_revision(&revision.to_string()).unwrap(),
                revision
            );
        }
        for invalid in [
            "",
            "0",
            "-1",
            "+1",
            " 1",
            "1 ",
            "1.0",
            "9223372036854775808",
        ] {
            assert!(
                parse_category_copy_owner_revision(invalid).is_err(),
                "{invalid}"
            );
        }
    }
}

fn parse_catalog_category_kind(value: &str) -> Result<rustok_product_ports::CatalogCategoryKind> {
    rustok_product_ports::CatalogCategoryKind::from_storage(value.trim())
        .map_err(invalid_catalog_input)
}

fn parse_category_schema_mode(value: &str) -> Result<rustok_product_ports::CategorySchemaMode> {
    rustok_product_ports::CategorySchemaMode::from_storage(value.trim())
        .map_err(invalid_catalog_input)
}

fn parse_category_attribute_binding_kind(
    value: &str,
) -> Result<rustok_product_ports::CategoryAttributeBindingKind> {
    rustok_product_ports::CategoryAttributeBindingKind::from_storage(value.trim())
        .map_err(invalid_catalog_input)
}

#[cfg(test)]
mod bundle_update_tests {
    use super::{bundle_metadata_update, bundle_product_id_update, bundle_translation_updates};
    use async_graphql::MaybeUndefined;
    use uuid::Uuid;

    #[test]
    fn bundle_metadata_and_translation_updates_preserve_patch_states() {
        assert_eq!(
            bundle_metadata_update(
                MaybeUndefined::<async_graphql::Json<serde_json::Value>>::Undefined
            ),
            None
        );
        assert_eq!(
            bundle_metadata_update(MaybeUndefined::<async_graphql::Json<serde_json::Value>>::Null),
            Some(None)
        );

        assert!(
            bundle_translation_updates(
                MaybeUndefined::<String>::Undefined,
                MaybeUndefined::<String>::Undefined,
                "en".to_owned(),
            )
            .expect("omitted translation patch")
            .is_none()
        );
        let description_only = bundle_translation_updates(
            MaybeUndefined::<String>::Undefined,
            MaybeUndefined::Value("Updated description".to_owned()),
            "en".to_owned(),
        )
        .expect("description-only patch")
        .expect("patch must be present");
        assert_eq!(description_only[0].name, None);
        assert_eq!(
            description_only[0].description,
            Some(Some("Updated description".to_owned()))
        );
        assert!(
            bundle_translation_updates(
                MaybeUndefined::<String>::Null,
                MaybeUndefined::<String>::Undefined,
                "en".to_owned(),
            )
            .is_err()
        );
    }

    #[test]
    fn bundle_owner_update_preserves_omitted_null_and_value() {
        let owner_product_id = Uuid::from_u128(42);

        assert_eq!(
            bundle_product_id_update(MaybeUndefined::<Uuid>::Undefined),
            None,
            "omitting the field must keep the existing owner"
        );
        assert_eq!(
            bundle_product_id_update(MaybeUndefined::<Uuid>::Null),
            Some(None),
            "an explicit GraphQL null must clear the existing owner"
        );
        assert_eq!(
            bundle_product_id_update(MaybeUndefined::Value(owner_product_id)),
            Some(Some(owner_product_id)),
            "a concrete product ID must replace the existing owner"
        );
    }
}

#[cfg(test)]
mod product_error_outcome_tests {
    use super::product_command_error_outcome;
    use rustok_api::{PortError, PortErrorKind};

    #[test]
    fn dependency_conflict_and_not_found_are_definitive_only_with_domain_classes() {
        assert_eq!(
            product_command_error_outcome(&PortError::conflict("product.conflict", "bounded")),
            "rejected"
        );
        assert_eq!(
            product_command_error_outcome(&PortError::not_found(
                "product.dependency_not_found",
                "bounded"
            )),
            "rejected"
        );
        assert_eq!(
            product_command_error_outcome(&PortError::forbidden("product.forbidden", "bounded")),
            "unknown"
        );
        assert_eq!(
            product_command_error_outcome(&PortError::forbidden("product.conflict", "bounded")),
            "unknown"
        );
    }

    #[test]
    fn only_receipt_finalized_domain_refusals_are_definitive() {
        for code in [
            "product.validation",
            "product.revision_conflict",
            "product.duplicate_handle",
        ] {
            assert_eq!(
                product_command_error_outcome(&PortError::validation(code, "bounded")),
                "rejected"
            );
            assert_eq!(
                product_command_error_outcome(&PortError::new(
                    PortErrorKind::Validation,
                    code,
                    "bounded",
                    true,
                )),
                "unknown"
            );
        }
        for code in [
            "product.idempotency_invalid",
            "product.idempotency_conflict",
            "product.tenant_id_invalid",
            "product.actor_id_invalid",
            "product.revision_required",
            "product.receipt_corrupt",
            "product.receipt_invariant",
            "product.receipt_forbidden",
            "product.receipt_unavailable",
            "port.deadline_required",
        ] {
            assert_eq!(
                product_command_error_outcome(&PortError::validation(code, "bounded")),
                "unknown"
            );
        }
    }
}

#[cfg(test)]
mod deletion_errors {
    use super::*;
    use rustok_product::ProductInventoryDeletionBlocker;

    fn context() -> PortContext {
        PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "current-deletion-correlation",
        )
    }

    #[test]
    fn graphql_deletion_refusals_use_fixed_copy_and_current_correlation() {
        let context = context();
        for reason in ProductInventoryDeletionBlocker::ALL {
            let mut owner = rustok_product::error::inventory_deletion_port_error(&reason);
            owner.message = "private-provider-details".into();
            let expected = rustok_product::error::inventory_deletion_public_policy(&reason);
            let error = product_command_port_error(&context, owner, "delete_product");
            assert_eq!(error.message, reason.message());
            let extensions = error.extensions.as_ref().unwrap();
            assert_eq!(
                extensions.get("code"),
                Some(&async_graphql::Value::String(expected.1.into()))
            );
            assert_eq!(
                extensions.get("retryable"),
                Some(&async_graphql::Value::Boolean(false))
            );
            assert_eq!(
                extensions.get("correlation_id"),
                Some(&async_graphql::Value::String(
                    context.correlation_id.clone()
                ))
            );
        }
    }

    #[test]
    fn contradictory_provider_retry_hint_is_not_a_finalized_outcome() {
        let context = context();
        let mut owner = rustok_product::error::inventory_deletion_port_error(
            &ProductInventoryDeletionBlocker::HistoryPresent,
        );
        owner.retryable = true;
        owner.message = "private-provider-details".into();
        let error = product_command_port_error(&context, owner, "delete_product");
        assert!(!error.message.contains("private-provider-details"));
        let extensions = error.extensions.as_ref().unwrap();
        assert_eq!(
            extensions.get("retryable"),
            Some(&async_graphql::Value::Boolean(false))
        );
        assert_eq!(
            extensions.get("outcome"),
            Some(&async_graphql::Value::String("unknown".into()))
        );
    }
}

#[cfg(test)]
mod quantity_errors {
    use super::*;
    use rustok_product::ProductInventoryQuantityBlocker;

    fn context() -> PortContext {
        PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "current-quantity-correlation",
        )
    }

    #[test]
    fn quantity_graphql_has_fixed_copy_current_correlation_and_finite_public_code() {
        let context = context();
        for reason in ProductInventoryQuantityBlocker::ALL {
            let mut port = rustok_product::error::inventory_quantity_port_error(&reason);
            port.message = "private-provider-details".into();
            let expected = rustok_product::error::inventory_quantity_public_policy(&reason);
            let error = product_command_port_error(&context, port, "update_variant");
            assert_eq!(error.message, reason.message());
            let extensions = error.extensions.as_ref().unwrap();
            assert_eq!(
                extensions.get("code"),
                Some(&async_graphql::Value::String(expected.1.into()))
            );
            assert_eq!(
                extensions.get("retryable"),
                Some(&async_graphql::Value::Boolean(false))
            );
            assert_eq!(
                extensions.get("correlation_id"),
                Some(&async_graphql::Value::String(
                    context.correlation_id.clone()
                ))
            );
        }
    }

    #[test]
    fn quantity_graphql_retry_hint_does_not_certify_original_command_outcome() {
        let context = context();
        let mut port = rustok_product::error::inventory_quantity_port_error(
            &ProductInventoryQuantityBlocker::InsufficientStock,
        );
        port.retryable = true;
        port.message = "private-provider-details".into();
        let error = product_command_port_error(&context, port, "update_variant");
        let extensions = error.extensions.as_ref().unwrap();
        assert!(!error.message.contains("private-provider-details"));
        assert_eq!(
            extensions.get("retryable"),
            Some(&async_graphql::Value::Boolean(false))
        );
        assert_eq!(
            extensions.get("outcome"),
            Some(&async_graphql::Value::String("unknown".into()))
        );
    }
}
