use std::{sync::Arc, time::Duration};

use async_graphql::{ComplexObject, Context, SimpleObject};
use rustok_api::{PortActor, PortContext, RequestContext, TenantContext};
use rustok_core::ModuleRuntimeExtensions;
use rustok_media_ports::{MediaPublicImageAsset, MediaPublicImageProvider};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::GqlBrand;

const LOGO_READ_TIMEOUT: Duration = Duration::from_secs(2);
// The Brand directory can request a logo for every member of a page. Bound concurrent
// owner calls without making the optional image slow down every other field indefinitely.
static LOGO_READS: Semaphore = Semaphore::const_new(16);

#[derive(SimpleObject)]
pub struct GqlBrandLogoImage {
    pub url: String,
}

#[ComplexObject]
impl GqlBrand {
    async fn logo_image(&self, ctx: &Context<'_>) -> Option<GqlBrandLogoImage> {
        let media_id = self.logo_media_id.filter(|id| !id.is_nil())?;
        let tenant = ctx.data_opt::<TenantContext>()?;
        if !self.is_active || tenant.id.is_nil() || tenant.id != self.tenant_id {
            return None;
        }

        let provider = ctx
            .data_opt::<Arc<ModuleRuntimeExtensions>>()?
            .get::<MediaPublicImageProvider>()?
            .port();
        let request = ctx.data_opt::<RequestContext>();
        let locale = request.map_or(tenant.default_locale.as_str(), |request| &request.locale);
        let correlation_id = request
            .map(|request| request.correlation_id.clone())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let mut context = PortContext::new(
            tenant.id.to_string(),
            PortActor::service("commerce-brand-logo-presentation"),
            locale,
            correlation_id,
        )
        .with_deadline(LOGO_READ_TIMEOUT);
        if let Some(channel) = request.and_then(|request| request.channel_slug.as_deref()) {
            context = context.with_channel(channel);
        }

        match tokio::time::timeout(LOGO_READ_TIMEOUT, async {
            // This semaphore is never closed. Keep the permit until the port call settles.
            let _permit = LOGO_READS.acquire().await.ok()?;
            Some(provider.get_public_image_asset(context, media_id, None).await)
        })
        .await
        {
            Ok(Some(Ok(image))) => public_brand_logo(tenant.id, media_id, image),
            Ok(Some(Err(error))) => {
                tracing::debug!(kind = ?error.kind, "Optional public brand logo is unavailable");
                None
            }
            _ => None,
        }
    }
}

fn public_brand_logo(
    tenant_id: Uuid,
    media_id: Uuid,
    image: MediaPublicImageAsset,
) -> Option<GqlBrandLogoImage> {
    if image.asset.id != media_id
        || image.asset.tenant_id != tenant_id
        || !is_image(&image.asset.mime_type)
    {
        return None;
    }
    let descriptor = image.descriptor?;
    if !descriptor.mime_type.as_deref().is_some_and(is_image) {
        return None;
    }
    let url = descriptor.normalized_public_url()?;
    if url.bytes().any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace() || byte == b'\\') {
        return None;
    }
    if url.starts_with('/') {
        if url.starts_with("//") {
            return None;
        }
    } else {
        let absolute = url::Url::parse(url).ok()?;
        if !matches!(absolute.scheme(), "http" | "https")
            || !absolute.has_host()
            || !absolute.username().is_empty()
            || absolute.password().is_some()
        {
            return None;
        }
    }
    Some(GqlBrandLogoImage { url: url.to_owned() })
}

fn is_image(mime: &str) -> bool {
    mime.split(';')
        .next()
        .is_some_and(|mime| mime.trim().to_ascii_lowercase().starts_with("image/"))
}

#[cfg(test)]
mod tests {
    use rustok_media_ports::{MediaImageDescriptor, MediaItem};

    use super::*;

    fn image(tenant_id: Uuid, media_id: Uuid, url: &str) -> MediaPublicImageAsset {
        MediaPublicImageAsset {
            asset: MediaItem {
                id: media_id,
                tenant_id,
                owner_module: "brand".into(),
                uploaded_by: None,
                filename: "logo.png".into(),
                original_name: "logo.png".into(),
                mime_type: "image/png".into(),
                size: 100,
                storage_path: "tenant/internal/logo.png".into(),
                storage_driver: "local".into(),
                public_url: url.into(),
                width: None,
                height: None,
                metadata: serde_json::json!({}),
                created_at: chrono::Utc::now(),
            },
            descriptor: MediaImageDescriptor::from_parts(url, None, None, None, Some("image/png".into())),
        }
    }

    #[test]
    fn brand_logo_requires_the_exact_tenant_asset_and_public_image_descriptor() {
        let tenant = Uuid::new_v4();
        let id = Uuid::new_v4();
        for url in ["/api/media/public/images/owner-path", "https://cdn.example/logo.png"] {
            let logo = public_brand_logo(tenant, id, image(tenant, id, url)).expect("owner URL");
            assert_eq!(logo.url, url);
        }
        for url in [
            "tenant/internal/logo.png",
            "//other.example/logo.png",
            "/\\other.example/logo.png",
            "https://user:secret@cdn.example/logo.png",
        ] {
            assert!(public_brand_logo(tenant, id, image(tenant, id, url)).is_none());
        }
        let url = "https://cdn.example/logo.png";
        assert!(public_brand_logo(tenant, id, image(Uuid::new_v4(), id, url)).is_none());
        assert!(public_brand_logo(tenant, id, image(tenant, Uuid::new_v4(), url)).is_none());

        let mut no_descriptor = image(tenant, id, url);
        no_descriptor.descriptor = None;
        assert!(public_brand_logo(tenant, id, no_descriptor).is_none());

        let mut non_image = image(tenant, id, url);
        non_image.asset.mime_type = "application/pdf".into();
        assert!(public_brand_logo(tenant, id, non_image).is_none());
    }
}
