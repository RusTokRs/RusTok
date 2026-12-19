use std::{collections::HashMap, sync::Arc, time::Duration};

use async_graphql::{ComplexObject, Context};
use rustok_api::{PortActor, PortContext, RequestContext, TenantContext};
use rustok_core::ModuleRuntimeExtensions;
use rustok_product::{
    media_presentation::{
        MediaPublicImageProvider, resolve_product_image_url, resolve_shop_category_image_urls,
    },
    services::StorefrontCategoryOption,
};
use uuid::Uuid;

use super::{GqlProductImage, GqlProductListImage};

#[ComplexObject]
impl GqlProductImage {
    async fn url(&self, ctx: &Context<'_>) -> String {
        resolve_url(ctx, self.media_id, &self.url)
            .await
            .unwrap_or_default()
    }
}

#[ComplexObject]
impl GqlProductListImage {
    async fn url(&self, ctx: &Context<'_>) -> String {
        resolve_url(ctx, self.media_id, &self.url)
            .await
            .unwrap_or_default()
    }
}

async fn resolve_url(ctx: &Context<'_>, media_id: Uuid, owner_url: &str) -> Option<String> {
    let tenant = ctx
        .data_opt::<TenantContext>()
        .filter(|tenant| !tenant.id.is_nil())?;
    let extensions = ctx.data_opt::<Arc<ModuleRuntimeExtensions>>();
    let media = extensions.and_then(|extensions| extensions.get::<MediaPublicImageProvider>());
    let request = ctx.data_opt::<RequestContext>();
    let locale = request.map_or(tenant.default_locale.as_str(), |request| &request.locale);
    let correlation_id = request
        .map(|request| request.correlation_id.clone())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let mut context = PortContext::new(
        tenant.id.to_string(),
        PortActor::service("commerce-product-image-presentation"),
        locale,
        correlation_id,
    )
    .with_deadline(Duration::from_secs(2));
    context.channel = request.and_then(|request| request.channel_slug.clone());
    resolve_product_image_url(media, context, media_id, owner_url).await
}

pub(super) async fn shop_category_images(
    ctx: &Context<'_>,
    context: PortContext,
    categories: &[StorefrontCategoryOption],
) -> HashMap<String, String> {
    let read = async {
        let request = ctx.data_opt::<RequestContext>()?;
        if Uuid::parse_str(&context.tenant_id).ok() != Some(request.tenant_id) {
            return None;
        }
        let extensions = ctx.data_opt::<Arc<ModuleRuntimeExtensions>>()?;
        let media = extensions.get::<MediaPublicImageProvider>()?;
        rustok_api::graphql::require_module_enabled(ctx, "media")
            .await
            .ok()?;
        if !super::catalog_channel::catalog_channel_modules_available(
            ctx,
            request,
            &["product", "media"],
        )
        .await
        .ok()?
        {
            return None;
        }
        Some(resolve_shop_category_image_urls(media, context, categories).await)
    };
    tokio::time::timeout(Duration::from_secs(2), read)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}
