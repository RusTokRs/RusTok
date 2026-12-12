use std::sync::Arc;

use rustok_ai::blog_draft::{AiBlogDraftCopy, AiBlogDraftPort, AiBlogDraftSnapshot};
use rustok_api::{
    HostRuntimeContext, Patch, Permission, PortActorKind, PortContext, PortError,
    has_effective_permission, module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_blog::{
    BlogError, BlogPostStatus, BlogPublicError, CreatePostInput, PostResponse, PostService,
    UpdatePostInput, blog_taxonomy_from_runtime, richtext::article_document_from_plain_text,
};
use rustok_core::{SecurityContext, UserRole, events::TransactionalEventBus};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

pub(crate) fn embedded_drafts(runtime: &HostRuntimeContext) -> Option<Arc<dyn AiBlogDraftPort>> {
    let policy = runtime.shared_get::<SharedModuleEffectivePolicyReader>()?;
    let events = runtime.shared_get::<TransactionalEventBus>()?;
    let db = runtime.db_clone();
    let owner = PostService::new(db.clone(), events)
        .with_taxonomy_port(blog_taxonomy_from_runtime(runtime));
    Some(Arc::new(EmbeddedBlogDrafts { db, policy, owner }))
}

struct EmbeddedBlogDrafts {
    db: DatabaseConnection,
    policy: SharedModuleEffectivePolicyReader,
    owner: PostService,
}

impl EmbeddedBlogDrafts {
    async fn admit(
        &self,
        context: &PortContext,
        permissions: &[Permission],
        update: bool,
    ) -> Result<(Uuid, SecurityContext), PortError> {
        let deny = || {
            PortError::forbidden(
                "ai_blog.draft_permission_denied",
                "Blog draft access is denied",
            )
        };
        let user_id = Uuid::parse_str(&context.actor.id)
            .ok()
            .filter(|id| !id.is_nil() && context.actor.kind == PortActorKind::User)
            .ok_or_else(deny)?;
        let write = if update {
            Permission::BLOG_POSTS_UPDATE
        } else {
            Permission::BLOG_POSTS_CREATE
        };
        if !has_effective_permission(permissions, &write)
            || !has_effective_permission(permissions, &Permission::BLOG_POSTS_READ)
        {
            return Err(deny());
        }
        let tenant_id = Uuid::parse_str(&context.tenant_id)
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or_else(|| {
                PortError::validation("ai_blog.invalid_tenant", "A valid tenant is required")
            })?;
        let policy = self.policy.0.resolve(tenant_id).await.map_err(|_| {
            PortError::unavailable("ai_blog.policy_unavailable", "Module policy is unavailable")
        })?;
        for slug in ["ai", "blog", "ai_blog_connector"] {
            if !policy
                .decisions
                .iter()
                .any(|entry| entry.module_slug == slug && entry.enabled)
            {
                return Err(PortError::unavailable(
                    "ai_blog.connector_disabled",
                    "AI draft generation is not enabled for this tenant",
                ));
            }
        }

        // Blog scopes are role-sensitive: never promote a caller based on the
        // permissions or role labels forwarded in the port request.
        let role = rustok_rbac::resolve_persisted_role_slug_on(&self.db, tenant_id, user_id)
            .await
            .map_err(|_| {
                PortError::unavailable("ai_blog.scope_unavailable", "Blog scope is unavailable")
            })?
            .parse::<UserRole>()
            .unwrap_or(UserRole::Customer);
        let security =
            SecurityContext::from_permissions(role, Some(user_id), permissions.iter().copied());
        if !update {
            PostService::authorize_editorial_draft_creation(&security).map_err(blog_error)?;
        }
        Ok((tenant_id, security))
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
        let (tenant_id, security) = self.admit(&context, permissions, post_id.is_some()).await?;
        let Some(post_id) = post_id else {
            return Ok(None);
        };
        let post = self
            .owner
            .read_editable_editorial_draft(
                tenant_id,
                security,
                post_id,
                &context.locale,
                Some("en"),
            )
            .await
            .map_err(blog_error)?;
        snapshot(post).map(Some)
    }

    async fn save(
        &self,
        context: PortContext,
        permissions: &[Permission],
        copy: AiBlogDraftCopy,
    ) -> Result<AiBlogDraftSnapshot, PortError> {
        let (tenant_id, security) = self
            .admit(&context, permissions, copy.target.is_some())
            .await?;
        let content = article_document_from_plain_text(&copy.body);
        let locale = context.locale;
        let (post_id, expected_revision) = if let Some(target) = copy.target {
            let revision = self
                .owner
                .update_editorial_draft(
                    tenant_id,
                    target.id,
                    security.clone(),
                    copy.command_id,
                    UpdatePostInput {
                        locale: Some(locale.clone()),
                        title: Some(copy.title),
                        content: Some(content),
                        excerpt: Patch::from(copy.excerpt),
                        slug: copy.slug,
                        tags: (!copy.tags.is_empty()).then_some(copy.tags),
                        category_id: Patch::from(copy.category_id),
                        featured_image_url: Patch::from(copy.featured_image_url),
                        seo_title: Patch::from(copy.seo_title),
                        seo_description: Patch::from(copy.seo_description),
                        channel_slugs: None,
                        metadata: None,
                        version: target.version,
                        scheduled_at: Patch::Keep,
                    },
                )
                .await
                .map_err(blog_error)?;
            (target.id, Some(revision))
        } else {
            let id = self
                .owner
                .create_post(
                    tenant_id,
                    security.clone(),
                    CreatePostInput {
                        command_id: copy.command_id,
                        locale: locale.clone(),
                        title: copy.title,
                        content,
                        excerpt: copy.excerpt,
                        slug: copy.slug,
                        publish: false,
                        tags: copy.tags,
                        category_id: copy.category_id,
                        featured_image_url: copy.featured_image_url,
                        seo_title: copy.seo_title,
                        seo_description: copy.seo_description,
                        channel_slugs: None,
                        metadata: None,
                        scheduled_at: None,
                    },
                )
                .await
                .map_err(blog_error)?;
            (id, None)
        };
        let post = self
            .owner
            .get_post_with_locale_fallback(tenant_id, security, post_id, &locale, Some("en"))
            .await
            .map_err(blog_error)?;
        // Receipt replay acknowledges the original revision. A later write
        // must not be returned as the generated copy of this command.
        if expected_revision.is_some_and(|revision| post.version != revision) {
            return Err(PortError::conflict(
                "ai_blog.draft_changed",
                "Blog draft changed after the editorial edit was committed",
            ));
        }
        snapshot(post)
    }
}

fn snapshot(post: PostResponse) -> Result<AiBlogDraftSnapshot, PortError> {
    if post.status != BlogPostStatus::Draft || post.scheduled_at.is_some() {
        return Err(PortError::conflict(
            "ai_blog.draft_changed",
            "Blog draft is no longer available for editorial review",
        ));
    }
    Ok(AiBlogDraftSnapshot {
        id: post.id,
        version: post.version,
        locale: post.locale,
        effective_locale: post.effective_locale,
        title: post.title,
        body: post.content_plain_text,
        slug: post.slug,
        excerpt: post.excerpt,
        seo_title: post.seo_title,
        seo_description: post.seo_description,
        tags: post.tags,
        category_id: post.category_id,
        featured_image_url: post.featured_image_url,
    })
}

fn blog_error(error: BlogError) -> PortError {
    let database_failure = matches!(&error, BlogError::Database(_));
    let public = BlogPublicError::from(error);
    if database_failure {
        return PortError::unavailable(public.code, public.message);
    }
    match public.status {
        400 | 422 => PortError::validation(public.code, public.message),
        401 | 403 => PortError::forbidden(public.code, public.message),
        404 => PortError::not_found(public.code, public.message),
        409 => PortError::conflict(public.code, public.message),
        503 => PortError::unavailable(public.code, public.message),
        _ => PortError::invariant_violation(public.code, public.message),
    }
}
