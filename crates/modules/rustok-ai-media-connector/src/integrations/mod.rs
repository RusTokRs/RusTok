use std::sync::Arc;

use rustok_ai::generated_image_sink::{
    GeneratedImage, GeneratedImageActor, GeneratedImageReceipt, GeneratedImageSink, StoredImage,
    StoredImageTranslation,
};
use rustok_api::{
    HostRuntimeContext, Permission, PortError, has_effective_permission,
    module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_media::{MediaService, UploadInput, UpsertTranslationInput};
use rustok_storage::StorageRuntime;

pub(crate) fn embedded_sink(context: &HostRuntimeContext) -> Option<Arc<dyn GeneratedImageSink>> {
    let policy = context.shared_get::<SharedModuleEffectivePolicyReader>()?;
    let storage = context.shared_get::<StorageRuntime>()?;
    Some(Arc::new(EmbeddedImageSink {
        policy,
        media: MediaService::new(context.db_clone(), storage),
    }))
}

struct EmbeddedImageSink {
    policy: SharedModuleEffectivePolicyReader,
    media: MediaService,
}

#[async_trait::async_trait]
impl GeneratedImageSink for EmbeddedImageSink {
    async fn check_admission(&self, operator: &GeneratedImageActor<'_>) -> Result<(), PortError> {
        if operator.tenant_id.is_nil()
            || operator.user_id.is_nil()
            || [Permission::MEDIA_CREATE, Permission::MEDIA_UPDATE]
                .iter()
                .any(|permission| !has_effective_permission(operator.permissions, permission))
        {
            return Err(PortError::forbidden(
                "ai_media_permission_denied",
                "Media create and update permissions are required",
            ));
        }

        let policy = self
            .policy
            .0
            .resolve(operator.tenant_id)
            .await
            .map_err(|_| {
                PortError::unavailable(
                    "ai_media_policy_unavailable",
                    "Module policy is unavailable",
                )
            })?;
        for slug in ["ai", "media", "ai_media_connector"] {
            if !policy
                .decisions
                .iter()
                .any(|entry| entry.module_slug == slug && entry.enabled)
            {
                return Err(PortError::unavailable(
                    "ai_media_connector_disabled",
                    "AI image storage is not enabled for this tenant",
                ));
            }
        }
        Ok(())
    }

    async fn save(
        &self,
        operator: &GeneratedImageActor<'_>,
        image: GeneratedImage,
    ) -> Result<GeneratedImageReceipt, PortError> {
        // Recheck after the external provider returns; a stale early check
        // does not authorize saving after the tenant turns a module off.
        self.check_admission(operator).await?;
        let (asset, translation) = self.media.upload_localized(
            UploadInput {
                tenant_id: operator.tenant_id,
                uploaded_by: Some(operator.user_id),
                original_name: image.file_name,
                content_type: image.mime_type,
                data: image.bytes.into(),
                owner_module: Some("ai".to_string()),
            },
            UpsertTranslationInput {
                locale: image.locale,
                title: image.title,
                alt_text: image.alt_text,
                caption: image.caption,
            },
        ).await.map_err(|error| {
            tracing::warn!(tenant_id = %operator.tenant_id, %error, "Media rejected AI image storage");
            PortError::unavailable("ai_media_store_failed", "Generated image could not be saved")
        })?;
        Ok(GeneratedImageReceipt {
            media_item: StoredImage {
                id: asset.id,
                filename: asset.filename,
                original_name: asset.original_name,
                mime_type: asset.mime_type,
                public_url: asset.public_url,
                size: asset.size,
                width: asset.width,
                height: asset.height,
                metadata: asset.metadata,
            },
            translation: StoredImageTranslation {
                id: translation.id,
                locale: translation.locale,
                title: translation.title,
                alt_text: translation.alt_text,
                caption: translation.caption,
            },
        })
    }
}
