//! Trusted admin admission for Product category images. Product owns the
//! storefront category; Taxonomy owns its presentation and revision.

use std::time::Duration;

use rustok_api::{Action, Resource};
use rustok_api::{
    AuthContext, AuthPrincipalKind, HostRuntimeContext, Permission, PortActor, PortContext,
    PortError, TenantContext, TenantLocale, has_any_effective_permission,
    module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_core::{PermissionScope, SecurityContext};
use uuid::Uuid;

use crate::{
    ProductCatalogCommandProfile, ProductCatalogCommandRuntime, ProductCatalogReadProfile,
    ProductCatalogReadRuntime,
    media_presentation::MediaPublicImageProvider,
    ports::{ProductTaxonomyPortFactory, SharedProductTaxonomyPort},
};

pub struct CategoryImageScope {
    pub tenant_id: Uuid,
    pub security: SecurityContext,
    pub media: Option<(MediaPublicImageProvider, PortContext)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryImageSnapshot {
    pub category_id: Uuid,
    pub image_media_id: Option<Uuid>,
    pub revision: i64,
}

#[derive(Debug, Clone, Copy)]
pub struct CategoryImageWrite {
    pub image_media_id: Option<Uuid>,
    pub expected_revision: i64,
}

pub fn category_image_unavailable() -> PortError {
    PortError::unavailable(
        "product.category_image_unavailable",
        "Category image management is unavailable",
    )
}

pub fn parse_category_image_revision(value: &str) -> Result<i64, PortError> {
    if value.bytes().all(|byte| byte.is_ascii_digit())
        && let Ok(revision) = value.parse::<i64>()
    {
        return Ok(revision);
    }
    Err(PortError::validation(
        "product.category_image_revision_invalid",
        "A valid presentation revision is required",
    ))
}

pub async fn read_category_image(
    host: &HostRuntimeContext,
    tenant: &TenantContext,
    auth: &AuthContext,
    locale: &str,
    category_id: Uuid,
) -> Result<CategoryImageSnapshot, PortError> {
    let (owner, scope) =
        admit_category_image(host, tenant, auth, locale, category_id, None).await?;
    owner.read_category_image(scope, category_id).await
}

pub async fn write_category_image(
    host: &HostRuntimeContext,
    tenant: &TenantContext,
    auth: &AuthContext,
    locale: &str,
    category_id: Uuid,
    mutation: CategoryImageWrite,
) -> Result<CategoryImageSnapshot, PortError> {
    let (owner, scope) =
        admit_category_image(host, tenant, auth, locale, category_id, Some(mutation)).await?;
    owner
        .write_category_image(scope, category_id, mutation)
        .await
}

async fn admit_category_image(
    host: &HostRuntimeContext,
    tenant: &TenantContext,
    auth: &AuthContext,
    locale: &str,
    category_id: Uuid,
    mutation: Option<CategoryImageWrite>,
) -> Result<(SharedProductTaxonomyPort, CategoryImageScope), PortError> {
    let principal = AuthPrincipalKind::from_authenticated_facts(
        &auth.grant_type,
        auth.client_id,
        auth.session_id,
    );
    if tenant.id.is_nil()
        || auth.tenant_id != tenant.id
        || auth.user_id.is_nil()
        || principal != Some(AuthPrincipalKind::DirectUser)
        || !has_any_effective_permission(&auth.permissions, &[Permission::PRODUCTS_MANAGE])
    {
        return Err(PortError::forbidden(
            "product.category_image_access_denied",
            "Category image access requires a signed-in Product administrator",
        ));
    }
    if category_id.is_nil() {
        return Err(PortError::validation(
            "product.category_image_category_invalid",
            "Category is required",
        ));
    }
    let security = SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions);
    let action = if mutation.is_some() {
        Action::Update
    } else {
        Action::Read
    };
    if security.get_scope(Resource::Taxonomy, action) != PermissionScope::All {
        return Err(PortError::forbidden(
            "product.category_image_access_denied",
            "Taxonomy permission is required",
        ));
    }
    let needs_media = mutation.is_some_and(|write| write.image_media_id.is_some());
    if needs_media && !has_any_effective_permission(&auth.permissions, &[Permission::MEDIA_READ]) {
        return Err(PortError::forbidden(
            "product.category_image_access_denied",
            "Media read permission is required",
        ));
    }
    let policy = host
        .shared_get::<SharedModuleEffectivePolicyReader>()
        .ok_or_else(category_image_unavailable)?
        .0
        .resolve(tenant.id)
        .await
        .map_err(|_| category_image_unavailable())?;
    let module_enabled = |slug| {
        policy
            .decisions
            .iter()
            .any(|row| row.module_slug == slug && row.enabled)
    };
    if !module_enabled("product")
        || !module_enabled("taxonomy")
        || (needs_media && !module_enabled("media"))
    {
        return Err(category_image_unavailable());
    }

    // No native-table fallback when the selected Product profile is extracted.
    let read = host
        .shared_get::<ProductCatalogReadRuntime>()
        .ok_or_else(category_image_unavailable)?;
    let write = host
        .shared_get::<ProductCatalogCommandRuntime>()
        .ok_or_else(category_image_unavailable)?;
    if read.profile() != ProductCatalogReadProfile::EmbeddedNative
        || write.profile() != ProductCatalogCommandProfile::EmbeddedNative
    {
        return Err(category_image_unavailable());
    }

    let locale = TenantLocale::new(locale).map_err(|_| {
        PortError::validation(
            "product.category_image_locale_invalid",
            "Invalid catalog locale",
        )
    })?;
    let media = if needs_media {
        let provider = host
            .shared_get::<MediaPublicImageProvider>()
            .ok_or_else(category_image_unavailable)?;
        let context = PortContext::new(
            tenant.id.to_string(),
            PortActor::user(auth.user_id.to_string()),
            locale.into_inner(),
            format!("write_product_category_image:{}", Uuid::new_v4()),
        )
        .with_deadline(Duration::from_secs(2));
        Some((provider, context))
    } else {
        None
    };
    let factory = host
        .shared_get::<ProductTaxonomyPortFactory>()
        .ok_or_else(category_image_unavailable)?;
    Ok((
        (factory.0)(host.db_clone()),
        CategoryImageScope {
            tenant_id: tenant.id,
            security,
            media,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::parse_category_image_revision;

    #[test]
    fn revision_is_nonnegative_full_width_and_never_coerced_to_js_number() {
        assert_eq!(parse_category_image_revision("0").unwrap(), 0);
        assert_eq!(
            parse_category_image_revision("9223372036854775807").unwrap(),
            i64::MAX
        );
        assert_eq!(
            parse_category_image_revision("9007199254740993").unwrap(),
            9_007_199_254_740_993
        );
        for invalid in [
            "",
            "-1",
            " 1",
            "1 ",
            "+1",
            "1.0",
            "١",
            "9223372036854775808",
        ] {
            let error = parse_category_image_revision(invalid).unwrap_err();
            assert_eq!(
                error.code, "product.category_image_revision_invalid",
                "{invalid:?}"
            );
        }
    }
}
