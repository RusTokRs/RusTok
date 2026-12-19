use async_trait::async_trait;
use bytes::Bytes;
use object_store::ObjectStoreExt;
use rustok_api::{PortCallPolicy, PortContext, PortError, PortErrorKind};
use rustok_storage::StorageRuntime;
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    dto::{DEFAULT_MAX_SIZE, MediaImageDescriptor, MediaImagePublicUrlPolicy, MediaItem},
    entities::{asset, blob},
    error::MediaError,
    lifecycle::{AssetState, BlobState},
    service::{owned_blob_path, read_exact_media_body},
};

pub const MEDIA_PUBLIC_IMAGE_PATH_PREFIX: &str = "/api/media/public/images";

pub use rustok_media_ports::{
    MediaPublicImageAsset, MediaPublicImageProvider, MediaPublicImageReadPort,
};

#[derive(Debug, Clone)]
pub struct MediaPublicImageBody {
    pub bytes: Bytes,
    pub mime_type: String,
    pub checksum_sha256: String,
}

impl MediaPublicImageBody {
    pub fn etag(&self) -> String {
        format!("\"sha256-{}\"", self.checksum_sha256)
    }
}

#[derive(Clone)]
pub struct MediaPublicImageService {
    db: DatabaseConnection,
    storage: StorageRuntime,
}

impl MediaPublicImageService {
    pub fn new(db: DatabaseConnection, storage: StorageRuntime) -> Self {
        Self { db, storage }
    }

    pub async fn read_public_image(
        &self,
        tenant_id: Uuid,
        media_id: Uuid,
        checksum_sha256: &str,
    ) -> Result<MediaPublicImageBody, PortError> {
        if tenant_id.is_nil() || media_id.is_nil() {
            return Err(public_image_not_found());
        }
        let checksum_sha256 =
            normalize_checksum(checksum_sha256).ok_or_else(public_image_not_found)?;
        let (asset, blob) = self.active_asset_blob(tenant_id, media_id).await?;
        if !blob.mime_type.starts_with("image/")
            || !blob.checksum_sha256.eq_ignore_ascii_case(&checksum_sha256)
        {
            return Err(public_image_not_found());
        }

        let expected = u64::try_from(blob.size)
            .ok()
            .filter(|size| (1..=DEFAULT_MAX_SIZE).contains(size))
            .ok_or_else(|| {
                PortError::invariant_violation(
                    "media.public_image_size_mismatch",
                    "media public image requires review",
                )
            })?;
        let result = self
            .storage
            .objects
            .get(&owned_blob_path(&blob, &asset).map_err(|_| public_image_not_found())?)
            .await
            .map_err(map_storage_error)?;
        if result.meta.size != expected || result.range != (0..expected) {
            tracing::error!(
                tenant_id = %tenant_id,
                media_id = %media_id,
                expected_size = blob.size,
                actual_size = result.meta.size,
                "Media public image object size does not match owner metadata"
            );
            return Err(PortError::invariant_violation(
                "media.public_image_size_mismatch",
                "media public image requires review",
            ));
        }
        let bytes = read_exact_media_body(result, expected, &blob.mime_type)
            .await
            .map_err(|error| match error {
                MediaError::Storage(error) => map_storage_error(error),
                _ => {
                    tracing::error!(
                        tenant_id = %tenant_id,
                        media_id = %media_id,
                        expected_size = blob.size,
                        "Media public image body size does not match owner metadata"
                    );
                    PortError::invariant_violation(
                        "media.public_image_body_size_mismatch",
                        "media public image requires review",
                    )
                }
            })?;

        if hex::encode(Sha256::digest(&bytes)) != checksum_sha256 {
            tracing::error!(
                tenant_id = %tenant_id,
                media_id = %media_id,
                "Media public image body checksum does not match owner metadata"
            );
            return Err(PortError::invariant_violation(
                "media.public_image_body_checksum_mismatch",
                "media public image requires review",
            ));
        }

        Ok(MediaPublicImageBody {
            bytes,
            mime_type: blob.mime_type,
            checksum_sha256,
        })
    }

    async fn active_asset_blob(
        &self,
        tenant_id: Uuid,
        media_id: Uuid,
    ) -> Result<(asset::Model, blob::Model), PortError> {
        if tenant_id.is_nil() || media_id.is_nil() {
            return Err(public_image_not_found());
        }
        let (asset, active_blob) = asset::Entity::find_by_id(media_id)
            .filter(asset::Column::TenantId.eq(tenant_id))
            .filter(asset::Column::LifecycleState.eq(AssetState::Active.as_str()))
            .find_also_related(blob::Entity)
            .one(&self.db)
            .await
            .map_err(map_database_error)?
            .ok_or_else(public_image_not_found)?;
        let active_blob = active_blob.ok_or_else(public_image_not_found)?;
        if active_blob.state != BlobState::Ready.as_str()
            || active_blob.tenant_id != tenant_id
            || active_blob.asset_id != asset.id
            || owned_blob_path(&active_blob, &asset).is_err()
        {
            return Err(public_image_not_found());
        }
        Ok((asset, active_blob))
    }

    fn media_item(&self, asset: asset::Model, blob: blob::Model) -> Result<MediaItem, PortError> {
        media_item_from_storage(&self.storage, asset, blob).map_err(|_| public_image_not_found())
    }
}

pub(crate) fn media_item_from_storage(
    storage: &StorageRuntime,
    asset: asset::Model,
    blob: blob::Model,
) -> crate::Result<MediaItem> {
    if blob.tenant_id != asset.tenant_id
        || blob.asset_id != asset.id
        || asset.active_blob_id != Some(blob.id)
    {
        return Err(MediaError::NotFound(asset.id));
    }
    let path = owned_blob_path(&blob, &asset)?;
    let public_url = if asset.lifecycle_state == AssetState::Active.as_str()
        && blob.state == BlobState::Ready.as_str()
    {
        storage.public_url(&path).or_else(|| {
            if blob.mime_type.starts_with("image/") {
                checked_public_image_path(asset.id, &blob.checksum_sha256)
            } else {
                None
            }
        })
    } else {
        None
    }
    .unwrap_or_default();

    let filename = std::path::Path::new(&blob.object_key)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&blob.object_key)
        .to_string();

    Ok(MediaItem {
        id: asset.id,
        tenant_id: asset.tenant_id,
        owner_module: asset.owner_module,
        uploaded_by: asset.uploaded_by,
        filename,
        original_name: asset.original_name,
        mime_type: blob.mime_type,
        size: blob.size,
        storage_path: blob.object_key,
        storage_driver: storage.kind.as_str().to_string(),
        public_url,
        width: blob.width,
        height: blob.height,
        metadata: asset.metadata,
        created_at: asset.created_at.with_timezone(&chrono::Utc),
    })
}

#[async_trait]
impl MediaPublicImageReadPort for MediaPublicImageService {
    async fn get_public_image_asset(
        &self,
        context: PortContext,
        media_id: Uuid,
        alt: Option<String>,
    ) -> Result<MediaPublicImageAsset, PortError> {
        if media_id.is_nil() {
            return Err(PortError::validation(
                "media.nil_media_id",
                "media_id cannot be nil",
            ));
        }
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = Uuid::parse_str(&context.tenant_id).map_err(|_| {
            PortError::validation(
                "media.tenant_id_invalid",
                "media ports require a valid tenant identifier",
            )
        })?;
        if tenant_id.is_nil() {
            return Err(PortError::validation(
                "media.nil_tenant_id",
                "media port context tenant_id cannot be nil",
            ));
        }
        let (asset, blob) = self.active_asset_blob(tenant_id, media_id).await?;
        let checksum_sha256 = blob.checksum_sha256.clone();
        let asset = self.media_item(asset, blob)?;
        let descriptor = if asset.mime_type.starts_with("image/") {
            MediaImageDescriptor::from_media_item(&asset, alt).and_then(|descriptor| {
                match descriptor.public_url_policy() {
                    MediaImagePublicUrlPolicy::DirectPublic => Some(descriptor),
                    MediaImagePublicUrlPolicy::ProxyRequired => MediaImageDescriptor::from_parts(
                        checked_public_image_path(media_id, &checksum_sha256)?,
                        descriptor.alt,
                        descriptor.width,
                        descriptor.height,
                        descriptor.mime_type,
                    ),
                    MediaImagePublicUrlPolicy::NotAddressable => None,
                }
            })
        } else {
            None
        };

        Ok(MediaPublicImageAsset { asset, descriptor })
    }
}

pub fn public_image_path(media_id: Uuid, checksum_sha256: &str) -> String {
    format!(
        "{MEDIA_PUBLIC_IMAGE_PATH_PREFIX}/{media_id}/{}",
        checksum_sha256.to_ascii_lowercase()
    )
}

// Persisted checksums must match the same exact metadata comparison used
// by the capability GET. A malformed row must not mint an unusable URL.
fn checked_public_image_path(media_id: Uuid, checksum: &str) -> Option<String> {
    let normalized = normalize_checksum(checksum)?;
    checksum
        .eq_ignore_ascii_case(&normalized)
        .then(|| crate::public_image::public_image_path(media_id, &normalized))
}

fn normalize_checksum(value: &str) -> Option<String> {
    let value = value.trim();
    (value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| value.to_ascii_lowercase())
}

fn public_image_not_found() -> PortError {
    PortError::not_found(
        "media.public_image_not_found",
        "media public image was not found",
    )
}

fn map_database_error(error: sea_orm::DbErr) -> PortError {
    tracing::warn!(error = %error, "Media public image database read failed");
    PortError::new(
        PortErrorKind::Unavailable,
        "media.public_image_database_unavailable",
        "media public image is temporarily unavailable",
        true,
    )
}

fn map_storage_error(error: object_store::Error) -> PortError {
    if matches!(error, object_store::Error::NotFound { .. }) {
        return public_image_not_found();
    }
    tracing::warn!(error = %error, "Media public image storage read failed");
    PortError::new(
        PortErrorKind::Unavailable,
        "media.public_image_storage_unavailable",
        "media public image is temporarily unavailable",
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::{MediaPublicImageBody, normalize_checksum, public_image_path};
    use bytes::Bytes;
    use uuid::Uuid;

    #[test]
    fn capability_path_uses_media_id_and_normalized_checksum() {
        let media_id = Uuid::nil();
        let checksum = "A".repeat(64);
        assert_eq!(
            public_image_path(media_id, &checksum),
            format!("/api/media/public/images/{media_id}/{}", "a".repeat(64))
        );
        assert_eq!(normalize_checksum(&checksum), Some("a".repeat(64)));
        assert_eq!(normalize_checksum("not-a-checksum"), None);
    }

    #[test]
    fn normalize_checksum_bounds_and_character_validation() {
        assert_eq!(normalize_checksum(""), None);
        assert_eq!(normalize_checksum(&"a".repeat(63)), None);
        assert_eq!(normalize_checksum(&"a".repeat(65)), None);

        let valid_64 = "0123456789abcdef0123456789ABCDEF0123456789abcdef0123456789ABCDEF";
        assert_eq!(
            normalize_checksum(valid_64),
            Some(valid_64.to_ascii_lowercase())
        );

        // Leading/trailing whitespace is trimmed
        let padded = format!("  {valid_64}  ");
        assert_eq!(
            normalize_checksum(&padded),
            Some(valid_64.to_ascii_lowercase())
        );

        // Non-hex characters are rejected
        let invalid_char = format!("{}g", "0".repeat(63));
        assert_eq!(normalize_checksum(&invalid_char), None);
        let special_char = format!("{}!", "0".repeat(63));
        assert_eq!(normalize_checksum(&special_char), None);
    }

    #[test]
    fn public_image_body_etag_formatting() {
        let body = MediaPublicImageBody {
            bytes: Bytes::from_static(b"data"),
            mime_type: "image/png".to_string(),
            checksum_sha256: "abc123def456".to_string(),
        };
        assert_eq!(body.etag(), "\"sha256-abc123def456\"");
    }
}
