use super::forum_channel_enabled;
use crate::topic_read_transport::validate_forum_read_context;
use async_graphql::{Context, Enum, Object, Result, SimpleObject};
use rustok_api::graphql::require_module_enabled;
use rustok_api::{AuthContext, RequestContext, StorageScope};
use rustok_core::SecurityContext;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{
    ForumCategoryReadOperation, ForumCategoryReadTransport, ForumCategoryRouteDescriptor,
    ForumCategoryRouteDisposition, ForumCategoryRouteResolution, ForumError,
    category_read_audience_port_context,
};

use super::ForumGraphqlRuntimeData;

const MODULE_SLUG: &str = "forum";

#[derive(Default)]
pub(crate) struct ForumCategoryRouteQuery;

#[Object]
impl ForumCategoryRouteQuery {
    /// Resolves one localized storefront category route only after the canonical
    /// category passes the exact Forum category audience and channel boundary.
    async fn forum_storefront_category_route(
        &self,
        ctx: &Context<'_>,
        locale: String,
        slug: String,
    ) -> Result<Option<GqlForumStorefrontCategoryRouteResolution>> {
        let Some(resolution) = resolve_authorized_public_category_route(ctx, locale, slug).await?
        else {
            return Ok(None);
        };
        Ok(Some(map_public_category_route_resolution(resolution)))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Enum)]
pub enum GqlForumStorefrontCategoryRouteDisposition {
    Canonical,
    Redirect,
}

#[derive(Clone, Debug, Eq, PartialEq, SimpleObject)]
pub struct GqlForumStorefrontCategoryRouteDescriptor {
    pub category_id: Uuid,
    pub locale: String,
    pub slug: String,
    pub path: String,
}

impl From<ForumCategoryRouteDescriptor> for GqlForumStorefrontCategoryRouteDescriptor {
    fn from(value: ForumCategoryRouteDescriptor) -> Self {
        Self {
            category_id: value.category_id,
            locale: value.locale,
            slug: value.slug,
            path: value.path,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, SimpleObject)]
pub struct GqlForumStorefrontCategoryRouteResolution {
    pub requested_locale: String,
    pub requested_slug: String,
    pub disposition: GqlForumStorefrontCategoryRouteDisposition,
    pub canonical: GqlForumStorefrontCategoryRouteDescriptor,
}

async fn resolve_authorized_public_category_route(
    ctx: &Context<'_>,
    locale: String,
    slug: String,
) -> Result<Option<ForumCategoryRouteResolution>> {
    require_module_enabled(ctx, MODULE_SLUG).await?;

    let db = ctx.data::<DatabaseConnection>()?;
    let (storage, _) = StorageScope::graphql(ctx, None)?;
    validate_forum_read_context(
        storage.for_adapter(),
        ctx.data_opt::<AuthContext>(),
        ctx.data_opt::<RequestContext>(),
    )?;
    let Some(publication) = crate::ForumPublicationLocale::admit_route(
        storage,
        ctx.data_opt::<RequestContext>(),
        ctx.data_opt::<rustok_api::SiteLocaleAdmission>(),
        &locale,
    )?
    else {
        return Ok(None);
    };
    let locale = publication.requested().to_owned();
    let default_locale = publication.default_locale();
    if ctx.data_opt::<AuthContext>().is_none()
        && !super::forum_graphql_runtime(ctx)
            .anonymous_reading_allowed(storage.for_adapter())
            .await?
    {
        return Ok(None);
    }
    if !forum_channel_enabled(ctx).await? {
        return Ok(None);
    }

    let runtime = ctx
        .data_opt::<ForumGraphqlRuntimeData>()
        .cloned()
        .unwrap_or_default();
    let route_service = runtime.category_route_service(db.clone());
    let resolution = match route_service
        .resolve(storage, &locale, &slug, Some(default_locale))
        .await
    {
        Ok(resolution) => resolution,
        Err(ForumError::CategoryNotFound(_)) | Err(ForumError::CategoryRouteNotFound) => {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };

    let Some(resolution) = publication
        .category_route(&route_service, storage, resolution)
        .await?
    else {
        return Ok(None);
    };
    let service = runtime
        .category_audience_read_service(db.clone())
        .with_publication_locales(publication.policy());
    let visible = if let Some(auth) = ctx.data_opt::<AuthContext>() {
        let security =
            SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions);
        let audience_context = category_read_audience_port_context(
            ForumCategoryReadTransport::Graphql,
            ForumCategoryReadOperation::SelectedCategory,
            storage.for_adapter(),
            auth,
            ctx.data_opt::<RequestContext>(),
            resolution.canonical.locale.as_str(),
        )?;
        service
            .get_authenticated_storefront_list_visible_with_audience_context(
                storage,
                security,
                audience_context,
                resolution.canonical.category_id,
                Some(default_locale),
            )
            .await
    } else {
        service
            .get_public_storefront_visible_with_locale_fallback(
                storage,
                resolution.canonical.category_id,
                resolution.canonical.locale.as_str(),
                Some(default_locale),
            )
            .await
    };

    match visible {
        Ok(category)
            if category.id == resolution.canonical.category_id
                && category.effective_locale == resolution.canonical.locale
                && publication
                    .matches_canonical(&category.effective_locale, &category.available_locales) =>
        {
            Ok(Some(resolution))
        }
        Ok(_) => Ok(None),
        Err(ForumError::CategoryNotFound(_)) | Err(ForumError::CategoryRouteNotFound) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn map_public_category_route_resolution(
    resolution: ForumCategoryRouteResolution,
) -> GqlForumStorefrontCategoryRouteResolution {
    let disposition = match resolution.disposition {
        ForumCategoryRouteDisposition::Canonical => {
            GqlForumStorefrontCategoryRouteDisposition::Canonical
        }
        ForumCategoryRouteDisposition::Redirect => {
            GqlForumStorefrontCategoryRouteDisposition::Redirect
        }
    };

    GqlForumStorefrontCategoryRouteResolution {
        requested_locale: resolution.requested_locale,
        requested_slug: resolution.requested_slug,
        disposition,
        canonical: resolution.canonical.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor() -> ForumCategoryRouteDescriptor {
        ForumCategoryRouteDescriptor {
            category_id: Uuid::parse_str("00000000-0000-4000-8000-000000000001")
                .expect("category id"),
            locale: "en".to_string(),
            slug: "general".to_string(),
            path: "/en/forum/c/general".to_string(),
        }
    }

    #[test]
    fn mapping_exposes_only_public_category_route_shape() {
        let mapped = map_public_category_route_resolution(ForumCategoryRouteResolution {
            requested_locale: "en".to_string(),
            requested_slug: "old-general".to_string(),
            disposition: ForumCategoryRouteDisposition::Redirect,
            canonical: descriptor(),
            alias_id: Some(Uuid::new_v4()),
        });

        assert_eq!(
            mapped.disposition,
            GqlForumStorefrontCategoryRouteDisposition::Redirect
        );
        assert_eq!(mapped.canonical.path, "/en/forum/c/general");
    }

    #[test]
    fn canonical_mapping_preserves_owner_descriptor() {
        let mapped = map_public_category_route_resolution(ForumCategoryRouteResolution {
            requested_locale: "en".to_string(),
            requested_slug: "general".to_string(),
            disposition: ForumCategoryRouteDisposition::Canonical,
            canonical: descriptor(),
            alias_id: None,
        });

        assert_eq!(
            mapped.disposition,
            GqlForumStorefrontCategoryRouteDisposition::Canonical
        );
        assert_eq!(mapped.canonical.slug, "general");
    }
}
