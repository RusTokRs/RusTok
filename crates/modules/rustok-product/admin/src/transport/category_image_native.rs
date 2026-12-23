//! Native adapter for the Product category image editor. The selected owner
//! and permission gates are identical to the Commerce GraphQL adapter.

use leptos::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AdminCategoryImage {
    pub category_id: String,
    pub image_media_id: Option<String>,
    pub revision: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CategoryImageSelection {
    Assign { media_id: String },
    Clear,
}

#[cfg(feature = "ssr")]
impl From<rustok_product_ports::CategoryImageSnapshot> for AdminCategoryImage {
    fn from(value: rustok_product_ports::CategoryImageSnapshot) -> Self {
        Self {
            category_id: value.category_id.to_string(),
            image_media_id: value.image_media_id.map(|id| id.to_string()),
            revision: value.revision.to_string(),
        }
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "product/admin/category-image",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
pub async fn product_admin_category_image(
    tenant_id: String,
    actor_id: String,
    locale: String,
    category_id: String,
) -> Result<AdminCategoryImage, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (host, auth, tenant) = category_image_context(&tenant_id, &actor_id).await?;
        selected_port(&host)?
            .read_category_image(
                trusted_context(&tenant, &auth, &locale),
                parse_id(&category_id)?,
            )
            .await
            .map(Into::into)
            .map_err(super::native_server_adapter::map_schema_port_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (tenant_id, actor_id, locale, category_id);
        Err(ServerFnError::new(
            "Product category image requires the native server",
        ))
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "product/admin/set-category-image",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
pub async fn product_admin_set_category_image(
    tenant_id: String,
    actor_id: String,
    locale: String,
    category_id: String,
    expected_revision: String,
    selection: CategoryImageSelection,
) -> Result<AdminCategoryImage, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use super::native_server_adapter::map_schema_port_error;
        use rustok_product_ports::{CategoryImageWrite, parse_category_image_revision};
        let (host, auth, tenant) = category_image_context(&tenant_id, &actor_id).await?;
        let image_media_id = match selection {
            CategoryImageSelection::Assign { media_id } => Some(parse_id(&media_id)?),
            CategoryImageSelection::Clear => None,
        };
        let expected_revision =
            parse_category_image_revision(&expected_revision).map_err(map_schema_port_error)?;
        selected_port(&host)?
            .write_category_image(
                trusted_context(&tenant, &auth, &locale),
                parse_id(&category_id)?,
                CategoryImageWrite {
                    expected_revision,
                    image_media_id,
                },
            )
            .await
            .map(Into::into)
            .map_err(map_schema_port_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (
            tenant_id,
            actor_id,
            locale,
            category_id,
            expected_revision,
            selection,
        );
        Err(ServerFnError::new(
            "Product category image requires the native server",
        ))
    }
}

#[cfg(feature = "ssr")]
fn parse_id(value: &str) -> Result<uuid::Uuid, ServerFnError> {
    uuid::Uuid::parse_str(value)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| ServerFnError::new("Invalid category image identifier"))
}

#[cfg(feature = "ssr")]
async fn category_image_context(
    expected_tenant: &str,
    expected_actor: &str,
) -> Result<
    (
        rustok_api::HostRuntimeContext,
        rustok_api::AuthContext,
        rustok_api::TenantContext,
    ),
    ServerFnError,
> {
    let host = use_context::<rustok_api::HostRuntimeContext>()
        .ok_or_else(|| ServerFnError::new("Product category image is unavailable"))?;
    let auth = leptos_axum::extract::<rustok_api::AuthContext>()
        .await
        .map_err(|_| ServerFnError::new("Authentication required"))?;
    let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
        .await
        .map_err(|_| ServerFnError::new("Product category image is unavailable"))?;
    if parse_id(expected_tenant)? != tenant.id || parse_id(expected_actor)? != auth.user_id {
        return Err(ServerFnError::new("Product authenticated context changed"));
    }
    Ok((host, auth, tenant))
}

#[cfg(feature = "ssr")]
fn selected_port(
    host: &rustok_api::HostRuntimeContext,
) -> Result<std::sync::Arc<dyn rustok_product_ports::ProductCategoryImageAdminPort>, ServerFnError>
{
    host.shared_get::<Option<std::sync::Arc<dyn rustok_product_ports::ProductCategoryImageAdminPort>>>()
        .flatten()
        .ok_or_else(|| super::native_server_adapter::map_schema_port_error(rustok_product_ports::category_image_unavailable()))
}

#[cfg(feature = "ssr")]
fn trusted_context(
    tenant: &rustok_api::TenantContext,
    auth: &rustok_api::AuthContext,
    locale: &str,
) -> rustok_product_ports::CategoryImageAdminContext {
    rustok_product_ports::CategoryImageAdminContext {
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
