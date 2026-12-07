use rustok_media_ports::MediaPublicImageAsset;
use uuid::Uuid;

/// Public URL for the exact logo selected by the Brand owner.
pub fn brand_logo_public_url(
    tenant_id: Uuid,
    media_id: Uuid,
    image: &MediaPublicImageAsset,
) -> Option<&str> {
    if image.asset.id != media_id
        || image.asset.tenant_id != tenant_id
        || !is_image(&image.asset.mime_type)
    {
        return None;
    }
    let descriptor = image.descriptor.as_ref()?;
    if !descriptor.mime_type.as_deref().is_some_and(is_image) {
        return None;
    }
    let url = descriptor.normalized_public_url()?;
    if url
        .bytes()
        .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace() || byte == b'\\')
    {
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
    Some(url)
}

fn is_image(mime: &str) -> bool {
    mime.split(';')
        .next()
        .is_some_and(|mime| mime.trim().to_ascii_lowercase().starts_with("image/"))
}
