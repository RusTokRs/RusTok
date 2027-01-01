use leptos::prelude::*;

use crate::model::{ReplyDraft, ReplyListItem};

#[cfg(feature = "ssr")]
use super::native_server_support::{
    forum_settings_providers, parse_uuid, require_expected_session, require_forum_module_enabled,
    require_permission, runtime,
};

#[server(prefix = "/api/fn", endpoint = "forum/reply-create")]
pub(super) async fn create_reply_native(
    topic_id: String,
    draft: ReplyDraft,
    expected_session_id: Option<String>,
) -> Result<ReplyListItem, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let auth = leptos_axum::extract::<rustok_api::AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        let request = leptos_axum::extract::<rustok_api::RequestContext>()
            .await
            .map_err(ServerFnError::new)?;

        let storage = rustok_api::StorageScope::admitted(&tenant, Some(&auth), None)
            .map_err(ServerFnError::new)?;
        require_expected_session(&auth, expected_session_id.as_deref())?;
        let (host, event_bus) = runtime()?;
        require_forum_module_enabled(&host, tenant.id).await?;
        require_permission(
            &auth,
            rustok_api::Permission::FORUM_REPLIES_CREATE,
            "forum_replies:create required",
        )?;

        let topic_id = parse_uuid(topic_id.as_str(), "topic_id")?;
        let parent_reply_id = draft
            .parent_reply_id
            .as_deref()
            .map(|value| parse_uuid(value, "parent_reply_id"))
            .transpose()?;
        let settings = forum_settings_providers(&host)?;
        let audience_context = rustok_forum::reply_create_audience_port_context(
            rustok_forum::ForumReplyCreateTransport::NativeServer,
            tenant.id,
            &auth,
            Some(&request),
            tenant.default_locale.as_str(),
        )
        .map_err(|error| ServerFnError::new(error.to_string()))?;
        let service = match host.shared_get::<rustok_forum::SharedForumAudienceFactsPort>() {
            Some(facts) => {
                rustok_forum::ReplyService::with_audience_facts(host.db_clone(), event_bus, facts)
            }
            None => rustok_forum::ReplyService::new(host.db_clone(), event_bus),
        };
        let service = match host.shared_get::<std::sync::Arc<dyn rustok_forum::ForumTaxonomyPort>>()
        {
            Some(port) => service.with_taxonomy_port(port),
            None => service,
        };
        let reply = service
            .with_settings_providers(settings)
            .with_mention_reader(host.shared_get::<rustok_forum::SharedForumMentionReader>())
            .create_with_audience_context(
                storage,
                rustok_core::SecurityContext::from_permission_snapshot(
                    Some(auth.user_id),
                    &auth.permissions,
                ),
                topic_id,
                audience_context,
                rustok_forum::CreateReplyInput {
                    locale: draft.locale,
                    content: draft.content,
                    parent_reply_id,
                },
            )
            .await
            .map_err(|error| ServerFnError::new(error.to_string()))?;

        Ok(ReplyListItem {
            id: reply.id.to_string(),
            locale: reply.locale,
            effective_locale: reply.effective_locale,
            topic_id: reply.topic_id.to_string(),
            author_id: reply.author_id.map(|value| value.to_string()),
            content_preview: reply.content_plain_text,
            status: reply.status,
            is_deleted: reply.is_deleted,
            parent_reply_id: reply.parent_reply_id.map(|value| value.to_string()),
            created_at: reply.created_at,
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (topic_id, draft, expected_session_id);
        Err(ServerFnError::new(
            "forum/reply-create requires the `ssr` feature",
        ))
    }
}
