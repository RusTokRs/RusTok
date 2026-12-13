use std::sync::Arc;

use rustok_ai::generated_image_sink::{
    GeneratedImage, GeneratedImageActor, GeneratedImageReceipt, GeneratedImageSink, StoredImage,
    StoredImageTranslation,
};
use rustok_api::{HostRuntimeContext, PortActor, PortContext, PortError};
use rustok_media::ports::LocalizedMediaImportFactory;
use rustok_media_ports::{
    LOCALIZED_IMPORT_PERMISSIONS, LocalizedMediaImport, LocalizedMediaImportPort,
    UpsertTranslationInput,
};

use super::ai_integration::{Admission, Integration};
use rustok_ai::generated_image_sink::SharedGeneratedImageSinkFactory;

pub(super) fn register(
    extensions: &mut rustok_core::ModuleRuntimeExtensions,
) -> rustok_core::Result<()> {
    if extensions.contains::<SharedGeneratedImageSinkFactory>() {
        return Err(rustok_core::Error::Validation(
            "AI media factory is already registered".into(),
        ));
    }
    extensions.insert(SharedGeneratedImageSinkFactory(embedded_sink));
    Ok(())
}

pub(crate) fn embedded_sink(context: &HostRuntimeContext) -> Option<Arc<dyn GeneratedImageSink>> {
    let admission = Admission::from_host(context, Integration::Media)?;
    let factory = context.shared_get::<LocalizedMediaImportFactory>()?;
    Some(Arc::new(EmbeddedImageSink {
        admission,
        media: (factory.0)(context)?,
    }))
}

struct EmbeddedImageSink {
    admission: Admission,
    media: Arc<dyn LocalizedMediaImportPort>,
}

#[async_trait::async_trait]
impl GeneratedImageSink for EmbeddedImageSink {
    async fn check_admission(&self, operator: &GeneratedImageActor<'_>) -> Result<(), PortError> {
        self.admission
            .admit(
                operator.tenant_id,
                operator.user_id,
                operator.permissions,
                &LOCALIZED_IMPORT_PERMISSIONS,
            )
            .await
    }

    async fn save(
        &self,
        operator: &GeneratedImageActor<'_>,
        image: GeneratedImage,
    ) -> Result<GeneratedImageReceipt, PortError> {
        // Recheck after the external provider returns; a stale early check
        // does not authorize saving after the tenant turns a module off.
        self.check_admission(operator).await?;
        let context = PortContext::new(
            operator.tenant_id.to_string(),
            PortActor::user(operator.user_id.to_string()),
            image.locale.clone(),
            format!("ai-image:{}", operator.run_id),
        )
        .with_deadline(std::time::Duration::from_secs(30))
        .with_idempotency_key(format!("ai-image:{}", operator.run_id));
        let context = LOCALIZED_IMPORT_PERMISSIONS
            .into_iter()
            .fold(context, |context, permission| {
                context.with_claim(permission.to_string())
            });
        let receipt = self
            .media
            .import_localized(
                context,
                LocalizedMediaImport {
                    original_name: image.file_name,
                    content_type: image.mime_type,
                    bytes: image.bytes.into(),
                    owner_module: Some("ai".to_string()),
                    translation: UpsertTranslationInput {
                        locale: image.locale,
                        title: image.title,
                        alt_text: image.alt_text,
                        caption: image.caption,
                    },
                },
            )
            .await?;
        let asset = receipt.asset;
        let translation = receipt.translation;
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

#[cfg(test)]
#[path = "ai_media_tests.rs"]
mod tests;
