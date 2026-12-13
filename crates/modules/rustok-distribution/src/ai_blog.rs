use std::sync::Arc;

use rustok_ai::blog_draft::{
    AiBlogDraftCopy, AiBlogDraftPort, AiBlogDraftSnapshot, SharedAiBlogDraftFactory,
};
use rustok_api::{HostRuntimeContext, Permission, PortContext, PortError};
use rustok_blog::ports::BlogEditorialDraftFactory;
use rustok_blog_ports::{
    BlogEditorialDraftPort, EditorialDraft, EditorialDraftRevision, SaveEditorialDraft,
    editorial_draft_permissions,
};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use super::ai_integration::{Admission, Integration};

pub(super) fn register(
    extensions: &mut rustok_core::ModuleRuntimeExtensions,
) -> rustok_core::Result<()> {
    if extensions.contains::<SharedAiBlogDraftFactory>() {
        return Err(rustok_core::Error::Validation(
            "AI blog factory is already registered".into(),
        ));
    }
    extensions.insert(SharedAiBlogDraftFactory(embedded_drafts));
    Ok(())
}

fn embedded_drafts(runtime: &HostRuntimeContext) -> Option<Arc<dyn AiBlogDraftPort>> {
    let admission = Admission::from_host(runtime, Integration::Blog)?;
    let factory = runtime.shared_get::<BlogEditorialDraftFactory>()?;
    Some(Arc::new(EmbeddedBlogDrafts {
        admission,
        owner: (factory.0)(runtime)?,
        db: runtime.db_clone(),
    }))
}

struct EmbeddedBlogDrafts {
    admission: Admission,
    owner: Arc<dyn BlogEditorialDraftPort>,
    db: DatabaseConnection,
}

impl EmbeddedBlogDrafts {
    async fn authorized_context(
        &self,
        mut context: PortContext,
        permissions: &[Permission],
        target_present: bool,
    ) -> Result<PortContext, PortError> {
        let required = editorial_draft_permissions(target_present);
        let (tenant, user) = self
            .admission
            .admit_request(&context, permissions, &required)
            .await?;
        let role = rustok_rbac::resolve_persisted_role_slug_on(&self.db, tenant, user)
            .await
            .map_err(|_| {
                PortError::unavailable(
                    "blog.editorial_scope_unavailable",
                    "Blog scope is unavailable",
                )
            })?;
        context.roles = vec![role];
        context.claims = required.iter().map(ToString::to_string).collect();
        Ok(context)
    }
}

#[async_trait::async_trait]
impl AiBlogDraftPort for EmbeddedBlogDrafts {
    async fn prepare(
        &self,
        context: PortContext,
        permissions: &[Permission],
        post_id: Option<Uuid>,
    ) -> Result<Option<AiBlogDraftSnapshot>, PortError> {
        let context = self
            .authorized_context(context, permissions, post_id.is_some())
            .await?;
        self.owner
            .prepare(context, post_id)
            .await
            .map(|draft| draft.map(project))
    }

    async fn save(
        &self,
        context: PortContext,
        permissions: &[Permission],
        copy: AiBlogDraftCopy,
    ) -> Result<AiBlogDraftSnapshot, PortError> {
        let context = self
            .authorized_context(context, permissions, copy.target.is_some())
            .await?;
        self.owner
            .save(
                context.with_idempotency_key(copy.command_id.to_string()),
                SaveEditorialDraft {
                    target: copy.target.map(|target| EditorialDraftRevision {
                        id: target.id,
                        version: target.version,
                    }),
                    command_id: copy.command_id,
                    title: copy.title,
                    body: copy.body,
                    slug: copy.slug,
                    excerpt: copy.excerpt,
                    seo_title: copy.seo_title,
                    seo_description: copy.seo_description,
                    tags: copy.tags,
                    category_id: copy.category_id,
                    featured_image_url: copy.featured_image_url,
                },
            )
            .await
            .map(project)
    }
}

fn project(draft: EditorialDraft) -> AiBlogDraftSnapshot {
    AiBlogDraftSnapshot {
        id: draft.id,
        version: draft.version,
        locale: draft.locale,
        effective_locale: draft.effective_locale,
        title: draft.title,
        body: draft.body,
        slug: draft.slug,
        excerpt: draft.excerpt,
        seo_title: draft.seo_title,
        seo_description: draft.seo_description,
        tags: draft.tags,
        category_id: draft.category_id,
        featured_image_url: draft.featured_image_url,
    }
}

#[cfg(test)]
#[path = "ai_blog_tests.rs"]
mod tests;
