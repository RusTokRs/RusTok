//! Delivery URLs for Product-owned attachments. Media, not Product, owns the
//! public image descriptor and the delivery (CDN or checksum-bound route).

use std::time::Duration;

use rustok_api::PortContext;
use rustok_media_ports::dto::MediaImageDescriptor;
pub use rustok_media_ports::MediaPublicImageProvider;
use tokio::sync::Semaphore;
use uuid::Uuid;

const READ_TIMEOUT: Duration = Duration::from_secs(2);
static IMAGE_READS: Semaphore = Semaphore::const_new(16);

fn public_url(url: &str) -> Option<&str> {
    if url.bytes().any(|byte| {
        byte.is_ascii_control() || byte.is_ascii_whitespace() || byte == b'\\'
    }) {
        return None;
    }
    if url.starts_with('/') {
        return (!url.starts_with("//") && !url.starts_with("/api/v1/media/")).then_some(url);
    }
    let absolute = url::Url::parse(url).ok()?;
    (matches!(absolute.scheme(), "http" | "https")
        && absolute.has_host()
        && absolute.username().is_empty()
        && absolute.password().is_none()
        && !absolute.path().starts_with("/api/v1/media/"))
    .then_some(url)
}

/// Call only for an attachment returned by the authorized Product read in
/// this tenant. A provider refusal leaves the image unavailable; never replace
/// it with a fabricated URL or a Media storage key.
pub async fn resolve_product_image_url(
    provider: Option<&MediaPublicImageProvider>,
    context: PortContext,
    media_id: Uuid,
    owner_url: &str,
) -> Option<String> {
    resolve_product_image_descriptor(provider, context, media_id, owner_url, None)
        .await
        .map(|descriptor| descriptor.url)
}

/// Resolves the same delivery URL with the metadata required by SEO consumers.
pub(crate) async fn resolve_product_image_descriptor(
    provider: Option<&MediaPublicImageProvider>,
    context: PortContext,
    media_id: Uuid,
    owner_url: &str,
    alt: Option<String>,
) -> Option<MediaImageDescriptor> {
    if media_id.is_nil() {
        return None;
    }
    // An external Product owner may already provide a valid delivery URL.
    if let Some(url) = public_url(owner_url) {
        return MediaImageDescriptor::from_parts(url, alt, None, None, None);
    }
    let provider = provider?.port();
    let tenant_id = Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|id| !id.is_nil())?;
    let budget = context.deadline_ms
        .map(Duration::from_millis)
        .unwrap_or(READ_TIMEOUT)
        .min(READ_TIMEOUT);
    match tokio::time::timeout(budget, async {
        let _permit = IMAGE_READS.acquire().await.ok()?;
        Some(provider.get_public_image_asset(context, media_id, alt).await)
    }).await {
        Ok(Some(Ok(image))) if image.asset.id == media_id
            && image.asset.tenant_id == tenant_id
            && image.asset.mime_type.starts_with("image/") => {
            let descriptor = image.descriptor?;
            if !descriptor.mime_type.as_deref().is_some_and(|mime| mime.starts_with("image/")) {
                return None;
            }
            let url = public_url(descriptor.normalized_public_url()?)?.to_owned();
            Some(MediaImageDescriptor { url, ..descriptor })
        }
        Ok(Some(Err(error))) => {
            tracing::debug!(kind = ?error.kind, "Public Product image is unavailable");
            None
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_accepts_real_public_image_paths() {
        for url in ["/api/media/public/images/id/checksum", "https://cdn.example/photo.png"] {
            assert_eq!(public_url(url), Some(url));
        }
        for url in ["", "/api/v1/media/id", "storage/path.png", "//other.example/x", "/\\other.example/x", "https://u:p@cdn.example/x"] {
            assert!(public_url(url).is_none());
        }
    }
}
