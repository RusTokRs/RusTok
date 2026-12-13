use rustok_api::{Permission, PortContext, PortError};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct EditorialDraft {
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
pub struct EditorialDraftRevision {
    pub id: Uuid,
    pub version: i32,
}

#[derive(Debug, Clone)]
pub struct SaveEditorialDraft {
    pub target: Option<EditorialDraftRevision>,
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

/// Trusted service ingress. The host binds tenant and user, supplies a
/// single current role and sets the required permission claims after
/// intersecting current RBAC with the caller's request authority.
/// Network transports must authenticate that grant at their own boundary.
#[async_trait::async_trait]
pub trait BlogEditorialDraftPort: Send + Sync {
    /// Check create/update admission and return the editable source if updating.
    async fn prepare(
        &self,
        context: PortContext,
        post_id: Option<Uuid>,
    ) -> Result<Option<EditorialDraft>, PortError>;

    /// Create or update an unscheduled editorial draft with the supplied command identity.
    async fn save(
        &self,
        context: PortContext,
        copy: SaveEditorialDraft,
    ) -> Result<EditorialDraft, PortError>;
}

pub fn editorial_draft_permissions(editing: bool) -> [Permission; 2] {
    let write = if editing {
        Permission::BLOG_POSTS_UPDATE
    } else {
        Permission::BLOG_POSTS_CREATE
    };
    [Permission::BLOG_POSTS_READ, write]
}
