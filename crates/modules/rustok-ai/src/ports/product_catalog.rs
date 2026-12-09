//! Consumer contracts for AI's optional Product integration.

use std::sync::Arc;

#[cfg(feature = "product-catalog-access")]
use rustok_api::HostRuntimeContext;
use rustok_api::{Permission, PortContext, PortError};
use serde::Serialize;
use uuid::Uuid;

pub struct AiProductReadRequest {
    pub product_id: Uuid,
    pub locale: Option<String>,
    pub fallback_locale: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AiProductTranslation {
    pub locale: String,
    pub title: String,
    pub handle: String,
    pub description: Option<String>,
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AiProductSnapshot {
    pub id: Uuid,
    pub revision: i32,
    pub status: String,
    pub vendor: Option<String>,
    pub product_type: Option<String>,
    pub shipping_profile_slug: Option<String>,
    pub tags: Vec<String>,
    pub translations: Vec<AiProductTranslation>,
}

pub struct AiProductTranslationInput {
    pub locale: String,
    pub title: String,
    pub handle: Option<String>,
    pub description: Option<String>,
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
}

pub struct AiProductCopyUpdate {
    pub product_id: Uuid,
    pub expected_revision: i32,
    pub translations: Vec<AiProductTranslationInput>,
}

#[async_trait::async_trait]
pub trait AiProductReader: Send + Sync {
    async fn read_product_projection(
        &self,
        context: PortContext,
        permissions: &[Permission],
        request: AiProductReadRequest,
    ) -> Result<AiProductSnapshot, PortError>;
}

#[async_trait::async_trait]
pub trait AiProductCopyWriter: Send + Sync {
    async fn check_copy_admission(
        &self,
        context: &PortContext,
        permissions: &[Permission],
    ) -> Result<(), PortError>;

    async fn update_product_copy(
        &self,
        context: PortContext,
        permissions: &[Permission],
        update: AiProductCopyUpdate,
    ) -> Result<AiProductSnapshot, PortError>;
}

pub struct AiProductCatalogAccess {
    pub reader: Arc<dyn AiProductReader>,
    pub writer: Option<Arc<dyn AiProductCopyWriter>>,
}

#[cfg(feature = "product-catalog-access")]
#[derive(Clone, Copy)]
pub struct SharedAiProductCatalogFactory(
    pub fn(&HostRuntimeContext) -> Option<AiProductCatalogAccess>,
);
