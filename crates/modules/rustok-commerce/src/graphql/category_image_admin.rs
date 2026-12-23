//! GraphQL maps the same Product category-image use case as native admin.

use async_graphql::{Context, Error, ErrorExtensions, Result, SimpleObject};
use rustok_api::{
    Permission, PortError, PortErrorKind, TenantContext, graphql::GraphqlRuntimeInputs,
};
use rustok_product_ports::{
    CategoryImageAdminContext, CategoryImageSnapshot, CategoryImageWrite,
    ProductCategoryImageAdminPort, category_image_unavailable, parse_category_image_revision,
};
use std::sync::Arc;
use uuid::Uuid;

#[derive(SimpleObject)]
pub struct GqlProductCategoryImage {
    pub category_id: Uuid,
    pub image_media_id: Option<Uuid>,
    /// Full-width Taxonomy presentation revision, safe in JS clients.
    pub revision: String,
}

impl From<CategoryImageSnapshot> for GqlProductCategoryImage {
    fn from(value: CategoryImageSnapshot) -> Self {
        Self {
            category_id: value.category_id,
            image_media_id: value.image_media_id,
            revision: value.revision.to_string(),
        }
    }
}

pub(super) async fn read(
    ctx: &Context<'_>,
    locale: &str,
    category_id: Uuid,
) -> Result<GqlProductCategoryImage> {
    let auth = super::require_commerce_permission(
        ctx,
        &[Permission::PRODUCTS_MANAGE],
        "Product management permission is required",
    )?;
    let tenant = ctx.data::<TenantContext>()?;
    let runtime = ctx
        .data_opt::<GraphqlRuntimeInputs>()
        .ok_or_else(|| image_error(category_image_unavailable()))?;
    selected_port(runtime.host())?
        .read_category_image(trusted_context(tenant, &auth, locale), category_id)
        .await
        .map(Into::into)
        .map_err(image_error)
}

pub(super) async fn write(
    ctx: &Context<'_>,
    locale: &str,
    category_id: Uuid,
    expected_revision: &str,
    image_media_id: async_graphql::MaybeUndefined<Uuid>,
) -> Result<GqlProductCategoryImage> {
    let auth = super::require_commerce_permission(
        ctx,
        &[Permission::PRODUCTS_MANAGE],
        "Product management permission is required",
    )?;
    let tenant = ctx.data::<TenantContext>()?;
    let runtime = ctx
        .data_opt::<GraphqlRuntimeInputs>()
        .ok_or_else(|| image_error(category_image_unavailable()))?;
    let image_media_id = match image_media_id {
        async_graphql::MaybeUndefined::Value(id) => Some(id),
        async_graphql::MaybeUndefined::Null => None,
        async_graphql::MaybeUndefined::Undefined => {
            return Err(
                Error::new("Specify imageMediaId; null explicitly removes the image")
                    .extend_with(|_, ext| ext.set("code", "BAD_USER_INPUT")),
            );
        }
    };
    let expected_revision =
        parse_category_image_revision(expected_revision).map_err(image_error)?;
    selected_port(runtime.host())?
        .write_category_image(
            trusted_context(tenant, &auth, locale),
            category_id,
            CategoryImageWrite {
                expected_revision,
                image_media_id,
            },
        )
        .await
        .map(Into::into)
        .map_err(image_error)
}

fn selected_port(
    host: &rustok_api::HostRuntimeContext,
) -> Result<Arc<dyn ProductCategoryImageAdminPort>> {
    host.shared_get::<Option<Arc<dyn ProductCategoryImageAdminPort>>>()
        .flatten()
        .ok_or_else(|| image_error(category_image_unavailable()))
}

fn trusted_context(
    tenant: &TenantContext,
    auth: &rustok_api::AuthContext,
    locale: &str,
) -> CategoryImageAdminContext {
    CategoryImageAdminContext {
        tenant_id: tenant.id,
        authenticated_tenant_id: auth.tenant_id,
        actor_id: auth.user_id,
        grant_type: auth.grant_type.clone(),
        client_id: auth.client_id,
        session_id: auth.session_id,
        permissions: auth.permissions.clone(),
        locale: locale.to_owned(),
    }
}

fn image_error(error: PortError) -> Error {
    let code = match error.kind {
        PortErrorKind::Validation => "BAD_USER_INPUT",
        PortErrorKind::Forbidden => "FORBIDDEN",
        PortErrorKind::NotFound => "PRODUCT_CATEGORY_NOT_FOUND",
        PortErrorKind::Conflict => "PRODUCT_CONFLICT",
        _ => "PRODUCT_TEMPORARILY_UNAVAILABLE",
    };
    Error::new(error.message).extend_with(|_, ext| ext.set("code", code))
}
