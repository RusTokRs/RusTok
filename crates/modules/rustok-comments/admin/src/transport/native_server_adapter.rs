use leptos::prelude::*;

use crate::core::{
    CommentThreadDetailRequest, CommentThreadsRequest, SetCommentStatusCommand,
    SetThreadStatusCommand,
};
use rustok_comments::{
    CommentRecord, CommentStatus, CommentThreadDetail, CommentThreadStatus, CommentThreadSummary,
};

use super::CommentThreadsPayload;

pub(crate) async fn fetch_threads(
    request: CommentThreadsRequest,
) -> Result<CommentThreadsPayload, ServerFnError> {
    comments_threads_native(
        request.page,
        request.per_page,
        request.target_type,
        request.thread_status,
        request.comment_status,
    )
    .await
}

pub(crate) async fn fetch_thread_detail(
    request: CommentThreadDetailRequest,
) -> Result<CommentThreadDetail, ServerFnError> {
    comments_thread_detail_native(
        request.thread_id,
        request.locale,
        request.page,
        request.per_page,
    )
    .await
}

pub(crate) async fn set_thread_status(
    command: SetThreadStatusCommand,
) -> Result<CommentThreadSummary, ServerFnError> {
    comments_set_thread_status_native(command.thread_id, command.status).await
}

pub(crate) async fn set_comment_status(
    command: SetCommentStatusCommand,
) -> Result<CommentRecord, ServerFnError> {
    comments_set_comment_status_native(command.comment_id, command.expected_revision, command.status, command.locale).await
}

#[cfg(feature = "ssr")]
fn security_context(auth: &rustok_api::AuthContext) -> rustok_core::SecurityContext {
    rustok_core::security_context_from_access_token(
        auth.user_id,
        &auth.grant_type,
        &auth.permissions,
    )
}

#[server(prefix = "/api/fn", endpoint = "comments/threads")]
async fn comments_threads_native(
    page: u64,
    per_page: u64,
    target_type: String,
    thread_status: Option<CommentThreadStatus>,
    comment_status: Option<CommentStatus>,
) -> Result<CommentThreadsPayload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let auth = leptos_axum::extract::<rustok_api::AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let service = rustok_comments::CommentsService::new(runtime_ctx.db_clone());
        let (items, total) = service
            .list_threads(
                tenant.id,
                security_context(&auth),
                rustok_comments::ListThreadsFilter {
                    page: page.max(1),
                    per_page: per_page.clamp(1, crate::core::MAX_PAGE_SIZE),
                    target_type: Some(target_type).filter(|value| !value.trim().is_empty()),
                    thread_status,
                    comment_status,
                },
            )
            .await
            .map_err(ServerFnError::new)?;
        Ok(CommentThreadsPayload { items, total })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (page, per_page, target_type, thread_status, comment_status);
        Err(ServerFnError::new(
            "comments/threads requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "comments/thread-detail")]
async fn comments_thread_detail_native(
    thread_id: String,
    locale: String,
    page: u64,
    per_page: u64,
) -> Result<CommentThreadDetail, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let auth = leptos_axum::extract::<rustok_api::AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let request =
            crate::core::CommentThreadDetailRequest::new(thread_id, locale, page, per_page);
        let parsed_thread_id = request.validate().map_err(ServerFnError::new)?;
        let effective_locale = if request.locale.is_empty() {
            tenant.default_locale.clone()
        } else {
            request.locale
        };
        let service = rustok_comments::CommentsService::new(runtime_ctx.db_clone());
        service
            .get_thread_detail(
                tenant.id,
                security_context(&auth),
                rustok_comments::GetThreadDetailFilter {
                    thread_id: parsed_thread_id,
                    locale: effective_locale,
                    fallback_locale: Some(tenant.default_locale),
                    page: request.page,
                    per_page: request.per_page.clamp(1, crate::core::MAX_PAGE_SIZE),
                },
            )
            .await
            .map_err(ServerFnError::new)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (thread_id, locale, page, per_page);
        Err(ServerFnError::new(
            "comments/thread-detail requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "comments/set-thread-status")]
async fn comments_set_thread_status_native(
    thread_id: String,
    status: CommentThreadStatus,
) -> Result<CommentThreadSummary, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let auth = leptos_axum::extract::<rustok_api::AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let command = crate::core::SetThreadStatusCommand::new(thread_id, status);
        let parsed_thread_id = command.validate().map_err(ServerFnError::new)?;
        let service = rustok_comments::CommentsService::new(runtime_ctx.db_clone());
        service
            .set_thread_status(
                tenant.id,
                security_context(&auth),
                parsed_thread_id,
                command.status,
            )
            .await
            .map_err(ServerFnError::new)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (thread_id, status);
        Err(ServerFnError::new(
            "comments/set-thread-status requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "comments/set-comment-status")]
async fn comments_set_comment_status_native(
    comment_id: String,
    expected_revision: i64,
    status: CommentStatus,
    locale: String,
) -> Result<CommentRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let auth = leptos_axum::extract::<rustok_api::AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let command = crate::core::SetCommentStatusCommand::new(comment_id, expected_revision, status, locale);
        let parsed_comment_id = command.validate().map_err(ServerFnError::new)?;
        let effective_locale = if command.locale.is_empty() {
            tenant.default_locale.clone()
        } else {
            command.locale
        };
        // Moderation is a lifecycle mutation. Use the same host-composed
        // transactional writer as the Comments port; without it, committing
        // the status would strand Blog's derived count and snapshot cursor.
        let event_bus = runtime_ctx
            .shared_get::<rustok_core::events::TransactionalEventBus>()
            .ok_or_else(|| ServerFnError::new("Comments event writer unavailable"))?;
        let service =
            rustok_comments::CommentsService::with_event_bus(runtime_ctx.db_clone(), event_bus);
        service
            .set_comment_status(
                tenant.id,
                security_context(&auth),
                parsed_comment_id,
                command.status,
                command.expected_revision,
                &effective_locale,
                Some(tenant.default_locale.as_str()),
            )
            .await
            .map_err(ServerFnError::new)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (comment_id, expected_revision, status, locale);
        Err(ServerFnError::new(
            "comments/set-comment-status requires the `ssr` feature",
        ))
    }
}
