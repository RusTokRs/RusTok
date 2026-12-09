//! AI-owned contract for editorial draft generation; no publication operation.

use std::sync::Arc;

use rustok_api::{HostRuntimeContext, Permission, PortContext, PortError};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct AiBlogDraftSnapshot {
    pub id: Uuid,
    pub version: i32,
    pub locale: String,
    pub effective_locale: String,
    pub title: String,
    pub body: String,
    pub slug: String,
    pub excerpt: Option<String>,
    pub seo_title: Option<String>,
    pub seo_description: Option<String>,
    pub tags: Vec<String>,
    pub category_id: Option<Uuid>,
    pub featured_image_url: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct AiBlogDraftRevision {
    pub id: Uuid,
    pub version: i32,
}

#[derive(Debug, Clone)]
pub struct AiBlogDraftCopy {
    pub target: Option<AiBlogDraftRevision>,
    pub command_id: Uuid,
    pub title: String,
    pub body: String,
    pub slug: Option<String>,
    pub excerpt: Option<String>,
    pub seo_title: Option<String>,
    pub seo_description: Option<String>,
    pub tags: Vec<String>,
    pub category_id: Option<Uuid>,
    pub featured_image_url: Option<String>,
}

#[async_trait::async_trait]
pub trait AiBlogDraftPort: Send + Sync {
    /// Check create/update admission before inference; return the editable source if updating.
    async fn prepare(
        &self,
        context: PortContext,
        permissions: &[Permission],
        post_id: Option<Uuid>,
    ) -> Result<Option<AiBlogDraftSnapshot>, PortError>;

    /// Recheck authority; only create or update an unscheduled editorial draft.
    async fn save(
        &self,
        context: PortContext,
        permissions: &[Permission],
        copy: AiBlogDraftCopy,
    ) -> Result<AiBlogDraftSnapshot, PortError>;
}

#[derive(Clone, Copy)]
pub struct SharedAiBlogDraftFactory(
    pub fn(&HostRuntimeContext) -> Option<Arc<dyn AiBlogDraftPort>>,
);
