//! Product-owned durable Media reference and maintenance contracts.
use async_trait::async_trait;
use chrono::Utc;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const PRODUCT_MEDIA_PAGE_LIMIT: u64 = 100;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProductMediaReferencePolicy {
    DurableRetention,
    Unavailable,
    ExternalOwner,
}
impl ProductMediaReferencePolicy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DurableRetention => "durable_retention",
            Self::Unavailable => "unavailable",
            Self::ExternalOwner => "external_owner",
        }
    }
}
/// An explicitly consumer-local projection, not an alternate Media hold record.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProductMediaReference {
    pub tenant_id: Uuid,
    pub media_id: Uuid,
    pub image_id: Uuid,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProductMediaReferencePage {
    pub references: Vec<ProductMediaReference>,
    pub next_image_id: Option<Uuid>,
    pub has_more: bool,
}
#[async_trait]
pub trait ProductMediaReferencePort: Send + Sync {
    async fn retain(
        &self,
        context: PortContext,
        media_id: Uuid,
        image_id: Uuid,
    ) -> Result<(), PortError>;
    async fn release(
        &self,
        context: PortContext,
        media_id: Uuid,
        image_id: Uuid,
    ) -> Result<(), PortError>;
    async fn lookup(
        &self,
        context: PortContext,
        image_ids: Vec<Uuid>,
    ) -> Result<Vec<ProductMediaReference>, PortError>;
    async fn list(
        &self,
        context: PortContext,
        after: Option<Uuid>,
        limit: u64,
    ) -> Result<ProductMediaReferencePage, PortError>;
}
/// Operator-only maintenance boundary, composed with the same owner as commands.
#[async_trait]
pub trait ProductMediaMaintenancePort: Send + Sync {
    async fn releases(
        &self,
        context: PortContext,
        after_image: Option<Uuid>,
        limit: u64,
    ) -> Result<ProductMediaReleasePage, PortError>;
    async fn audit(
        &self,
        context: PortContext,
        after_image: Option<Uuid>,
        after_hold: Option<Uuid>,
        limit: u64,
    ) -> Result<ProductMediaAuditPage, PortError>;
    async fn backfill(
        &self,
        context: PortContext,
        after_image: Option<Uuid>,
        limit: u64,
    ) -> Result<ProductMediaBackfillPage, PortError>;
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ProductMediaAuditIssue {
    pub kind: String,
    pub image_id: Uuid,
    pub media_id: Uuid,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ProductMediaAuditPage {
    pub issues: Vec<ProductMediaAuditIssue>,
    pub next_image_id: Option<Uuid>,
    pub next_hold_id: Option<Uuid>,
    pub images_have_more: bool,
    pub holds_have_more: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ProductMediaBackfillPage {
    pub examined: u64,
    pub retained: u64,
    pub failed: Vec<Uuid>,
    pub next_image_id: Option<Uuid>,
    pub has_more: bool,
    pub legacy_images_remaining: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProductMediaReleaseReport {
    pub examined: u64,
    pub released: u64,
    pub failed: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ProductMediaReleaseStatus {
    pub image_id: Uuid,
    pub media_id: Uuid,
    pub attempts: i32,
    pub next_attempt_at: chrono::DateTime<Utc>,
    pub last_error_code: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ProductMediaReleasePage {
    pub jobs: Vec<ProductMediaReleaseStatus>,
    pub next_image_id: Option<Uuid>,
    pub has_more: bool,
}
