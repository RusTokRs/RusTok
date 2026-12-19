use leptos::prelude::*;
#[cfg(all(test, feature = "ssr"))]
mod test_support;
pub(super) mod widget;

#[cfg(all(test, feature = "ssr"))]
mod write_ack_tests;

#[cfg(feature = "ssr")]
use std::sync::Arc;

use crate::core::creation::CreationScope;
use crate::model::{
    BlogCategoryOption, BlogModerationCommentList, BlogModerationOutcome, BlogModerationStatus, BlogPostDetail,
    BlogPostDraft, BlogPostList, BlogPostUpdate,
};
#[cfg(feature = "ssr")]
use crate::model::{BlogModerationComment, BlogPostListItem};

pub(super) async fn fetch_categories(
    locale: Option<String>,
) -> Result<Vec<BlogCategoryOption>, ServerFnError> {
    blog_admin_categories_native(locale).await
}

pub(super) async fn fetch_posts(
    locale: Option<String>,
    after: Option<String>,
    sort: crate::core::BlogPostAdminSort,
) -> Result<BlogPostList, ServerFnError> {
    blog_admin_posts_native(locale, after, sort).await
}

/// Bounded authoring suggestions. Use the logged-in Blog reader's own scope;
/// a request for the editor never needs private text or a preview token.
#[cfg(feature = "ssr")]
pub async fn load_page_builder_published_articles(
    locale: String,
    title: Option<String>,
) -> Result<Vec<crate::BlogPublishedArticleOption>, ServerFnError> {
    use rustok_blog::{BlogPostStatus, PostListQuery, PostSortField, PostSortOrder};

    let context = native_context().await?;
    if !context.tenant.is_active
        || !rustok_api::has_effective_permission(
            &context.auth.permissions,
            &rustok_api::Permission::BLOG_POSTS_READ,
        )
    {
        return Err(ServerFnError::new("Blog article options are unavailable"));
    }
    let locale = requested_locale(Some(locale), context.tenant.default_locale.as_str());
    let result = context.post_service()
        .list_posts_with_locale_fallback(
            context.tenant.id,
            security_context(&context.auth),
            PostListQuery {
                status: Some(BlogPostStatus::Published),
                locale: Some(locale),
                title,
                per_page: Some(24),
                sort_by: Some(PostSortField::PublishedAt),
                sort_order: Some(PostSortOrder::Desc),
                ..Default::default()
            },
            Some(context.tenant.default_locale.as_str()),
        )
        .await
        .map_err(public_blog_error)?;
    Ok(result.items.into_iter()
        .filter(|post| post.status == BlogPostStatus::Published && post.published_at.is_some())
        .map(|post| crate::BlogPublishedArticleOption { slug: post.slug, title: post.title })
        .collect())
}

pub(super) async fn fetch_post(
    id: String,
    locale: Option<String>,
) -> Result<Option<BlogPostDetail>, ServerFnError> {
    blog_admin_post_native(id, locale).await
}

pub(super) async fn create_post(
    scope: CreationScope,
    draft: BlogPostDraft,
) -> Result<crate::model::BlogPostCreationOutcome, ServerFnError> {
    blog_admin_create_post_native(scope, draft).await
}

pub(super) async fn fetch_creation_scope() -> Result<CreationScope, ServerFnError> {
    blog_admin_creation_scope_native().await
}

pub(super) async fn update_post(
    scope: CreationScope,
    id: String,
    update: BlogPostUpdate,
) -> Result<crate::model::BlogPostCreationOutcome, ServerFnError> {
    blog_admin_update_post_native(scope, id, update).await
}

pub(super) async fn publish_post(id: String) -> Result<(), ServerFnError> {
    blog_admin_publish_post_native(id).await
}

pub(super) async fn unpublish_post(id: String) -> Result<(), ServerFnError> {
    blog_admin_unpublish_post_native(id).await
}

pub(super) async fn pin_post(id: String) -> Result<(), ServerFnError> {
    blog_admin_pin_post_native(id).await
}

pub(super) async fn unpin_post(id: String) -> Result<(), ServerFnError> {
    blog_admin_unpin_post_native(id).await
}

pub(super) async fn archive_post(id: String) -> Result<(), ServerFnError> {
    blog_admin_archive_post_native(id).await
}

pub(super) async fn restore_post(id: String) -> Result<(), ServerFnError> {
    blog_admin_restore_post_native(id).await
}

pub(super) async fn delete_post(id: String) -> Result<bool, ServerFnError> {
    blog_admin_delete_post_native(id).await
}

pub(super) async fn create_preview_token(
    post_id: String,
    ttl_hours: Option<i64>,
) -> Result<crate::model::BlogPreviewToken, ServerFnError> {
    blog_admin_create_preview_token_native(post_id, ttl_hours).await
}

mod categories;
pub(super) use categories::{
    create_category, delete_category, fetch_category_details, update_category,
};

pub(super) async fn fetch_moderation_comments(
    post_id: String,
    locale: Option<String>,
    page: u64,
    per_page: u64,
) -> Result<BlogModerationCommentList, ServerFnError> {
    blog_admin_moderation_comments_native(post_id, locale, page, per_page).await
}

pub(super) async fn moderate_comment(
    scope: CreationScope,
    comment_id: String,
    command_id: String,
    expected_revision: String,
    status: BlogModerationStatus,
    locale: Option<String>,
) -> Result<BlogModerationOutcome, ServerFnError> {
    blog_admin_moderate_comment_native(scope, comment_id, command_id, expected_revision, status, locale).await
}

#[cfg(feature = "ssr")]
struct NativeContext {
    db: sea_orm::DatabaseConnection,
    event_bus: rustok_core::events::TransactionalEventBus,
    taxonomy_port: Arc<dyn rustok_blog::BlogTaxonomyPort>,
    comments_thread_port: Option<Arc<dyn rustok_blog::CommentsThreadPort>>,
    settings_reader: Option<rustok_api::SharedStaticModuleSettingsReader>,
    category_delete_cleanup: Option<Arc<dyn rustok_blog::BlogCategoryDeleteCleanupPort>>,
    auth: rustok_api::AuthContext,
    tenant: rustok_api::TenantContext,
}

#[cfg(feature = "ssr")]
impl NativeContext {
    fn category_service(&self) -> rustok_blog::CategoryService {
        let mut service =
            rustok_blog::CategoryService::new(self.db.clone(), self.event_bus.clone())
                .with_taxonomy_port(self.taxonomy_port.clone());
        if let Some(cleanup) = self.category_delete_cleanup.clone() {
            service = service.with_category_delete_cleanup(cleanup);
        }
        service
    }

    fn tag_service(&self) -> rustok_blog::TagService {
        rustok_blog::TagService::new(self.db.clone(), self.event_bus.clone())
            .with_taxonomy_port(self.taxonomy_port.clone())
    }

    fn post_service(&self) -> rustok_blog::PostService {
        rustok_blog::PostService::new(self.db.clone(), self.event_bus.clone())
            .with_taxonomy_port(self.taxonomy_port.clone())
    }
}

#[cfg(feature = "ssr")]
async fn native_context() -> Result<NativeContext, ServerFnError> {
    use leptos::prelude::use_context;
    use rustok_api::HostRuntimeContext;
    use rustok_core::events::TransactionalEventBus;

    let runtime = use_context::<HostRuntimeContext>().ok_or_else(public_internal_error)?;
    let auth = leptos_axum::extract::<rustok_api::AuthContext>()
        .await
        .map_err(|_| ServerFnError::new("Authentication required"))?;
    let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
        .await
        .map_err(|_| public_internal_error())?;
    if auth.tenant_id != tenant.id {
        return Err(ServerFnError::new(
            "Authenticated actor is not bound to the current tenant",
        ));
    }

    match rustok_api::is_tenant_module_enabled(runtime.db(), tenant.id, "blog").await {
        Ok(true) => {}
        Ok(false) => return Err(ServerFnError::new("Blog module is not enabled")),
        Err(_) => return Err(public_internal_error()),
    }

    let event_bus = runtime
        .shared_get::<TransactionalEventBus>()
        .ok_or_else(public_internal_error)?;
    let comments_thread_port = runtime.shared_get::<Arc<dyn rustok_blog::CommentsThreadPort>>();
    let settings_reader = runtime.shared_get::<rustok_api::SharedStaticModuleSettingsReader>();
    let category_delete_cleanup =
        runtime.shared_get::<Arc<dyn rustok_blog::BlogCategoryDeleteCleanupPort>>();

    Ok(NativeContext {
        db: runtime.db_clone(),
        event_bus,
        taxonomy_port: rustok_blog::blog_taxonomy_from_runtime(&runtime),
        comments_thread_port,
        settings_reader,
        category_delete_cleanup,
        auth,
        tenant,
    })
}

#[cfg(feature = "ssr")]
fn comment_service(context: &NativeContext) -> rustok_blog::CommentService {
    rustok_blog::CommentService::from_runtime_capabilities(
        context.db.clone(),
        context.comments_thread_port.clone(),
        context.settings_reader.clone(),
    )
}

#[cfg(feature = "ssr")]
fn security_context(auth: &rustok_api::AuthContext) -> rustok_core::SecurityContext {
    rustok_core::security_context_from_access_token(
        auth.user_id,
        &auth.grant_type,
        &auth.permissions,
    )
}

#[cfg(feature = "ssr")]
fn public_blog_error(error: rustok_blog::BlogError) -> ServerFnError {
    let public = rustok_blog::BlogPublicError::from(error);
    ServerFnError::new(format!("{}: {}", public.code, public.message))
}

#[cfg(feature = "ssr")]
fn public_internal_error() -> ServerFnError {
    let public = rustok_blog::BlogPublicError::internal();
    ServerFnError::new(format!("{}: {}", public.code, public.message))
}

#[cfg(feature = "ssr")]
fn parse_schedule(value: String) -> Result<chrono::DateTime<chrono::Utc>, ServerFnError> {
    chrono::DateTime::parse_from_rfc3339(value.trim())
        .map(|date| date.with_timezone(&chrono::Utc))
        .map_err(|_| {
            ServerFnError::new("scheduled_at requires an RFC 3339 timestamp with timezone")
        })
}

#[cfg(feature = "ssr")]
fn parse_uuid(value: &str, field: &str) -> Result<uuid::Uuid, ServerFnError> {
    uuid::Uuid::parse_str(value.trim()).map_err(|_| ServerFnError::new(format!("Invalid {field}")))
}

#[cfg(feature = "ssr")]
fn require_moderation_permission(auth: &rustok_api::AuthContext) -> Result<(), ServerFnError> {
    if rustok_api::has_any_effective_permission(
        &auth.permissions,
        &[rustok_api::Permission::COMMENTS_MODERATE],
    ) {
        Ok(())
    } else {
        Err(ServerFnError::new(
            "Permission denied: comments:moderate required",
        ))
    }
}

/// Mirrors the `blog_posts:create` gate that the GraphQL mutation enforces before
/// creating a post. The native server path must enforce the same gate.
#[cfg(feature = "ssr")]
fn require_blog_posts_create_permission(
    auth: &rustok_api::AuthContext,
) -> Result<(), ServerFnError> {
    if rustok_api::has_any_effective_permission(
        &auth.permissions,
        &[rustok_api::Permission::BLOG_POSTS_CREATE],
    ) {
        Ok(())
    } else {
        Err(ServerFnError::new(
            "Permission denied: blog_posts:create required",
        ))
    }
}

/// Mirrors the `blog_posts:publish` gate that the GraphQL mutation enforces before
/// changing a post's publish/pin/archive/restore state.
#[cfg(feature = "ssr")]
fn require_blog_posts_publish_permission(
    auth: &rustok_api::AuthContext,
) -> Result<(), ServerFnError> {
    if rustok_api::has_any_effective_permission(
        &auth.permissions,
        &[rustok_api::Permission::BLOG_POSTS_PUBLISH],
    ) {
        Ok(())
    } else {
        Err(ServerFnError::new(
            "Permission denied: blog_posts:publish required",
        ))
    }
}

/// Mirrors the `blog_posts:delete` gate that the GraphQL mutation enforces before
/// deleting a post.
#[cfg(feature = "ssr")]
fn require_blog_posts_delete_permission(
    auth: &rustok_api::AuthContext,
) -> Result<(), ServerFnError> {
    if rustok_api::has_any_effective_permission(
        &auth.permissions,
        &[rustok_api::Permission::BLOG_POSTS_DELETE],
    ) {
        Ok(())
    } else {
        Err(ServerFnError::new(
            "Permission denied: blog_posts:delete required",
        ))
    }
}

/// Mirrors the `blog_posts:update` gate that the GraphQL mutation and the REST
/// controller enforce before minting a preview token.
#[cfg(feature = "ssr")]
fn require_blog_posts_update_permission(
    auth: &rustok_api::AuthContext,
) -> Result<(), ServerFnError> {
    if rustok_api::has_any_effective_permission(
        &auth.permissions,
        &[rustok_api::Permission::BLOG_POSTS_UPDATE],
    ) {
        Ok(())
    } else {
        Err(ServerFnError::new(
            "Permission denied: blog_posts:update required",
        ))
    }
}

/// Mirrors the category permission gates that the GraphQL mutations and the
/// REST controllers enforce before create, update and delete commands.
#[cfg(feature = "ssr")]
fn require_category_permission(
    auth: &rustok_api::AuthContext,
    permission: rustok_api::Permission,
) -> Result<(), ServerFnError> {
    if rustok_api::has_any_effective_permission(&auth.permissions, &[permission]) {
        Ok(())
    } else {
        Err(ServerFnError::new(
            "Permission denied: blog_categories command permission required",
        ))
    }
}

#[cfg(feature = "ssr")]
fn requested_locale(locale: Option<String>, fallback: &str) -> String {
    locale
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

/// Read the bounded owner projection; the editor does not need category settings.
#[cfg(feature = "ssr")]
pub async fn load_page_builder_category_options(
    locale: String,
) -> Result<Vec<BlogCategoryOption>, ServerFnError> {
    let context = native_context().await?;
    if !context.tenant.is_active
        || !rustok_api::has_effective_permission(
            &context.auth.permissions,
            &rustok_api::Permission::BLOG_CATEGORIES_READ,
        )
    {
        return Err(ServerFnError::new("Blog category options are unavailable"));
    }
    let locale = requested_locale(Some(locale), context.tenant.default_locale.as_str());
    context.category_service()
        .public_directory(context.tenant.id, &locale, false)
        .await
        .map(|rows| rows.into_iter().map(|row| BlogCategoryOption {
            id: row.id.to_string(),
            name: row.name,
        }).collect())
        .map_err(public_blog_error)
}

/// The editor can read tags only with the same request-effective list permission as Blog.
#[cfg(feature = "ssr")]
pub async fn load_page_builder_tag_options(
    locale: String,
) -> Result<Vec<crate::BlogTagOption>, ServerFnError> {
    let context = native_context().await?;
    if !context.tenant.is_active
        || !rustok_api::has_effective_permission(
            &context.auth.permissions,
            &rustok_api::Permission::TAGS_LIST,
        )
    {
        return Err(ServerFnError::new("Blog tag options are unavailable"));
    }
    let fallback = context.tenant.default_locale.as_str();
    let locale = requested_locale(Some(locale), fallback);
    context
        .tag_service()
        .editorial_tag_options(context.tenant.id, security_context(&context.auth), &locale, fallback)
        .await
        .map(|items| {
            items.into_iter().map(|item| crate::BlogTagOption {
                slug: item.slug,
                name: item.name,
            }).collect()
        })
        .map_err(public_blog_error)
}

#[server(prefix = "/api/fn", endpoint = "blog/admin/categories", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn blog_admin_categories_native(
    locale: Option<String>,
) -> Result<Vec<BlogCategoryOption>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_blog::ListCategoriesFilter;

        let context = native_context().await?;
        let locale = requested_locale(locale, context.tenant.default_locale.as_str());
        let service = context.category_service();
        let mut items = Vec::new();
        for page in 1.. {
            let (rows, total) = service
                .list(
                    context.tenant.id,
                    security_context(&context.auth),
                    ListCategoriesFilter {
                        locale: Some(locale.clone()),
                        page,
                        per_page: 100,
                    },
                )
                .await
                .map_err(public_blog_error)?;
            items.extend(rows.into_iter().map(|row| BlogCategoryOption {
                id: row.id.to_string(),
                name: row.name,
            }));
            if items.len() as u64 >= total {
                return Ok(items);
            }
            if (items.len() as u64) < page * 100 {
                return Err(ServerFnError::new("Incomplete Blog categories projection"));
            }
        }
        // INVARIANT: Blog categories are bounded by the Taxonomy owner
        Err(ServerFnError::new(
            "Blog categories exceeded maximum supported pagination depth",
        ))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = locale;
        Err(ServerFnError::new("blog/admin/categories requires ssr"))
    }
}

#[server(prefix = "/api/fn", endpoint = "blog/admin/posts", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn blog_admin_posts_native(
    locale: Option<String>,
    after: Option<String>,
    sort: crate::core::BlogPostAdminSort,
) -> Result<BlogPostList, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_blog::{PostListQuery, PostSortField, PostSortOrder};

        let context = native_context().await?;
        let locale = requested_locale(locale, context.tenant.default_locale.as_str());
        // The owner query is reached through the same typed sort the GraphQL adapter
        // sends, so both transports read the same keyset index.
        let sort_by = match sort.field {
            crate::model::BlogPostSortField::CreatedAt => PostSortField::CreatedAt,
            crate::model::BlogPostSortField::UpdatedAt => PostSortField::UpdatedAt,
            crate::model::BlogPostSortField::PublishedAt => PostSortField::PublishedAt,
        };
        let sort_order = match sort.order {
            crate::model::BlogPostSortOrder::Asc => PostSortOrder::Asc,
            crate::model::BlogPostSortOrder::Desc => PostSortOrder::Desc,
        };
        let result = context
            .post_service()
            .list_posts_with_locale_fallback(
                context.tenant.id,
                security_context(&context.auth),
                PostListQuery {
                    locale: Some(locale),
                    after,
                    per_page: Some(20),
                    sort_by: Some(sort_by),
                    sort_order: Some(sort_order),
                    ..Default::default()
                },
                Some(context.tenant.default_locale.as_str()),
            )
            .await
            .map_err(public_blog_error)?;

        Ok(BlogPostList {
            items: result.items.into_iter().map(map_post_list_item).collect(),
            next_cursor: result.next_cursor,
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = locale;
        let _ = after;
        let _ = sort;
        Err(ServerFnError::new(
            "blog/admin/posts requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "blog/admin/post", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn blog_admin_post_native(
    id: String,
    locale: Option<String>,
) -> Result<Option<BlogPostDetail>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_blog::BlogError;

        let context = native_context().await?;
        let post_id = parse_uuid(&id, "post_id")?;
        let locale = requested_locale(locale, context.tenant.default_locale.as_str());
        match context
            .post_service()
            .get_post_with_locale_fallback(
                context.tenant.id,
                security_context(&context.auth),
                post_id,
                locale.as_str(),
                Some(context.tenant.default_locale.as_str()),
            )
            .await
        {
            Ok(post) => Ok(Some(map_post_detail(post))),
            Err(BlogError::PostNotFound(_)) => Ok(None),
            Err(error) => Err(public_blog_error(error)),
        }
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (id, locale);
        Err(ServerFnError::new(
            "blog/admin/post requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "blog/admin/creation-scope", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn blog_admin_creation_scope_native() -> Result<CreationScope, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let context = native_context().await?;
        Ok(CreationScope {
            actor_id: context.auth.user_id,
            tenant_id: context.tenant.id,
        })
    }
    #[cfg(not(feature = "ssr"))]
    Err(ServerFnError::new(
        "blog/admin/creation-scope requires the `ssr` feature",
    ))
}

#[server(prefix = "/api/fn", endpoint = "blog/admin/create-post", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn blog_admin_create_post_native(
    scope: CreationScope,
    draft: BlogPostDraft,
) -> Result<crate::model::BlogPostCreationOutcome, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_blog::CreatePostInput;

        let context = native_context().await?;
        if scope.actor_id != context.auth.user_id || scope.tenant_id != context.tenant.id {
            return Err(ServerFnError::new("Blog creation scope changed"));
        }
        require_blog_posts_create_permission(&context.auth)?;
        let service = context.post_service();
        let result = service
            .create_post(
                context.tenant.id,
                security_context(&context.auth),
                CreatePostInput {
                    command_id: draft.command_id,
                    locale: draft.locale,
                    title: draft.title,
                    content: draft.content,
                    excerpt: optional_text(draft.excerpt),
                    slug: optional_text(draft.slug),
                    publish: draft.publish,
                    tags: draft.tags,
                    category_id: draft
                        .category_id
                        .map(|id| parse_uuid(&id, "category_id"))
                        .transpose()?,
                    featured_image_url: draft.featured_image_url,
                    seo_title: draft.seo_title,
                    seo_description: draft.seo_description,
                    channel_slugs: Some(draft.channel_slugs),
                    metadata: None,
                    scheduled_at: draft.scheduled_at.map(parse_schedule).transpose()?,
                },
            )
            .await;
        match result {
            Ok(post_id) => Ok(crate::model::BlogPostCreationOutcome::Created(
                post_id.to_string(),
            )),
            Err(rustok_blog::BlogError::CreationRejected(public)) => Ok(
                crate::model::BlogPostCreationOutcome::Rejected(public.message),
            ),
            Err(error) => Err(public_blog_error(error)),
        }
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, draft);
        Err(ServerFnError::new(
            "blog/admin/create-post requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "blog/admin/update-post", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn blog_admin_update_post_native(
    scope: CreationScope,
    id: String,
    update: BlogPostUpdate,
) -> Result<crate::model::BlogPostCreationOutcome, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::Patch;
        use rustok_blog::UpdatePostInput;
        let context = native_context().await?;
        if scope.actor_id != context.auth.user_id || scope.tenant_id != context.tenant.id {
            return Err(ServerFnError::new("Blog edit scope changed"));
        }
        require_blog_posts_update_permission(&context.auth)?;
        let post_id = parse_uuid(&id, "post_id")?;
        let category_id = match update.category_id {
            Patch::Keep => Patch::Keep,
            Patch::Clear => Patch::Clear,
            Patch::Set(value) => Patch::Set(parse_uuid(&value, "category_id")?),
        };
        let scheduled_at = match update.scheduled_at {
            Patch::Keep => Patch::Keep,
            Patch::Clear => Patch::Clear,
            Patch::Set(value) => Patch::Set(parse_schedule(value)?),
        };
        let result = context
            .post_service()
            .update_post(
                context.tenant.id,
                post_id,
                security_context(&context.auth),
                update.command_id,
                UpdatePostInput {
                    locale: update.locale,
                    title: update.title,
                    content: update.content,
                    excerpt: update.excerpt,
                    slug: update.slug,
                    tags: update.tags,
                    category_id,
                    featured_image_url: update.featured_image_url,
                    seo_title: update.seo_title,
                    seo_description: update.seo_description,
                    channel_slugs: update.channel_slugs,
                    metadata: None,
                    version: update.version,
                    scheduled_at,
                },
            )
            .await;
        match result {
            Ok(()) => Ok(crate::model::BlogPostCreationOutcome::Created(post_id.to_string())),
            Err(rustok_blog::BlogError::EditRejected(public)) => Ok(
                crate::model::BlogPostCreationOutcome::Rejected(public.message),
            ),
            Err(error) => Err(public_blog_error(error)),
        }
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, id, update);
        Err(ServerFnError::new(
            "blog/admin/update-post requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "blog/admin/publish-post", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn blog_admin_publish_post_native(id: String) -> Result<(), ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        update_status(id, StatusMutation::Publish).await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = id;
        Err(ServerFnError::new(
            "blog/admin/publish-post requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "blog/admin/unpublish-post", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn blog_admin_unpublish_post_native(id: String) -> Result<(), ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        update_status(id, StatusMutation::Unpublish).await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = id;
        Err(ServerFnError::new(
            "blog/admin/unpublish-post requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "blog/admin/pin-post", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn blog_admin_pin_post_native(id: String) -> Result<(), ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        update_status(id, StatusMutation::Pin).await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = id;
        Err(ServerFnError::new(
            "blog/admin/pin-post requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "blog/admin/unpin-post", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn blog_admin_unpin_post_native(id: String) -> Result<(), ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        update_status(id, StatusMutation::Unpin).await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = id;
        Err(ServerFnError::new(
            "blog/admin/unpin-post requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "blog/admin/archive-post", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn blog_admin_archive_post_native(id: String) -> Result<(), ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        update_status(id, StatusMutation::Archive).await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = id;
        Err(ServerFnError::new(
            "blog/admin/archive-post requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "blog/admin/restore-post", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn blog_admin_restore_post_native(id: String) -> Result<(), ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        update_status(id, StatusMutation::Restore).await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = id;
        Err(ServerFnError::new(
            "blog/admin/restore-post requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
enum StatusMutation {
    Publish,
    Unpublish,
    Pin,
    Unpin,
    Archive,
    Restore,
}

#[cfg(feature = "ssr")]
async fn update_status(id: String, mutation: StatusMutation) -> Result<(), ServerFnError> {
    let context = native_context().await?;
    match &mutation {
        StatusMutation::Pin | StatusMutation::Unpin => {
            require_blog_posts_update_permission(&context.auth)?;
        }
        _ => require_blog_posts_publish_permission(&context.auth)?,
    }
    let post_id = parse_uuid(&id, "post_id")?;
    let service = context.post_service();
    let security = security_context(&context.auth);
    match mutation {
        StatusMutation::Publish => {
            service
                .publish_post(context.tenant.id, post_id, security)
                .await
        }
        StatusMutation::Unpublish => {
            service
                .unpublish_post(context.tenant.id, post_id, security)
                .await
        }
        StatusMutation::Pin => service.pin_post(context.tenant.id, post_id, security).await,
        StatusMutation::Unpin => {
            service
                .unpin_post(context.tenant.id, post_id, security)
                .await
        }
        StatusMutation::Archive => {
            service
                .archive_post(context.tenant.id, post_id, security, None)
                .await
        }
        StatusMutation::Restore => {
            service
                .restore_post(context.tenant.id, post_id, security)
                .await
        }
    }
    .map_err(public_blog_error)?;

    Ok(())
}

#[server(prefix = "/api/fn", endpoint = "blog/admin/delete-post", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn blog_admin_delete_post_native(id: String) -> Result<bool, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let context = native_context().await?;
        require_blog_posts_delete_permission(&context.auth)?;
        let post_id = parse_uuid(&id, "post_id")?;
        context
            .post_service()
            .delete_post(context.tenant.id, post_id, security_context(&context.auth))
            .await
            .map_err(public_blog_error)?;
        Ok(true)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = id;
        Err(ServerFnError::new(
            "blog/admin/delete-post requires the `ssr` feature",
        ))
    }
}

/// Mints a draft preview token through the owner service. The plaintext secret
/// crosses the server-function boundary exactly once; the service stores only
/// its SHA-256 digest and the listing surface never returns it again.
#[server(prefix = "/api/fn", endpoint = "blog/admin/create-preview-token", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn blog_admin_create_preview_token_native(
    post_id: String,
    ttl_hours: Option<i64>,
) -> Result<crate::model::BlogPreviewToken, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_blog::PreviewTokenService;

        let context = native_context().await?;
        require_blog_posts_update_permission(&context.auth)?;
        let post_id = parse_uuid(&post_id, "post_id")?;
        let token = PreviewTokenService::new(context.db, context.event_bus)
            .create_token(
                context.tenant.id,
                post_id,
                security_context(&context.auth),
                ttl_hours,
            )
            .await
            .map_err(public_blog_error)?;
        Ok(crate::model::BlogPreviewToken {
            id: token.id.to_string(),
            token: token.token.ok_or_else(|| {
                ServerFnError::new("preview token create result is missing its one-time plaintext")
            })?,
            post_id: token.post_id.to_string(),
            expires_at: token.expires_at.to_rfc3339(),
            created_at: token.created_at.to_rfc3339(),
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (post_id, ttl_hours);
        Err(ServerFnError::new(
            "blog/admin/create-preview-token requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "blog/admin/moderation-comments", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn blog_admin_moderation_comments_native(
    post_id: String,
    locale: Option<String>,
    page: u64,
    per_page: u64,
) -> Result<BlogModerationCommentList, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_blog::ListCommentsFilter;

        let context = native_context().await?;
        require_moderation_permission(&context.auth)?;
        let post_id = parse_uuid(&post_id, "post_id")?;
        let locale = requested_locale(locale, context.tenant.default_locale.as_str());
        let (items, total) = comment_service(&context)
            .list_for_post_with_locale_fallback(
                context.tenant.id,
                security_context(&context.auth),
                post_id,
                ListCommentsFilter {
                    locale: Some(locale),
                    page: page.max(1),
                    per_page: per_page.clamp(1, 100),
                },
                Some(context.tenant.default_locale.as_str()),
                None,
            )
            .await
            .map_err(public_blog_error)?;

        Ok(BlogModerationCommentList {
            items: items.into_iter().map(map_moderation_comment).collect(),
            total,
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (post_id, locale, page, per_page);
        Err(ServerFnError::new(
            "blog/admin/moderation-comments requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "blog/admin/moderate-comment", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn blog_admin_moderate_comment_native(
    scope: CreationScope,
    comment_id: String,
    command_id: String,
    expected_revision: String,
    status: BlogModerationStatus,
    locale: Option<String>,
) -> Result<BlogModerationOutcome, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_blog::{ModerateCommentInput, ModerateCommentStatus};

        let context = native_context().await?;
        if scope.actor_id != context.auth.user_id || scope.tenant_id != context.tenant.id {
            return Err(ServerFnError::new("Blog moderation scope changed"));
        }
        require_moderation_permission(&context.auth)?;
        let comment_id = parse_uuid(&comment_id, "comment_id")?;
        let command_id = parse_uuid(&command_id, "command_id")?;
        let status = match status {
            BlogModerationStatus::Approved => ModerateCommentStatus::Approved,
            BlogModerationStatus::Spam => ModerateCommentStatus::Spam,
            BlogModerationStatus::Trash => ModerateCommentStatus::Trash,
        };
        let result = comment_service(&context)
            .moderate_comment(
                context.tenant.id,
                comment_id,
                security_context(&context.auth),
                ModerateCommentInput {
                    command_id,
                    expected_revision: expected_revision.parse::<i64>().map_err(|_| ServerFnError::new("Invalid expected comment revision"))?,
                    status,
                    locale,
                },
                Some(context.tenant.default_locale.as_str()),
            )
            .await;
        match result {
            Ok(_) => Ok(BlogModerationOutcome::Applied),
            Err(rustok_blog::BlogError::ModerationRejected(public)) => {
                if public.code == "comments.moderation_stale_revision" {
                    Ok(BlogModerationOutcome::StaleRevision)
                } else {
                    Ok(BlogModerationOutcome::Rejected)
                }
            }
            Err(error) => Err(public_blog_error(error)),
        }
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, comment_id, command_id, expected_revision, status, locale);
        Err(ServerFnError::new(
            "blog/admin/moderate-comment requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
fn optional_text(value: String) -> Option<String> {
    let value = value.trim().to_string();
    (!value.is_empty()).then_some(value)
}

#[cfg(feature = "ssr")]
fn status_label(status: rustok_blog::BlogPostStatus) -> String {
    match status {
        rustok_blog::BlogPostStatus::Draft => "draft",
        rustok_blog::BlogPostStatus::Published => "published",
        rustok_blog::BlogPostStatus::Archived => "archived",
    }
    .to_string()
}

#[cfg(feature = "ssr")]
fn map_post_list_item(post: rustok_blog::PostSummary) -> BlogPostListItem {
    BlogPostListItem {
        id: post.id.to_string(),
        title: post.title,
        effective_locale: post.effective_locale,
        slug: Some(post.slug),
        excerpt: post.excerpt,
        status: status_label(post.status),
        // The native transport has no profile runtime data, so the Author
        // column falls back to the raw author id.
        author_id: Some(post.author_id.to_string()),
        author_profile: post
            .author_name
            .map(|display_name| crate::model::BlogAuthorProfileName { display_name }),
        created_at: post.created_at.to_rfc3339(),
        published_at: post.published_at.map(|value| value.to_rfc3339()),
        scheduled_at: post.scheduled_at.map(|value| value.to_rfc3339()),
        is_pinned: post.is_pinned,
        pinned_at: post.pinned_at.map(|value| value.to_rfc3339()),
    }
}

#[cfg(feature = "ssr")]
fn map_post_detail(post: rustok_blog::PostResponse) -> BlogPostDetail {
    BlogPostDetail {
        id: post.id.to_string(),
        requested_locale: post.requested_locale,
        effective_locale: post.effective_locale,
        available_locales: post.available_locales,
        title: post.title,
        slug: Some(post.slug),
        excerpt: post.excerpt,
        content: Some(post.content),
        content_plain_text: Some(post.content_plain_text),
        status: status_label(post.status),
        created_at: post.created_at.to_rfc3339(),
        updated_at: post.updated_at.to_rfc3339(),
        published_at: post.published_at.map(|value| value.to_rfc3339()),
        scheduled_at: post.scheduled_at.map(|value| value.to_rfc3339()),
        is_pinned: post.is_pinned,
        pinned_at: post.pinned_at.map(|value| value.to_rfc3339()),
        tags: post.tags,
        category_id: post.category_id.map(|id| id.to_string()),
        channel_slugs: post.channel_slugs,
        featured_image_url: post.featured_image_url,
        seo_title: post.seo_title,
        seo_description: post.seo_description,
        version: post.version,
    }
}

#[cfg(feature = "ssr")]
fn map_moderation_comment(comment: rustok_blog::CommentListItem) -> BlogModerationComment {
    BlogModerationComment {
        id: comment.id.to_string(),
        revision: comment.revision.to_string(),
        effective_locale: comment.effective_locale,
        author_id: comment.author_id.map(|value| value.to_string()),
        content_preview: comment.content_preview,
        status: comment.status,
        parent_comment_id: comment.parent_comment_id.map(|value| value.to_string()),
        created_at: comment.created_at,
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;

    #[test]
    fn admin_native_runtime_exposes_comments_port_selection() {
        let selector: fn(&NativeContext) -> rustok_blog::CommentService = comment_service;
        let _ = selector;
    }
}
