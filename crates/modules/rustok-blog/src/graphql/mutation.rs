use async_graphql::{Context, FieldError, Object, Result};
use rustok_api::{Action, Permission, RequestContext, Resource};
use rustok_api::{
    AuthContext, TenantContext,
    graphql::{GraphQLError, require_module_enabled},
    has_any_effective_permission,
};
use rustok_core::events::TransactionalEventBus;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::ModerateCommentInput;

use super::runtime_data::BlogGraphqlRuntimeData;
use super::types::*;

const MODULE_SLUG: &str = "blog";

#[derive(Default)]
pub struct BlogMutation;

#[Object]
impl BlogMutation {
    async fn create_post(
        &self,
        ctx: &Context<'_>,
        input: CreatePostInput,
        tenant_id: Option<Uuid>,
    ) -> Result<Uuid> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_POSTS_CREATE],
            "Permission denied: blog_posts:create required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        let input: crate::CreatePostInput = input
            .try_into()
            .map_err(crate::error::public::to_graphql_error)?;
        let post_id = service
            .create_post(
                tenant_id,
                rustok_core::security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
                input,
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(post_id)
    }

    async fn update_post(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        input: UpdatePostInput,
        tenant_id: Option<Uuid>,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_POSTS_UPDATE],
            "Permission denied: blog_posts:update required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        let command_id = input.command_id;
        let input: crate::UpdatePostInput = input
            .try_into()
            .map_err(crate::error::public::to_graphql_error)?;
        service
            .update_post(
                tenant_id,
                id,
                rustok_core::security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
                command_id,
                input,
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(true)
    }

    async fn delete_post(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        tenant_id: Option<Uuid>,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_POSTS_DELETE],
            "Permission denied: blog_posts:delete required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        service
            .delete_post(
                tenant_id,
                id,
                rustok_core::security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(true)
    }

    async fn publish_post(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        tenant_id: Option<Uuid>,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_POSTS_PUBLISH],
            "Permission denied: blog_posts:publish required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        service
            .publish_post(
                tenant_id,
                id,
                rustok_core::security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(true)
    }

    async fn unpublish_post(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        tenant_id: Option<Uuid>,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_POSTS_PUBLISH],
            "Permission denied: blog_posts:publish required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        service
            .unpublish_post(
                tenant_id,
                id,
                rustok_core::security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(true)
    }

    async fn archive_post(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        reason: Option<String>,
        tenant_id: Option<Uuid>,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_POSTS_PUBLISH],
            "Permission denied: blog_posts:publish required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        service
            .archive_post(
                tenant_id,
                id,
                rustok_core::security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
                reason,
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(true)
    }

    async fn restore_post(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        tenant_id: Option<Uuid>,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_POSTS_PUBLISH],
            "Permission denied: blog_posts:publish required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        BlogGraphqlRuntimeData::attached(ctx)
            .post_service(db.clone(), event_bus.clone())
            .restore_post(
                tenant_id,
                id,
                rustok_core::security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(true)
    }

    async fn create_blog_comment(
        &self,
        ctx: &Context<'_>,
        post_id: Uuid,
        input: GqlCreateBlogCommentInput,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlBlogComment> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let runtime = ctx.data::<BlogGraphqlRuntimeData>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::new(Resource::Comments, Action::Create)],
            "Permission denied: comments:create required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;
        super::query::ensure_authenticated_blog_channel_enabled(
            runtime.channel_availability(),
            tenant_id,
            ctx.data_opt::<RequestContext>(),
        )
        .await?;
        let public_channel_slug = ctx
            .data_opt::<RequestContext>()
            .and_then(|request| request.channel_slug.as_deref());

        let comment = runtime
            .comment_service(db.clone())
            .create_public_comment(
                tenant_id,
                rustok_core::security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
                post_id,
                public_channel_slug,
                input.into(),
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(comment.into())
    }

    async fn moderate_comment(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        command_id: Uuid,
        status: GqlModerateCommentStatus,
        expected_revision: String,
        locale: Option<String>,
        tenant_id: Option<Uuid>,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let runtime = ctx.data::<BlogGraphqlRuntimeData>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::COMMENTS_MODERATE],
            "Permission denied: comments:moderate required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;
        let locale = locale
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| tenant.default_locale.clone());

        runtime
            .comment_service(db.clone())
            .moderate_comment(
                tenant_id,
                id,
                rustok_core::security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
                ModerateCommentInput {
                    command_id,
                    expected_revision: expected_revision.parse::<i64>().map_err(|_| {
                        crate::error::public::to_graphql_error(crate::BlogError::validation(
                            "Invalid expected comment revision",
                        ))
                    })?,
                    status: status.into(),
                    locale: Some(locale),
                },
                Some(tenant.default_locale.as_str()),
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(true)
    }

    async fn create_blog_category(
        &self,
        ctx: &Context<'_>,
        input: CreateBlogCategoryInput,
        tenant_id: Option<Uuid>,
    ) -> Result<Uuid> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let runtime = ctx.data::<BlogGraphqlRuntimeData>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_CATEGORIES_CREATE],
            "Permission denied: blog_categories:create required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service = runtime.category_service(db.clone(), event_bus.clone());
        let category_id = service
            .create(
                tenant_id,
                rustok_core::security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
                input
                    .try_into()
                    .map_err(crate::error::public::to_graphql_error)?,
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(category_id)
    }

    async fn update_blog_category(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        input: UpdateBlogCategoryInput,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlBlogCategory> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let runtime = ctx.data::<BlogGraphqlRuntimeData>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_CATEGORIES_UPDATE],
            "Permission denied: blog_categories:update required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service = runtime.category_service(db.clone(), event_bus.clone());
        let updated = service
            .update(
                tenant_id,
                id,
                rustok_core::security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
                input
                    .try_into()
                    .map_err(crate::error::public::to_graphql_error)?,
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(updated.into())
    }

    async fn delete_blog_category(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        tenant_id: Option<Uuid>,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let runtime = ctx.data::<BlogGraphqlRuntimeData>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_CATEGORIES_DELETE],
            "Permission denied: blog_categories:delete required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service = runtime.category_service(db.clone(), event_bus.clone());
        service
            .delete(
                tenant_id,
                id,
                rustok_core::security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(true)
    }

    async fn create_preview_token(
        &self,
        ctx: &Context<'_>,
        input: CreatePreviewTokenInput,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlPreviewToken> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_POSTS_UPDATE],
            "Permission denied: blog_posts:update required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service = crate::services::PreviewTokenService::new(db.clone(), event_bus.clone());
        let token = service
            .create_token(
                tenant_id,
                input.post_id,
                rustok_core::security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
                input.ttl_hours,
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(GqlPreviewToken {
            id: token.id,
            // The plaintext exists only on the create result; it is never stored.
            token: token.token.ok_or_else(|| {
                crate::error::public::to_graphql_error(crate::BlogError::invariant(
                    "preview token create result is missing its one-time plaintext",
                ))
            })?,
            post_id: token.post_id,
            expires_at: token.expires_at.to_rfc3339(),
            created_at: token.created_at.to_rfc3339(),
        })
    }

    async fn revoke_preview_token(
        &self,
        ctx: &Context<'_>,
        token_id: Uuid,
        tenant_id: Option<Uuid>,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_POSTS_UPDATE],
            "Permission denied: blog_posts:update required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service = crate::services::PreviewTokenService::new(db.clone(), event_bus.clone());
        service
            .revoke_token(
                tenant_id,
                token_id,
                rustok_core::security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(true)
    }

    // ═══════════════════════════════════════════════════════════════════════
    // BULK OPERATIONS
    // ═══════════════════════════════════════════════════════════════════════

    /// Publish multiple posts at once. Only posts in Draft status will be published.
    async fn bulk_publish_posts(
        &self,
        ctx: &Context<'_>,
        input: BulkOperationInput,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlBulkOperationResult> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_POSTS_PUBLISH],
            "Permission denied: blog_posts:publish required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        let security = rustok_core::security_context_from_access_token(
            auth.user_id,
            &auth.grant_type,
            &auth.permissions,
        );
        let result = service
            .bulk_transition_posts(
                tenant_id,
                &input.post_ids,
                crate::BlogPostStatus::Published,
                security,
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(result.into())
    }

    /// Unpublish multiple posts at once. Only posts in Published status will be unpublished.
    async fn bulk_unpublish_posts(
        &self,
        ctx: &Context<'_>,
        input: BulkOperationInput,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlBulkOperationResult> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_POSTS_PUBLISH],
            "Permission denied: blog_posts:publish required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        let security = rustok_core::security_context_from_access_token(
            auth.user_id,
            &auth.grant_type,
            &auth.permissions,
        );
        let result = service
            .bulk_unpublish_posts(tenant_id, &input.post_ids, security)
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(result.into())
    }

    /// Archive multiple posts at once. Only posts in Published status will be archived.
    async fn bulk_archive_posts(
        &self,
        ctx: &Context<'_>,
        input: BulkOperationInput,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlBulkOperationResult> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_POSTS_PUBLISH],
            "Permission denied: blog_posts:publish required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        let security = rustok_core::security_context_from_access_token(
            auth.user_id,
            &auth.grant_type,
            &auth.permissions,
        );
        let result = service
            .bulk_transition_posts(
                tenant_id,
                &input.post_ids,
                crate::BlogPostStatus::Archived,
                security,
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(result.into())
    }

    /// Restore multiple archived posts to Draft at once.
    async fn bulk_restore_posts(
        &self,
        ctx: &Context<'_>,
        input: BulkOperationInput,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlBulkOperationResult> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_POSTS_PUBLISH],
            "Permission denied: blog_posts:publish required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        let security = rustok_core::security_context_from_access_token(
            auth.user_id,
            &auth.grant_type,
            &auth.permissions,
        );
        let result = service
            .bulk_restore_posts(tenant_id, &input.post_ids, security)
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(result.into())
    }

    /// Pin a post to the top of public listings. Only published posts can be pinned.
    async fn pin_post(&self, ctx: &Context<'_>, id: Uuid, tenant_id: Option<Uuid>) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_POSTS_UPDATE],
            "Permission denied: blog_posts:update required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        service
            .pin_post(
                tenant_id,
                id,
                rustok_core::security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(true)
    }

    /// Unpin a post from the top of public listings.
    async fn unpin_post(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        tenant_id: Option<Uuid>,
    ) -> Result<bool> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_POSTS_UPDATE],
            "Permission denied: blog_posts:update required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        service
            .unpin_post(
                tenant_id,
                id,
                rustok_core::security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
            )
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(true)
    }

    /// Delete multiple posts at once. Only posts in Draft or Archived status can be deleted.
    async fn bulk_delete_posts(
        &self,
        ctx: &Context<'_>,
        input: BulkOperationInput,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlBulkOperationResult> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = require_blog_permission(
            ctx,
            &[Permission::BLOG_POSTS_DELETE],
            "Permission denied: blog_posts:delete required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;

        let service =
            BlogGraphqlRuntimeData::attached(ctx).post_service(db.clone(), event_bus.clone());
        let security = rustok_core::security_context_from_access_token(
            auth.user_id,
            &auth.grant_type,
            &auth.permissions,
        );
        let result = service
            .bulk_delete_posts(tenant_id, &input.post_ids, security)
            .await
            .map_err(crate::error::public::to_graphql_error)?;

        Ok(result.into())
    }
}

fn mutation_tenant_id(
    tenant: &TenantContext,
    auth: &AuthContext,
    requested: Option<Uuid>,
) -> Result<Uuid> {
    if tenant.id.is_nil() || auth.tenant_id.is_nil() {
        return Err(<FieldError as GraphQLError>::bad_user_input(
            "Tenant ID must not be nil",
        ));
    }
    if auth.tenant_id != tenant.id {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "Authenticated actor is not bound to the current tenant",
        ));
    }
    if let Some(requested) = requested {
        if requested.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Requested tenant ID must not be nil",
            ));
        }
        if requested != tenant.id {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Blog mutations must use the current tenant",
            ));
        }
    }
    Ok(tenant.id)
}

fn require_blog_permission(
    ctx: &Context<'_>,
    permissions: &[Permission],
    message: &str,
) -> Result<AuthContext> {
    let auth = ctx
        .data::<AuthContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?
        .clone();

    if !has_any_effective_permission(&auth.permissions, permissions) {
        return Err(<FieldError as GraphQLError>::permission_denied(message));
    }

    Ok(auth)
}

#[cfg(test)]
mod tests {
    use super::mutation_tenant_id;
    use rustok_api::{AuthContext, TenantContext};
    use uuid::Uuid;

    fn tenant(id: Uuid) -> TenantContext {
        TenantContext {
            id,
            name: "Tenant".to_string(),
            slug: "tenant".to_string(),
            domain: None,
            settings: serde_json::json!({}),
            default_locale: "en".to_string(),
            is_active: true,
        }
    }

    fn auth(tenant_id: Uuid) -> AuthContext {
        AuthContext {
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            tenant_id,
            permissions: Vec::new(),
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
        }
    }

    #[test]
    fn blog_mutation_tenant_override_fails_closed() {
        let current = Uuid::new_v4();
        assert_eq!(
            mutation_tenant_id(&tenant(current), &auth(current), None).unwrap(),
            current
        );
        assert!(
            mutation_tenant_id(&tenant(current), &auth(current), Some(Uuid::new_v4())).is_err()
        );
        assert!(mutation_tenant_id(&tenant(current), &auth(Uuid::new_v4()), None).is_err());
        assert!(mutation_tenant_id(&tenant(Uuid::nil()), &auth(current), None).is_err());
        assert!(mutation_tenant_id(&tenant(current), &auth(Uuid::nil()), None).is_err());
        assert!(mutation_tenant_id(&tenant(current), &auth(current), Some(Uuid::nil())).is_err());
    }
}
