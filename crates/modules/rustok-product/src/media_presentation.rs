//! Delivery URLs for images in Product presentation. Media, not Product, owns the
//! public image descriptor and the delivery (CDN or checksum-bound route).

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::Duration,
};

use rustok_api::PortContext;
pub use rustok_media_ports::MediaPublicImageProvider;
use rustok_media_ports::dto::MediaImageDescriptor;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::services::StorefrontCategoryOption;

const SHOP_ROOT_LIMIT: usize = 8;
const READ_TIMEOUT: Duration = Duration::from_secs(2);
static IMAGE_READS: Semaphore = Semaphore::const_new(16);

fn public_url(url: &str) -> Option<&str> {
    if url
        .bytes()
        .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace() || byte == b'\\')
    {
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
    let budget = context
        .deadline_ms
        .map(Duration::from_millis)
        .unwrap_or(READ_TIMEOUT)
        .min(READ_TIMEOUT);
    match tokio::time::timeout(budget, async {
        let _permit = IMAGE_READS.acquire().await.ok()?;
        Some(
            provider
                .get_public_image_asset(context, media_id, alt)
                .await,
        )
    })
    .await
    {
        Ok(Some(Ok(image)))
            if image.asset.id == media_id
                && image.asset.tenant_id == tenant_id
                && image.asset.mime_type.starts_with("image/") =>
        {
            let descriptor = image.descriptor?;
            if !descriptor
                .mime_type
                .as_deref()
                .is_some_and(|mime| mime.starts_with("image/"))
            {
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

/// Resolve only visible root cards; children and roots after the bounded
/// preview never cause Media reads. Caller must first admit Media for the
/// exact tenant/channel of this Product directory.
pub async fn resolve_shop_category_image_urls(
    provider: &MediaPublicImageProvider,
    context: PortContext,
    categories: &[StorefrontCategoryOption],
) -> HashMap<String, String> {
    let mut jobs = tokio::task::JoinSet::new();
    for (media_id, categories) in shop_category_image_targets(categories) {
        let provider = provider.clone();
        let context = context.clone();
        jobs.spawn(async move {
            let url = resolve_product_image_url(Some(&provider), context, media_id, "").await;
            (categories, url)
        });
    }

    let mut urls = HashMap::new();
    while let Some(result) = jobs.join_next().await {
        match result {
            Ok((categories, Some(url))) => {
                urls.extend(
                    categories
                        .into_iter()
                        .map(|category| (category, url.clone())),
                );
            }
            Ok((_, None)) => {}
            Err(error) => tracing::debug!(
                cancelled = error.is_cancelled(),
                "Shop category image lookup did not complete"
            ),
        }
    }
    urls
}

fn shop_category_image_targets(
    categories: &[StorefrontCategoryOption],
) -> BTreeMap<Uuid, Vec<String>> {
    let mut seen = HashSet::new();
    let mut repeated = HashSet::new();
    for category in categories {
        if !seen.insert(category.value.as_str()) {
            repeated.insert(category.value.as_str());
        }
    }
    let mut targets = BTreeMap::<Uuid, Vec<String>>::new();
    for category in categories
        .iter()
        .filter(|category| {
            category.parent_id.is_none()
                && !repeated.contains(category.value.as_str())
                && (!category.name.trim().is_empty() || !category.label.trim().is_empty())
                && Uuid::parse_str(&category.value).is_ok_and(|id| !id.is_nil())
        })
        .take(SHOP_ROOT_LIMIT)
    {
        if let Some(id) = category.image_media_id.filter(|id| !id.is_nil()) {
            targets.entry(id).or_default().push(category.value.clone());
        }
    }
    targets
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_image_reads_cover_only_the_first_eight_roots_and_deduplicate_assets() {
        let row = |id, parent_id: Option<u128>, media: Option<u128>| StorefrontCategoryOption {
            value: Uuid::from_u128(id).to_string(),
            name: format!("Category {id}"),
            label: format!("Category {id}"),
            parent_id: parent_id.map(|id| Uuid::from_u128(id).to_string()),
            image_media_id: media.map(Uuid::from_u128),
        };
        let mut rows = vec![
            row(1, None, None),
            row(2, None, Some(20)),
            row(3, None, Some(20)),
        ];
        rows.push(row(11, Some(2), Some(21)));
        rows.push(row(0, None, Some(21)));
        rows.push(row(12, None, Some(21)));
        rows.push(row(12, Some(2), Some(22)));
        rows.extend((4..=9).map(|id| row(id, None, Some(id + 40))));
        let targets = shop_category_image_targets(&rows);
        assert_eq!(targets.len(), 6); // 8 roots, one without image, one shared asset.
        assert_eq!(
            targets[&Uuid::from_u128(20)],
            [
                Uuid::from_u128(2).to_string(),
                Uuid::from_u128(3).to_string(),
            ]
        );
        for omitted in [21, 22, 49] {
            assert!(!targets.contains_key(&Uuid::from_u128(omitted)));
        }
    }

    #[test]
    fn only_accepts_real_public_image_paths() {
        for url in [
            "/api/media/public/images/id/checksum",
            "https://cdn.example/photo.png",
        ] {
            assert_eq!(public_url(url), Some(url));
        }
        for url in [
            "",
            "/api/v1/media/id",
            "storage/path.png",
            "//other.example/x",
            "/\\other.example/x",
            "https://u:p@cdn.example/x",
        ] {
            assert!(public_url(url).is_none());
        }
    }
}
