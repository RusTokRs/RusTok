use leptos::prelude::*;

use crate::core::{
    CommentThreadDetailRequest, CommentThreadsRequest, ModerationOutcome, ModerationScope,
    ModerationSession, RetainedModeration, SetThreadStatusCommand,
};
use rustok_comments::{
    CommentStatus, CommentThreadDetail, CommentThreadStatus, CommentThreadSummary,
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
    scope: ModerationScope,
    command: SetThreadStatusCommand,
) -> Result<CommentThreadSummary, ServerFnError> {
    comments_set_thread_status_native(scope, command.thread_id, command.status, command.expected_revision).await
}

pub(crate) async fn set_comment_status(
    command: RetainedModeration,
) -> Result<ModerationOutcome, ServerFnError> {
    comments_set_comment_status_native(command).await
}

pub(crate) async fn fetch_moderation_session() -> Result<ModerationSession, ServerFnError> {
    comments_moderation_session_native().await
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
async fn native_context() -> Result<(rustok_api::HostRuntimeContext, rustok_api::AuthContext, rustok_api::TenantContext), ServerFnError> {
    let runtime = use_context::<rustok_api::HostRuntimeContext>()
        .ok_or_else(|| ServerFnError::new("Comments runtime unavailable"))?;
    let auth = leptos_axum::extract::<rustok_api::AuthContext>().await
        .map_err(|_| ServerFnError::new("Authentication required"))?;
    let tenant = leptos_axum::extract::<rustok_api::TenantContext>().await
        .map_err(|_| ServerFnError::new("Tenant context unavailable"))?;
    if auth.tenant_id != tenant.id || auth.user_id.is_nil() || tenant.id.is_nil()
        || security_context(&auth).actor_kind != rustok_core::SecurityActorKind::User
        || !rustok_api::has_any_effective_permission(&auth.permissions, &[rustok_api::Permission::COMMENTS_MODERATE])
    {
        return Err(ServerFnError::new("Comments moderation permission required"));
    }
    match rustok_api::is_tenant_module_enabled(runtime.db(), tenant.id, "comments").await {
        Ok(true) => Ok((runtime, auth, tenant)),
        Ok(false) => Err(ServerFnError::new("Comments module is not enabled")),
        Err(_) => Err(ServerFnError::new("Comments runtime unavailable")),
    }
}

#[server(prefix = "/api/fn", endpoint = "comments/moderation-session", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn comments_moderation_session_native() -> Result<ModerationSession, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (_, auth, tenant) = native_context().await?;
        Ok(ModerationSession {
            scope: ModerationScope { tenant_id: tenant.id, actor_id: auth.user_id },
            fallback_locale: tenant.default_locale,
        })
    }
    #[cfg(not(feature = "ssr"))]
    Err(ServerFnError::new("Comments moderation requires the ssr feature"))
}

#[server(prefix = "/api/fn", endpoint = "comments/threads", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn comments_threads_native(
    page: u64,
    per_page: u64,
    target_type: String,
    thread_status: Option<CommentThreadStatus>,
    comment_status: Option<CommentStatus>,
) -> Result<CommentThreadsPayload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (runtime_ctx, auth, tenant) = native_context().await?;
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

#[server(prefix = "/api/fn", endpoint = "comments/thread-detail", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn comments_thread_detail_native(
    thread_id: String,
    locale: String,
    page: u64,
    per_page: u64,
) -> Result<CommentThreadDetail, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (runtime_ctx, auth, tenant) = native_context().await?;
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

#[server(prefix = "/api/fn", endpoint = "comments/set-thread-status", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn comments_set_thread_status_native(
    scope: ModerationScope,
    thread_id: String,
    status: CommentThreadStatus,
    expected_revision: i64,
) -> Result<CommentThreadSummary, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (runtime_ctx, auth, tenant) = native_context().await?;
        if scope != (ModerationScope { tenant_id: tenant.id, actor_id: auth.user_id }) {
            return Err(ServerFnError::new("Comments moderation scope changed"));
        }
        let command = crate::core::SetThreadStatusCommand::new(thread_id, status, expected_revision);
        let parsed_thread_id = command.validate().map_err(ServerFnError::new)?;
        let service = rustok_comments::CommentsService::new(runtime_ctx.db_clone());
        service
            .set_thread_status(
                tenant.id,
                security_context(&auth),
                parsed_thread_id,
                command.status,
                command.expected_revision,
            )
            .await
            .map_err(ServerFnError::new)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (scope, thread_id, status, expected_revision);
        Err(ServerFnError::new(
            "comments/set-thread-status requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "comments/set-comment-status", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn comments_set_comment_status_native(
    request: RetainedModeration,
) -> Result<ModerationOutcome, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{PortActor, PortContext};
        use rustok_comments::{CommentsThreadPort, SetCommentStatusRequest};
        use std::{sync::Arc, time::Duration};

        let (runtime, auth, tenant) = native_context().await?;
        let scope = ModerationScope { tenant_id: tenant.id, actor_id: auth.user_id };
        if !request.valid_for(scope) {
            return Err(ServerFnError::new("Comments moderation command or scope invalid"));
        }
        let comment_id = request.command.validate().map_err(ServerFnError::new)?;
        // The host-selected owner provider owns both the transaction and receipt.
        // Never construct a second provider or fall back to a direct service write.
        let provider = runtime.shared_get::<Arc<dyn CommentsThreadPort>>()
            .ok_or_else(|| ServerFnError::new("Comments owner provider unavailable"))?;
        let security = security_context(&auth);
        let correlation = format!("comments-admin:moderate:{comment_id}");
        let mut context = PortContext::new(
            tenant.id.to_string(), PortActor::user(auth.user_id.to_string()),
            &request.command.locale, correlation.clone(),
        )
        .with_idempotency_key(format!("{correlation}:command:{}", request.command_id))
        .with_deadline(Duration::from_secs(10))
        .with_role(security.role.to_string());
        for permission in security.permissions() {
            context = context.with_claim(permission.to_string());
        }
        let result = provider.set_comment_status(context, comment_id, SetCommentStatusRequest {
            expected_revision: request.command.expected_revision,
            status: request.command.status,
            fallback_locale: Some(request.fallback_locale),
        }).await;
        match result {
            Ok(record) if record.id == comment_id && record.status == request.command.status
                && record.revision.is_some_and(|revision| revision >= request.command.expected_revision) =>
                Ok(ModerationOutcome::Applied),
            Err(error) if !error.retryable && error.code == rustok_comments::ports::MODERATION_STALE_REVISION =>
                Ok(ModerationOutcome::StaleRevision),
            Err(error) if !error.retryable && error.code == rustok_comments::ports::MODERATION_REJECTED =>
                Ok(ModerationOutcome::Rejected),
            // An attempt error is not proof of the durable outcome. Preserve the
            // command, including when authorization changed or the response was lost.
            _ => Err(ServerFnError::new("Comments moderation outcome not confirmed")),
        }
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = request;
        Err(ServerFnError::new("Comments moderation requires the ssr feature"))
    }
}
