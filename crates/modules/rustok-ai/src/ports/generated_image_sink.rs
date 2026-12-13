//! AI-owned contract for saving a generated image; no Media runtime types.

#[cfg(feature = "generated-image-sink")]
use std::sync::Arc;

#[cfg(feature = "generated-image-sink")]
use rustok_api::HostRuntimeContext;
use rustok_api::{Permission, PortError};
use serde::Serialize;
use uuid::Uuid;

/// Trusted caller identity projected from the AI request, not the model payload.
pub struct GeneratedImageActor<'a> {
    pub run_id: Uuid,
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub permissions: &'a [Permission],
}

pub struct GeneratedImage {
    pub file_name: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
    pub locale: String,
    pub title: Option<String>,
    pub alt_text: Option<String>,
    pub caption: Option<String>,
}

#[derive(Serialize)]
pub struct StoredImage {
    pub id: Uuid,
    pub filename: String,
    pub original_name: String,
    pub mime_type: String,
    pub public_url: String,
    pub size: i64,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub metadata: serde_json::Value,
}

#[derive(Serialize)]
pub struct StoredImageTranslation {
    pub id: Uuid,
    pub locale: String,
    pub title: Option<String>,
    pub alt_text: Option<String>,
    pub caption: Option<String>,
}

pub struct GeneratedImageReceipt {
    pub media_item: StoredImage,
    pub translation: StoredImageTranslation,
}

#[async_trait::async_trait]
pub trait GeneratedImageSink: Send + Sync {
    /// Called before AI asks the inference provider to produce paid output.
    async fn check_admission(&self, operator: &GeneratedImageActor<'_>) -> Result<(), PortError>;

    async fn save(
        &self,
        operator: &GeneratedImageActor<'_>,
        image: GeneratedImage,
    ) -> Result<GeneratedImageReceipt, PortError>;
}

/// Only a selected connector supplies this owner binding in the host.
#[cfg(feature = "generated-image-sink")]
#[derive(Clone, Copy)]
pub struct SharedGeneratedImageSinkFactory(
    pub fn(&HostRuntimeContext) -> Option<Arc<dyn GeneratedImageSink>>,
);
