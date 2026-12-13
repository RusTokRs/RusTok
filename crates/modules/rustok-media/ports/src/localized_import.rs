use async_trait::async_trait;
use bytes::Bytes;
use rustok_api::{Permission, PortContext, PortError};
use serde::{Deserialize, Serialize};

use crate::{MediaItem, MediaTranslationItem, UpsertTranslationInput};

pub const LOCALIZED_IMPORT_PERMISSIONS: [Permission; 2] =
    [Permission::MEDIA_CREATE, Permission::MEDIA_UPDATE];

/// An already available binary body for a co-located Media owner.
/// Remote callers use the streaming upload transport and its control ports.
pub struct LocalizedMediaImport {
    pub original_name: String,
    pub content_type: String,
    pub bytes: Bytes,
    pub owner_module: Option<String>,
    pub translation: UpsertTranslationInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalizedMediaReceipt {
    pub asset: MediaItem,
    pub translation: MediaTranslationItem,
}

/// Trusted co-located ingress. The caller adapter authenticates the actor
/// and binds Media create and update permission claims to the request.
#[async_trait]
pub trait LocalizedMediaImportPort: Send + Sync {
    /// Store the asset and translation atomically with an operation receipt.
    /// Replay with the original caller key and request to recover that receipt.
    async fn import_localized(
        &self,
        context: PortContext,
        input: LocalizedMediaImport,
    ) -> Result<LocalizedMediaReceipt, PortError>;
}
